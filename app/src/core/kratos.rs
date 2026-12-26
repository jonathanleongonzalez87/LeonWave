//! Kratos — biblioteca de sonidos (fase 1, Issue #70). Todo sonido sale de muestras reales del usuario:
//! aquí se indexa una carpeta, se cortan los golpes de los archivos compilados y se prepara la preescucha.
//! Los originales nunca se modifican. El trabajo pesado corre en hilos; la interfaz solo consulta.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};

use super::audio_io;

/// Tope de archivos indexados y profundidad de carpetas (límites contra carpetas enormes o enlaces circulares).
pub const MAX_ASSETS: usize = 5000;
pub const MAX_DEPTH: usize = 4;
/// Segundos máximos que se cargan de un archivo (los ambientes largos se leen por el inicio).
pub const LOAD_MAX_SECS: f64 = 120.0;
/// Bajo esta frecuencia el archivo se marca de calidad reducida (sin agudos).
pub const LOW_RATE: u32 = 32_000;
/// Licencia por defecto del pack de stock (anotada por el usuario).
pub const DEFAULT_LICENSE: &str = "Pixabay · free stock";

#[derive(Clone, Debug)]
pub struct Asset {
    pub path: PathBuf,
    pub name: String,
    pub category: String,
    pub duration: f64,
    pub rate: u32,
    pub channels: u16,
}

impl Asset {
    pub fn low_quality(&self) -> bool {
        self.rate < LOW_RATE
    }
}

/// Rechaza rutas de red (Windows enviaría credenciales NTLM al servidor) y de dispositivo.
pub fn validate_dir(p: &Path) -> Result<PathBuf, String> {
    let raw = p.to_string_lossy();
    if raw.starts_with(r"\\") || raw.starts_with("//") {
        return Err("no se admiten rutas de red (UNC)".into());
    }
    let canon = std::fs::canonicalize(p).map_err(|e| format!("no se pudo abrir la carpeta: {e}"))?;
    let s = canon.to_string_lossy().to_string();
    let s = match s.strip_prefix(r"\\?\") {
        Some(rest) if rest.len() >= 2 && rest.as_bytes()[1] == b':' => rest.to_string(),
        _ => s,
    };
    if s.starts_with(r"\\") {
        return Err("no se admiten rutas de red (UNC)".into());
    }
    let out = PathBuf::from(s);
    if !out.is_dir() {
        return Err("no es una carpeta".into());
    }
    Ok(out)
}

/// Frecuencia, canales y duración leyendo solo las cabeceras de los paquetes (sin decodificar): rápido incluso en MP3 de 14 min.
pub fn probe_audio(path: &Path) -> Result<(u32, u16, f64), String> {
    use symphonia::core::codecs::CODEC_TYPE_NULL;
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let probed = symphonia::default::get_probe().format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default()).map_err(|_| "formato no reconocido".to_string())?;
    let mut format = probed.format;
    let track = format.tracks().iter().find(|t| t.codec_params.codec != CODEC_TYPE_NULL).ok_or("sin pista de audio")?;
    let (id, rate, channels, frames) = (track.id, track.codec_params.sample_rate, track.codec_params.channels.map(|c| c.count() as u16), track.codec_params.n_frames);
    let rate = rate.ok_or("sin frecuencia de muestreo")?;
    let frames = match frames {
        Some(n) => n,
        None => {
            // Sin largo en la cabecera: se suman las duraciones de los paquetes, sin decodificar.
            let mut sum = 0u64;
            while let Ok(p) = format.next_packet() {
                if p.track_id() == id {
                    sum += p.dur;
                }
            }
            sum
        }
    };
    Ok((rate, channels.unwrap_or(2), frames as f64 / rate as f64))
}

fn scan_into(root: &Path, dir: &Path, depth: usize, out: &mut Vec<Asset>) {
    if depth > MAX_DEPTH || out.len() >= MAX_ASSETS {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let Ok(ft) = e.file_type() else { continue };
        // Los enlaces simbólicos no se siguen (evita ciclos y salir de la carpeta elegida).
        if ft.is_symlink() {
            continue;
        }
        let p = e.path();
        if ft.is_dir() {
            scan_into(root, &p, depth + 1, out);
        } else if ft.is_file() && audio_io::is_openable(&p) {
            if out.len() >= MAX_ASSETS {
                return;
            }
            let Ok((rate, channels, duration)) = probe_audio(&p) else { continue };
            if duration <= 0.0 {
                continue;
            }
            let rel = p.strip_prefix(root).unwrap_or(&p);
            let category = rel.components().next().filter(|_| rel.components().count() > 1).map(|c| c.as_os_str().to_string_lossy().to_string()).unwrap_or_else(|| "General".into());
            let name = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            out.push(Asset { path: p, name, category, duration, rate, channels });
        }
    }
}

