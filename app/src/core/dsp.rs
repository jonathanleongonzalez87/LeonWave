//! Procesamiento de audio. Las constantes salen de MECHANICS.md (con su dirección en el original).

use super::project::{AudioFile, Project, SESSION_RATE};

/// ln(10)/20: conversión dB -> lineal (plugin de normalizar de referencia, constante en 0x23030c0).
pub const LN10_OVER_20: f64 = 0.115_129_254_649_702_28;
/// Pico mínimo para normalizar (plugin de normalizar de referencia, 0x2303110).
pub const NORMALIZE_MIN_PEAK: f64 = 1e-6;
/// Si la ganancia difiere de 1 menos que esto, no se toca el audio (plugin de normalizar de referencia, 0x2303108).
pub const NORMALIZE_EPSILON: f64 = 1e-5;
/// Bloque de proceso de Normalizar (proceso de normalizar de referencia, 0x2301a70: 0x10000 muestras).
pub const PROCESS_BLOCK: usize = 65536;
/// Objetivo de Normalizar por defecto en LeonWave (diseño del usuario: -1.0 dBFS).
pub const NORMALIZE_DEFAULT_DB: f64 = -1.0;
/// Bloque del caché de picos para dibujar formas de onda (estimado).
pub const PEAK_BLOCK: usize = 256;

pub fn db_to_lin(db: f64) -> f64 {
    (db * LN10_OVER_20).exp()
}
pub fn lin_to_db(lin: f64) -> f64 {
    if lin <= 1e-9 {
        f64::NEG_INFINITY
    } else {
        20.0 * lin.log10()
    }
}

/// Ley del fader: posición 0..1, 0.8 = 0 dB, 1.0 ≈ +5.8 dB (ganancia = (p/0.8)^3). Estimado.
pub fn fader_gain(p: f32) -> f32 {
    if p <= 0.001 {
        0.0
    } else {
        (p / 0.8).powi(3)
    }
}
pub fn fader_db(p: f32) -> f32 {
    if p <= 0.001 {
        f32::NEG_INFINITY
    } else {
        60.0 * (p / 0.8).log10()
    }
}
pub fn fmt_db(db: f32) -> String {
    if !db.is_finite() || db < -96.0 {
        "-∞ dB".into()
    } else {
        format!("{}{:.1}dB", if db > 0.05 { "+" } else { "" }, db)
    }
}

/// Paneo de potencia constante (-3 dB al centro; cf. preset "Pan Left 3dB" = 70.7946 % en el plugin de amplificar de referencia).
pub fn pan_gains(pan: f32) -> (f32, f32) {
    let th = ((pan.clamp(-100.0, 100.0) + 100.0) / 200.0) * std::f32::consts::FRAC_PI_2;
    (th.cos(), th.sin())
}

pub fn fmt_time(sec: f64) -> String {
    let sec = sec.max(0.0) + 1e-7;
    let m = (sec / 60.0).floor() as u64;
    let s = (sec % 60.0).floor() as u64;
    let cs = ((sec % 1.0) * 100.0).floor() as u64;
    format!("{:02}:{:02}.{:02}", m, s, cs)
}

/// Rango en muestras desde un rango en segundos; si es demasiado corto, todo el archivo
/// (como el prototipo HTML: menos de 4 muestras = sin selección).
pub fn range_or_all(f: &AudioFile, start: f64, end: f64) -> (usize, usize, bool) {
    let a = f.to_index(start.min(end));
    let b = f.to_index(start.max(end));
    if b.saturating_sub(a) > 4 {
        (a, b, true)
    } else {
        (0, f.len(), false)
    }
}

/// Pico absoluto de ambos canales (Normalize "L/R Equally", por defecto activo al iniciar el plugin de referencia, 0x2301360).
pub fn peak(f: &AudioFile, a: usize, b: usize) -> f64 {
    let mut p = 0.0f32;
    for i in a..b {
        p = p.max(f.l[i].abs()).max(f.r[i].abs());
    }
    p as f64
}

