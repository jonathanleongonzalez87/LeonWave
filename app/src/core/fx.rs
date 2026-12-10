//! Efectos reales del Bastidor (Issue #4): EQ paramétrico y compresor.
//!
//! La cadena se procesa sobre la mezcla ya hecha (después de las pistas y antes del fader master),
//! con la misma función en la reproducción y en la exportación: ambos dan el mismo resultado.
//!
//! - EQ: filtros biquad de segundo orden (fórmulas del «Audio EQ Cookbook» de R. Bristow-Johnson),
//!   7 bandas: pasa altos, estante grave, 3 de campana, estante agudo y pasa bajos.
//! - Compresor: de alimentación hacia adelante, detector de pico enlazado en estéreo, rodilla suave
//!   y suavizado del envolvente en dB con constantes de tiempo de ataque y liberación (63 %).

use serde::{Deserialize, Serialize};

use super::project::FxSlot;

/// Tipo de banda del EQ.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BandKind {
    HighPass,
    LowShelf,
    Peak,
    HighShelf,
    LowPass,
}

impl BandKind {
    pub fn label(self) -> &'static str {
        match self {
            BandKind::HighPass => "Pasa altos",
            BandKind::LowShelf => "Estante grave",
            BandKind::Peak => "Campana",
            BandKind::HighShelf => "Estante agudo",
            BandKind::LowPass => "Pasa bajos",
        }
    }
    /// ¿La banda usa ganancia? (los pasa altos/bajos no).
    pub fn has_gain(self) -> bool {
        !matches!(self, BandKind::HighPass | BandKind::LowPass)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct EqBand {
    pub kind: BandKind,
    pub on: bool,
    /// Frecuencia central o de corte (Hz).
    pub freq: f32,
    /// Ganancia (dB); no aplica a pasa altos/bajos.
    pub gain_db: f32,
    pub q: f32,
}

pub const EQ_FREQ_RANGE: (f32, f32) = (20.0, 20_000.0);
pub const EQ_GAIN_RANGE: (f32, f32) = (-18.0, 18.0);
pub const EQ_Q_RANGE: (f32, f32) = (0.1, 18.0);
/// Q de Butterworth (pasa altos/bajos sin resonancia).
pub const Q_BUTTERWORTH: f32 = std::f32::consts::FRAC_1_SQRT_2;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EqParams {
    pub bands: Vec<EqBand>,
}

impl Default for EqParams {
    fn default() -> Self {
        let b = |kind, on, freq, gain_db, q| EqBand { kind, on, freq, gain_db, q };
        EqParams {
            bands: vec![
                b(BandKind::HighPass, false, 80.0, 0.0, Q_BUTTERWORTH),
                b(BandKind::LowShelf, true, 120.0, 0.0, Q_BUTTERWORTH),
                b(BandKind::Peak, true, 400.0, 0.0, 1.0),
                b(BandKind::Peak, true, 1_200.0, 0.0, 1.0),
                b(BandKind::Peak, true, 3_200.0, 0.0, 1.0),
                b(BandKind::HighShelf, true, 8_000.0, 0.0, Q_BUTTERWORTH),
                b(BandKind::LowPass, false, 18_000.0, 0.0, Q_BUTTERWORTH),
            ],
        }
    }
}

impl EqParams {
    /// Preajuste de la sesión de demostración: realce vocal +2.5 dB en 3.2 kHz.
    pub fn vocal_lift() -> Self {
        let mut p = Self::default();
        p.bands[4].gain_db = 2.5;
        p
    }
    /// ¿Cambia el sonido? (alguna banda encendida que filtre o tenga ganancia).
    pub fn is_neutral(&self) -> bool {
        self.bands.iter().all(|b| !b.on || (b.kind.has_gain() && b.gain_db.abs() < 1e-3))
    }
    /// Respuesta en frecuencia de toda la cadena en `freq` Hz (dB).
    pub fn response_db(&self, freq: f64, sr: f64) -> f64 {
        self.bands.iter().filter(|b| b.on).map(|b| Biquad::design(b, sr).response_db(freq, sr)).sum()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CompParams {
    pub threshold_db: f32,
    pub ratio: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    /// Ancho de la rodilla suave (dB); 0 = rodilla dura.
    pub knee_db: f32,
    /// Ganancia de compensación (dB).
    pub makeup_db: f32,
}

pub const COMP_THRESHOLD_RANGE: (f32, f32) = (-60.0, 0.0);
pub const COMP_RATIO_RANGE: (f32, f32) = (1.0, 20.0);
pub const COMP_ATTACK_RANGE: (f32, f32) = (0.1, 200.0);
pub const COMP_RELEASE_RANGE: (f32, f32) = (10.0, 2_000.0);
pub const COMP_KNEE_RANGE: (f32, f32) = (0.0, 24.0);
pub const COMP_MAKEUP_RANGE: (f32, f32) = (-12.0, 24.0);

impl Default for CompParams {
    fn default() -> Self {
        // Valores de la sesión de demostración: ratio 4:1, umbral -16 dB.
        CompParams { threshold_db: -16.0, ratio: 4.0, attack_ms: 10.0, release_ms: 120.0, knee_db: 6.0, makeup_db: 0.0 }
    }
}

impl CompParams {
    /// Curva estática: reducción de ganancia (dB, ≥ 0) para un nivel de entrada `x` dB.
    pub fn gain_reduction_db(&self, x: f64) -> f64 {
        let t = self.threshold_db as f64;
        let r = (self.ratio as f64).max(1.0);
        let w = (self.knee_db as f64).max(0.0);
        let over = x - t;
        let y = if 2.0 * over < -w {
            x
        } else if w > 0.0 && 2.0 * over.abs() <= w {
            x + (1.0 / r - 1.0) * (over + w / 2.0).powi(2) / (2.0 * w)
        } else {
            t + over / r
        };
        (x - y).max(0.0)
    }
}

/// Parámetros de un efecto del bastidor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FxParams {
    Eq(EqParams),
    Comp(CompParams),
    /// Reducción de ruido: todavía sin procesamiento (siguiente paso del Issue #4).
    Denoise,
}

fn clampf(v: f32, (lo, hi): (f32, f32), def: f32) -> f32 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        def
    }
}

