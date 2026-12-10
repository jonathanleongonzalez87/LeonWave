//! Entrada dinámica (Proteus): analiza el dispositivo de entrada en vivo (nivel, tono aproximado y ataques)
//! para mover el pad. Solo mide: no reproduce ni guarda lo que entra.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::Sample;

const BLOCK: usize = 512;
/// Por debajo de este nivel RMS no se estima el tono (es ruido de fondo).
const FLOOR: f32 = 0.008;

/// Lo que se lee del análisis: nivel 0..1 (−50..0 dBFS), tono en Hz (0 = sin tono claro) y contador de ataques.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Features {
    pub level: f32,
    pub hz: f32,
    pub onsets: u32,
}

/// Analiza muestras mono bloque a bloque. Pura y determinista, para poder probarla sin dispositivo.
pub struct Tracker {
    rate: f32,
    buf: Vec<f32>,
    prev: f32,
    slow: f32,
    crossings: [u32; 4],
    k: usize,
    hz: f32,
    armed: bool,
    pub out: Features,
}

impl Tracker {
    pub fn new(rate: u32) -> Self {
        Self { rate: rate.max(8000) as f32, buf: Vec::with_capacity(BLOCK), prev: 0.0, slow: 0.0, crossings: [0; 4], k: 0, hz: 0.0, armed: true, out: Features::default() }
    }

    pub fn push(&mut self, x: f32) {
        self.buf.push(x);
        if self.buf.len() < BLOCK {
            return;
        }
        let rms = (self.buf.iter().map(|v| v * v).sum::<f32>() / BLOCK as f32).sqrt();
        // Cruces por cero ascendentes con una pequeña zona muerta (evita contar ruido).
        let (mut c, mut was_neg) = (0u32, self.prev < 0.0);
        for &v in &self.buf {
            if v < -0.01 * rms.max(0.01) {
                was_neg = true;
            } else if v >= 0.0 && was_neg {
                c += 1;
                was_neg = false;
            }
        }
        self.prev = *self.buf.last().unwrap_or(&0.0);
        self.buf.clear();
        self.crossings[self.k % 4] = c;
        self.k += 1;
        if rms > FLOOR {
            let n = self.k.min(4) as f32;
            let cs: u32 = self.crossings.iter().take(self.k.min(4)).sum();
            self.hz = cs as f32 / (n * BLOCK as f32 / self.rate);
        } else {
            self.hz = 0.0;
        }
        // Ataque: el bloque supera claramente la envolvente lenta.
        if self.armed && rms > 0.02 && rms > self.slow * 2.2 {
            self.out.onsets = self.out.onsets.wrapping_add(1);
            self.armed = false;
        } else if rms <= 0.02 || rms < self.slow * 0.6 {
            self.armed = true;
        }
        self.slow += (rms - self.slow) * if rms > self.slow { 0.15 } else { 0.05 };
        self.out.level = ((20.0 * rms.max(1e-6).log10() + 50.0) / 50.0).clamp(0.0, 1.0);
        self.out.hz = self.hz;
    }
}

#[derive(Default)]
struct Shared {
    level: AtomicU32,
    hz: AtomicU32,
    onsets: AtomicU32,
    error: std::sync::atomic::AtomicBool,
}

pub struct DynInput {
    _stream: cpal::Stream,
    shared: Arc<Shared>,
    pub device: String,
}

impl DynInput {
    pub fn start(input: Option<&str>) -> Result<Self, String> {
        let host = cpal::default_host();
        let device = match input {
            Some(n) => host.input_devices().map_err(|e| e.to_string())?.find(|d| d.name().map(|x| x == n).unwrap_or(false)).ok_or_else(|| format!("'{n}' ya no está conectado"))?,
            None => host.default_input_device().ok_or("No hay dispositivo de entrada (revisa Transporte → Dispositivos de audio)")?,
        };
        let config = device.default_input_config().map_err(|e| e.to_string())?;
        let (rate, ch, fmt) = (config.sample_rate().0, config.channels(), config.sample_format());
        let cfg: cpal::StreamConfig = config.into();
        let shared = Arc::new(Shared::default());
        let stream = match fmt {
            cpal::SampleFormat::F32 => build::<f32>(&device, &cfg, shared.clone(), rate, ch)?,
            cpal::SampleFormat::I16 => build::<i16>(&device, &cfg, shared.clone(), rate, ch)?,
            cpal::SampleFormat::U16 => build::<u16>(&device, &cfg, shared.clone(), rate, ch)?,
            _ => return Err("formato de muestra de entrada no soportado".into()),
        };
        stream.play().map_err(|e| e.to_string())?;
        Ok(Self { _stream: stream, shared, device: device.name().unwrap_or_default() })
    }
    pub fn read(&self) -> Features {
        Features { level: f32::from_bits(self.shared.level.load(Ordering::Relaxed)), hz: f32::from_bits(self.shared.hz.load(Ordering::Relaxed)), onsets: self.shared.onsets.load(Ordering::Relaxed) }
    }
    pub fn failed(&self) -> bool {
        self.shared.error.load(Ordering::Relaxed)
    }
}

fn build<T>(device: &cpal::Device, cfg: &cpal::StreamConfig, shared: Arc<Shared>, rate: u32, channels: u16) -> Result<cpal::Stream, String>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    let ch = channels.max(1) as usize;
    let mut tr = Tracker::new(rate);
    let err = shared.clone();
    device
        .build_input_stream(
            cfg,
            move |data: &[T], _| {
                for frame in data.chunks(ch) {
                    let m = frame.iter().map(|s| f32::from_sample(*s)).sum::<f32>() / frame.len() as f32;
                    tr.push(m);
                }
                shared.level.store(tr.out.level.to_bits(), Ordering::Relaxed);
                shared.hz.store(tr.out.hz.to_bits(), Ordering::Relaxed);
                shared.onsets.store(tr.out.onsets, Ordering::Relaxed);
            },
            move |_e| err.error.store(true, Ordering::Relaxed),
            None,
        )
        .map_err(|e| e.to_string())
}
