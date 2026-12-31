//! Reducción de ruido con huella (Issue #114): se mide el espectro de un trozo que solo tiene ruido
//! y se atenúa, banda por banda, lo que no sobresale de él.
//!
//! Transformada por ventanas (Hann, 75 % de solape). La ganancia de cada banda es la de Wiener con la
//! relación señal/ruido «guiada por la decisión» (Ephraim y Malah), que suaviza en el tiempo y evita
//! el «ruido musical» de la resta espectral simple. Los dos canales comparten ganancia.

use std::f64::consts::PI;

use super::fftfilter::{fft, twiddles};

/// Largo de la ventana (muestras).
pub const FRAME: usize = 2_048;
const HOP: usize = FRAME / 4;
const BINS: usize = FRAME / 2 + 1;

/// Huella: potencia media del ruido por banda, y la frecuencia de muestreo a la que se midió.
#[derive(Clone, Debug, PartialEq)]
pub struct NoisePrint {
    pub sample_rate: u32,
    pub power: Vec<f64>,
}

fn window() -> Vec<f64> {
    (0..FRAME).map(|i| 0.5 - 0.5 * (2.0 * PI * i as f64 / FRAME as f64).cos()).collect()
}

/// Carga la ventana que empieza en `at` (puede caer fuera: ceros) con L en la parte real y R en la
/// imaginaria, y la transforma.
fn frame(x: &mut [(f64, f64)], w: &[f64], tw: &[(f64, f64)], l: &[f32], r: &[f32], at: isize) {
    for (i, (d, w)) in x.iter_mut().zip(w).enumerate() {
        let k = at + i as isize;
        *d = if k >= 0 && (k as usize) < l.len() { (l[k as usize] as f64 * w, r[k as usize] as f64 * w) } else { (0.0, 0.0) };
    }
    fft(x, tw);
}

/// Potencia de la banda `k`, promedio de los dos canales.
fn power(x: &[(f64, f64)], k: usize) -> f64 {
    let (a, b) = (x[k], x[(FRAME - k) % FRAME]);
    (a.0 * a.0 + a.1 * a.1 + b.0 * b.0 + b.1 * b.1) / 4.0
}

/// Mide la huella. Pide al menos 4 ventanas (unos 75 ms a 48 kHz).
pub fn capture(l: &[f32], r: &[f32], sample_rate: u32) -> Result<NoisePrint, String> {
    let n = l.len().min(r.len());
    if n < FRAME + 3 * HOP {
        return Err(format!("la muestra de ruido es muy corta: selecciona al menos {:.2} s", (FRAME + 3 * HOP) as f64 / sample_rate as f64));
    }
    let (w, tw) = (window(), twiddles(FRAME));
    let mut x = vec![(0.0, 0.0); FRAME];
    let mut sum = vec![0.0; BINS];
    let mut count = 0usize;
    for at in (0..=n - FRAME).step_by(HOP) {
        frame(&mut x, &w, &tw, &l[..n], &r[..n], at as isize);
        for (k, s) in sum.iter_mut().enumerate() {
            *s += power(&x, k);
        }
        count += 1;
    }
    sum.iter_mut().for_each(|s| *s /= count as f64);
    Ok(NoisePrint { sample_rate, power: sum })
}

/// Baja el ruido hasta `reduction_db`. `sensitivity` (1–4) multiplica la huella: más alto quita más
/// ruido y arriesga más señal débil.
pub fn reduce(print: &NoisePrint, reduction_db: f64, sensitivity: f64, l: &mut [f32], r: &mut [f32]) {
    let sens = sensitivity.clamp(1.0, 4.0);
    let noise: Vec<f64> = print.power.iter().map(|p| p * sens).collect();
    suppress(reduction_db, l, r, |_, out| out.copy_from_slice(&noise));
}

/// Cuánto recuerda el estimador adaptativo (s): en ese tiempo busca el momento más callado.
pub const ADAPT_WINDOW_S: f64 = 1.5;
const SUBWINDOWS: usize = 8;
/// El mínimo del espectro suavizado queda por debajo del ruido medio; esto lo compensa.
const MIN_BIAS: f64 = 2.0;