impl FxParams {
    /// Parámetros por defecto según el nombre de un efecto (sesiones guardadas antes del Issue #4).
    pub fn from_name(name: &str) -> FxParams {
        let n = name.to_lowercase();
        if n.contains("eq") {
            FxParams::Eq(EqParams::default())
        } else if n.contains("compres") {
            FxParams::Comp(CompParams::default())
        } else {
            FxParams::Denoise
        }
    }
    /// Datos de afuera (sesión, consola): todo dentro de rango y el EQ con sus 7 bandas.
    pub fn sanitize(&mut self) {
        match self {
            FxParams::Eq(eq) => {
                let def = EqParams::default();
                eq.bands.truncate(def.bands.len());
                while eq.bands.len() < def.bands.len() {
                    eq.bands.push(def.bands[eq.bands.len()]);
                }
                for b in &mut eq.bands {
                    b.freq = clampf(b.freq, EQ_FREQ_RANGE, 1_000.0);
                    b.gain_db = clampf(b.gain_db, EQ_GAIN_RANGE, 0.0);
                    b.q = clampf(b.q, EQ_Q_RANGE, 1.0);
                }
            }
            FxParams::Comp(c) => {
                c.threshold_db = clampf(c.threshold_db, COMP_THRESHOLD_RANGE, -16.0);
                c.ratio = clampf(c.ratio, COMP_RATIO_RANGE, 4.0);
                c.attack_ms = clampf(c.attack_ms, COMP_ATTACK_RANGE, 10.0);
                c.release_ms = clampf(c.release_ms, COMP_RELEASE_RANGE, 120.0);
                c.knee_db = clampf(c.knee_db, COMP_KNEE_RANGE, 6.0);
                c.makeup_db = clampf(c.makeup_db, COMP_MAKEUP_RANGE, 0.0);
            }
            FxParams::Denoise => {}
        }
    }
    /// Resumen de una línea para el bastidor.
    pub fn summary(&self) -> String {
        match self {
            FxParams::Eq(eq) => {
                let active: Vec<String> = eq
                    .bands
                    .iter()
                    .filter(|b| b.on && (!b.kind.has_gain() || b.gain_db.abs() >= 0.05))
                    .map(|b| {
                        let f = if b.freq >= 1000.0 { format!("{:.1} kHz", b.freq / 1000.0) } else { format!("{:.0} Hz", b.freq) };
                        match b.kind {
                            BandKind::HighPass => format!("HP {f}"),
                            BandKind::LowPass => format!("LP {f}"),
                            _ => format!("{:+.1} dB @ {f}", b.gain_db),
                        }
                    })
                    .collect();
                if active.is_empty() {
                    "Plano (sin cambios)".into()
                } else {
                    active.join(" · ")
                }
            }
            FxParams::Comp(c) => format!("{:.1}:1 · Umbral {:.0} dB · {:.0}/{:.0} ms", c.ratio, c.threshold_db, c.attack_ms, c.release_ms),
            FxParams::Denoise => "Pendiente: aún no procesa el audio".into(),
        }
    }
}