pub fn normalize(f: &mut AudioFile, a: usize, b: usize, target_db: f64) -> Result<f64, String> {
    let pk = peak(f, a, b).max(NORMALIZE_MIN_PEAK);
    let gain = db_to_lin(target_db) / pk;
    if (gain - 1.0).abs() < NORMALIZE_EPSILON {
        return Err("La selección ya está a ese nivel".into());
    }
    apply_gain(f, a, b, gain as f32);
    Ok(gain)
}

pub fn apply_gain(f: &mut AudioFile, a: usize, b: usize, g: f32) {
    let (l, r) = f.channels_mut();
    let mut i = a;
    while i < b {
        let e = (i + PROCESS_BLOCK).min(b);
        for k in i..e {
            l[k] *= g;
            r[k] *= g;
        }
        i = e;
    }
    f.relink_mono();
}

/// Fundido lineal (presets "Fade In" 0→100 % y "Fade Out" 100→0 % del plugin de amplificar de referencia).
pub fn fade(f: &mut AudioFile, a: usize, b: usize, fade_in: bool) {
    let span = (b - a).max(1) as f32;
    let (l, r) = f.channels_mut();
    for i in a..b {
        let x = (i - a) as f32 / span;
        let m = if fade_in { x } else { 1.0 - x };
        l[i] *= m;
        r[i] *= m;
    }
    f.relink_mono();
}

pub fn silence(f: &mut AudioFile, a: usize, b: usize) {
    let (l, r) = f.channels_mut();
    l[a..b].fill(0.0);
    r[a..b].fill(0.0);
    f.relink_mono();
}

pub fn reverse(f: &mut AudioFile, a: usize, b: usize) {
    let (l, r) = f.channels_mut();
    l[a..b].reverse();
    r[a..b].reverse();
    f.relink_mono();
}

pub fn invert(f: &mut AudioFile, a: usize, b: usize) {
    apply_gain(f, a, b, -1.0);
}

pub fn crop(f: &mut AudioFile, a: usize, b: usize) {
    let (l, r) = f.channels_mut();
    *l = l[a..b].to_vec();
    *r = r[a..b].to_vec();
    f.relink_mono();
    for m in f.markers.iter_mut() {
        m.time -= a as f64 / f.sample_rate as f64;
    }
    let d = f.duration();
    f.markers.retain(|m| m.time >= 0.0 && m.time <= d);
}

pub fn delete(f: &mut AudioFile, a: usize, b: usize) {
    let (l, r) = f.channels_mut();
    l.drain(a..b);
    r.drain(a..b);
    f.relink_mono();
}

/// Reemplaza [a,b) por `data` (o lo inserta si a == b).
pub fn replace(f: &mut AudioFile, a: usize, b: usize, data_l: &[f32], data_r: &[f32]) {
    let (l, r) = f.channels_mut();
    l.splice(a..b, data_l.iter().copied());
    r.splice(a..b, data_r.iter().copied());
    if !f.stereo {
        f.r = f.l.clone();
    }
}

// ---------------------------------------------------------------------------
// Caché de picos para dibujar
// ---------------------------------------------------------------------------

#[derive(Clone, Default)]
pub struct Peaks {
    pub version: u64,
    /// Muestras cubiertas (para completar sin recalcular cuando el archivo solo crece).
    pub len: usize,
    pub min_l: Vec<f32>,
    pub max_l: Vec<f32>,
    pub min_r: Vec<f32>,
    pub max_r: Vec<f32>,
    /// Pico absoluto de todo el archivo (guardado: recorrer horas de picos en cada cuadro es caro).
    pub peak: f32,
}

impl Peaks {
    pub(super) fn top(&self) -> f32 {
        self.max_l.iter().chain(&self.max_r).chain(&self.min_l).chain(&self.min_r).fold(0.0f32, |a, v| a.max(v.abs()))
    }

