//! Motor de reproducción con cpal. Si no hay dispositivo de salida, la app sigue
//! funcionando con un reloj simulado (y sin sonido).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::resample::{kernel, Kernel};
use super::samples::Samples;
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
    /// Latencia de entrada en ms: las tomas se adelantan ese tiempo al insertarlas en la Multipista.
    #[serde(default)]
    pub input_latency_ms: f32,
}

/// Fundido cruzado al cambiar el buffer en plena reproducción (ms).
pub const XFADE_MS: f64 = 20.0;

/// Tamaños de buffer ofrecidos en la ventana.
pub const BUFFER_SIZES: [u32; 6] = [64, 128, 256, 512, 1024, 2048];

/// Duración de un bloque de `frames` muestras, en ms.
pub fn block_ms(frames: u32, rate: u32) -> f32 {
    frames as f32 * 1000.0 / rate.max(1) as f32
}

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
        p.input_latency_ms = if p.input_latency_ms.is_finite() { p.input_latency_ms.clamp(0.0, 500.0) } else { 0.0 };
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
    pub l: Samples,
    pub r: Samples,
    pub sr: u32,
    pub gain: f32,
    /// Remuestreo hacia la frecuencia del dispositivo; lo pone el motor al recibir el buffer.
    pub kernel: Option<Arc<Kernel>>,
    /// Muestra de la sesión en la que empiezan `l`/`r` (0 salvo en un tramo de una sesión larga).
    pub start: usize,
    /// Largo de todo lo que se reproduce, aunque `l`/`r` sean solo un tramo.
    pub total: usize,
    /// Comienzo de la sesión, para que la vuelta del bucle suene mientras llega su tramo.
    pub head: Option<(Samples, Samples)>,
}

impl PlayBuf {
    /// Todo el audio está en `l`/`r`.
    pub fn whole(l: Samples, r: Samples, sr: u32, gain: f32) -> Self {
        let total = l.len();
        PlayBuf { l, r, sr, gain, kernel: None, start: 0, total, head: None }
    }

    /// La muestra del instante `pos` (segundos).
    #[inline]
    fn at(&self, pos: f64) -> (f32, f32) {
        let x = pos * self.sr as f64;
        let i = x as usize;
        if i >= self.total {
            return (0.0, 0.0);
        }
        // Fuera del tramo y del comienzo: silencio hasta que llegue el tramo nuevo.
        let (bl, br, base) = if i >= self.start && i - self.start < self.l.len() {
            (&self.l, &self.r, self.start)
        } else {
            match &self.head {
                Some((hl, hr)) if i < hl.len() => (hl, hr, 0),
                _ => return (0.0, 0.0),
            }
        };
        let (l, r) = match &self.kernel {
            Some(k) => k.stereo(bl, br, x - base as f64),
            None => (bl[i - base], br[i - base]),
        };
        (l * self.gain, r * self.gain)
    }
}

#[derive(Default)]
struct Shared {
    buf: Mutex<Option<PlayBuf>>,
    /// Buffer anterior a un `swap_buffer`: se funde con el nuevo durante `xfade` muestras
    /// para que cambiar un parámetro en plena reproducción no suene como un clic.
    prev: Mutex<Option<PlayBuf>>,
    xfade: AtomicU32,
    pos: AtomicU64,
    loop_start: AtomicU64,
    loop_end: AtomicU64,
    playing: AtomicBool,
    looping: AtomicBool,
    peak_l: AtomicU32,
    peak_r: AtomicU32,
    /// Muestras del mayor bloque que ha pedido el dispositivo, y si la salida dejó de funcionar.
    block: AtomicU32,
    failed: AtomicBool,
    /// Metrónomo (sigue la posición de reproducción) y clics sueltos (cuenta previa).
    met_on: AtomicBool,
    met_bpm: AtomicU64,
    /// Clics pedidos por la interfaz: cuántos normales y cuántos de acento se han pedido.
    click_n: AtomicU32,
    click_accent: AtomicU32,
    /// Monitoreo de la entrada: cola (L, R) que llena la captura y vacía la salida.
    mon: MonitorTap,
    /// Voz de rendimiento (Kratos): parámetros en vivo y muestra nueva pendiente.
    voice_gate: AtomicBool,
    voice_pitch: AtomicU32,
    voice_level: AtomicU32,
    voice_tx: AtomicU32,
    voice_ty: AtomicU32,
    voice_new: AtomicBool,
    voice_src: Mutex<Option<super::voice::VoiceSrc>>,
    /// Captura de la salida de la voz (para guardar la interpretación).
    /// Motor de Hephaestus: 4 canales con muestra propia, pitch y nivel en vivo.
    /// Grupos de 4 voces: 0 = motor (Hephaestus), 1 = morphing (Proteus).
    eng_gate: [AtomicBool; 2],
    eng_loop: [AtomicBool; 2],
    eng_pitch: [AtomicU32; 8],
    eng_level: [AtomicU32; 8],
    eng_new: AtomicU32,
    eng_src: Mutex<[Option<super::voice::VoiceSrc>; 8]>,
    cap_on: AtomicBool,
    cap: Mutex<Vec<(f32, f32)>>,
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
    sources: Mutex<[Option<super::voice::VoiceSrc>; 9]>,
}