// ---------------------------------------------------------------------------
// Biquad
// ---------------------------------------------------------------------------

/// Coeficientes normalizados (a0 = 1).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

impl Biquad {
    pub fn design(band: &EqBand, sr: f64) -> Biquad {
        // Por encima de ~0.45·fs el filtro se vuelve inestable o sin sentido.
        let f = (band.freq as f64).clamp(10.0, sr * 0.45);
        let q = (band.q as f64).max(0.05);
        let a = 10f64.powf(band.gain_db as f64 / 40.0);
        let w0 = std::f64::consts::TAU * f / sr;
        let (sn, cs) = w0.sin_cos();
        let alpha = sn / (2.0 * q);
        let sa = 2.0 * a.sqrt() * alpha;
        let (b0, b1, b2, a0, a1, a2) = match band.kind {
            BandKind::Peak => (1.0 + alpha * a, -2.0 * cs, 1.0 - alpha * a, 1.0 + alpha / a, -2.0 * cs, 1.0 - alpha / a),
            BandKind::LowShelf => (
                a * ((a + 1.0) - (a - 1.0) * cs + sa),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cs),
                a * ((a + 1.0) - (a - 1.0) * cs - sa),
                (a + 1.0) + (a - 1.0) * cs + sa,
                -2.0 * ((a - 1.0) + (a + 1.0) * cs),
                (a + 1.0) + (a - 1.0) * cs - sa,
            ),
            BandKind::HighShelf => (
                a * ((a + 1.0) + (a - 1.0) * cs + sa),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cs),
                a * ((a + 1.0) + (a - 1.0) * cs - sa),
                (a + 1.0) - (a - 1.0) * cs + sa,
                2.0 * ((a - 1.0) - (a + 1.0) * cs),
                (a + 1.0) - (a - 1.0) * cs - sa,
            ),
            BandKind::LowPass => ((1.0 - cs) / 2.0, 1.0 - cs, (1.0 - cs) / 2.0, 1.0 + alpha, -2.0 * cs, 1.0 - alpha),
            BandKind::HighPass => ((1.0 + cs) / 2.0, -(1.0 + cs), (1.0 + cs) / 2.0, 1.0 + alpha, -2.0 * cs, 1.0 - alpha),
        };
        Biquad { b0: b0 / a0, b1: b1 / a0, b2: b2 / a0, a1: a1 / a0, a2: a2 / a0 }
    }

    /// Magnitud de la respuesta en `freq` Hz, en dB.
    pub fn response_db(&self, freq: f64, sr: f64) -> f64 {
        let w = std::f64::consts::TAU * freq / sr;
        let (s1, c1) = w.sin_cos();
        let (s2, c2) = (2.0 * w).sin_cos();
        // H(e^jw) = (b0 + b1 e^-jw + b2 e^-2jw) / (1 + a1 e^-jw + a2 e^-2jw)
        let nr = self.b0 + self.b1 * c1 + self.b2 * c2;
        let ni = -self.b1 * s1 - self.b2 * s2;
        let dr = 1.0 + self.a1 * c1 + self.a2 * c2;
        let di = -self.a1 * s1 - self.a2 * s2;
        let mag2 = (nr * nr + ni * ni) / (dr * dr + di * di).max(1e-300);
        10.0 * mag2.max(1e-300).log10()
    }

    /// Filtra en sitio (forma directa II transpuesta; estado en f64).
    fn run(&self, x: &mut [f32]) {
        let (mut z1, mut z2) = (0.0f64, 0.0f64);
        for s in x.iter_mut() {
            let i = *s as f64;
            let o = self.b0 * i + z1;
            z1 = self.b1 * i - self.a1 * o + z2;
            z2 = self.b2 * i - self.a2 * o;
            *s = o as f32;
        }
    }
}

