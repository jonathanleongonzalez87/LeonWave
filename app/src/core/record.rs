//! Captura de audio desde el dispositivo de entrada (cpal). La aplicación retira lo capturado en
//! cada cuadro y lo escribe en un WAV (`take_file`); en memoria solo queda lo aún no retirado.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::Sample;

use super::audio::{AudioPrefs, MonitorTap};
use super::samples::Samples;

/// Largo máximo de una toma: un WAV no pasa de 4 GB (casi 3 h estéreo a 48 kHz).
pub const MAX_REC_FRAMES: usize = 500_000_000;

/// Cuadros por bloque del resumen de onda en vivo.
pub const WAVE_BLOCK: usize = 512;

/// Resumen para dibujar en vivo: (mínimo, máximo) por bloque de `WAVE_BLOCK` cuadros.
pub type Wave = Arc<Mutex<Vec<(f32, f32)>>>;

/// Lo capturado de cada fuente: (izquierdo, derecho). En una fuente mono el derecho queda vacío.
pub type Chunks = Vec<(Vec<f32>, Vec<f32>)>;

/// Entradas que se pueden grabar a la vez.
pub const MAX_SOURCES: usize = 16;

/// Muestra (L, R) que toma una fuente de un cuadro del dispositivo: `channel` 0 = canales 1 y 2;
/// n = solo el canal n, como mono (si no existe, el último).
pub fn pick(frame: &[f32], channel: u8) -> (f32, f32) {
    let get = |i: usize| frame.get(i.min(frame.len().saturating_sub(1))).copied().unwrap_or(0.0);
    if channel > 0 {
        let c = get(channel as usize - 1);
        (c, c)
    } else {
        (get(0), get(1))
    }
}

#[derive(Default)]
struct Shared {
    data: Mutex<Chunks>,
    waves: Vec<Wave>,
    frames: AtomicUsize,
    peak_l: AtomicU32,
    peak_r: AtomicU32,
    full: AtomicBool,
    error: AtomicBool,
}

pub struct Recorder {
    _stream: cpal::Stream,
    shared: Arc<Shared>,
    pub rate: u32,
    pub channels: u16,
    pub device: String,
    /// Por cada fuente pedida, si se graba en estéreo.
    pub stereo: Vec<bool>,
}

/// Una toma terminada: frecuencia y canales (si el dispositivo es mono, R es copia de L).
#[derive(Clone, Debug)]
pub struct Take {
    pub rate: u32,
    pub l: Samples,
    pub r: Samples,
    pub truncated: bool,
    /// Nombre del archivo en que quedó la toma.
    pub name: Option<String>,
    /// Pista que la pidió al empezar a grabar.
    pub track: Option<u32>,
    pub stereo: bool,
}

impl Recorder {
    pub fn start(prefs: &AudioPrefs, tap: Option<MonitorTap>, sources: &[u8]) -> Result<Self, String> {
        let host = cpal::default_host();
        let device = match &prefs.input {
            Some(n) => host.input_devices().map_err(|e| e.to_string())?.find(|d| d.name().map(|x| &x == n).unwrap_or(false)).ok_or_else(|| format!("'{n}' ya no está conectado"))?,
            None => host.default_input_device().ok_or("No hay dispositivo de entrada (revisa Transporte → Dispositivos de audio)")?,
        };
        let config = device.default_input_config().map_err(|e| e.to_string())?;
        let rate = config.sample_rate().0;
        let channels = config.channels();
        let fmt = config.sample_format();
        let mut cfg: cpal::StreamConfig = config.into();
        // El buffer elegido vale también para grabar.
        if let Some(b) = prefs.buffer {
            cfg.buffer_size = cpal::BufferSize::Fixed(b);
        }
        let stereo: Vec<bool> = sources.iter().map(|&c| c == 0 && channels > 1).collect();
        let room = |on: bool| Vec::with_capacity(if on { rate as usize } else { 0 });
        let data = stereo.iter().map(|&s| (room(true), room(s))).collect();
        let waves = sources.iter().map(|_| Wave::default()).collect();
        let shared = Arc::new(Shared { data: Mutex::new(data), waves, ..Default::default() });
        let src: Vec<(u8, bool)> = sources.iter().copied().zip(stereo.iter().copied()).collect();
        let stream = match fmt {
            cpal::SampleFormat::F32 => build::<f32>(&device, &cfg, shared.clone(), rate, channels, tap, src)?,
            cpal::SampleFormat::I16 => build::<i16>(&device, &cfg, shared.clone(), rate, channels, tap, src)?,
            cpal::SampleFormat::U16 => build::<u16>(&device, &cfg, shared.clone(), rate, channels, tap, src)?,
            _ => return Err("formato de muestra de entrada no soportado".into()),
        };
        stream.play().map_err(|e| e.to_string())?;
        Ok(Self { _stream: stream, shared, rate, channels, device: device.name().unwrap_or_default(), stereo })
    }