/// Ruido por banda estimado sobre la marcha: el mínimo reciente del espectro suavizado
/// («estadística de mínimos», Martin). No guarda las ventanas, solo un mínimo por subtramo.
struct Tracker {
    smooth: Vec<f64>,
    current: Vec<f64>,
    past: std::collections::VecDeque<Vec<f64>>,
    len: usize,
    count: usize,
}

impl Tracker {
    fn new(sr: f64) -> Tracker {
        let len = ((ADAPT_WINDOW_S * sr / HOP as f64) as usize / SUBWINDOWS).max(1);
        Tracker { smooth: Vec::new(), current: vec![f64::INFINITY; BINS], past: Default::default(), len, count: 0 }
    }
    fn push(&mut self, power: &[f64]) {
        if self.smooth.is_empty() {
            self.smooth = power.to_vec();
        }
        for ((s, c), &p) in self.smooth.iter_mut().zip(&mut self.current).zip(power) {
            *s = 0.8 * *s + 0.2 * p;
            *c = c.min(*s);
        }
        self.count += 1;
        if self.count == self.len {
            self.count = 0;
            self.past.push_back(std::mem::replace(&mut self.current, vec![f64::INFINITY; BINS]));
            if self.past.len() > SUBWINDOWS {
                self.past.pop_front();
            }
        }
    }
    fn noise(&self, k: usize) -> f64 {
        self.past.iter().fold(self.current[k], |m, w| m.min(w[k]))
    }
}

/// Reducción adaptativa: sin huella. `sensitivity` (0,5–2) escala el ruido estimado. Lo que suena
/// parejo durante más de `ADAPT_WINDOW_S` se toma por ruido: es para diálogo, no para notas largas.
pub fn adaptive(reduction_db: f64, sensitivity: f64, sr: f64, l: &mut [f32], r: &mut [f32]) {
    track(reduction_db, sensitivity, 0.0, sr, l, r);
}

/// Siseo (ruido de cinta o de micrófono): como la adaptativa, pero solo desde `from_hz` hacia
/// arriba, con media octava de transición. Por debajo el audio queda igual.
pub fn dehiss(reduction_db: f64, from_hz: f64, sr: f64, l: &mut [f32], r: &mut [f32]) {
    track(reduction_db, 1.0, from_hz.max(500.0), sr, l, r);
}

fn track(reduction_db: f64, sensitivity: f64, from_hz: f64, sr: f64, l: &mut [f32], r: &mut [f32]) {
    let n = l.len().min(r.len());
    let mut tracker = Tracker::new(sr);
    // Arranque: el estimador se asienta con el primer tramo del propio audio.
    let (w, tw) = (window(), twiddles(FRAME));
    let mut x = vec![(0.0, 0.0); FRAME];
    let mut pw = vec![0.0; BINS];
    let warm = ((ADAPT_WINDOW_S * sr) as usize).min(n);
    for at in (0..warm.saturating_sub(FRAME - 1)).step_by(HOP) {
        frame(&mut x, &w, &tw, &l[..n], &r[..n], at as isize);
        pw.iter_mut().enumerate().for_each(|(k, p)| *p = power(&x, k));
        tracker.push(&pw);
    }
    let sens = sensitivity.clamp(0.5, 2.0) * MIN_BIAS;
    suppress(reduction_db, l, r, |power, out| {
        tracker.push(power);
        for (k, o) in out.iter_mut().enumerate() {
            // Cuánto de la banda cuenta como ruido: 0 por debajo del corte, 1 desde él.
            let weight = if from_hz <= 0.0 { 1.0 } else { ((k as f64 * sr / FRAME as f64 / from_hz).log2() * 2.0 + 1.0).clamp(0.0, 1.0) };
            *o = tracker.noise(k) * sens * weight;
        }
    });
}

/// Separación entre el sonido y la parte de él que se toma como su cola (s).
const LATE_S: f64 = 0.05;