    /// Completa los picos de un archivo que solo creció al final (`f.grow`). Devuelve false si no aplica.
    pub fn extend(&mut self, f: &AudioFile) -> bool {
        // `grow` marca dónde empezó una racha de añadidos; unos picos hechos dentro de la racha siguen valiendo hasta su largo.
        let Some((base_ver, _)) = f.grow else { return false };
        if self.version < base_ver || f.len() < self.len {
            return false;
        }
        let first = self.len / PEAK_BLOCK;
        for v in [&mut self.min_l, &mut self.max_l, &mut self.min_r, &mut self.max_r] {
            v.truncate(first);
        }
        let blocks = f.len().div_ceil(PEAK_BLOCK);
        for b in first..blocks {
            let s = b * PEAK_BLOCK;
            let e = (s + PEAK_BLOCK).min(f.len());
            let (mut a, mut z, mut c, mut d) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
            for i in s..e {
                a = a.min(f.l[i]);
                z = z.max(f.l[i]);
                c = c.min(f.r[i]);
                d = d.max(f.r[i]);
            }
            self.min_l.push(a);
            self.max_l.push(z);
            self.min_r.push(c);
            self.max_r.push(d);
        }
        self.version = f.version;
        self.len = f.len();
        self.peak = self.top();
        true
    }

    pub fn build(f: &AudioFile) -> Peaks {
        let blocks = f.len().div_ceil(PEAK_BLOCK);
        let mut p = Peaks { version: f.version, len: f.len(), min_l: Vec::with_capacity(blocks), max_l: Vec::with_capacity(blocks), min_r: Vec::with_capacity(blocks), max_r: Vec::with_capacity(blocks), peak: 0.0 };
        for b in 0..blocks {
            let s = b * PEAK_BLOCK;
            let e = (s + PEAK_BLOCK).min(f.len());
            let (mut a, mut z, mut c, mut d) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
            for i in s..e {
                a = a.min(f.l[i]);
                z = z.max(f.l[i]);
                c = c.min(f.r[i]);
                d = d.max(f.r[i]);
            }
            p.min_l.push(a);
            p.max_l.push(z);
            p.min_r.push(c);
            p.max_r.push(d);
        }
        p.peak = p.top();
        p
    }

    /// (min,max) del canal en el rango de muestras [a,b).
    pub fn range(&self, f: &AudioFile, right: bool, a: usize, b: usize) -> (f32, f32) {
        let b = b.min(f.len());
        if a >= b {
            return (0.0, 0.0);
        }
        let data = if right { &f.r } else { &f.l };
        if b - a < PEAK_BLOCK * 2 || self.min_l.is_empty() {
            let mut mn = f32::MAX;
            let mut mx = f32::MIN;
            for &v in &data[a..b] {
                mn = mn.min(v);
                mx = mx.max(v);
            }
            return (mn, mx);
        }
        let (mins, maxs) = if right { (&self.min_r, &self.max_r) } else { (&self.min_l, &self.max_l) };
        let ba = a / PEAK_BLOCK;
        let bb = b.div_ceil(PEAK_BLOCK).min(mins.len());
        let mut mn = f32::MAX;
        let mut mx = f32::MIN;
        for i in ba..bb {
            mn = mn.min(mins[i]);
            mx = mx.max(maxs[i]);
        }
        (mn, mx)
    }
}

// ---------------------------------------------------------------------------
// FFT (radix-2) para el analizador espectral
// ---------------------------------------------------------------------------

pub fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -2.0 * std::f32::consts::PI / len as f32;
        let (wr, wi) = (ang.cos(), ang.sin());
        let mut i = 0;
        while i < n {
            let (mut cr, mut ci) = (1.0f32, 0.0f32);
            for k in 0..len / 2 {
                let (ar, ai) = (re[i + k], im[i + k]);
                let (br, bi) = (re[i + k + len / 2], im[i + k + len / 2]);
                let tr = br * cr - bi * ci;
                let ti = br * ci + bi * cr;
                re[i + k] = ar + tr;
                im[i + k] = ai + ti;
                re[i + k + len / 2] = ar - tr;
                im[i + k + len / 2] = ai - ti;
                let ncr = cr * wr - ci * wi;
                ci = cr * wi + ci * wr;
                cr = ncr;
            }
            i += len;
        }
        len <<= 1;
    }
}