/// Indexa una carpeta (recursivo, con topes). Orden estable por categoría y nombre.
pub fn scan(root: &Path) -> Result<Vec<Asset>, String> {
    let root = validate_dir(root)?;
    let mut out = vec![];
    scan_into(&root, &root, 0, &mut out);
    out.sort_by(|a, b| a.category.to_lowercase().cmp(&b.category.to_lowercase()).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(out)
}

/// Corta un audio en golpes individuales por silencio: devuelve rangos (inicio, fin) en segundos.
/// Si no hay silencios claros devuelve el archivo entero. Máx. 256 golpes.
pub fn detect_hits(l: &[f32], r: &[f32], rate: u32) -> Vec<(f64, f64)> {
    let n = l.len().min(r.len());
    let dur = n as f64 / rate as f64;
    let whole = vec![(0.0, dur)];
    let w = ((rate as f64 * 0.01) as usize).max(1);
    if n < w * 4 {
        return whole;
    }
    let env: Vec<f32> = (0..n / w)
        .map(|i| {
            let s = &l[i * w..(i + 1) * w];
            let t = &r[i * w..(i + 1) * w];
            ((s.iter().zip(t).map(|(a, b)| ((a + b) * 0.5).powi(2)).sum::<f32>()) / w as f32).sqrt()
        })
        .collect();
    let peak = env.iter().cloned().fold(0.0f32, f32::max);
    if peak < 1e-4 {
        return whole;
    }
    let mut sorted = env.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let floor = sorted[sorted.len() / 10];
    // Umbral: sobre el ruido de fondo y al menos -30 dB bajo el pico, sin pasar de la mitad del pico.
    let thr = (floor * 3.0).max(peak * 0.03).min(peak * 0.5);
    let wsec = w as f64 / rate as f64;
    let mut regions: Vec<(usize, usize)> = vec![];
    let mut i = 0;
    while i < env.len() {
        if env[i] >= thr {
            let s = i;
            while i < env.len() && env[i] >= thr {
                i += 1;
            }
            regions.push((s, i));
        } else {
            i += 1;
        }
    }
    // Se unen regiones separadas por menos de 150 ms y se descartan las menores de 50 ms.
    let gap = (0.15 / wsec) as usize;
    let mut merged: Vec<(usize, usize)> = vec![];
    for (s, e) in regions {
        match merged.last_mut() {
            Some(last) if s.saturating_sub(last.1) < gap => last.1 = e,
            _ => merged.push((s, e)),
        }
    }
    merged.retain(|(s, e)| (e - s) as f64 * wsec >= 0.05);
    if merged.len() <= 1 {
        return whole;
    }
    merged.truncate(256);
    let mut out: Vec<(f64, f64)> = vec![];
    for (k, (s, e)) in merged.iter().enumerate() {
        let start = (*s as f64 * wsec - 0.015).max(0.0);
        let mut end = (*e as f64 * wsec + 0.12).min(dur);
        if let Some((ns, _)) = merged.get(k + 1) {
            end = end.min(*ns as f64 * wsec - 0.005).max(start + 0.02);
        }
        let start = out.last().map(|(_, pe)| start.max(*pe)).unwrap_or(start);
        if end > start {
            out.push((start, end));
        }
    }
    // Un sonido continuo (ambiente, ruido) no es una serie de golpes: si las regiones cubren casi todo, se deja entero.
    let covered: f64 = out.iter().map(|(s, e)| e - s).sum();
    if out.len() <= 1 || covered > dur * 0.6 {
        whole
    } else {
        out
    }
}

/// Un archivo cargado para trabajar: audio (estéreo), golpes detectados y resumen para dibujar.
pub struct Loaded {
    pub asset: usize,
    pub rate: u32,
    pub l: Arc<Vec<f32>>,
    pub r: Arc<Vec<f32>>,
    pub hits: Vec<(f64, f64)>,
    pub truncated: bool,
    /// (mínimo, máximo) por columna para dibujar la onda completa.
    pub peaks: Vec<(f32, f32)>,
}

pub const PEAK_COLS: usize = 1200;

fn load(asset: usize, path: &Path) -> Result<Loaded, String> {
    let (d, truncated) = audio_io::read_prefix(path, LOAD_MAX_SECS)?;
    let rate = d.sample_rate;
    let l = d.l;
    let r = d.r.unwrap_or_else(|| l.clone());
    let hits = detect_hits(&l, &r, rate);
    let n = l.len();
    let peaks = (0..PEAK_COLS)
        .map(|c| {
            let (a, b) = (c * n / PEAK_COLS, ((c + 1) * n / PEAK_COLS).max(c * n / PEAK_COLS + 1).min(n));
            l[a..b].iter().zip(&r[a..b]).fold((0.0f32, 0.0f32), |(mn, mx), (x, y)| {
                let m = (x + y) * 0.5;
                (mn.min(m), mx.max(m))
            })
        })
        .collect();
    Ok(Loaded { asset, rate, l: Arc::new(l.to_vec()), r: Arc::new(r.to_vec()), hits, truncated, peaks })
}

/// Prepara un trozo para sonar: copia con fundidos cortos (sin clics al empezar ni terminar).
pub fn prepare_slice(loaded: &Loaded, start: f64, end: f64) -> (Vec<f32>, Vec<f32>) {
    let rate = loaded.rate as f64;
    let n = loaded.l.len().min(loaded.r.len());
    let a = ((start.max(0.0) * rate) as usize).min(n);
    let b = ((end.max(start) * rate) as usize).min(n);
    let mut l = loaded.l[a..b].to_vec();
    let mut r = loaded.r[a..b].to_vec();
    let fade = ((rate * 0.008) as usize).min(l.len() / 2);
    for i in 0..fade {
        let g = i as f32 / fade as f32;
        l[i] *= g;
        r[i] *= g;
        let j = l.len() - 1 - i;
        l[j] *= g;
        r[j] *= g;
    }
    (l, r)
}

// ---- Ares: arsenal de 4 capas ----

pub const LAYER_NAMES: [&str; 4] = ["STRIKE", "FORGE", "QUAKE", "ECHO"];
pub const LAYER_ROLES: [&str; 4] = ["Transient", "Core Body", "Sub Thump", "Canyon Tail"];
/// Categorías de la biblioteca de donde sale cada capa al randomizar.
const LAYER_CATS: [&[&str]; 4] = [&["Impacts", "Foleys"], &["Impacts", "Beast", "Foleys"], &["Subs", "Impacts"], &["Ambients", "Whooshes", "Risers"]];
pub const LAYER_MAX_SECS: f64 = 6.0;
pub const OFFSET_MAX_MS: f32 = 500.0;
pub const ARES_RATE: u32 = 48_000;

/// Audio de una capa ya preparado: sin silencio en los extremos, con fundidos y máximo `LAYER_MAX_SECS`.
pub struct LayerAudio {
    pub rate: u32,
    pub l: Vec<f32>,
    pub r: Vec<f32>,
}

impl LayerAudio {
    pub fn secs(&self) -> f64 {
        self.l.len() as f64 / self.rate.max(1) as f64
    }
}

fn layer_from(loaded: &Loaded, fades: bool) -> LayerAudio {
    layer_from_max(loaded, fades, LAYER_MAX_SECS)
}

fn layer_from_max(loaded: &Loaded, fades: bool, max_secs: f64) -> LayerAudio {
    let mut l = (*loaded.l).clone();
    let mut r = (*loaded.r).clone();
    trim_silence(&mut l, &mut r, loaded.rate);
    let max = (max_secs * loaded.rate as f64) as usize;
    l.truncate(max);
    r.truncate(max);
    let n = l.len();
    // Las capas de un solo disparo llevan fundidos; las de bucle no (el bucle ya cruza el final con el inicio).
    let (fi, fo) = if fades { (((loaded.rate as usize) / 500).min(n / 2), ((loaded.rate as usize) / 50).min(n / 2)) } else { (0, 0) };
    for i in 0..fi {
        let g = i as f32 / fi as f32;
        l[i] *= g;
        r[i] *= g;
    }
    for i in 0..fo {
        let g = i as f32 / fo as f32;
        l[n - 1 - i] *= g;
        r[n - 1 - i] *= g;
    }
    LayerAudio { rate: loaded.rate, l, r }
}

/// Mezcla capas (audio, desfase en segundos, ganancia) a `out_rate`. Si pasa de −0,3 dBFS, baja el conjunto.
pub fn render_layers(layers: &[(&LayerAudio, f32, f32)], out_rate: u32) -> (Vec<f32>, Vec<f32>) {
    let total = layers.iter().map(|(a, off, _)| off.max(0.0) as f64 + a.secs()).fold(0.0, f64::max);
    let n = (total * out_rate as f64).ceil() as usize;
    let (mut ol, mut or) = (vec![0.0f32; n], vec![0.0f32; n]);
    for (a, off, gain) in layers {
        let start = (off.max(0.0) as f64 * out_rate as f64) as usize;
        let step = a.rate as f64 / out_rate as f64;
        let len = a.l.len().min(a.r.len());
        let mut i = 0usize;
        loop {
            let pos = i as f64 * step;
            let k = pos as usize;
            if k + 1 >= len || start + i >= n {
                break;
            }
            let f = (pos - k as f64) as f32;
            ol[start + i] += (a.l[k] + (a.l[k + 1] - a.l[k]) * f) * gain;
            or[start + i] += (a.r[k] + (a.r[k + 1] - a.r[k]) * f) * gain;
            i += 1;
        }
    }
    let peak = ol.iter().chain(or.iter()).fold(0.0f32, |m, x| m.max(x.abs()));
    if peak > 0.966 {
        let g = 0.966 / peak;
        ol.iter_mut().for_each(|x| *x *= g);
        or.iter_mut().for_each(|x| *x *= g);
    }
    (ol, or)
}

pub struct Layer {
    pub asset: Option<usize>,
    pub name: String,
    pub offset_ms: f32,
    pub gain: f32,
    pub mute: bool,
    pub solo: bool,
    pub error: Option<String>,
    /// Duración recortada en segundos (None = el sonido completo).
    pub trim_s: Option<f64>,
    audio: Option<Arc<LayerAudio>>,
    rx: Option<Receiver<Result<LayerAudio, String>>>,
}

impl Default for Layer {
    fn default() -> Self {
        Self { asset: None, name: String::new(), offset_ms: 0.0, gain: 0.9, mute: false, solo: false, error: None, trim_s: None, audio: None, rx: None }
    }
}

/// Lo que la pantalla necesita saber de una capa.
#[derive(Clone, Debug)]
pub struct LayerView {
    pub name: String,
    pub offset_ms: f32,
    pub gain: f32,
    pub mute: bool,
    pub solo: bool,
    pub loading: bool,
    /// Duración que suena (con el recorte aplicado).
    pub secs: f64,
    /// Duración del sonido completo.
    pub full_secs: f64,
    pub error: Option<String>,
}

fn trimmed(a: &LayerAudio, secs: f64) -> LayerAudio {
    let n = ((secs * a.rate as f64) as usize).min(a.l.len()).min(a.r.len());
    let (mut l, mut r) = (a.l[..n].to_vec(), a.r[..n].to_vec());
    let fo = ((a.rate as usize) / 50).min(n / 2);
    for i in 0..fo {
        let g = i as f32 / fo as f32;
        l[n - 1 - i] *= g;
        r[n - 1 - i] *= g;
    }
    LayerAudio { rate: a.rate, l, r }
}

fn rand_u64() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static S: AtomicU64 = AtomicU64::new(0);
    let mut x = S.load(Ordering::Relaxed);
    if x == 0 {
        x = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(88172645463325252) | 1;
    }
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    S.store(x, Ordering::Relaxed);
    x
}

// ---- Hephaestus: motor con RPM ----

pub const ENG_NAMES: [&str; 4] = ["INTAKE", "EXHAUST", "TURBO", "SUB"];
pub const ENG_ROLES: [&str; 4] = ["Admisión", "Escape", "Turbina", "Sub"];
pub const IDLE_RPM: f32 = 800.0;
pub const REDLINE_RPM: f32 = 9500.0;
/// Cuánto sube el pitch (semitonos) cada canal entre ralentí y línea roja.
const ENG_RANGE_ST: [f32; 4] = [12.0, 9.0, 19.0, 7.0];
/// Nivel de cada canal en ralentí (la turbina solo aparece al acelerar).
const ENG_IDLE_LEVEL: [f32; 4] = [0.55, 0.7, 0.0, 0.8];
/// Curva de respuesta de las RPM (la misma del diseño: norm^1.35).
pub const ENG_CURVE: f32 = 1.35;
/// Categorías de donde sale cada canal al randomizar el motor.
const ENG_CATS: [&[&str]; 4] = [&["Foleys", "Ambients"], &["Beast", "Impacts", "Foleys"], &["Risers", "Whooshes"], &["Subs", "Impacts"]];
/// Nombres de la biblioteca que se prueban para armar el motor la primera vez.
const ENG_DEFAULTS: [&str; 4] = ["Mechanical Motor", "Big motor", "Motor brake sound", "Sub Down"];

