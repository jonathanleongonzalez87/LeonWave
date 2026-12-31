//! Filtro FFT (Issue #113): la curva que se dibuja (puntos de frecuencia y ganancia) aplicada con un
//! FIR de fase lineal diseñado a partir de su espectro y convolucionado por bloques (superposición y
//! suma). No desplaza el audio: el retardo del filtro se compensa, a cambio de mirar 85 ms adelante.

use std::f64::consts::PI;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CurvePoint {
    pub freq: f32,
    pub db: f32,
}

/// Puntos de la curva, de menor a mayor frecuencia. Antes del primero y después del último, plana.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FftParams {
    pub points: Vec<CurvePoint>,
}

pub const FFT_DB_RANGE: (f32, f32) = (-60.0, 18.0);
pub const FFT_MAX_POINTS: usize = 32;

impl Default for FftParams {
    fn default() -> Self {
        FftParams { points: [100.0, 1_000.0, 10_000.0].map(|freq| CurvePoint { freq, db: 0.0 }).to_vec() }
    }
}

impl FftParams {
    /// Ganancia (dB) de la curva en `freq`: recta entre puntos con la frecuencia en escala logarítmica.
    pub fn gain_db(&self, freq: f64) -> f64 {
        let p = &self.points;
        let Some(first) = p.first() else { return 0.0 };
        if freq <= first.freq as f64 {
            return first.db as f64;
        }
        for w in p.windows(2) {
            let (a, b) = (w[0].freq as f64, w[1].freq as f64);
            if freq <= b {
                let t = (freq / a).ln() / (b / a).ln().max(1e-12);
                return w[0].db as f64 + t * (w[1].db - w[0].db) as f64;
            }
        }
        p[p.len() - 1].db as f64
    }
    pub fn is_neutral(&self) -> bool {
        self.points.iter().all(|p| p.db.abs() < 1e-3)
    }
}

/// Orden del filtro (muestras); su retardo, compensado, es la mitad.
const TAPS: usize = 8_192;
/// Largo de la transformada de la convolución.
const SIZE: usize = 32_768;

/// FFT radix-2 en f64, en sitio. `tw` son los giros e^(−2πik/n), k < n/2.
pub(super) fn fft(x: &mut [(f64, f64)], tw: &[(f64, f64)]) {
    let n = x.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            x.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let step = n / len;
        for block in x.chunks_exact_mut(len) {
            let (a, b) = block.split_at_mut(len / 2);
            for (k, (a, b)) in a.iter_mut().zip(b).enumerate() {
                let (wr, wi) = tw[k * step];
                let (tr, ti) = (b.0 * wr - b.1 * wi, b.0 * wi + b.1 * wr);
                *b = (a.0 - tr, a.1 - ti);
                *a = (a.0 + tr, a.1 + ti);
            }
        }
        len <<= 1;
    }
}

pub(super) fn twiddles(n: usize) -> Vec<(f64, f64)> {
    (0..n / 2).map(|k| {
        let (s, c) = (-2.0 * PI * k as f64 / n as f64).sin_cos();
        (c, s)
    }).collect()
}

/// Respuesta al impulso (TAPS + 1 muestras, centrada en TAPS/2) de la curva.
fn impulse(p: &FftParams, sr: f64) -> Vec<f64> {
    let mut h: Vec<(f64, f64)> = (0..TAPS).map(|k| {
        let f = k.min(TAPS - k) as f64 * sr / TAPS as f64;
        (10f64.powf(p.gain_db(f) / 20.0), 0.0)
    }).collect();
    // Espectro real y simétrico: la transformada directa ya es la inversa (salvo 1/N).
    fft(&mut h, &twiddles(TAPS));
    (0..=TAPS).map(|n| {
        let hann = 0.5 - 0.5 * (2.0 * PI * n as f64 / TAPS as f64).cos();
        h[(n + TAPS / 2) % TAPS].0 / TAPS as f64 * hann
    }).collect()
}

pub fn process(p: &FftParams, sr: f64, l: &mut [f32], r: &mut [f32]) {
    let n = l.len().min(r.len());
    let tw = twiddles(SIZE);
    let mut h = vec![(0.0, 0.0); SIZE];
    for (d, v) in h.iter_mut().zip(impulse(p, sr)) {
        d.0 = v;
    }
    fft(&mut h, &tw);
    let step = SIZE - TAPS;
    let mut out = vec![(0.0f64, 0.0f64); n + SIZE];
    let mut x = vec![(0.0, 0.0); SIZE];
    for start in (0..n).step_by(step) {
        x.fill((0.0, 0.0));
        // Izquierda como parte real y derecha como imaginaria: el filtro es real y no las mezcla.
        for (d, i) in x.iter_mut().zip(start..n.min(start + step)) {
            *d = (l[i] as f64, r[i] as f64);
        }
        fft(&mut x, &tw);
        // Producto conjugado: así la misma transformada directa sirve de inversa.
        for (a, b) in x.iter_mut().zip(&h) {
            *a = (a.0 * b.0 - a.1 * b.1, -(a.0 * b.1 + a.1 * b.0));
        }
        fft(&mut x, &tw);
        for (o, v) in out[start..start + SIZE].iter_mut().zip(&x) {
            o.0 += v.0 / SIZE as f64;
            o.1 -= v.1 / SIZE as f64;
        }
    }
    for i in 0..n {
        (l[i], r[i]) = (out[i + TAPS / 2].0 as f32, out[i + TAPS / 2].1 as f32);
    }
}