/// Magnitudes en dB (ventana de Hann) de `n` muestras desde `start`.
pub fn spectrum_db(data: &[f32], start: usize, n: usize) -> Vec<f32> {
    let mut re = vec![0.0f32; n];
    let mut im = vec![0.0f32; n];
    for i in 0..n {
        let s = data.get(start + i).copied().unwrap_or(0.0);
        let w = 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / n as f32).cos();
        re[i] = s * w;
    }
    fft(&mut re, &mut im);
    (0..n / 2)
        .map(|k| {
            let m = (re[k] * re[k] + im[k] * im[k]).sqrt() / (n as f32 / 4.0);
            20.0 * m.max(1e-6).log10()
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Mezcla de la sesión multipista (no destructiva)
// ---------------------------------------------------------------------------

/// Envolvente de fundido de un clip en el instante `t` relativo a su inicio.
pub fn clip_env(c: &super::project::Clip, t: f64) -> f32 {
    c.gain * clip_fade(c, t)
}

/// Solo los fundidos del clip (0–1).
fn clip_fade(c: &super::project::Clip, t: f64) -> f32 {
    let mut g = 1.0;
    if c.fade_in > 0.0 && t < c.fade_in {
        g *= (t / c.fade_in) as f32;
    }
    if c.fade_out > 0.0 && t > c.len - c.fade_out {
        g *= ((c.len - t) / c.fade_out).max(0.0) as f32;
    }
    g
}

/// Ganancia del clip en `rel` segundos desde su inicio: ganancia fija, fundidos y envolvente de volumen.
pub fn clip_gain_at(c: &super::project::Clip, rel: f64) -> f32 {
    clip_env(c, rel) * c.vol_env.value_at(rel).unwrap_or(1.0)
}

/// Ganancias (izquierda, derecha) de un clip en el instante `abs` de la sesión: fader y paneo de la pista
/// (con sus envolventes), paneo del clip y fase.
pub fn clip_gains_at(t: &super::project::Track, c: &super::project::Clip, abs: f64) -> (f32, f32) {
    let rel = abs - c.start;
    let pan = t.pan_at(abs) + c.pan_env.value_at(rel).unwrap_or(0.0);
    let (pl, pr) = pan_gains(pan);
    let g = clip_gain_at(c, rel) * fader_gain(t.vol_at(abs)) * if t.phase { -1.0 } else { 1.0 };
    (g * pl, g * pr)
}

pub fn track_audible(p: &Project, t: &super::project::Track) -> bool {
    // Un bus no entra en el solo: suena si lo que le llega suena (y no está en mute).
    !t.mute && (t.route.bus || !p.any_solo() || t.solo)
}

/// Orden de la mezcla (Issue #5): primero las pistas de audio, en su orden, y después los buses,
/// cada uno tras los buses que le mandan señal (salida o envío).
fn mix_order(p: &Project) -> Vec<usize> {
    let mut order: Vec<usize> = (0..p.tracks.len()).filter(|&i| !p.tracks[i].route.bus).collect();
    let mut pending: Vec<usize> = (0..p.tracks.len()).filter(|&i| p.tracks[i].route.bus).collect();
    while !pending.is_empty() {
        let ready: Vec<usize> = pending.iter().copied().filter(|&b| !pending.iter().any(|&o| o != b && p.tracks[o].route.targets().any(|x| x == p.tracks[b].id))).collect();
        if ready.is_empty() {
            // Imposible tras validar los ruteos; por si acaso, se mezclan igual para no perder audio.
            order.append(&mut pending);
            break;
        }
        order.extend(&ready);
        pending.retain(|i| !ready.contains(i));
    }
    order
}

/// A dónde va la señal de una pista o de un envío.
#[derive(Clone, Copy)]
enum Dest {
    Master,
    Bus(usize),
    /// Hacia un bus en mute: no suena.
    Drop,
}

/// Resuelve el bus `id` desde la pista `from`: un bus ya procesado (o ella misma) no puede recibir.
fn resolve_bus(p: &Project, done: &[bool], from: usize, id: u32) -> Option<Dest> {
    let i = p.tracks.iter().position(|b| b.id == id && b.route.bus)?;
    if i == from || done[i] {
        return None;
    }
    Some(if track_audible(p, &p.tracks[i]) { Dest::Bus(i) } else { Dest::Drop })
}

/// Mezcla toda la sesión a 48 kHz con la cadena del bastidor. Devuelve (L, R).
pub fn mixdown(p: &Project) -> (Vec<f32>, Vec<f32>) {
    let (l, r, _) = mixdown_fx(p);
    (l, r)
}

/// Como `mixdown`, y además lo que midió la cadena de efectos (reducción de ganancia).
/// Reproducción y exportación usan esta misma función: suenan igual.
pub fn mixdown_fx(p: &Project) -> (Vec<f32>, Vec<f32>, super::fx::FxReport) {
    mixdown_window(p, 0.0, f64::INFINITY)
}

/// Tramo que se remuestrea de una vez al mezclar (10 s).
const RESAMPLE_CHUNK: usize = 480_000;

/// Muestras de la sesión completa a 48 kHz.
pub fn session_samples(p: &Project) -> usize {
    (p.session_len() * SESSION_RATE as f64) as usize + 1
}

/// Mezcla solo `dur` segundos desde `t0` (la muestra 0 del resultado es el instante `t0`).
/// Con `t0 = 0` y toda la duración es exactamente `mixdown_fx`. Una ventana arranca con los
/// efectos y la reverberación en silencio: para empalmarla en una mezcla, empezarla un poco antes
/// (pre-roll) y usar solo lo que sigue. Sirve para oír al instante un cambio en plena reproducción.
pub fn mixdown_window(p: &Project, t0: f64, dur: f64) -> (Vec<f32>, Vec<f32>, super::fx::FxReport) {
    use super::fx::{self, FxTarget};
    let sr = SESSION_RATE as f64;
    let total = session_samples(p);
    // Alineado a bloques de 32 muestras: la geometría y la modulación de la reverberación se
    // calculan por bloque, y así caen en los mismos instantes que en la mezcla completa.
    let base = (((t0.max(0.0) * sr) as usize) / 32 * 32).min(total);
    let n = if dur.is_finite() { ((dur.max(0.0) * sr) as usize).min(total - base) } else { total - base };
    let t0 = base as f64 / sr;
    let mut l = vec![0.0f32; n];
    let mut r = vec![0.0f32; n];
    let mut rep = fx::FxReport::default();
    // Escena acústica (Issue #125): un solo bus de reverberación para todas las fuentes.
    let mut scene_bus: Option<super::spatial::render::SceneBus> = None;
    // Buses (Issue #5): lo que cada uno recibe de salidas y envíos, por índice de pista.
    let mut bus_in: Vec<Option<(Vec<f32>, Vec<f32>)>> = (0..p.tracks.len()).map(|_| None).collect();
    let mut done = vec![false; p.tracks.len()];
    for ti in mix_order(p) {
        let t = &p.tracks[ti];
        done[ti] = true;
        if !track_audible(p, t) {
            continue;
        }
        // Salida y envíos de la pista: un destino inválido o ya procesado cae al master / se ignora.
        let dest = match t.route.output {
            None => Dest::Master,
            Some(o) => resolve_bus(p, &done, ti, o).unwrap_or(Dest::Master),
        };
        let sends: Vec<(usize, &super::project::Send)> = t.route.sends.iter().filter_map(|s| match resolve_bus(p, &done, ti, s.bus) {
            Some(Dest::Bus(d)) => Some((d, s)),
            _ => None,
        }).collect();
        if matches!(dest, Dest::Drop) && sends.is_empty() {
            continue;
        }
        // Un bus sin nada en la entrada no tiene qué procesar.
        let bus_input = if t.route.bus {
            match bus_in[ti].take() {
                Some(x) => Some(x),
                None => continue,
            }
        } else {
            None
        };
        // Con cadena activa (y el botón FX encendido), los clips se suman en el bus de la pista,
        // la cadena lo procesa y recién después van el volumen, la fase y el paneo de la pista.
        // Sin cadena, la ruta de siempre (idéntica muestra a muestra).
        // Una fuente espacial también pasa por el bus: la escena reemplaza al paneo de la pista.
        let source = if super::spatial::is_source(p, t) { t.spatial.as_ref() } else { None };
        let bus = (t.fx && fx::chain_active(&t.fx_slots)) || source.is_some() || t.route.bus || !matches!(dest, Dest::Master) || !sends.is_empty();
        let (mut bl, mut br) = match bus_input {
            Some(x) => x,
            None if bus => (vec![0.0f32; n], vec![0.0f32; n]),
            None => (vec![], vec![]),
        };
        let (pl, pr) = pan_gains(t.pan);
        let tg = fader_gain(t.vol) * if t.phase { -1.0 } else { 1.0 };
        let t_env = !t.vol_env.is_empty() || !t.pan_env.is_empty();
        // Un bus no tiene clips propios: solo suma lo que le llega.
        let clips: &[super::project::Clip] = if t.route.bus { &[] } else { &t.clips };
        for c in clips {
            let Some(f) = p.file(c.file) else { continue };
            let with_env = t_env || !c.vol_env.is_empty() || !c.pan_env.is_empty();
            let s0 = (c.start * sr) as usize;
            let len = (c.len * sr) as usize;
            // Las repeticiones de los efectos del clip siguen sonando después de que termina.
            let has_fx = fx::chain_active(&c.fx_slots);
            let tail = if has_fx { (fx::tail_secs(&c.fx_slots) * sr) as usize } else { 0 };
            if s0 >= base + n || s0 + len + tail <= base {
                continue;
            }
            let ratio = f.sample_rate as f64 / sr;
            let src_of = |i: usize| ((c.offset * f.sample_rate as f64) + i as f64 * ratio) as usize;
            // Audio del clip preparado aparte (desde la muestra `from` del clip): con cadena de efectos,
            // o con otra frecuencia, que se remuestrea a 48 kHz (Issue #156).
            let resampled = f.sample_rate != SESSION_RATE;
            let origin = c.offset * f.sample_rate as f64;
            // Muestras del clip que caben en el archivo (sin recorrerlas una a una).
            let m = if has_fx || resampled {
                let mut m = ((f.len() as f64 - origin) / ratio).ceil().clamp(0.0, len as f64) as usize;
                while m > 0 && src_of(m - 1) >= f.len() {
                    m -= 1;
                }
                while m < len && src_of(m) < f.len() {
                    m += 1;
                }
                m
            } else {
                0
            };
            let k = resampled.then(|| super::resample::kernel(f.sample_rate, SESSION_RATE));
            let read = |a: usize, b: usize| -> (Vec<f32>, Vec<f32>) {
                match &k {
                    Some(k) => k.block(&f.l, &f.r, origin, ratio, a..b),
                    None => (a..b).map(|i| (f.l[src_of(i)], f.r[src_of(i)])).unzip(),
                }
            };
            // `from` = muestra del clip donde empieza lo preparado.
            let mut from = 0;
            // Hasta dónde se va a leer (lo que entra en la ventana).
            let last = (base + n).saturating_sub(s0).min(m);
            let mut prepared = if has_fx {
                // La cadena procesa desde donde empieza la ventana (el pre-roll la pone en marcha):
                // así un clip de horas no se copia entero a memoria. En la mezcla completa es todo el clip.
                let end = (base + n).saturating_sub(s0).min(len + tail);
                from = (base.saturating_sub(s0) / 32 * 32).min(if tail > 0 { end } else { last });
                let (mut cl, mut cr) = read(from.min(last), last);
                if tail > 0 {
                    // Con cola, los fundidos van antes de la cadena: así el final se apaga y su eco queda.
                    for (i, (a, b)) in cl.iter_mut().zip(cr.iter_mut()).enumerate() {
                        let g = clip_fade(c, (from + i) as f64 / sr);
                        *a *= g;
                        *b *= g;
                    }
                    cl.resize(end - from, 0.0);
                    cr.resize(end - from, 0.0);
                }
                let cr_rep = fx::process_chain_of(FxTarget::Clip(t.id, c.id), c.start + from as f64 / sr, &c.fx_slots, sr, &mut cl, &mut cr);
                rep.meters.extend(cr_rep.meters);
                Some((cl, cr))
            } else {
                // Sin cadena se remuestrea por tramos mientras se mezcla: la memoria no crece con el clip.
                resampled.then(|| (vec![], vec![]))
            };
            let by_parts = resampled && !has_fx;
            // Ganancias después de la cadena: si ya se fundió antes, sin fundidos.
            let unfaded = (tail > 0).then(|| super::project::Clip { fade_in: 0.0, fade_out: 0.0, ..c.clone() });
            let cg = unfaded.as_ref().unwrap_or(c);
            for i in base.saturating_sub(s0)..len + tail {
                let o = s0 + i - base;
                if o >= n {
                    break;
                }
                if by_parts && prepared.as_ref().is_some_and(|(cl, _)| i >= from + cl.len()) {
                    from = i;
                    prepared = Some(read(i, (i + RESAMPLE_CHUNK).min(last).max(i)));
                }
                let (xl, xr) = match &prepared {
                    Some((cl, cr)) => match (cl.get(i - from), cr.get(i - from)) {
                        (Some(a), Some(b)) => (*a, *b),
                        _ => break,
                    },
                    None => {
                        let src = src_of(i);
                        if src >= f.len() {
                            break;
                        }
                        (f.l[src], f.r[src])
                    }
                };
                if bus {
                    // Al bus de la pista: ganancia, fundidos y envolventes del clip; el paneo del
                    // clip como balance (centro = sin cambio). El de la pista va después.
                    let rel = i as f64 / sr;
                    let g = clip_gain_at(cg, rel);
                    let (ql, qr) = match c.pan_env.value_at(rel) {
                        Some(pan) => {
                            let (a, b) = pan_gains(pan);
                            (a * std::f32::consts::SQRT_2, b * std::f32::consts::SQRT_2)
                        }
                        None => (1.0, 1.0),
                    };
                    bl[o] += xl * g * ql;
                    br[o] += xr * g * qr;
                } else if with_env {
                    // Con envolventes la ganancia y el paneo cambian muestra a muestra.
                    let (gl, gr) = clip_gains_at(t, cg, c.start + i as f64 / sr);
                    l[o] += xl * gl;
                    r[o] += xr * gr;
                } else {
                    let g = clip_env(cg, i as f64 / sr) * tg;
                    l[o] += xl * g * pl;
                    r[o] += xr * g * pr;
                }
            }
        }
        if bus && t.fx && fx::chain_active(&t.fx_slots) {
            let tr = fx::process_chain_of(FxTarget::Track(t.id), t0, &t.fx_slots, sr, &mut bl, &mut br);
            rep.meters.extend(tr.meters);
        }
        let ph = if t.phase { -1.0 } else { 1.0 };
        // Envíos a buses: pre-fader (después de los efectos de la pista) o post-fader (con su volumen y fase).
        for (d, s) in &sends {
            let g = fader_gain(s.level);
            let e = bus_in[*d].get_or_insert_with(|| (vec![0.0f32; n], vec![0.0f32; n]));
            for o in 0..n {
                let pg = if s.pre {
                    1.0
                } else if t_env {
                    fader_gain(t.vol_at(t0 + o as f64 / sr)) * ph
                } else {
                    tg
                };
                e.0[o] += bl[o] * g * pg;
                e.1[o] += br[o] * g * pg;
            }
        }
        // Salida: al master o a la entrada de otro bus.
        let mut dst = match dest {
            Dest::Master => None,
            Dest::Bus(d) => Some(bus_in[d].get_or_insert_with(|| (vec![0.0f32; n], vec![0.0f32; n]))),
            Dest::Drop => continue,
        };
        let (ol, or_): (&mut Vec<f32>, &mut Vec<f32>) = match dst.as_mut() {
            Some(e) => (&mut e.0, &mut e.1),
            None => (&mut l, &mut r),
        };
        if let Some(src) = source {
            let sb = scene_bus.get_or_insert_with(|| super::spatial::render::SceneBus::new(n));
            super::spatial::render::render_source(&p.spatial, src, t, &bl, &br, sr, t0, ol, or_, sb);
        } else if bus {
            // El paneo de un bus es un balance (centro = sin cambio): rutear por un bus no baja 3 dB.
            let bal = if t.route.bus { std::f32::consts::SQRT_2 } else { 1.0 };
            for o in 0..n {
                if bl[o] == 0.0 && br[o] == 0.0 {
                    continue;
                }
                let (g, (ql, qr)) = if t_env {
                    let abs = t0 + o as f64 / sr;
                    let (a, b) = pan_gains(t.pan_at(abs));
                    (fader_gain(t.vol_at(abs)) * ph, (a * bal, b * bal))
                } else {
                    (tg, (pl * bal, pr * bal))
                };
                ol[o] += bl[o] * g * ql;
                or_[o] += br[o] * g * qr;
            }
        }
    }
    if let Some(sb) = &scene_bus {
        super::spatial::render::finish(&p.spatial, sb, sr, base, &mut l, &mut r);
    }
    // Bus master: la pila del bastidor y después el fader × la ganancia de salida.
    let mg = fader_gain(p.master_vol) * db_to_lin(p.out_gain_db as f64) as f32;
    let mut mrep = super::fx::render_master(&p.fx_slots, sr, &mut l, &mut r, mg);
    mrep.meters.iter_mut().for_each(|m| m.start += t0);
    rep.meters.extend(mrep.meters);
    (l, r, rep)
}

/// Nivel aproximado (pico) de una pista alrededor del instante `time` de la sesión.
pub fn track_level(p: &Project, t: &super::project::Track, time: f64) -> (f32, f32) {
    if !track_audible(p, t) {
        return (0.0, 0.0);
    }
    if t.route.bus {
        return bus_level(p, t, time, 0);
    }
    let mut ml = 0.0f32;
    let mut mr = 0.0f32;
    for c in &t.clips {
        if time < c.start || time >= c.end() {
            continue;
        }
        let Some(f) = p.file(c.file) else { continue };
        let rel = time - c.start;
        let a = f.to_index(c.offset + rel);
        let b = (a + 1024).min(f.len());
        let (gl, gr) = clip_gains_at(t, c, time);
        let (gl, gr) = (gl.abs(), gr.abs());
        for i in a..b {
            ml = ml.max(f.l[i].abs() * gl);
            mr = mr.max(f.r[i].abs() * gr);
        }
    }
    (ml, mr)
}

/// Nivel aproximado de un bus: lo que le llega (salidas y envíos) por su fader. Es un indicador
/// para el vúmetro, no la medición de la mezcla.
fn bus_level(p: &Project, bus: &super::project::Track, time: f64, depth: u32) -> (f32, f32) {
    if depth > 8 {
        return (0.0, 0.0);
    }
    let (mut l, mut r) = (0.0f32, 0.0f32);
    for s in &p.tracks {
        let direct = s.route.output == Some(bus.id);
        let send = s.route.sends.iter().find(|x| x.bus == bus.id);
        if !direct && send.is_none() {
            continue;
        }
        if !track_audible(p, s) {
            continue;
        }
        let (sl, sr) = if s.route.bus { bus_level(p, s, time, depth + 1) } else { track_level(p, s, time) };
        if direct {
            l += sl;
            r += sr;
        }
        if let Some(x) = send {
            let k = fader_gain(x.level);
            l += sl * k;
            r += sr * k;
        }
    }
    let g = fader_gain(bus.vol_at(time));
    (l * g, r * g)
}
