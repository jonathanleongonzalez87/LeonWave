//! Motor de reproducción con cpal. Si no hay dispositivo de salida, la app sigue
//! funcionando con un reloj simulado (y sin sonido).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::samples::Samples;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

pub struct PlayBuf {
    pub l: Samples,
    pub r: Samples,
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
        match Self::try_new() {
            Ok(e) => e,
            Err(_) => Self::disabled(),
        }
    }

    fn try_new() -> Result<Self, String> {
        let host = cpal::default_host();
        let device = host.default_output_device().ok_or("sin dispositivo")?;
        let config = device.default_output_config().map_err(|e| e.to_string())?;
        let shared = Arc::new(Shared::default());
        let rate = config.sample_rate().0;
        let channels = config.channels() as usize;
        let fmt = config.sample_format();
        let cfg: cpal::StreamConfig = config.into();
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
    device
        .build_output_stream(
            cfg,
            move |data: &mut [T], _| {
                let silence = T::from_sample(0.0f32);
                let playing = shared.playing.load(Ordering::Relaxed);
                let guard = if playing { shared.buf.try_lock().ok() } else { None };
                let Some(guard) = guard else {
                    data.iter_mut().for_each(|s| *s = silence);
                    return;
                };
                let Some(buf) = guard.as_ref() else {
                    data.iter_mut().for_each(|s| *s = silence);
                    return;
                };
                let mut pos = f64_load(&shared.pos);
                let ls = f64_load(&shared.loop_start);
                let le = f64_load(&shared.loop_end);
                let looping = shared.looping.load(Ordering::Relaxed);
                let total = buf.l.len() as f64 / buf.sr as f64;
                let end = if looping && le > ls { le } else { total };
                let mut pk_l = f32::from_bits(shared.peak_l.load(Ordering::Relaxed));
                let mut pk_r = f32::from_bits(shared.peak_r.load(Ordering::Relaxed));
                let mut stopped = false;
                for frame in data.chunks_mut(channels) {
                    if pos >= end {
                        if looping {
                            pos = if le > ls { ls } else { 0.0 };
                        } else {
                            stopped = true;
                        }
                    }
                    let (mut l, mut r) = (0.0, 0.0);
                    if !stopped {
                        let i = (pos * buf.sr as f64) as usize;
                        if i < buf.l.len() {
                            l = buf.l[i] * buf.gain;
                            r = buf.r[i] * buf.gain;
                        }
                        pos += dt;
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
                f64_store(&shared.pos, pos.min(end));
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