pub fn rpm_norm(rpm: f32) -> f32 {
    ((rpm - IDLE_RPM) / (REDLINE_RPM - IDLE_RPM)).clamp(0.0, 1.0)
}
pub fn eng_pitch_st(ch: usize, rpm: f32) -> f32 {
    ENG_RANGE_ST[ch.min(3)] * rpm_norm(rpm).powf(ENG_CURVE)
}
pub fn eng_level(ch: usize, rpm: f32) -> f32 {
    let n = rpm_norm(rpm);
    let k = if ch == 2 { n * n } else { n.sqrt() };
    ENG_IDLE_LEVEL[ch.min(3)] + (1.0 - ENG_IDLE_LEVEL[ch.min(3)]) * k
}
pub fn gear_of(rpm: f32) -> u8 {
    (rpm_norm(rpm) * 6.0).floor().min(5.0) as u8 + 1
}

#[derive(Clone, Copy, Debug)]
pub struct Engine {
    pub rpm: f32,
    /// Encendido: el motor suena (en un solo disparo, suena una vez por encendido).
    pub on: bool,
    pub oneshot: bool,
    /// Barrido automático ralentí ↔ línea roja.
    pub auto: bool,
    pub active: usize,
}

impl Default for Engine {
    fn default() -> Self {
        Self { rpm: 2450.0, on: false, oneshot: false, auto: false, active: 0 }
    }
}

// ---- Proteus: morphing de 4 esquinas ----

pub const MOR_NAMES: [&str; 4] = ["A", "B", "C", "D"];
const MOR_CATS: [&[&str]; 4] = [&["Beast"], &["Foleys", "Cloth & Leather"], &["Beast", "Whooshes"], &["Subs", "Impacts"]];
const MOR_DEFAULTS: [&str; 4] = ["Deep Monster Growl", "Chirrido de puerta", "Dragon growl", "Sub Down"];
/// Constante de tiempo (s) con que el cursor alcanza el punto elegido: Slow, Medium, Fast.
pub const MOR_TAU: [f32; 3] = [1.0, 0.3, 0.06];

/// Pesos bilineales de las 4 esquinas (A arriba-izq, B arriba-der, C abajo-izq, D abajo-der); suman 1.
pub fn morph_weights(x: f32, y: f32) -> [f32; 4] {
    let (x, y) = (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
    [(1.0 - x) * (1.0 - y), x * (1.0 - y), (1.0 - x) * y, x * y]
}

#[derive(Clone, Copy, Debug)]
pub struct Morph {
    /// Punto elegido y punto actual (el cursor lo persigue a la velocidad elegida), 0..1; y=0 es arriba.
    pub x: f32,
    pub y: f32,
    pub cx: f32,
    pub cy: f32,
    pub speed: u8,
    /// Sostener: sigue sonando sin mantener el clic.
    pub on: bool,
    pub pressed: bool,
    pub active: usize,
    /// Punto que persigue el cursor: el elegido más lo que aporta la entrada dinámica.
    pub tx: f32,
    pub ty: f32,
}

/// Entrada dinámica de Proteus: ajustes (0..1), lo último medido y el estado de la captura.
#[derive(Clone, Debug)]
pub struct DynIn {
    pub enabled: bool,
    /// Sensibilidad de amplitud: el volumen mueve el cursor en vertical.
    pub amp: f32,
    /// Seguimiento de tono: el tono mueve el cursor en horizontal.
    pub freq: f32,
    /// Ancho: cuánto del pad puede recorrer la entrada alrededor del punto elegido.
    pub band: f32,
    /// Densidad de transitorios: cada ataque da un empujón al cursor.
    pub trans: f32,
    pub level: f32,
    pub hz: f32,
    fnorm: f32,
    onsets_seen: u32,
    kick: (f32, f32),
    rng: u64,
    /// La captura está corriendo.
    pub live: bool,
    pub error: Option<String>,
}

impl Default for DynIn {
    fn default() -> Self {
        Self { enabled: false, amp: 0.76, freq: 0.62, band: 0.48, trans: 0.84, level: 0.0, hz: 0.0, fnorm: 0.5, onsets_seen: 0, kick: (0.0, 0.0), rng: 0x2545_F491_4F6C_DD1D, live: false, error: None }
    }
}

impl Default for Morph {
    fn default() -> Self {
        Self { x: 0.5, y: 0.5, cx: 0.5, cy: 0.5, speed: 1, on: false, pressed: false, active: 0, tx: 0.5, ty: 0.5 }
    }
}

// ---- Tartarus: voz a criatura ----

pub const TAR_NODES: [&str; 4] = ["Abyss Pitch", "Cerberus Ring", "Chaos Granular", "Titan Trigger"];
/// Máximo de voz que se procesa (segundos).
pub const TAR_MAX_SECS: f64 = 30.0;
const TAR_TRIGGER_DEFAULT: &str = "Large Monster Roar";

#[derive(Default)]
struct TarState {
    params: super::tartarus::TarParams,
    active: usize,
    src: Option<(String, Arc<super::tartarus::Sig>)>,
    src_rx: Option<Receiver<Result<LayerAudio, String>>>,
    src_err: Option<String>,
    trig: Option<(String, Arc<super::tartarus::Sig>)>,
    trig_rx: Option<Receiver<Result<LayerAudio, String>>>,
    out: Option<Arc<super::tartarus::Sig>>,
    out_peaks: Vec<(f32, f32)>,
    render_rx: Option<Receiver<super::tartarus::Sig>>,
    play_after: bool,
    defaults_done: bool,
}

fn to_sig(a: LayerAudio) -> super::tartarus::Sig {
    super::tartarus::Sig { rate: a.rate, l: a.l, r: a.r }
}

#[derive(Default)]
struct Inner {
    dynin: DynIn,
    tar: TarState,
    mor: Morph,
    mor_layers: [Layer; 4],
    mor_src: [Option<super::voice::VoiceSrc>; 4],
    mor_defaults_done: bool,
    eng: Engine,
    eng_layers: [Layer; 4],
    eng_src: [Option<super::voice::VoiceSrc>; 4],
    eng_defaults_done: bool,
    /// Módulo visible: 0 = Olympus, 1 = Ares.
    module: u8,
    layers: [Layer; 4],
    layer_active: usize,
    ares_loop: bool,
    /// Duración de la mezcla que suena ahora y su posición (para el cabezal); `ares_dirty` pide rehacerla en vivo.
    ares_len: Option<f64>,
    ares_pos: f64,
    ares_dirty: bool,
    root: Option<PathBuf>,
    assets: Vec<Asset>,
    scan_rx: Option<Receiver<Result<Vec<Asset>, String>>>,
    scan_error: Option<String>,
    load_rx: Option<(usize, Receiver<Result<Loaded, String>>)>,
    load_error: Option<String>,
    loaded: Option<Arc<Loaded>>,
    selected: Option<usize>,
    query: String,
    category: Option<String>,
    /// Orden de sonar pendiente (la toma la aplicación y la manda al motor de audio).
    play_req: Option<(Vec<f32>, Vec<f32>, u32, bool)>,
    stop_req: bool,
    /// Posición de la preescucha en el archivo (segundos) para dibujar el cursor.
    preview: Option<(f64, f64)>,
    /// Pad de rendimiento (Olympus): posición 0..1, pulsado, estilo, auto y muestra pendiente de enviar al motor.
    pad: Pad,
    voice_src: Option<super::voice::VoiceSrc>,
    voice_key: Option<(usize, i64, i64)>,
    /// Captura de la interpretación: orden pendiente (true = empezar, false = terminar) y resultado.
    capture_req: Option<bool>,
    capturing: bool,
    captured: Option<(u32, Vec<f32>, Vec<f32>)>,
}

#[derive(Clone, Copy, Debug)]
pub struct Pad {
    pub x: f32,
    pub y: f32,
    pub gate: bool,
    /// Pad de textura (0..1; ty=0 es la fila de arriba: Regular/Noisy).
    pub tx: f32,
    pub ty: f32,
    pub auto: bool,
}

impl Default for Pad {
    fn default() -> Self {
        Self { x: 0.5, y: 0.5, gate: false, tx: 0.42, ty: 0.38, auto: false }
    }
}

impl Pad {
    /// X = pitch (−12..+12 semitonos), Y = nivel.
    pub fn pitch_st(&self) -> f32 {
        (self.x.clamp(0.0, 1.0) - 0.5) * 24.0
    }
    pub fn level(&self) -> f32 {
        self.y.clamp(0.0, 1.0).powf(1.2)
    }
}

/// Recorta silencio al principio y al final (bajo −60 dB) con un margen corto.
pub fn trim_silence(l: &mut Vec<f32>, r: &mut Vec<f32>, rate: u32) {
    let thr = 0.001f32;
    let n = l.len().min(r.len());
    let first = (0..n).find(|&i| l[i].abs() > thr || r[i].abs() > thr);
    let last = (0..n).rev().find(|&i| l[i].abs() > thr || r[i].abs() > thr);
    if let (Some(a), Some(b)) = (first, last) {
        let pad = (rate as usize) / 50;
        let (a, b) = (a.saturating_sub(pad), (b + pad).min(n - 1));
        *l = l[a..=b].to_vec();
        *r = r[a..=b].to_vec();
    }
}

/// Estado compartido de Kratos (se clona barato: es un `Arc`).
#[derive(Clone, Default)]
pub struct Kratos(Arc<Mutex<Inner>>);

impl std::fmt::Debug for Kratos {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Kratos")
    }
}