// ---------------------------------------------------------------------------
// Cadena
// ---------------------------------------------------------------------------

/// Muestras por punto del registro de reducción de ganancia (10 ms a 48 kHz).
pub const GR_BLOCK: usize = 480;

/// Lo que mide la cadena al procesar: reducción de ganancia del compresor (dB, ≥ 0), un valor
/// máximo por bloque de `GR_BLOCK` muestras, para el medidor que sigue al cabezal.
#[derive(Clone, Debug, Default)]
pub struct FxReport {
    pub gr_db: Vec<f32>,
    pub gr_max_db: f32,
}

impl FxReport {
    /// Reducción de ganancia en el instante `t` (segundos) de la mezcla procesada a `sr`.
    pub fn gr_at(&self, t: f64, sr: f64) -> f32 {
        if t < 0.0 {
            return 0.0;
        }
        self.gr_db.get((t * sr) as usize / GR_BLOCK).copied().unwrap_or(0.0)
    }
}

/// ¿Algún efecto activo cambia el sonido?
pub fn chain_active(slots: &[FxSlot]) -> bool {
    slots.iter().any(|s| {
        s.enabled
            && match &s.params {
                FxParams::Eq(eq) => !eq.is_neutral(),
                FxParams::Comp(_) => true,
                FxParams::Denoise => false,
            }
    })
}

pub fn eq_process(eq: &EqParams, sr: f64, l: &mut [f32], r: &mut [f32]) {
    for b in eq.bands.iter().filter(|b| b.on && (!b.kind.has_gain() || b.gain_db.abs() >= 1e-3)) {
        let bq = Biquad::design(b, sr);
        bq.run(l);
        bq.run(r);
    }
}

/// Compresor enlazado en estéreo. Devuelve la reducción de ganancia por bloque y la máxima.
pub fn comp_process(c: &CompParams, sr: f64, l: &mut [f32], r: &mut [f32]) -> (Vec<f32>, f32) {
    let coef = |ms: f32| (-1.0 / ((ms as f64 / 1000.0) * sr).max(1e-9)).exp();
    let (ca, cr) = (coef(c.attack_ms), coef(c.release_ms));
    let makeup = c.makeup_db as f64;
    let n = l.len().min(r.len());
    let mut env = 0.0f64;
    let mut blocks = Vec::with_capacity(n / GR_BLOCK + 1);
    let (mut bmax, mut gmax) = (0.0f32, 0.0f32);
    for i in 0..n {
        let peak = (l[i].abs().max(r[i].abs()) as f64).max(1e-12);
        let target = c.gain_reduction_db(20.0 * peak.log10());
        let k = if target > env { ca } else { cr };
        env = k * env + (1.0 - k) * target;
        let g = super::dsp::db_to_lin(makeup - env) as f32;
        l[i] *= g;
        r[i] *= g;
        bmax = bmax.max(env as f32);
        if (i + 1).is_multiple_of(GR_BLOCK) {
            blocks.push(bmax);
            gmax = gmax.max(bmax);
            bmax = 0.0;
        }
    }
    if !n.is_multiple_of(GR_BLOCK) {
        blocks.push(bmax);
        gmax = gmax.max(bmax);
    }
    (blocks, gmax)
}

/// Procesa la cadena del bastidor sobre (L, R) en orden. Los efectos apagados se saltan.
pub fn process_chain(slots: &[FxSlot], sr: f64, l: &mut [f32], r: &mut [f32]) -> FxReport {
    let mut rep = FxReport::default();
    for s in slots.iter().filter(|s| s.enabled) {
        match &s.params {
            FxParams::Eq(eq) => eq_process(eq, sr, l, r),
            FxParams::Comp(c) => {
                let (gr, max) = comp_process(c, sr, l, r);
                // Con dos compresores en cadena se muestra el que más reduce.
                if max >= rep.gr_max_db {
                    rep.gr_db = gr;
                    rep.gr_max_db = max;
                }
            }
            FxParams::Denoise => {}
        }
    }
    rep
}