/// Reducción de reverberación (método de Lebart): la cola de la sala cae a un ritmo conocido (`t60`,
/// lo que tarda en bajar 60 dB), así que lo que sonó hace `LATE_S` predice cuánto queda ahora, y eso
/// se resta. No necesita huella. Quita la cola tardía, no las primeras reflexiones.
pub fn dereverb(t60: f64, reduction_db: f64, sr: f64, l: &mut [f32], r: &mut [f32]) {
    let delay = ((LATE_S * sr / HOP as f64).round() as usize).max(1);
    let decay = (-6.0 * std::f64::consts::LN_10 * (delay * HOP) as f64 / sr / t60.max(0.1)).exp();
    let floor = 10f64.powf(-reduction_db.clamp(0.0, 60.0) / 20.0);
    let mut smooth = vec![0.0f64; BINS];
    let mut past = std::collections::VecDeque::with_capacity(delay + 1);
    let mut prev = vec![1.0f64; BINS];
    stft(l, r, |power, gain| {
        smooth.iter_mut().zip(power).for_each(|(s, p)| *s = 0.6 * *s + 0.4 * p);
        past.push_back(smooth.clone());
        let old = if past.len() > delay { past.pop_front() } else { None };
        for k in 0..BINS {
            // Se resta de más (×1,4) porque la cola real fluctúa alrededor de su caída media.
            let late = old.as_ref().map_or(0.0, |o| o[k] * decay * 1.4);
            let g = (1.0 - late / smooth[k].max(1e-30)).max(0.0).sqrt().max(floor);
            // Los ataques pasan enteros; la bajada se suaviza para que no «burbujee».
            prev[k] = if g > prev[k] { g } else { 0.6 * prev[k] + 0.4 * g };
            gain[k] = prev[k];
        }
    });
}

/// Motor de las reducciones de ruido: `noise` recibe la potencia de cada ventana y escribe el ruido
/// que hay que quitar.
fn suppress(reduction_db: f64, l: &mut [f32], r: &mut [f32], mut noise: impl FnMut(&[f64], &mut [f64])) {
    let floor = 10f64.powf(-reduction_db.clamp(0.0, 60.0) / 20.0);
    let mut floor_power = vec![0.0f64; BINS];
    let mut prev = vec![0.0f64; BINS];
    stft(l, r, |pw, gain| {
        noise(pw, &mut floor_power);
        for k in 0..BINS {
            let snr = pw[k] / floor_power[k].max(1e-30);
            let prior = 0.98 * prev[k] + 0.02 * (snr - 1.0).max(0.0);
            let g = prior / (1.0 + prior);
            prev[k] = g * g * snr;
            gain[k] = g.max(floor);
        }
    });
}

/// Aplica por ventanas la ganancia por banda que decide `rule` a partir de la potencia de cada una.
fn stft(l: &mut [f32], r: &mut [f32], mut rule: impl FnMut(&[f64], &mut [f64])) {
    let n = l.len().min(r.len());
    let (w, tw) = (window(), twiddles(FRAME));
    let mut x = vec![(0.0, 0.0); FRAME];
    let mut pw = vec![0.0f64; BINS];
    let mut gain = vec![0.0f64; BINS];
    // Suma de la ventana al cuadrado con este solape.
    let norm = 1.5;
    let (mut ol, mut or) = (vec![0.0f32; n], vec![0.0f32; n]);
    let mut at = HOP as isize - FRAME as isize;
    while at < n as isize {
        frame(&mut x, &w, &tw, &l[..n], &r[..n], at);
        pw.iter_mut().enumerate().for_each(|(k, p)| *p = power(&x, k));
        rule(&pw, &mut gain);
        // Producto conjugado: la misma transformada directa sirve de inversa.
        for (k, v) in x.iter_mut().enumerate() {
            let g = gain[k.min(FRAME - k)];
            *v = (v.0 * g, -v.1 * g);
        }
        fft(&mut x, &tw);
        for (i, (v, w)) in x.iter().zip(&w).enumerate() {
            let k = at + i as isize;
            if k >= 0 && (k as usize) < n {
                ol[k as usize] += (v.0 * w / (FRAME as f64 * norm)) as f32;
                or[k as usize] += (-v.1 * w / (FRAME as f64 * norm)) as f32;
            }
        }
        at += HOP as isize;
    }
    l[..n].copy_from_slice(&ol);
    r[..n].copy_from_slice(&or);
}
