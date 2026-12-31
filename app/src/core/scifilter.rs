//! Diseño del filtro científico (Issue #113): pasa bajos, pasa altos, pasa banda y rechazo de banda
//! de orden alto, con aproximación Butterworth, Chebyshev (tipo I), Bessel o elíptica.
//!
//! Camino clásico: prototipo analógico pasa bajos (polos y ceros, corte en 1 rad/s) → cambio de
//! tipo → transformación bilineal con la frecuencia corregida → secciones de segundo orden.
//! El elíptico sigue S. Orfanidis, «Lecture Notes on Elliptic Filter Design» (transformaciones de
//! Landen).

use std::f64::consts::{FRAC_PI_2, PI};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SciKind {
    LowPass,
    HighPass,
    BandPass,
    BandStop,
}

impl SciKind {
    pub const ALL: [SciKind; 4] = [SciKind::HighPass, SciKind::LowPass, SciKind::BandPass, SciKind::BandStop];
    pub fn label(self) -> &'static str {
        match self {
            SciKind::LowPass => "Pasa bajos",
            SciKind::HighPass => "Pasa altos",
            SciKind::BandPass => "Pasa banda",
            SciKind::BandStop => "Rechazo",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            SciKind::LowPass => "low_pass",
            SciKind::HighPass => "high_pass",
            SciKind::BandPass => "band_pass",
            SciKind::BandStop => "band_stop",
        }
    }
    /// ¿Usa dos frecuencias?
    pub fn is_band(self) -> bool {
        matches!(self, SciKind::BandPass | SciKind::BandStop)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SciDesign {
    Butterworth,
    Chebyshev,
    Bessel,
    Elliptic,
}

impl SciDesign {
    pub const ALL: [SciDesign; 4] = [SciDesign::Butterworth, SciDesign::Chebyshev, SciDesign::Bessel, SciDesign::Elliptic];
    pub fn label(self) -> &'static str {
        match self {
            SciDesign::Butterworth => "Butterworth",
            SciDesign::Chebyshev => "Chebyshev",
            SciDesign::Bessel => "Bessel",
            SciDesign::Elliptic => "Elíptico",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            SciDesign::Butterworth => "butterworth",
            SciDesign::Chebyshev => "chebyshev",
            SciDesign::Bessel => "bessel",
            SciDesign::Elliptic => "elliptic",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SciParams {
    pub kind: SciKind,
    pub design: SciDesign,
    /// Corte (Hz); en banda, el borde inferior.
    pub freq: f32,
    /// Borde superior (Hz); solo en banda.
    pub freq_hi: f32,
    pub order: u8,
    /// Rizado en la banda de paso (dB): Chebyshev y elíptico.
    pub ripple_db: f32,
    /// Atenuación mínima en la banda rechazada (dB): elíptico.
    pub atten_db: f32,
}

pub const SCI_ORDER_RANGE: (f32, f32) = (1.0, 12.0);
pub const SCI_RIPPLE_RANGE: (f32, f32) = (0.05, 3.0);
pub const SCI_ATTEN_RANGE: (f32, f32) = (20.0, 100.0);

impl Default for SciParams {
    fn default() -> Self {
        SciParams { kind: SciKind::HighPass, design: SciDesign::Butterworth, freq: 80.0, freq_hi: 8_000.0, order: 4, ripple_db: 0.5, atten_db: 60.0 }
    }
}

/// Número complejo, lo mínimo que pide el diseño.
#[derive(Clone, Copy, Debug)]
struct C(f64, f64);

impl std::ops::Add for C {
    type Output = C;
    fn add(self, o: C) -> C {
        C(self.0 + o.0, self.1 + o.1)
    }
}
impl std::ops::Sub for C {
    type Output = C;
    fn sub(self, o: C) -> C {
        C(self.0 - o.0, self.1 - o.1)
    }
}
impl std::ops::Mul for C {
    type Output = C;
    fn mul(self, o: C) -> C {
        C(self.0 * o.0 - self.1 * o.1, self.0 * o.1 + self.1 * o.0)
    }
}
impl std::ops::Div for C {
    type Output = C;
    fn div(self, o: C) -> C {
        let d = o.0 * o.0 + o.1 * o.1;
        C((self.0 * o.0 + self.1 * o.1) / d, (self.1 * o.0 - self.0 * o.1) / d)
    }
}

impl C {
    fn re(x: f64) -> C {
        C(x, 0.0)
    }
    fn abs(self) -> f64 {
        self.0.hypot(self.1)
    }
    fn sqrt(self) -> C {
        let r = self.abs();
        C(((r + self.0) / 2.0).max(0.0).sqrt(), ((r - self.0) / 2.0).max(0.0).sqrt().copysign(self.1))
    }
}

/// Secuencia descendente de Landen del módulo `k`.
fn landen(mut k: f64) -> Vec<f64> {
    let mut v = Vec::new();
    while k > 1e-12 && v.len() < 12 {
        k = (k / (1.0 + (1.0 - k * k).sqrt())).powi(2);
        v.push(k);
    }
    v
}

/// Función elíptica de Jacobi a partir de su valor «circular» (seno para sn, coseno para cd).
fn ascend(mut w: C, k: f64) -> C {
    for &v in landen(k).iter().rev() {
        w = C::re(1.0 + v) * w / (C::re(1.0) + C::re(v) * w * w);
    }
    w
}

/// Polos y ceros del prototipo analógico y su ganancia en continua.
fn prototype(p: &SciParams) -> (Vec<C>, Vec<C>, f64) {
    let n = p.order.max(1) as usize;
    let angle = |i: usize| PI * (2 * i + 1) as f64 / (2 * n) as f64;
    // Con orden par, los de rizado arrancan en el fondo del rizado.
    let ripple_dc = if n.is_multiple_of(2) { 10f64.powf(-(p.ripple_db as f64) / 20.0) } else { 1.0 };
    let eps = (10f64.powf(p.ripple_db as f64 / 10.0) - 1.0).sqrt();
    match p.design {
        SciDesign::Butterworth => (Vec::new(), (0..n).map(|i| C(-angle(i).sin(), angle(i).cos())).collect(), 1.0),
        SciDesign::Chebyshev => {
            let a = (1.0 / eps).asinh() / n as f64;
            (Vec::new(), (0..n).map(|i| C(-a.sinh() * angle(i).sin(), a.cosh() * angle(i).cos())).collect(), ripple_dc)
        }
        SciDesign::Bessel => (Vec::new(), bessel_poles(n), 1.0),
        SciDesign::Elliptic => {
            let k1 = eps / (10f64.powf(p.atten_db as f64 / 10.0) - 1.0).sqrt();
            let k1c = (1.0 - k1 * k1).sqrt();
            let u: Vec<f64> = (0..n / 2).map(|i| (2 * i + 1) as f64 / n as f64).collect();
            // Ecuación de grado: el módulo que cumple rizado y atenuación con este orden.
            let kc = k1c.powi(n as i32) * u.iter().map(|&u| ascend(C::re((u * FRAC_PI_2).sin()), k1c).0.powi(4)).product::<f64>();
            let k = (1.0 - kc * kc).sqrt();
            // v0 = asn(j/eps, k1)/(j·n): el argumento es imaginario puro y basta con su parte real.
            let mut y = 1.0 / eps;
            let mut prev = k1;
            for v in landen(k1) {
                y = 2.0 * y / ((1.0 + v) * (1.0 + (1.0 + prev * prev * y * y).sqrt()));
                prev = v;
            }
            let v0 = y.asinh() / (FRAC_PI_2 * n as f64);
            let (mut zeros, mut poles) = (Vec::new(), Vec::new());
            for &u in &u {
                let z = 1.0 / (k * ascend(C::re((u * FRAC_PI_2).cos()), k).0);
                zeros.extend([C(0.0, z), C(0.0, -z)]);
                // cos((u − j·v0)·π/2)
                let (a, b) = (u * FRAC_PI_2, v0 * FRAC_PI_2);
                let q = C(0.0, 1.0) * ascend(C(a.cos() * b.cosh(), a.sin() * b.sinh()), k);
                poles.extend([q, C(q.0, -q.1)]);
            }
            if !n.is_multiple_of(2) {
                let q = C(0.0, 1.0) * ascend(C(0.0, (v0 * FRAC_PI_2).sinh()), k);
                poles.push(C::re(q.0));
            }
            (zeros, poles, ripple_dc)
        }
    }
}

/// Raíces del polinomio inverso de Bessel (Durand-Kerner), escaladas a −3 dB en 1 rad/s.
fn bessel_poles(n: usize) -> Vec<C> {
    // Coeficientes de s^0..s^n: (2n−k)! / (2^(n−k) · k! · (n−k)!), de mayor a menor.
    let mut c = vec![1.0f64];
    for k in (0..n).rev() {
        let next = c[c.len() - 1] * ((2 * n - k) as f64 * (k + 1) as f64) / (2.0 * (n - k) as f64);
        c.push(next);
    }
    let eval = |z: C| c.iter().fold(C::re(0.0), |acc, &a| acc * z + C::re(a));
    let radius = c[n].powf(1.0 / n as f64);
    let mut roots: Vec<C> = (0..n).map(|i| {
        let t = 2.0 * PI * i as f64 / n as f64 + 0.4;
        C(radius * t.cos(), radius * t.sin())
    }).collect();
    for _ in 0..200 {
        for i in 0..n {
            let mut den = C::re(1.0);
            for j in 0..n {
                if i != j {
                    den = den * (roots[i] - roots[j]);
                }
            }
            roots[i] = roots[i] - eval(roots[i]) / den;
        }
    }
    let gain = |w: f64| c[n] / eval(C(0.0, w)).abs();
    let (mut lo, mut hi) = (1e-3, 1e3);
    for _ in 0..100 {
        let mid = (lo + hi) / 2.0;
        if gain(mid) > std::f64::consts::FRAC_1_SQRT_2 {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    roots.iter().map(|r| C(r.0 / lo, r.1 / lo)).collect()
}

/// Agrupa raíces en pares de coeficientes: conjugadas juntas, y las reales de extremos opuestos.
fn pairs(roots: &[C]) -> Vec<(C, Option<C>)> {
    let mut out: Vec<(C, Option<C>)> = roots.iter().filter(|r| r.1 > 1e-10).map(|&r| (r, Some(C(r.0, -r.1)))).collect();
    let mut real: Vec<f64> = roots.iter().filter(|r| r.1.abs() <= 1e-10).map(|r| r.0).collect();
    real.sort_by(f64::total_cmp);
    while real.len() > 1 {
        let (a, b) = (real.remove(0), real.pop().unwrap_or_default());
        out.push((C::re(a), Some(C::re(b))));
    }
    out.extend(real.into_iter().map(|a| (C::re(a), None)));
    out
}

/// (c1, c2) del polinomio 1 + c1·z⁻¹ + c2·z⁻².
fn poly((a, b): (C, Option<C>)) -> (f64, f64) {
    match b {
        Some(b) => (-(a + b).0, (a * b).0),
        None => (-a.0, 0.0),
    }
}

/// Secciones de segundo orden [b0, b1, b2, a1, a2] a la frecuencia de muestreo `sr`.
pub fn design(p: &SciParams, sr: f64) -> Vec<[f64; 5]> {
    let warp = |f: f32| (PI * (f as f64).clamp(10.0, sr * 0.45) / sr).tan();
    let (zeros, poles, dc) = prototype(p);
    let (w1, w2) = (warp(p.freq), warp(p.freq_hi.max(p.freq * 1.05)).max(warp(p.freq) * 1.001));
    let (w0, bw) = ((w1 * w2).sqrt(), w2 - w1);
    let excess = poles.len() - zeros.len();
    let map = |r: C| -> Vec<C> {
        match p.kind {
            SciKind::LowPass => vec![r * C::re(w1)],
            SciKind::HighPass => vec![C::re(w1) / r],
            SciKind::BandPass | SciKind::BandStop => {
                let h = if p.kind == SciKind::BandPass { r * C::re(bw / 2.0) } else { C::re(bw / 2.0) / r };
                let d = (h * h - C::re(w0 * w0)).sqrt();
                vec![h + d, h - d]
            }
        }
    };
    let mut z: Vec<C> = zeros.iter().flat_map(|&r| map(r)).collect();
    let q: Vec<C> = poles.iter().flat_map(|&r| map(r)).collect();
    // Los ceros que el prototipo tiene en el infinito.
    for _ in 0..excess {
        match p.kind {
            SciKind::LowPass => {}
            SciKind::HighPass | SciKind::BandPass => z.push(C::re(0.0)),
            SciKind::BandStop => z.extend([C(0.0, w0), C(0.0, -w0)]),
        }
    }
    let bilinear = |s: C| (C::re(1.0) + s) / (C::re(1.0) - s);
    let mut z: Vec<C> = z.into_iter().map(bilinear).collect();
    let q: Vec<C> = q.into_iter().map(bilinear).collect();
    z.resize(q.len(), C::re(-1.0));

    // Frecuencia (en el plano z) que corresponde a la continua del prototipo.
    let w_ref = match p.kind {
        SciKind::LowPass | SciKind::BandStop => 0.0,
        SciKind::HighPass => PI,
        SciKind::BandPass => 2.0 * w0.atan(),
    };
    let z1 = C(w_ref.cos(), -w_ref.sin());
    let (zp, qp) = (pairs(&z), pairs(&q));
    let mut out: Vec<[f64; 5]> = qp
        .iter()
        .zip(&zp)
        .map(|(&den, &num)| {
            let ((b1, b2), (a1, a2)) = (poly(num), poly(den));
            let at = |c1: f64, c2: f64| (C::re(1.0) + C::re(c1) * z1 + C::re(c2) * z1 * z1).abs();
            let g = at(a1, a2) / at(b1, b2).max(1e-300);
            [g, g * b1, g * b2, a1, a2]
        })
        .collect();
    if let Some(s) = out.first_mut() {
        for b in &mut s[..3] {
            *b *= dc;
        }
    }
    out
}
