//! Motor de reproducción con cpal. Si no hay dispositivo de salida, la app sigue
//! funcionando con un reloj simulado (y sin sonido).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

/// Preferencias de dispositivos (se guardan en `%APPDATA%\LeonWaveudio.json`). `None` = el del sistema.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AudioPrefs {
    #[serde(default)]
    pub output: Option<String>,
    #[serde(default)]
    pub input: Option<String>,
    /// Tamaño de buffer de salida en muestras (`None` = el del dispositivo).
    #[serde(default)]
    pub buffer: Option<u32>,
    /// Metrónomo, monitoreo de la entrada al grabar y compases de cuenta previa (0, 1 o 2).
    #[serde(default)]
    pub metronome: bool,
    #[serde(default)]
    pub monitor: bool,
    #[serde(default)]
    pub count_in: u8,
}

/// Tamaños de buffer ofrecidos en la ventana.
pub const BUFFER_SIZES: [u32; 6] = [64, 128, 256, 512, 1024, 2048];

impl AudioPrefs {
    fn path() -> std::path::PathBuf {
        crate::workspaces::config_dir().join("audio.json")
    }
    pub fn load() -> Self {
        let mut p: Self = std::fs::read_to_string(Self::path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        // Datos de un archivo externo: nombres acotados y buffer permitido.
        p.output = p.output.filter(|s| s.len() <= 200);
        p.input = p.input.filter(|s| s.len() <= 200);
        p.buffer = p.buffer.filter(|b| BUFFER_SIZES.contains(b));
        p.count_in = p.count_in.min(2);
        p
    }
    pub fn save(&self) -> Result<(), String> {
        let _ = std::fs::create_dir_all(crate::workspaces::config_dir());
        std::fs::write(Self::path(), serde_json::to_string_pretty(self).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
    }
}

/// Dispositivos disponibles: (salidas, entradas, salida por defecto, entrada por defecto).
pub struct DeviceList {
    pub outputs: Vec<String>,
    pub inputs: Vec<String>,
    pub default_output: Option<String>,
    pub default_input: Option<String>,
}

pub fn list_devices() -> DeviceList {
    let host = cpal::default_host();
    let names = |it: Result<Vec<cpal::Device>, String>| -> Vec<String> {
        let mut v: Vec<String> = it.unwrap_or_default().iter().filter_map(|d| d.name().ok()).collect();
        v.sort();
        v.dedup();
        v
    };
    DeviceList {
        outputs: names(host.output_devices().map(|i| i.collect()).map_err(|e| e.to_string())),
        inputs: names(host.input_devices().map(|i| i.collect()).map_err(|e| e.to_string())),
        default_output: host.default_output_device().and_then(|d| d.name().ok()),
        default_input: host.default_input_device().and_then(|d| d.name().ok()),
    }
}

/// Datos de un dispositivo de entrada: (canales, frecuencia). Para mostrar en la ventana.
pub fn input_info(name: Option<&str>) -> Result<(String, u16, u32), String> {
    let host = cpal::default_host();
    let dev = match name {
        Some(n) => host.input_devices().map_err(|e| e.to_string())?.find(|d| d.name().map(|x| x == n).unwrap_or(false)).ok_or("el dispositivo ya no está conectado")?,
        None => host.default_input_device().ok_or("no hay dispositivo de entrada")?,
    };
    let c = dev.default_input_config().map_err(|e| e.to_string())?;
    Ok((dev.name().unwrap_or_default(), c.channels(), c.sample_rate().0))
}

pub struct PlayBuf {
    pub l: Arc<Vec<f32>>,
    pub r: Arc<Vec<f32>>,
    pub sr: u32,
    pub gain: f32,
}

#[derive(Default)]
struct Shared {
    buf: Mutex<Option<PlayBuf>>,
    pos: AtomicU64,
    loop_start: AtomicU64,
    loop_end: AtomicU64,
    playing: AtomicBool,
    looping: AtomicBool,
    peak_l: AtomicU32,
    peak_r: AtomicU32,
    /// Metrónomo (sigue la posición de reproducción) y clics sueltos (cuenta previa).
    met_on: AtomicBool,
    met_bpm: AtomicU64,
    /// Clics pedidos por la interfaz: cuántos normales y cuántos de acento se han pedido.
    click_n: AtomicU32,
    click_accent: AtomicU32,
    /// Monitoreo de la entrada: cola (L, R) que llena la captura y vacía la salida.
    mon: MonitorTap,
}

/// Puente entre la captura de entrada y la salida para oír lo que se graba.
#[derive(Clone, Default)]
pub struct MonitorTap {
    pub on: Arc<AtomicBool>,
    pub q: Arc<Mutex<std::collections::VecDeque<(f32, f32)>>>,
    pub out_rate: Arc<AtomicU32>,
}

fn f64_load(a: &AtomicU64) -> f64 {
    f64::from_bits(a.load(Ordering::Relaxed))
}
fn f64_store(a: &AtomicU64, v: f64) {
    a.store(v.to_bits(), Ordering::Relaxed)
}

pub struct AudioEngine {
    _stream: Option<cpal::Stream>,
    shared: Arc<Shared>,
    pub device_name: String,
    pub device_rate: u32,
}

impl AudioEngine {
    pub fn disabled() -> Self {
        Self { _stream: None, shared: Arc::new(Shared::default()), device_name: "sin salida de audio".into(), device_rate: 48_000 }
    }

    pub fn new() -> Self {
        Self::with_prefs(&AudioPrefs::load()).0
    }

    /// Abre la salida elegida (o la del sistema). Si falla, devuelve el motor sin sonido y el motivo.
    pub fn with_prefs(prefs: &AudioPrefs) -> (Self, Option<String>) {
        match Self::try_new(prefs) {
            Ok(e) => (e, None),
            Err(e) => match Self::try_new(&AudioPrefs::default()) {
                // El dispositivo elegido falló: se vuelve al del sistema y se avisa.
                Ok(sys) if prefs.output.is_some() || prefs.buffer.is_some() => (sys, Some(e)),
                _ => (Self::disabled(), Some(e)),
            },
        }
    }

    fn try_new(prefs: &AudioPrefs) -> Result<Self, String> {
        let host = cpal::default_host();
        let device = match &prefs.output {
            Some(n) => host.output_devices().map_err(|e| e.to_string())?.find(|d| d.name().map(|x| &x == n).unwrap_or(false)).ok_or_else(|| format!("'{n}' ya no está conectado"))?,
            None => host.default_output_device().ok_or("sin dispositivo")?,
        };
        let config = device.default_output_config().map_err(|e| e.to_string())?;
        let shared = Arc::new(Shared::default());
        let rate = config.sample_rate().0;
        shared.mon.out_rate.store(rate, Ordering::Relaxed);
        let channels = config.channels() as usize;
        let fmt = config.sample_format();
        let mut cfg: cpal::StreamConfig = config.into();
        if let Some(b) = prefs.buffer {
            cfg.buffer_size = cpal::BufferSize::Fixed(b);
        }
        let stream = match fmt {
            cpal::SampleFormat::F32 => build::<f32>(&device, &cfg, shared.clone(), rate, channels)?,
            cpal::SampleFormat::I16 => build::<i16>(&device, &cfg, shared.clone(), rate, channels)?,
            cpal::SampleFormat::U16 => build::<u16>(&device, &cfg, shared.clone(), rate, channels)?,
            _ => return Err("formato de muestra no soportado".into()),
        };
        stream.play().map_err(|e| e.to_string())?;
        Ok(Self { _stream: Some(stream), shared, device_name: device.name().unwrap_or_default(), device_rate: rate })
    }

    pub fn available(&self) -> bool {
        self._stream.is_some()
    }

    pub fn start(&self, buf: PlayBuf, from: f64, loop_range: (f64, f64), looping: bool) {
        if let Ok(mut b) = self.shared.buf.lock() {
            *b = Some(buf);
        }
        f64_store(&self.shared.pos, from);
        f64_store(&self.shared.loop_start, loop_range.0);
        f64_store(&self.shared.loop_end, loop_range.1);
        self.shared.looping.store(looping, Ordering::Relaxed);
        self.shared.playing.store(true, Ordering::Relaxed);
    }

    /// Cambia el audio en curso (por ejemplo, tras mover un fader) sin cortar la reproducción.
    pub fn swap_buffer(&self, buf: PlayBuf) {
        if let Ok(mut b) = self.shared.buf.lock() {
            *b = Some(buf);
        }
    }

    pub fn set_metronome(&self, on: bool, bpm: f64) {
        self.shared.met_on.store(on, Ordering::Relaxed);
        f64_store(&self.shared.met_bpm, bpm.clamp(20.0, 400.0));
    }
    /// Un clic suelto (cuenta previa); `accent` = primer tiempo del compás.
    pub fn click(&self, accent: bool) {
        if accent { &self.shared.click_accent } else { &self.shared.click_n }.fetch_add(1, Ordering::Relaxed);
    }
    pub fn monitor_tap(&self) -> MonitorTap {
        self.shared.mon.clone()
    }
    pub fn set_monitor(&self, on: bool) {
        self.shared.mon.on.store(on, Ordering::Relaxed);
        if !on {
            if let Ok(mut q) = self.shared.mon.q.lock() {
                q.clear();
            }
        }
    }

    pub fn stop(&self) {
        self.shared.playing.store(false, Ordering::Relaxed);
    }
    pub fn set_looping(&self, l: bool) {
        self.shared.looping.store(l, Ordering::Relaxed);
    }
    pub fn seek(&self, t: f64) {
        f64_store(&self.shared.pos, t);
    }
    pub fn position(&self) -> f64 {
        f64_load(&self.shared.pos)
    }
    pub fn is_playing(&self) -> bool {
        self.shared.playing.load(Ordering::Relaxed)
    }
    /// Lee y reinicia los picos medidos desde la última llamada.
    pub fn take_peaks(&self) -> (f32, f32) {
        let l = f32::from_bits(self.shared.peak_l.swap(0, Ordering::Relaxed));
        let r = f32::from_bits(self.shared.peak_r.swap(0, Ordering::Relaxed));
        (l, r)
    }
}

fn build<T>(device: &cpal::Device, cfg: &cpal::StreamConfig, shared: Arc<Shared>, rate: u32, channels: usize) -> Result<cpal::Stream, String>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    let dt = 1.0 / rate as f64;
    // Estado del generador de clics (vive en el hilo de audio).
    let (mut seen_n, mut seen_a, mut last_beat) = (0u32, 0u32, i64::MIN);
    let (mut click_left, mut click_len, mut click_freq, mut click_phase) = (0usize, 1usize, 1000.0f32, 0.0f32);
    device
        .build_output_stream(
            cfg,
            move |data: &mut [T], _| {
                let playing = shared.playing.load(Ordering::Relaxed);
                let guard = if playing { shared.buf.try_lock().ok() } else { None };
                let buf = guard.as_ref().and_then(|g| g.as_ref());
                let mut pos = f64_load(&shared.pos);
                let ls = f64_load(&shared.loop_start);
                let le = f64_load(&shared.loop_end);
                let looping = shared.looping.load(Ordering::Relaxed);
                let total = buf.map(|b| b.l.len() as f64 / b.sr as f64).unwrap_or(0.0);
                let end = if looping && le > ls { le } else { total };
                let met = shared.met_on.load(Ordering::Relaxed);
                let bpm = f64_load(&shared.met_bpm).max(20.0);
                let mut mon = if shared.mon.on.load(Ordering::Relaxed) { shared.mon.q.try_lock().ok() } else { None };
                let (nn, na) = (shared.click_n.load(Ordering::Relaxed), shared.click_accent.load(Ordering::Relaxed));
                if buf.is_none() {
                    last_beat = i64::MIN;
                }
                let mut pk_l = f32::from_bits(shared.peak_l.load(Ordering::Relaxed));
                let mut pk_r = f32::from_bits(shared.peak_r.load(Ordering::Relaxed));
                let mut stopped = false;
                let mut start_click = |accent: bool, left: &mut usize, len: &mut usize, freq: &mut f32, ph: &mut f32| {
                    *freq = if accent { 1500.0 } else { 1000.0 };
                    *len = (rate as f64 * 0.03) as usize;
                    *left = *len;
                    *ph = 0.0;
                };
                if nn != seen_n || na != seen_a {
                    start_click(na != seen_a, &mut click_left, &mut click_len, &mut click_freq, &mut click_phase);
                    (seen_n, seen_a) = (nn, na);
                }
                for frame in data.chunks_mut(channels) {
                    let (mut l, mut r) = (0.0f32, 0.0f32);
                    if let Some(buf) = buf {
                        if pos >= end && !stopped {
                            if looping {
                                pos = if le > ls { ls } else { 0.0 };
                            } else {
                                stopped = true;
                            }
                        }
                        if !stopped {
                            let i = (pos * buf.sr as f64) as usize;
                            if i < buf.l.len() {
                                l = buf.l[i] * buf.gain;
                                r = buf.r[i] * buf.gain;
                            }
                            if met {
                                let beat = (pos * bpm / 60.0).floor() as i64;
                                if beat != last_beat {
                                    // Al arrancar a mitad de un tiempo no suena; sí si se arranca justo sobre él.
                                    if last_beat != i64::MIN || (pos * bpm / 60.0).fract() < 0.03 {
                                        start_click(beat.rem_euclid(4) == 0, &mut click_left, &mut click_len, &mut click_freq, &mut click_phase);
                                    }
                                    last_beat = beat;
                                }
                            }
                            pos += dt;
                        }
                    }
                    if let Some(q) = mon.as_mut() {
                        if let Some((ml, mr)) = q.pop_front() {
                            l += ml;
                            r += mr;
                        }
                    }
                    if click_left > 0 {
                        let env = click_left as f32 / click_len as f32;
                        let v = (click_phase * std::f32::consts::TAU).sin() * env * 0.5;
                        click_phase = (click_phase + click_freq / rate as f32).fract();
                        click_left -= 1;
                        l += v;
                        r += v;
                    }
                    pk_l = pk_l.max(l.abs());
                    pk_r = pk_r.max(r.abs());
                    for (c, s) in frame.iter_mut().enumerate() {
                        let v = match (channels, c) {
                            (1, _) => (l + r) * 0.5,
                            (_, 0) => l,
                            (_, 1) => r,
                            _ => 0.0,
                        };
                        *s = T::from_sample(v.clamp(-1.0, 1.0));
                    }
                }
                if buf.is_some() {
                    f64_store(&shared.pos, pos.min(end));
                }
                shared.peak_l.store(pk_l.to_bits(), Ordering::Relaxed);
                shared.peak_r.store(pk_r.to_bits(), Ordering::Relaxed);
                if stopped {
                    shared.playing.store(false, Ordering::Relaxed);
                }
            },
            |_err| {},
            None,
        )
        .map_err(|e| e.to_string())
}