impl AudioEngine {
    pub fn disabled() -> Self {
        Self { _stream: None, shared: Arc::new(Shared::default()), device_name: "sin salida de audio".into(), device_rate: 48_000, sources: Default::default() }
    }

    pub fn new() -> Self {
        Self::with_prefs(&AudioPrefs::load()).0
    }

    /// Abre la salida elegida (o la del sistema). Si falla, devuelve el motor sin sonido y el motivo.
    pub fn with_prefs(prefs: &AudioPrefs) -> (Self, Option<String>) {
        Self::open(prefs, MonitorTap::default())
    }

    /// Vuelve a abrir la salida conservando el puente de monitoreo (la grabación sigue oyéndose).
    pub fn reopen(&self, prefs: &AudioPrefs) -> (Self, Option<String>) {
        // Lo que quedó en la cola ya llega tarde: conservarlo retrasaría el monitoreo para siempre.
        if let Ok(mut q) = self.shared.mon.q.lock() {
            q.clear();
        }
        let (engine, err) = Self::open(prefs, self.monitor_tap());
        // Las muestras de las voces solo se entregan una vez: se reenvían al motor nuevo.
        if let Ok(v) = self.sources.lock() {
            for (slot, src) in v.iter().enumerate() {
                if let Some(src) = src.clone() {
                    engine.set_source(slot, src);
                }
            }
        }
        (engine, err)
    }

    /// Ranuras 0..8: motor y morphing; 8: la voz del pad.
    fn set_source(&self, slot: usize, src: super::voice::VoiceSrc) {
        if slot < 8 {
            self.engine_source(slot, src);
        } else {
            self.voice_source(src);
        }
    }

    fn remember(&self, slot: usize, src: &super::voice::VoiceSrc) {
        if let Ok(mut v) = self.sources.lock() {
            v[slot] = Some(src.clone());
        }
    }

    fn open(prefs: &AudioPrefs, mon: MonitorTap) -> (Self, Option<String>) {
        match Self::try_new(prefs, mon.clone()) {
            Ok(e) => (e, None),
            Err(e) => match Self::try_new(&AudioPrefs::default(), mon) {
                // El dispositivo elegido falló: se vuelve al del sistema y se avisa.
                Ok(sys) if prefs.output.is_some() || prefs.buffer.is_some() => (sys, Some(e)),
                _ => (Self::disabled(), Some(e)),
            },
        }
    }

    /// ¿La salida abierta dejó de funcionar (se desconectó el dispositivo)?
    pub fn failed(&self) -> bool {
        self.shared.failed.load(Ordering::Relaxed)
    }

    /// Muestras que la salida llena por adelantado (0 hasta que suena el primero).
    pub fn block_frames(&self) -> u32 {
        self.shared.block.load(Ordering::Relaxed)
    }

    fn try_new(prefs: &AudioPrefs, mon: MonitorTap) -> Result<Self, String> {
        let host = cpal::default_host();
        let device = match &prefs.output {
            Some(n) => host.output_devices().map_err(|e| e.to_string())?.find(|d| d.name().map(|x| &x == n).unwrap_or(false)).ok_or_else(|| format!("'{n}' ya no está conectado"))?,
            None => host.default_output_device().ok_or("sin dispositivo")?,
        };
        let config = device.default_output_config().map_err(|e| e.to_string())?;
        let shared = Arc::new(Shared { mon, ..Default::default() });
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
        Ok(Self { _stream: Some(stream), shared, device_name: device.name().unwrap_or_default(), device_rate: rate, sources: Default::default() })
    }

    pub fn available(&self) -> bool {
        self._stream.is_some()
    }

    fn adapt(&self, mut buf: PlayBuf) -> PlayBuf {
        buf.kernel = (buf.sr != self.device_rate).then(|| kernel(buf.sr, self.device_rate));
        buf
    }