/// Dónde está la carpeta de ajustes de Kratos.
fn error_set(d: &DynIn) -> bool {
    d.error.is_some()
}

fn presets_path() -> PathBuf {
    match std::env::var_os("LW_PRESETS") {
        Some(p) => PathBuf::from(p),
        None => crate::workspaces::config_dir().join("kratos_presets.json"),
    }
}

fn config_path() -> PathBuf {
    crate::workspaces::config_dir().join("kratos.json")
}

/// Busca `reference/SFX Pack` subiendo desde el ejecutable (útil en desarrollo).
fn find_default_root() -> Option<PathBuf> {
    let mut dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    for _ in 0..9 {
        let cand = dir.join("reference").join("SFX Pack");
        if cand.is_dir() {
            return Some(cand);
        }
        if !dir.pop() {
            break;
        }
    }
    None
}

impl Kratos {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Carga la carpeta guardada (o busca la del pack) y empieza a indexar.
    pub fn init(&self) {
        let saved: Option<PathBuf> = std::fs::read_to_string(config_path()).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).and_then(|v| v.get("root").and_then(|r| r.as_str().map(PathBuf::from)));
        if let Some(root) = saved.filter(|p| p.is_dir()).or_else(find_default_root) {
            let _ = self.set_root(&root, false);
        }
    }

    pub fn set_root(&self, root: &Path, save: bool) -> Result<(), String> {
        let root = validate_dir(root)?;
        if save {
            let _ = std::fs::create_dir_all(crate::workspaces::config_dir());
            let _ = std::fs::write(config_path(), serde_json::json!({"root": root.to_string_lossy()}).to_string());
        }
        let mut g = self.lock();
        g.root = Some(root);
        g.selected = None;
        g.loaded = None;
        drop(g);
        self.rescan();
        Ok(())
    }

    pub fn rescan(&self) {
        let mut g = self.lock();
        let Some(root) = g.root.clone() else { return };
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(scan(&root));
        });
        g.scan_rx = Some(rx);
        g.scan_error = None;
    }

    /// Trae los resultados de los hilos (se llama cada cuadro).
    pub fn poll(&self) {
        let mut g = self.lock();
        if let Some(rx) = &g.scan_rx {
            match rx.try_recv() {
                Ok(Ok(a)) => {
                    g.assets = a;
                    g.scan_rx = None;
                }
                Ok(Err(e)) => {
                    g.scan_error = Some(e);
                    g.scan_rx = None;
                }
                Err(TryRecvError::Disconnected) => g.scan_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        {
            let t = &mut g.tar;
            if let Some(rx) = &t.src_rx {
                match rx.try_recv() {
                    Ok(r) => {
                        t.src_rx = None;
                        match r {
                            Ok(a) => {
                                let name = t.src.as_ref().map(|(n, _)| n.clone()).unwrap_or_default();
                                t.src = Some((name, Arc::new(to_sig(a))));
                            }
                            Err(e) => {
                                t.src = None;
                                t.src_err = Some(e);
                            }
                        }
                    }
                    Err(TryRecvError::Disconnected) => t.src_rx = None,
                    Err(TryRecvError::Empty) => {}
                }
            }
            if let Some(rx) = &t.trig_rx {
                match rx.try_recv() {
                    Ok(r) => {
                        t.trig_rx = None;
                        let name = t.trig.as_ref().map(|(n, _)| n.clone()).unwrap_or_default();
                        t.trig = r.ok().map(|a| (name, Arc::new(to_sig(a))));
                    }
                    Err(TryRecvError::Disconnected) => t.trig_rx = None,
                    Err(TryRecvError::Empty) => {}
                }
            }
        }
        let mut render_done: Option<super::tartarus::Sig> = None;
        if let Some(rx) = &g.tar.render_rx {
            match rx.try_recv() {
                Ok(o) => render_done = Some(o),
                Err(TryRecvError::Disconnected) => g.tar.render_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(o) = render_done {
            g.tar.render_rx = None;
            let n = o.l.len().max(1);
            g.tar.out_peaks = (0..600).map(|c| {
                let (a, b) = (c * n / 600, ((c + 1) * n / 600).max(c * n / 600 + 1).min(n));
                o.l[a..b].iter().zip(&o.r[a..b]).fold((0.0f32, 0.0f32), |(mn, mx), (x, y)| {
                    let m = (x + y) * 0.5;
                    (mn.min(m), mx.max(m))
                })
            }).collect();
            if g.tar.play_after {
                g.tar.play_after = false;
                g.play_req = Some((o.l.clone(), o.r.clone(), o.rate, false));
                g.preview = None;
            }
            g.tar.out = Some(Arc::new(o));
        }
        let mut arrived = false;
        for l in g.layers.iter_mut() {
            if let Some(rx) = &l.rx {
                match rx.try_recv() {
                    Ok(Ok(a)) => {
                        l.audio = Some(Arc::new(a));
                        l.rx = None;
                        arrived = true;
                    }
                    Ok(Err(e)) => {
                        l.error = Some(e);
                        l.rx = None;
                    }
                    Err(TryRecvError::Disconnected) => l.rx = None,
                    Err(TryRecvError::Empty) => {}
                }
            }
        }
        if arrived {
            g.ares_dirty = true;
        }
        for i in 0..4 {
            let got = match &g.mor_layers[i].rx {
                Some(rx) => match rx.try_recv() {
                    Ok(r) => Some(Some(r)),
                    Err(TryRecvError::Disconnected) => Some(None),
                    Err(TryRecvError::Empty) => None,
                },
                None => None,
            };
            if let Some(r) = got {
                g.mor_layers[i].rx = None;
                match r {
                    Some(Ok(a)) => {
                        g.mor_src[i] = Some(super::voice::VoiceSrc { l: Arc::new(a.l.clone()), r: Arc::new(a.r.clone()), rate: a.rate });
                        g.mor_layers[i].audio = Some(Arc::new(a));
                    }
                    Some(Err(e)) => g.mor_layers[i].error = Some(e),
                    None => {}
                }
            }
        }
        for i in 0..4 {
            let got = match &g.eng_layers[i].rx {
                Some(rx) => match rx.try_recv() {
                    Ok(r) => Some(Some(r)),
                    Err(TryRecvError::Disconnected) => Some(None),
                    Err(TryRecvError::Empty) => None,
                },
                None => None,
            };
            if let Some(r) = got {
                g.eng_layers[i].rx = None;
                match r {
                    Some(Ok(a)) => {
                        g.eng_src[i] = Some(super::voice::VoiceSrc { l: Arc::new(a.l.clone()), r: Arc::new(a.r.clone()), rate: a.rate });
                        g.eng_layers[i].audio = Some(Arc::new(a));
                    }
                    Some(Err(e)) => g.eng_layers[i].error = Some(e),
                    None => {}
                }
            }
        }
        if let Some((id, rx)) = &g.load_rx {
            let id = *id;
            match rx.try_recv() {
                Ok(Ok(l)) => {
                    if g.selected == Some(id) {
                        g.loaded = Some(Arc::new(l));
                    }
                    g.load_rx = None;
                }
                Ok(Err(e)) => {
                    g.load_error = Some(e);
                    g.load_rx = None;
                }
                Err(TryRecvError::Disconnected) => g.load_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
    }

    pub fn busy(&self) -> bool {
        let g = self.lock();
        g.scan_rx.is_some() || g.load_rx.is_some() || g.tar.src_rx.is_some() || g.tar.trig_rx.is_some() || g.tar.render_rx.is_some() || g.layers.iter().any(|l| l.rx.is_some())
    }

    /// Selecciona un archivo y lo carga en un hilo.
    pub fn select(&self, idx: usize) {
        let mut g = self.lock();
        let Some(a) = g.assets.get(idx).cloned() else { return };
        g.selected = Some(idx);
        g.loaded = None;
        g.load_error = None;
        g.stop_req = true;
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(load(idx, &a.path));
        });
        g.load_rx = Some((idx, rx));
    }

    /// Pide sonar un trozo del archivo cargado.
    pub fn preview(&self, start: f64, end: f64) -> Result<(), String> {
        let mut g = self.lock();
        let loaded = g.loaded.clone().ok_or("El archivo todavía se está cargando")?;
        let (l, r) = prepare_slice(&loaded, start, end);
        if l.is_empty() {
            return Err("El trozo está vacío".into());
        }
        g.play_req = Some((l, r, loaded.rate, false));
        g.preview = Some((start, end));
        Ok(())
    }
    pub fn stop(&self) {
        let mut g = self.lock();
        g.stop_req = true;
        g.preview = None;
    }

    // ---- Ares ----
    pub fn module(&self) -> u8 {
        self.lock().module
    }
    pub fn set_module(&self, m: u8) {
        self.lock().module = m.min(4);
        if m == 2 {
            self.engine_defaults();
        }
        if m == 3 {
            self.morph_defaults();
        }
        if m == 4 {
            self.tar_defaults();
        }
    }

    // ---- Hephaestus ----
    pub fn engine(&self) -> Engine {
        self.lock().eng
    }
    pub fn set_engine(&self, f: impl FnOnce(&mut Engine)) {
        let mut g = self.lock();
        f(&mut g.eng);
        g.eng.rpm = g.eng.rpm.clamp(IDLE_RPM, REDLINE_RPM);
        g.eng.active = g.eng.active.min(3);
    }
    pub fn eng_layers(&self) -> Vec<LayerView> {
        self.lock().eng_layers.iter().map(|l| LayerView { name: l.name.clone(), offset_ms: 0.0, gain: l.gain, mute: l.mute, solo: false, loading: l.rx.is_some(), secs: l.audio.as_ref().map(|a| a.secs()).unwrap_or(0.0), full_secs: 0.0, error: l.error.clone() }).collect()
    }
    pub fn set_eng_layer(&self, i: usize, f: impl FnOnce(&mut Layer)) {
        if i < 4 {
            let mut g = self.lock();
            f(&mut g.eng_layers[i]);
            g.eng_layers[i].gain = g.eng_layers[i].gain.clamp(0.0, 1.0);
        }
    }
    pub fn eng_assets(&self) -> [Option<usize>; 4] {
        let g = self.lock();
        std::array::from_fn(|i| g.eng_layers[i].asset)
    }
    pub fn assign_eng(&self, i: usize, idx: usize) {
        let mut g = self.lock();
        let Some(a) = g.assets.get(idx).cloned() else { return };
        if i >= 4 {
            return;
        }
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(load(idx, &a.path).map(|l| layer_from(&l, false)));
        });
        let l = &mut g.eng_layers[i];
        l.asset = Some(idx);
        l.name = a.name.clone();
        l.audio = None;
        l.error = None;
        l.rx = Some(rx);
    }
    pub fn clear_eng(&self, i: usize) {
        if i < 4 {
            let mut g = self.lock();
            let l = &mut g.eng_layers[i];
            l.asset = None;
            l.name.clear();
            l.audio = None;
            l.rx = None;
            l.error = None;
        }
    }
    /// Elige un sonido al azar para cada canal del motor, con niveles nuevos (no toca las RPM ni el encendido).
    pub fn randomize_engine(&self) {
        let picks: Vec<Option<usize>> = {
            let g = self.lock();
            (0..4)
                .map(|i| {
                    let pool: Vec<usize> = g.assets.iter().enumerate().filter(|(_, a)| ENG_CATS[i].contains(&a.category.as_str())).map(|(k, _)| k).collect();
                    if pool.is_empty() { None } else { Some(pool[(rand_u64() % pool.len() as u64) as usize]) }
                })
                .collect()
        };
        for (i, p) in picks.into_iter().enumerate() {
            if let Some(idx) = p {
                self.assign_eng(i, idx);
            }
            let gain = 0.65 + (rand_u64() % 1000) as f32 / 1000.0 * 0.3;
            self.set_eng_layer(i, |l| {
                l.gain = gain;
                l.mute = false;
            });
        }
    }
    // ---- Entrada dinámica de Proteus ----
    pub fn dyn_in(&self) -> DynIn {
        self.lock().dynin.clone()
    }
    pub fn set_dyn(&self, f: impl FnOnce(&mut DynIn)) {
        let mut g = self.lock();
        f(&mut g.dynin);
        let d = &mut g.dynin;
        for v in [&mut d.amp, &mut d.freq, &mut d.band, &mut d.trans] {
            *v = v.clamp(0.0, 1.0);
        }
        if !d.enabled {
            d.live = false;
            d.level = 0.0;
        }
    }
    /// Lo medido en la entrada: nivel 0..1, tono en Hz (0 = sin tono) y contador de ataques.
    pub fn dyn_feed(&self, level: f32, hz: f32, onsets: u32) {
        let mut g = self.lock();
        let d = &mut g.dynin;
        d.level = level.clamp(0.0, 1.0);
        d.hz = hz;
        if hz > 40.0 {
            d.fnorm = ((hz / 80.0).log2() / (2000.0f32 / 80.0).log2()).clamp(0.0, 1.0);
        }
        if onsets != d.onsets_seen {
            d.onsets_seen = onsets;
            d.rng ^= d.rng << 13;
            d.rng ^= d.rng >> 7;
            d.rng ^= d.rng << 17;
            let (a, b) = ((d.rng % 2001) as f32 / 1000.0 - 1.0, ((d.rng >> 20) % 2001) as f32 / 1000.0 - 1.0);
            d.kick = (a * d.trans * 0.45, b * d.trans * 0.45);
        }
    }
    pub fn dyn_status(&self, live: bool, error: Option<String>) {
        let mut g = self.lock();
        g.dynin.live = live;
        g.dynin.error = error;
        if error_set(&g.dynin) {
            g.dynin.enabled = false;
        }
    }

    // ---- Presets ----
    fn presets_read() -> serde_json::Map<String, serde_json::Value> {
        std::fs::read_to_string(presets_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }
    pub fn preset_names(&self, module: u8) -> Vec<String> {
        let all = Self::presets_read();
        let mut v: Vec<String> = all.get(&module.to_string()).and_then(|m| m.as_object()).map(|m| m.keys().cloned().collect()).unwrap_or_default();
        v.sort_by_key(|n| n.to_lowercase());
        v
    }
    fn layer_json(l: &Layer) -> serde_json::Value {
        serde_json::json!({"name": l.name, "offset_ms": l.offset_ms, "gain": l.gain, "mute": l.mute, "solo": l.solo, "trim_s": l.trim_s})
    }
    /// Guarda el estado del módulo con un nombre (los sonidos se guardan por nombre de la biblioteca, no por ruta).
    pub fn preset_save(&self, module: u8, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 60 {
            return Err("Escribe un nombre (hasta 60 caracteres)".into());
        }
        let v = {
            let g = self.lock();
            match module {
                1 => serde_json::json!({"layers": g.layers.iter().map(Self::layer_json).collect::<Vec<_>>()}),
                2 => serde_json::json!({"rpm": g.eng.rpm, "oneshot": g.eng.oneshot, "auto": g.eng.auto, "layers": g.eng_layers.iter().map(Self::layer_json).collect::<Vec<_>>()}),
                3 => serde_json::json!({"x": g.mor.x, "y": g.mor.y, "speed": g.mor.speed, "layers": g.mor_layers.iter().map(Self::layer_json).collect::<Vec<_>>()}),
                4 => {
                    let p = g.tar.params;
                    serde_json::json!({"in_gain_db": p.in_gain_db, "pitch_on": p.pitch_on, "pitch_st": p.pitch_st, "ring_on": p.ring_on, "ring_hz": p.ring_hz, "ring_mix": p.ring_mix, "gran_on": p.gran_on, "grain_ms": p.grain_ms, "chaos": p.chaos, "trig_on": p.trig_on, "trig_thr_db": p.trig_thr_db, "trig_level": p.trig_level, "dry_wet": p.dry_wet, "trigger": g.tar.trig.as_ref().map(|(n, _)| n.clone())})
                }
                _ => return Err("Este módulo no tiene presets".into()),
            }
        };
        let mut all = Self::presets_read();
        let m = all.entry(module.to_string()).or_insert_with(|| serde_json::json!({}));
        if let Some(o) = m.as_object_mut() {
            o.insert(name.to_string(), v);
        }
        let _ = std::fs::create_dir_all(presets_path().parent().unwrap_or(Path::new(".")));
        std::fs::write(presets_path(), serde_json::to_string_pretty(&all).unwrap_or_default()).map_err(|e| format!("No se pudo guardar: {e}"))
    }
    pub fn preset_delete(&self, module: u8, name: &str) {
        let mut all = Self::presets_read();
        if let Some(o) = all.get_mut(&module.to_string()).and_then(|m| m.as_object_mut()) {
            o.remove(name);
            let _ = std::fs::write(presets_path(), serde_json::to_string_pretty(&all).unwrap_or_default());
        }
    }
    /// Carga un preset; devuelve los sonidos que ya no están en la biblioteca.
    pub fn preset_load(&self, module: u8, name: &str) -> Result<Vec<String>, String> {
        let all = Self::presets_read();
        let v = all.get(&module.to_string()).and_then(|m| m.get(name)).cloned().ok_or("No existe ese preset")?;
        let f = |k: &str, d: f32| v.get(k).and_then(|x| x.as_f64()).map(|x| x as f32).unwrap_or(d);
        let b = |k: &str, d: bool| v.get(k).and_then(|x| x.as_bool()).unwrap_or(d);
        let find = |n: &str| self.lock().assets.iter().position(|a| a.name.eq_ignore_ascii_case(n));
        let mut missing = vec![];
        let layers = v.get("layers").and_then(|l| l.as_array()).cloned().unwrap_or_default();
        for i in 0..4 {
            let Some(lj) = layers.get(i) else { continue };
            let n = lj.get("name").and_then(|x| x.as_str()).unwrap_or("");
            let (gain, off, mute, solo) = (lj.get("gain").and_then(|x| x.as_f64()).unwrap_or(0.8) as f32, lj.get("offset_ms").and_then(|x| x.as_f64()).unwrap_or(0.0) as f32, lj.get("mute").and_then(|x| x.as_bool()).unwrap_or(false), lj.get("solo").and_then(|x| x.as_bool()).unwrap_or(false));
            let trim = lj.get("trim_s").and_then(|x| x.as_f64());
            match (module, n.is_empty(), find(n)) {
                (1, true, _) => self.clear_layer(i),
                (2, true, _) => self.clear_eng(i),
                (3, true, _) => self.clear_mor(i),
                (1, false, Some(idx)) => self.assign_layer(i, idx),
                (2, false, Some(idx)) => self.assign_eng(i, idx),
                (3, false, Some(idx)) => self.assign_mor(i, idx),
                (1, false, None) => { self.clear_layer(i); missing.push(n.to_string()) }
                (2, false, None) => { self.clear_eng(i); missing.push(n.to_string()) }
                (3, false, None) => { self.clear_mor(i); missing.push(n.to_string()) }
                _ => {}
            }
            match module {
                1 => self.set_layer(i, |l| { l.gain = gain; l.offset_ms = off; l.mute = mute; l.solo = solo; if l.asset.is_some() { l.trim_s = trim; } }),
                2 => self.set_eng_layer(i, |l| { l.gain = gain; l.mute = mute; }),
                3 => self.set_mor_layer(i, |l| { l.gain = gain; l.mute = mute; }),
                _ => {}
            }
        }
        match module {
            2 => self.set_engine(|e| { e.rpm = f("rpm", IDLE_RPM); e.oneshot = b("oneshot", false); e.auto = b("auto", false); }),
            3 => self.set_morph(|m| { m.x = f("x", 0.5); m.y = f("y", 0.5); m.speed = f("speed", 1.0) as u8; }),
            4 => {
                let d = super::tartarus::TarParams::default();
                self.set_tar(|p| {
                    *p = super::tartarus::TarParams { in_gain_db: f("in_gain_db", d.in_gain_db), pitch_on: b("pitch_on", d.pitch_on), pitch_st: f("pitch_st", d.pitch_st), ring_on: b("ring_on", d.ring_on), ring_hz: f("ring_hz", d.ring_hz), ring_mix: f("ring_mix", d.ring_mix), gran_on: b("gran_on", d.gran_on), grain_ms: f("grain_ms", d.grain_ms), chaos: f("chaos", d.chaos), trig_on: b("trig_on", d.trig_on), trig_thr_db: f("trig_thr_db", d.trig_thr_db), trig_level: f("trig_level", d.trig_level), dry_wet: f("dry_wet", d.dry_wet) }
                });
                match v.get("trigger").and_then(|x| x.as_str()) {
                    Some(n) => match find(n) {
                        Some(idx) => self.assign_tar_trigger(idx),
                        None => { self.clear_tar_trigger(); missing.push(n.to_string()) }
                    },
                    None => self.clear_tar_trigger(),
                }
            }
            _ => {}
        }
        Ok(missing)
    }

    // ---- Tartarus ----
    pub fn tar_params(&self) -> super::tartarus::TarParams {
        self.lock().tar.params
    }
    pub fn set_tar(&self, f: impl FnOnce(&mut super::tartarus::TarParams)) {
        let mut g = self.lock();
        f(&mut g.tar.params);
        g.tar.params = g.tar.params.clamped();
    }
    pub fn tar_active(&self) -> usize {
        self.lock().tar.active
    }
    pub fn set_tar_active(&self, i: usize) {
        self.lock().tar.active = i.min(3);
    }
    /// (voz: nombre y segundos, cargando voz, muestra del trigger, cargando, renderizando, error)
    pub fn tar_info(&self) -> (Option<(String, f64)>, bool, Option<String>, bool, bool, Option<String>) {
        let g = self.lock();
        let t = &g.tar;
        (t.src.as_ref().map(|(n, s)| (n.clone(), s.secs())), t.src_rx.is_some(), t.trig.as_ref().map(|(n, _)| n.clone()), t.trig_rx.is_some(), t.render_rx.is_some(), t.src_err.clone())
    }
    pub fn tar_out_info(&self) -> Option<(f64, Vec<(f32, f32)>)> {
        let g = self.lock();
        g.tar.out.as_ref().map(|o| (o.secs(), g.tar.out_peaks.clone()))
    }
    pub fn take_tar_out(&self) -> Option<(u32, Vec<f32>, Vec<f32>)> {
        self.lock().tar.out.as_ref().map(|o| (o.rate, o.l.clone(), o.r.clone()))
    }
    /// La voz es un sonido de la biblioteca (se carga en un hilo; hasta `TAR_MAX_SECS`).
    pub fn assign_tar_source(&self, idx: usize) {
        let mut g = self.lock();
        let Some(a) = g.assets.get(idx).cloned() else { return };
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(load(idx, &a.path).map(|l| layer_from_max(&l, false, TAR_MAX_SECS)));
        });
        g.tar.src = Some((a.name.clone(), Arc::new(super::tartarus::Sig { rate: 48_000, l: vec![], r: vec![] })));
        g.tar.src_rx = Some(rx);
        g.tar.src_err = None;
    }
    /// La voz es un trozo del archivo activo de la sesión (la copia no toca el original).
    pub fn set_tar_source_from(&self, name: String, rate: u32, l: Vec<f32>, r: Vec<f32>) {
        let mut g = self.lock();
        g.tar.src = Some((name, Arc::new(super::tartarus::Sig { rate, l, r })));
        g.tar.src_rx = None;
        g.tar.src_err = None;
    }
    pub fn assign_tar_trigger(&self, idx: usize) {
        let mut g = self.lock();
        let Some(a) = g.assets.get(idx).cloned() else { return };
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(load(idx, &a.path).map(|l| layer_from(&l, true)));
        });
        g.tar.trig = Some((a.name.clone(), Arc::new(super::tartarus::Sig { rate: 48_000, l: vec![], r: vec![] })));
        g.tar.trig_rx = Some(rx);
    }
    pub fn clear_tar_trigger(&self) {
        let mut g = self.lock();
        g.tar.trig = None;
        g.tar.trig_rx = None;
    }
    fn tar_defaults(&self) {
        let idx = {
            let mut g = self.lock();
            if g.tar.defaults_done || g.assets.is_empty() {
                return;
            }
            g.tar.defaults_done = true;
            g.assets.iter().position(|a| a.name.eq_ignore_ascii_case(TAR_TRIGGER_DEFAULT))
        };
        if let Some(i) = idx {
            self.assign_tar_trigger(i);
        }
    }
    /// Procesa la voz en un hilo; con `play`, suena al terminar (UNLEASH). Error si no hay voz lista.
    pub fn tar_render(&self, play: bool) -> Result<(), String> {
        let mut g = self.lock();
        if g.tar.render_rx.is_some() {
            return Err("Ya se está procesando".into());
        }
        let src = g.tar.src.clone().filter(|(_, s)| !s.l.is_empty() && g.tar.src_rx.is_none()).ok_or("Elige una voz: un sonido de la lista o «Usar archivo activo»")?.1;
        let trig = g.tar.trig.clone().filter(|(_, s)| !s.l.is_empty()).map(|(_, s)| s);
        let p = g.tar.params;
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(super::tartarus::process(&src, &p, trig.as_deref()));
        });
        g.tar.render_rx = Some(rx);
        g.tar.play_after = play;
        Ok(())
    }

    // ---- Proteus ----
    pub fn morph(&self) -> Morph {
        self.lock().mor
    }
    pub fn set_morph(&self, f: impl FnOnce(&mut Morph)) {
        let mut g = self.lock();
        f(&mut g.mor);
        let m = &mut g.mor;
        m.x = m.x.clamp(0.0, 1.0);
        m.y = m.y.clamp(0.0, 1.0);
        m.speed = m.speed.min(2);
        m.active = m.active.min(3);
    }
    /// El cursor persigue el punto elegido con la velocidad Slow/Medium/Fast (`dt` en segundos).
    pub fn morph_tick(&self, dt: f32) {
        let mut g = self.lock();
        let dt = dt.clamp(0.0, 0.2);
        let (mut tx, mut ty) = (g.mor.x, g.mor.y);
        if g.dynin.enabled && g.dynin.live {
            let d = &mut g.dynin;
            let span = 0.25 + 0.75 * d.band;
            let lvl = (d.level * (0.5 + 1.5 * d.amp)).clamp(0.0, 1.0);
            tx += (d.fnorm - 0.5) * 2.0 * span * d.freq;
            ty += (0.5 - lvl) * 2.0 * span * d.amp;
            d.kick = (d.kick.0 * (-dt / 0.15).exp(), d.kick.1 * (-dt / 0.15).exp());
            tx += d.kick.0;
            ty += d.kick.1;
        }
        let m = &mut g.mor;
        m.tx = tx.clamp(0.0, 1.0);
        m.ty = ty.clamp(0.0, 1.0);
        let k = 1.0 - (-dt / MOR_TAU[m.speed.min(2) as usize]).exp();
        m.cx += (m.tx - m.cx) * k;
        m.cy += (m.ty - m.cy) * k;
    }
    pub fn mor_layers(&self) -> Vec<LayerView> {
        self.lock().mor_layers.iter().map(|l| LayerView { name: l.name.clone(), offset_ms: 0.0, gain: l.gain, mute: l.mute, solo: false, loading: l.rx.is_some(), secs: l.audio.as_ref().map(|a| a.secs()).unwrap_or(0.0), full_secs: 0.0, error: l.error.clone() }).collect()
    }
    pub fn mor_assets(&self) -> [Option<usize>; 4] {
        let g = self.lock();
        std::array::from_fn(|i| g.mor_layers[i].asset)
    }
    pub fn set_mor_layer(&self, i: usize, f: impl FnOnce(&mut Layer)) {
        if i < 4 {
            let mut g = self.lock();
            f(&mut g.mor_layers[i]);
            g.mor_layers[i].gain = g.mor_layers[i].gain.clamp(0.0, 1.0);
        }
    }
    pub fn assign_mor(&self, i: usize, idx: usize) {
        let mut g = self.lock();
        let Some(a) = g.assets.get(idx).cloned() else { return };
        if i >= 4 {
            return;
        }
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(load(idx, &a.path).map(|l| layer_from(&l, false)));
        });
        let l = &mut g.mor_layers[i];
        l.asset = Some(idx);
        l.name = a.name.clone();
        l.audio = None;
        l.error = None;
        l.rx = Some(rx);
    }
    pub fn clear_mor(&self, i: usize) {
        if i < 4 {
            let mut g = self.lock();
            let l = &mut g.mor_layers[i];
            l.asset = None;
            l.name.clear();
            l.audio = None;
            l.rx = None;
            l.error = None;
        }
    }
    pub fn randomize_morph(&self) {
        let picks: Vec<Option<usize>> = {
            let g = self.lock();
            (0..4)
                .map(|i| {
                    let pool: Vec<usize> = g.assets.iter().enumerate().filter(|(_, a)| MOR_CATS[i].contains(&a.category.as_str())).map(|(k, _)| k).collect();
                    if pool.is_empty() { None } else { Some(pool[(rand_u64() % pool.len() as u64) as usize]) }
                })
                .collect()
        };
        for (i, p) in picks.into_iter().enumerate() {
            if let Some(idx) = p {
                self.assign_mor(i, idx);
            }
        }
    }
    fn morph_defaults(&self) {
        let picks: Vec<Option<usize>> = {
            let mut g = self.lock();
            if g.mor_defaults_done || g.assets.is_empty() {
                return;
            }
            g.mor_defaults_done = true;
            MOR_DEFAULTS.iter().map(|n| g.assets.iter().position(|a| a.name.eq_ignore_ascii_case(n))).collect()
        };
        for (i, p) in picks.into_iter().enumerate() {
            if let Some(idx) = p {
                self.assign_mor(i, idx);
            }
        }
    }
    /// Parámetros para el motor de audio: (suena, pitch, nivel por esquina, bucle). Potencia constante: √peso.
    pub fn morph_audio(&self) -> (bool, [f32; 4], [f32; 4], bool) {
        let g = self.lock();
        let w = morph_weights(g.mor.cx, g.mor.cy);
        let level = std::array::from_fn(|i| if g.mor_layers[i].mute || g.mor_layers[i].audio.is_none() { 0.0 } else { g.mor_layers[i].gain * w[i].sqrt() });
        (g.mor.on || g.mor.pressed || (g.dynin.enabled && g.dynin.live && g.dynin.level > 0.2), [0.0; 4], level, true)
    }
    #[cfg(test)]
    pub fn test_set_mor_audio(&self, i: usize, a: LayerAudio) {
        let mut g = self.lock();
        g.mor_layers[i].name = "prueba".into();
        g.mor_layers[i].audio = Some(Arc::new(a));
    }
    pub fn take_mor_src(&self, i: usize) -> Option<super::voice::VoiceSrc> {
        self.lock().mor_src.get_mut(i).and_then(|s| s.take())
    }
    /// La primera vez que se abre el módulo arma el motor con sonidos de la biblioteca (si están).
    fn engine_defaults(&self) {
        let picks: Vec<Option<usize>> = {
            let mut g = self.lock();
            if g.eng_defaults_done || g.assets.is_empty() {
                return;
            }
            g.eng_defaults_done = true;
            ENG_DEFAULTS.iter().map(|n| g.assets.iter().position(|a| a.name.eq_ignore_ascii_case(n))).collect()
        };
        for (i, p) in picks.into_iter().enumerate() {
            if let Some(idx) = p {
                self.assign_eng(i, idx);
            }
        }
    }
    /// Parámetros para el motor de audio: (encendido, pitch por canal, nivel por canal, bucle).
    pub fn engine_audio(&self) -> (bool, [f32; 4], [f32; 4], bool) {
        let g = self.lock();
        let rpm = g.eng.rpm;
        let pitch = std::array::from_fn(|i| eng_pitch_st(i, rpm));
        let level = std::array::from_fn(|i| if g.eng_layers[i].mute || g.eng_layers[i].audio.is_none() { 0.0 } else { g.eng_layers[i].gain * eng_level(i, rpm) });
        (g.eng.on, pitch, level, !g.eng.oneshot)
    }
    pub fn take_eng_src(&self, i: usize) -> Option<super::voice::VoiceSrc> {
        self.lock().eng_src.get_mut(i).and_then(|s| s.take())
    }
    /// Barrido automático: sube y baja entre ralentí y línea roja (`t` en segundos).
    pub fn engine_tick(&self, t: f64) {
        let mut g = self.lock();
        if g.eng.auto {
            let k = 0.5 - 0.5 * (t * 0.9).cos();
            g.eng.rpm = IDLE_RPM + (REDLINE_RPM - IDLE_RPM) * k as f32;
        }
    }
    pub fn layer_active(&self) -> usize {
        self.lock().layer_active
    }
    pub fn set_layer_active(&self, i: usize) {
        self.lock().layer_active = i.min(3);
    }
    pub fn layers(&self) -> Vec<LayerView> {
        self.lock().layers.iter().map(|l| LayerView { name: l.name.clone(), offset_ms: l.offset_ms, gain: l.gain, mute: l.mute, solo: l.solo, loading: l.rx.is_some(), secs: l.audio.as_ref().map(|a| a.secs().min(l.trim_s.unwrap_or(f64::MAX))).unwrap_or(0.0), full_secs: l.audio.as_ref().map(|a| a.secs()).unwrap_or(0.0), error: l.error.clone() }).collect()
    }
    pub fn layer_assets(&self) -> [Option<usize>; 4] {
        let g = self.lock();
        [g.layers[0].asset, g.layers[1].asset, g.layers[2].asset, g.layers[3].asset]
    }
    pub fn set_layer(&self, i: usize, f: impl FnOnce(&mut Layer)) {
        if i < 4 {
            let mut g = self.lock();
            f(&mut g.layers[i]);
            let l = &mut g.layers[i];
            l.offset_ms = l.offset_ms.clamp(0.0, OFFSET_MAX_MS);
            l.gain = l.gain.clamp(0.0, 1.0);
            if let (Some(t), Some(a)) = (l.trim_s, &l.audio) {
                l.trim_s = if t >= a.secs() - 0.001 { None } else { Some(t.max(0.03)) };
            }
            g.ares_dirty = true;
        }
    }
    /// Pone un sonido de la biblioteca en una capa (se carga en un hilo).
    pub fn assign_layer(&self, i: usize, idx: usize) {
        let mut g = self.lock();
        let Some(a) = g.assets.get(idx).cloned() else { return };
        if i >= 4 {
            return;
        }
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(load(idx, &a.path).map(|l| layer_from(&l, true)));
        });
        let l = &mut g.layers[i];
        l.asset = Some(idx);
        l.name = a.name.clone();
        l.audio = None;
        l.error = None;
        l.trim_s = None;
        l.rx = Some(rx);
    }
    #[cfg(test)]
    pub fn test_set_audio(&self, i: usize, a: LayerAudio) {
        let mut g = self.lock();
        g.layers[i].name = "prueba".into();
        g.layers[i].audio = Some(Arc::new(a));
    }
    /// Quita el sonido de una capa (conserva su desfase y nivel).
    pub fn clear_layer(&self, i: usize) {
        if i < 4 {
            let mut g = self.lock();
            let l = &mut g.layers[i];
            l.asset = None;
            l.name.clear();
            l.audio = None;
            l.rx = None;
            l.error = None;
            l.trim_s = None;
            g.ares_dirty = true;
        }
    }
    pub fn ares_loop(&self) -> bool {
        self.lock().ares_loop
    }
    pub fn set_ares_loop(&self, on: bool) {
        self.lock().ares_loop = on;
    }
    /// (duración, posición) de la mezcla de Ares mientras suena.
    pub fn ares_playing(&self) -> Option<(f64, f64)> {
        let g = self.lock();
        g.ares_len.map(|l| (l, g.ares_pos))
    }
    pub fn set_ares_pos(&self, pos: Option<f64>) {
        let mut g = self.lock();
        match pos {
            Some(p) => g.ares_pos = p,
            None => g.ares_len = None,
        }
    }
    /// Si suena y algo cambió, devuelve la mezcla nueva para cambiarla sin cortar el bucle.
    pub fn take_ares_refresh(&self) -> Option<(u32, Vec<f32>, Vec<f32>)> {
        {
            let mut g = self.lock();
            if g.ares_len.is_none() || !g.ares_dirty {
                return None;
            }
            g.ares_dirty = false;
        }
        let m = self.render_arsenal();
        let mut g = self.lock();
        match &m {
            Some((r, l, _)) => g.ares_len = Some(l.len() as f64 / *r as f64),
            None => g.ares_len = None,
        }
        m
    }
    /// Reparte sonidos de la biblioteca a las 4 capas, con desfases y niveles al azar.
    pub fn randomize_arsenal(&self) {
        let picks: Vec<Option<usize>> = {
            let g = self.lock();
            (0..4)
                .map(|i| {
                    let pool: Vec<usize> = g.assets.iter().enumerate().filter(|(_, a)| LAYER_CATS[i].contains(&a.category.as_str())).map(|(k, _)| k).collect();
                    if pool.is_empty() { None } else { Some(pool[(rand_u64() % pool.len() as u64) as usize]) }
                })
                .collect()
        };
        let range = [(0.0f32, 0.0f32), (0.0, 60.0), (0.0, 40.0), (20.0, 200.0)];
        for i in 0..4 {
            if let Some(idx) = picks[i] {
                self.assign_layer(i, idx);
            }
            let (a, b) = range[i];
            let off = a + (rand_u64() % 1000) as f32 / 1000.0 * (b - a);
            let gain = 0.65 + (rand_u64() % 1000) as f32 / 1000.0 * 0.3;
            self.set_layer(i, |l| {
                l.offset_ms = off;
                l.gain = gain;
                l.mute = false;
                l.solo = false;
            });
        }
    }
    /// Mezcla de las capas audibles (silencio/solo aplicados). None si no hay ninguna lista.
    pub fn render_arsenal(&self) -> Option<(u32, Vec<f32>, Vec<f32>)> {
        let g = self.lock();
        let any_solo = g.layers.iter().any(|l| l.solo);
        let active: Vec<&Layer> = g.layers.iter().filter(|l| if any_solo { l.solo } else { !l.mute }).filter(|l| l.audio.is_some()).collect();
        if active.is_empty() {
            return None;
        }
        let cuts: Vec<Option<LayerAudio>> = active.iter().map(|l| l.trim_s.map(|t| trimmed(l.audio.as_ref().unwrap(), t))).collect();
        let parts: Vec<(&LayerAudio, f32, f32)> = active.iter().zip(&cuts).map(|(l, c)| (c.as_ref().unwrap_or_else(|| l.audio.as_ref().unwrap()), l.offset_ms / 1000.0, l.gain)).collect();
        let (l, r) = render_layers(&parts, ARES_RATE);
        Some((ARES_RATE, l, r))
    }
    /// STRIKE WEAPON: suena la mezcla por la salida de audio.
    pub fn fire_arsenal(&self) -> Result<(), String> {
        let (rate, l, r) = self.render_arsenal().ok_or("Asigna al menos un sonido a una capa (clic en la lista)")?;
        let mut g = self.lock();
        g.ares_len = Some(l.len() as f64 / rate as f64);
        g.ares_pos = 0.0;
        g.ares_dirty = false;
        g.play_req = Some((l, r, rate, g.ares_loop));
        g.preview = None;
        Ok(())
    }

    // ---- Pad de rendimiento ----
    pub fn pad(&self) -> Pad {
        self.lock().pad
    }
    pub fn set_pad(&self, f: impl FnOnce(&mut Pad)) {
        f(&mut self.lock().pad);
    }
    /// Prepara la muestra del pad: el trozo [start, end) del sonido cargado. Solo reenvía si cambió.
    pub fn pad_source(&self, start: f64, end: f64) {
        let mut g = self.lock();
        let Some(loaded) = g.loaded.clone() else { return };
        let key = (loaded.asset, (start * 1000.0) as i64, (end * 1000.0) as i64);
        if g.voice_key == Some(key) {
            return;
        }
        let (l, r) = prepare_slice(&loaded, start, end);
        if l.len() < 64 {
            return;
        }
        g.voice_src = Some(super::voice::VoiceSrc { l: Arc::new(l), r: Arc::new(r), rate: loaded.rate });
        g.voice_key = Some(key);
    }
    pub fn take_voice_src(&self) -> Option<super::voice::VoiceSrc> {
        self.lock().voice_src.take()
    }
    pub fn request_capture(&self, on: bool) {
        let mut g = self.lock();
        g.capture_req = Some(on);
        g.capturing = on;
    }
    pub fn take_capture_req(&self) -> Option<bool> {
        self.lock().capture_req.take()
    }
    pub fn capturing(&self) -> bool {
        self.lock().capturing
    }
    pub fn set_captured(&self, c: Option<(u32, Vec<f32>, Vec<f32>)>) {
        self.lock().captured = c;
    }
    pub fn captured_secs(&self) -> Option<f64> {
        self.lock().captured.as_ref().map(|(r, l, _)| l.len() as f64 / *r as f64)
    }
    pub fn take_captured(&self) -> Option<(u32, Vec<f32>, Vec<f32>)> {
        self.lock().captured.take()
    }
    pub fn take_play_req(&self) -> Option<(Vec<f32>, Vec<f32>, u32, bool)> {
        self.lock().play_req.take()
    }
    pub fn take_stop_req(&self) -> bool {
        std::mem::take(&mut self.lock().stop_req)
    }
    pub fn set_preview_done(&self) {
        self.lock().preview = None;
    }
    pub fn loaded(&self) -> Option<Arc<Loaded>> {
        self.lock().loaded.clone()
    }
    pub fn selected_asset(&self) -> Option<Asset> {
        let g = self.lock();
        g.selected.and_then(|i| g.assets.get(i).cloned())
    }

    /// Lectura para dibujar: todo bajo un solo candado, sin copiar la lista.
    pub fn view<R>(&self, f: impl FnOnce(&View) -> R) -> R {
        let g = self.lock();
        f(&View { inner: &g })
    }
    pub fn set_query(&self, q: String) {
        self.lock().query = q;
    }
    pub fn set_category(&self, c: Option<String>) {
        self.lock().category = c;
    }
}