    /// Entrega (y quita) lo capturado desde la última llamada: para escribirlo en un archivo mientras se graba.
    pub fn drain(&self) -> Chunks {
        // Se deja sitio reservado para que el hilo de audio no tenga que pedir memoria.
        let room = |on: bool| Vec::with_capacity(if on { self.rate as usize / 5 } else { 0 });
        let empty = self.stereo.iter().map(|&s| (room(true), room(s))).collect();
        self.shared.data.lock().map(|mut d| std::mem::replace(&mut *d, empty)).unwrap_or_default()
    }
    /// Resumen de onda de cada fuente, compartido con la interfaz.
    pub fn waves(&self) -> Vec<Wave> {
        self.shared.waves.clone()
    }
    pub fn seconds(&self) -> f64 {
        self.shared.frames.load(Ordering::Relaxed) as f64 / self.rate as f64
    }
    /// Picos de entrada desde la última lectura.
    pub fn take_peaks(&self) -> (f32, f32) {
        (f32::from_bits(self.shared.peak_l.swap(0, Ordering::Relaxed)), f32::from_bits(self.shared.peak_r.swap(0, Ordering::Relaxed)))
    }
    pub fn is_full(&self) -> bool {
        self.shared.full.load(Ordering::Relaxed)
    }
    pub fn failed(&self) -> bool {
        self.shared.error.load(Ordering::Relaxed)
    }
    /// Detiene la captura y entrega lo que faltaba por retirar.
    pub fn finish(self) -> Chunks {
        drop(self._stream);
        self.shared.data.lock().map(|mut d| std::mem::take(&mut *d)).unwrap_or_default()
    }
}

fn build<T>(device: &cpal::Device, cfg: &cpal::StreamConfig, shared: Arc<Shared>, rate: u32, channels: u16, tap: Option<MonitorTap>, src: Vec<(u8, bool)>) -> Result<cpal::Stream, String>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    let ch = channels.max(1) as usize;
    let cap = MAX_REC_FRAMES;
    let err = shared.clone();
    // (mínimo, máximo, cuadros) del bloque de onda en curso de cada fuente.
    let mut blocks = vec![(0.0f32, 0.0f32, 0usize); src.len()];
    let mut buf = vec![0.0f32; ch];
    // Al monitor cada entrada entra una sola vez, aunque la graben varias pistas.
    let heard: Vec<bool> = src.iter().enumerate().map(|(i, s)| !src[..i].iter().any(|o| o.0 == s.0)).collect();
    device
        .build_input_stream(
            cfg,
            move |data: &[T], _| {
                let have = shared.frames.load(Ordering::Relaxed);
                if have >= cap {
                    shared.full.store(true, Ordering::Relaxed);
                    return;
                }
                let Ok(mut d) = shared.data.lock() else { return };
                // Monitoreo: solo si está activo y la salida corre a la misma frecuencia (no se remuestrea).
                let mut mon = tap.as_ref().filter(|t| t.on.load(Ordering::Relaxed) && t.out_rate.load(Ordering::Relaxed) == rate).and_then(|t| t.q.try_lock().ok().map(|q| (t, q)));
                let (mut pl, mut pr) = (0.0f32, 0.0f32);
                for frame in data.chunks_exact(ch) {
                    for (b, &s) in buf.iter_mut().zip(frame) {
                        *b = f32::from_sample(s);
                    }
                    let (mut ml, mut mr) = (0.0f32, 0.0f32);
                    for (i, (&(channel, stereo), (l_out, r_out))) in src.iter().zip(d.iter_mut()).enumerate() {
                        let (l, r) = pick(&buf, channel);
                        pl = pl.max(l.abs());
                        pr = pr.max(r.abs());
                        l_out.push(l);
                        if stereo {
                            r_out.push(r);
                        }
                        if heard[i] {
                            ml += l;
                            mr += r;
                        }
                        let (bmin, bmax, bn) = &mut blocks[i];
                        let m = (l + r) * 0.5;
                        *bmin = bmin.min(m);
                        *bmax = bmax.max(m);
                        *bn += 1;
                        if *bn == WAVE_BLOCK {
                            if let Ok(mut w) = shared.waves[i].lock() {
                                w.push((*bmin, *bmax));
                            }
                            (*bmin, *bmax, *bn) = (0.0, 0.0, 0);
                        }
                    }
                    if let Some((_, q)) = &mut mon {
                        q.push_back((ml, mr));
                    }
                }
                shared.frames.fetch_add(data.len() / ch, Ordering::Relaxed);
                // Tope de ~120 ms en la cola de monitoreo para que la latencia no crezca.
                if let Some((_, q)) = &mut mon {
                    let cap = (rate as usize) * 12 / 100;
                    while q.len() > cap {
                        q.pop_front();
                    }
                }
                shared.peak_l.fetch_max(pl.to_bits(), Ordering::Relaxed);
                shared.peak_r.fetch_max(pr.to_bits(), Ordering::Relaxed);
            },
            move |_e| err.error.store(true, Ordering::Relaxed),
            None,
        )
        .map_err(|e| e.to_string())
}