    pub fn start(&self, buf: PlayBuf, from: f64, loop_range: (f64, f64), looping: bool) {
        let buf = self.adapt(buf);
        self.shared.xfade.store(0, Ordering::Relaxed);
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
    /// El buffer anterior se funde con el nuevo en `XFADE_MS` (sin clics al mover parámetros).
    pub fn swap_buffer(&self, buf: PlayBuf) {
        let buf = self.adapt(buf);
        let old = self.shared.buf.lock().ok().and_then(|mut b| b.replace(buf));
        if let Ok(mut p) = self.shared.prev.lock() {
            // El buffer que se suelta aquí se libera en este hilo, no en el de audio.
            *p = old;
            let n = (self.device_rate as f64 * XFADE_MS / 1000.0) as u32;
            self.shared.xfade.store(if p.is_some() { n.max(1) } else { 0 }, Ordering::Relaxed);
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
    /// Muestra para la voz de Kratos (la toma el hilo de audio en el siguiente bloque).
    pub fn voice_source(&self, src: super::voice::VoiceSrc) {
        self.remember(8, &src);
        if let Ok(mut s) = self.shared.voice_src.lock() {
            *s = Some(src);
            self.shared.voice_new.store(true, Ordering::Relaxed);
        }
    }
    pub fn engine_source(&self, i: usize, src: super::voice::VoiceSrc) {
        if i < 8 {
            self.remember(i, &src);
            if let Ok(mut s) = self.shared.eng_src.lock() {
                s[i] = Some(src);
                self.shared.eng_new.fetch_or(1 << i, Ordering::Relaxed);
            }
        }
    }
    /// Parámetros de un grupo de 4 voces (`group` 0 = motor, 1 = morphing).
    pub fn engine_params(&self, group: usize, gate: bool, pitch: [f32; 4], level: [f32; 4], looping: bool) {
        let g = group.min(1);
        self.shared.eng_gate[g].store(gate, Ordering::Relaxed);
        self.shared.eng_loop[g].store(looping, Ordering::Relaxed);
        for i in 0..4 {
            self.shared.eng_pitch[g * 4 + i].store(pitch[i].to_bits(), Ordering::Relaxed);
            self.shared.eng_level[g * 4 + i].store(level[i].to_bits(), Ordering::Relaxed);
        }
    }
    pub fn voice_params(&self, gate: bool, pitch_st: f32, level: f32, tex_x: f32, tex_y: f32) {
        self.shared.voice_gate.store(gate, Ordering::Relaxed);
        self.shared.voice_pitch.store(pitch_st.to_bits(), Ordering::Relaxed);
        self.shared.voice_level.store(level.to_bits(), Ordering::Relaxed);
        self.shared.voice_tx.store(tex_x.to_bits(), Ordering::Relaxed);
        self.shared.voice_ty.store(tex_y.to_bits(), Ordering::Relaxed);
    }
    /// Empieza (o termina) la captura de lo que toca la voz. Al terminar devuelve lo capturado.
    pub fn voice_capture(&self, on: bool) -> Vec<(f32, f32)> {
        if on {
            if let Ok(mut c) = self.shared.cap.lock() {
                c.clear();
            }
            self.shared.cap_on.store(true, Ordering::Relaxed);
            vec![]
        } else {
            self.shared.cap_on.store(false, Ordering::Relaxed);
            self.shared.cap.lock().map(|mut c| std::mem::take(&mut *c)).unwrap_or_default()
        }
    }
    pub fn voice_capturing(&self) -> bool {
        self.shared.cap_on.load(Ordering::Relaxed)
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
    pub fn set_loop_range(&self, r: (f64, f64)) {
        f64_store(&self.shared.loop_start, r.0);
        f64_store(&self.shared.loop_end, r.1);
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
    let mut voice = super::voice::Voice::default();
    let mut eng: [super::voice::Voice; 8] = Default::default();
    let err = shared.clone();
    device
        .build_output_stream(
            cfg,
            move |data: &mut [T], _| {
                shared.block.fetch_max((data.len() / channels.max(1)) as u32, Ordering::Relaxed);
                let playing = shared.playing.load(Ordering::Relaxed);
                let guard = if playing { shared.buf.try_lock().ok() } else { None };
                let buf = guard.as_ref().and_then(|g| g.as_ref());
                let mut xf_left = shared.xfade.load(Ordering::Relaxed);
                let prev_guard = if playing && xf_left > 0 { shared.prev.try_lock().ok() } else { None };
                let prev = prev_guard.as_ref().and_then(|g| g.as_ref());
                let xf_len = ((rate as f64 * XFADE_MS / 1000.0) as u32).max(1);
                let mut pos = f64_load(&shared.pos);
                let ls = f64_load(&shared.loop_start);
                let le = f64_load(&shared.loop_end);
                let looping = shared.looping.load(Ordering::Relaxed);
                let total = buf.map(|b| b.total as f64 / b.sr as f64).unwrap_or(0.0);
                let end = if looping && le > ls { le } else { total };
                let met = shared.met_on.load(Ordering::Relaxed);
                let bpm = f64_load(&shared.met_bpm).max(20.0);
                let mut mon = if shared.mon.on.load(Ordering::Relaxed) { shared.mon.q.try_lock().ok() } else { None };
                if shared.voice_new.swap(false, Ordering::Relaxed) {
                    if let Ok(mut s) = shared.voice_src.try_lock() {
                        if let Some(src) = s.take() {
                            voice.set_source(src);
                        }
                    } else {
                        shared.voice_new.store(true, Ordering::Relaxed);
                    }
                }
                let vp = super::voice::VoiceParams { gate: shared.voice_gate.load(Ordering::Relaxed), pitch_st: f32::from_bits(shared.voice_pitch.load(Ordering::Relaxed)), level: f32::from_bits(shared.voice_level.load(Ordering::Relaxed)), tex_x: f32::from_bits(shared.voice_tx.load(Ordering::Relaxed)), tex_y: f32::from_bits(shared.voice_ty.load(Ordering::Relaxed)), looping: true };
                let nm = shared.eng_new.load(Ordering::Relaxed);
                if nm != 0 {
                    if let Ok(mut s) = shared.eng_src.try_lock() {
                        for i in 0..8 {
                            if nm & (1 << i) != 0 {
                                if let Some(src) = s[i].take() {
                                    eng[i].set_source(src);
                                }
                            }
                        }
                        shared.eng_new.fetch_and(!nm, Ordering::Relaxed);
                    }
                }
                let eg: [bool; 2] = std::array::from_fn(|g| shared.eng_gate[g].load(Ordering::Relaxed));
                let elp: [bool; 2] = std::array::from_fn(|g| shared.eng_loop[g].load(Ordering::Relaxed));
                let ep: [f32; 8] = std::array::from_fn(|i| f32::from_bits(shared.eng_pitch[i].load(Ordering::Relaxed)));
                let el: [f32; 8] = std::array::from_fn(|i| f32::from_bits(shared.eng_level[i].load(Ordering::Relaxed)));
                let eng_live = eg[0] || eg[1] || eng.iter().any(|v| v.is_active());
                let voice_live = voice.has_source() && (vp.gate || voice.is_active());
                let mut cap = if shared.cap_on.load(Ordering::Relaxed) { shared.cap.try_lock().ok() } else { None };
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
                            (l, r) = buf.at(pos);
                            if xf_left > 0 {
                                if let Some(pb) = prev {
                                    // Del buffer viejo al nuevo, con ganancias complementarias.
                                    let w = xf_left.min(xf_len) as f32 / xf_len as f32;
                                    let (ol, or) = pb.at(pos);
                                    l = l * (1.0 - w) + ol * w;
                                    r = r * (1.0 - w) + or * w;
                                }
                                xf_left -= 1;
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
                    let (mut vl, mut vr) = if voice_live { voice.next(&vp, rate) } else { (0.0, 0.0) };
                    if eng_live {
                        for i in 0..8 {
                            let pr = super::voice::VoiceParams { gate: eg[i / 4], pitch_st: ep[i], level: el[i], tex_x: 0.0, tex_y: 0.0, looping: elp[i / 4] };
                            let (a, b) = eng[i].next(&pr, rate);
                            vl += a;
                            vr += b;
                        }
                    }
                    if let Some(c) = cap.as_mut() {
                        if c.len() < rate as usize * 120 {
                            c.push((vl, vr));
                        }
                    }
                    l += vl;
                    r += vr;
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
                if prev.is_some() {
                    shared.xfade.store(xf_left, Ordering::Relaxed);
                }
                shared.peak_l.store(pk_l.to_bits(), Ordering::Relaxed);
                shared.peak_r.store(pk_r.to_bits(), Ordering::Relaxed);
                if stopped {
                    shared.playing.store(false, Ordering::Relaxed);
                }
            },
            // Con cualquier error el hilo de audio se detiene: hay que abrir otra salida.
            move |_e| err.failed.store(true, Ordering::Relaxed),
            None,
        )
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn un_tramo_se_lee_en_su_sitio_y_fuera_hay_silencio() {
        let s = |v: &[f32]| Samples::from_vec(v.to_vec());
        let buf = PlayBuf { l: s(&[0.5, 0.6]), r: s(&[0.5, 0.6]), sr: 1, gain: 1.0, kernel: None, start: 10, total: 20, head: Some((s(&[0.1]), s(&[0.1]))) };
        let at = |t: f64| buf.at(t).0;
        assert_eq!((at(10.0), at(11.0), at(0.0)), (0.5, 0.6, 0.1));
        assert_eq!((at(9.0), at(12.0), at(25.0)), (0.0, 0.0, 0.0));
    }
}