pub struct View<'a> {
    inner: &'a Inner,
}

impl View<'_> {
    pub fn root(&self) -> Option<&Path> {
        self.inner.root.as_deref()
    }
    pub fn assets(&self) -> &[Asset] {
        &self.inner.assets
    }
    pub fn scanning(&self) -> bool {
        self.inner.scan_rx.is_some()
    }
    pub fn loading(&self) -> bool {
        self.inner.load_rx.is_some()
    }
    pub fn error(&self) -> Option<&str> {
        self.inner.scan_error.as_deref().or(self.inner.load_error.as_deref())
    }
    pub fn selected(&self) -> Option<usize> {
        self.inner.selected
    }
    pub fn query(&self) -> &str {
        &self.inner.query
    }
    pub fn category(&self) -> Option<&str> {
        self.inner.category.as_deref()
    }
    pub fn preview(&self) -> Option<(f64, f64)> {
        self.inner.preview
    }
    /// Categorías con su conteo, en orden alfabético.
    pub fn categories(&self) -> Vec<(String, usize)> {
        let mut v: Vec<(String, usize)> = vec![];
        for a in &self.inner.assets {
            match v.iter_mut().find(|(c, _)| *c == a.category) {
                Some((_, n)) => *n += 1,
                None => v.push((a.category.clone(), 1)),
            }
        }
        v
    }
    /// Índices de los archivos que cumplen categoría y búsqueda.
    pub fn filtered(&self) -> Vec<usize> {
        let q = self.inner.query.to_lowercase();
        self.inner.assets.iter().enumerate().filter(|(_, a)| self.inner.category.as_deref().map(|c| c == a.category).unwrap_or(true) && (q.is_empty() || a.name.to_lowercase().contains(&q) || a.category.to_lowercase().contains(&q))).map(|(i, _)| i).collect()
    }
}
