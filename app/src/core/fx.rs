//! Efectos reales del Bastidor (Issue #4): puerta/expansor, EQ paramétrico, compresor, de-esser,
//! limitador, rechazo de banda, ecualizador gráfico filtro científico (`scifilter`) y filtro
//! FFT (`fftfilter`).
//!
//! El bastidor es una pila (como los modificadores de Blender): empieza vacía, se le agregan efectos
//! y se procesan en orden sobre la mezcla ya hecha (después de las pistas y antes del fader master),
//! con la misma función en la reproducción y en la exportación: ambos dan el mismo resultado.
//!
//! - EQ: filtros biquad de segundo orden (fórmulas del «Audio EQ Cookbook» de R. Bristow-Johnson),
//!   7 bandas: pasa altos, estante grave, 3 de campana, estante agudo y pasa bajos.
//! - Compresor: de alimentación hacia adelante, detector de pico enlazado en estéreo, rodilla suave
//!   y suavizado del envolvente en dB con constantes de tiempo de ataque y liberación (63 %).
//! - Puerta / expansor: detector de pico sostenido (máximo de las últimas `hold` muestras, así un
//!   seno no la hace castañetear en los cruces por cero). La puerta abre sobre el umbral y cierra
//!   bajo umbral − histéresis; el expansor baja (umbral − nivel)·(ratio − 1) dB. Ambos con tope `range`.
//! - De-esser: detecta la sibilancia con un pasa altos en `freq` y la comprime. En banda dividida
//!   es un estante agudo dinámico (mitad de la reducción en `freq`, toda por encima; con 0 dB es
//!   exactamente transparente); en banda ancha baja toda la señal.
//! - Limitador: actúa en su lugar de la pila, como los demás. Mira hacia adelante (lookahead): la
//!   ganancia baja en rampa antes de que llegue el pico y el techo se cumple muestra a muestra a su
//!   salida (el fader master y la ganancia de salida van después).

use serde::{Deserialize, Serialize};

use super::denoise;
use super::fftfilter::{self, FftParams, FFT_DB_RANGE, FFT_MAX_POINTS};
use super::project::FxSlot;
use super::scifilter::{self, SciParams, SCI_ATTEN_RANGE, SCI_ORDER_RANGE, SCI_RIPPLE_RANGE};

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

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LimiterParams {
    /// Techo: pico máximo de la salida (dBFS).
    pub ceiling_db: f32,
    /// Cuánto se adelanta la reducción al pico (ms): también es la duración de la rampa de bajada.
    pub lookahead_ms: f32,
    /// Constante de tiempo de la recuperación (63 %), en ms.
    pub release_ms: f32,
}

pub const LIM_CEILING_RANGE: (f32, f32) = (-24.0, 0.0);
pub const LIM_LOOKAHEAD_RANGE: (f32, f32) = (0.5, 20.0);
pub const LIM_RELEASE_RANGE: (f32, f32) = (5.0, 2_000.0);

impl Default for LimiterParams {
    fn default() -> Self {
        LimiterParams { ceiling_db: -1.0, lookahead_ms: 5.0, release_ms: 100.0 }
    }
}

/// Puerta (abre o cierra con histéresis) o expansor hacia abajo (atenúa en proporción).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateMode {
    Gate,
    Expander,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct GateParams {
    pub mode: GateMode,
    /// Nivel (pico, dBFS) sobre el que la puerta abre.
    pub threshold_db: f32,
    /// Puerta: cierra cuando el nivel baja de `umbral − histéresis` (evita que tiemble en el borde).
    pub hysteresis_db: f32,
    /// Atenuación máxima (dB): 80 ≈ silencio.
    pub range_db: f32,
    /// Expansor: dB de atenuación por cada dB bajo el umbral, más uno (2 = 1:2).
    pub ratio: f32,
    /// Constantes de tiempo (63 %) de apertura y de cierre, en ms.
    pub attack_ms: f32,
    pub release_ms: f32,
    /// Cuánto se sostiene el pico del detector antes de dejar cerrar (ms).
    pub hold_ms: f32,
}

pub const GATE_THRESHOLD_RANGE: (f32, f32) = (-80.0, 0.0);
pub const GATE_HYSTERESIS_RANGE: (f32, f32) = (0.0, 12.0);
pub const GATE_RANGE_RANGE: (f32, f32) = (0.0, 80.0);
pub const GATE_RATIO_RANGE: (f32, f32) = (1.0, 10.0);
pub const GATE_ATTACK_RANGE: (f32, f32) = (0.05, 50.0);
pub const GATE_RELEASE_RANGE: (f32, f32) = (5.0, 2_000.0);
pub const GATE_HOLD_RANGE: (f32, f32) = (0.0, 500.0);

impl Default for GateParams {
    fn default() -> Self {
        GateParams { mode: GateMode::Gate, threshold_db: -50.0, hysteresis_db: 4.0, range_db: 40.0, ratio: 2.0, attack_ms: 1.0, release_ms: 100.0, hold_ms: 50.0 }
    }
}

impl GateParams {
    /// Atenuación objetivo (dB, ≥ 0) del expansor para un nivel `x` dB.
    pub fn expander_db(&self, x: f64) -> f64 {
        let under = self.threshold_db as f64 - x;
        if under <= 0.0 {
            0.0
        } else {
            (under * (self.ratio as f64 - 1.0).max(0.0)).min(self.range_db as f64)
        }
    }
}

/// Banda dividida (solo baja los agudos) o banda ancha (baja toda la señal).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeessMode {
    Split,
    Wide,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeesserParams {
    pub mode: DeessMode,
    /// Desde dónde se considera sibilancia (Hz): corte del detector y de la división de bandas.
    pub freq: f32,
    /// Nivel de la sibilancia (pico tras el pasa altos, dBFS) desde el que reduce.
    pub threshold_db: f32,
    pub ratio: f32,
    /// Reducción máxima (dB).
    pub range_db: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
}

pub const DEESS_FREQ_RANGE: (f32, f32) = (2_000.0, 12_000.0);
pub const DEESS_THRESHOLD_RANGE: (f32, f32) = (-60.0, 0.0);
pub const DEESS_RATIO_RANGE: (f32, f32) = (1.0, 20.0);
pub const DEESS_RANGE_RANGE: (f32, f32) = (0.0, 24.0);
pub const DEESS_ATTACK_RANGE: (f32, f32) = (0.1, 20.0);
pub const DEESS_RELEASE_RANGE: (f32, f32) = (10.0, 500.0);

impl Default for DeesserParams {
    fn default() -> Self {
        DeesserParams { mode: DeessMode::Split, freq: 6_000.0, threshold_db: -30.0, ratio: 4.0, range_db: 10.0, attack_ms: 1.0, release_ms: 60.0 }
    }
}

impl DeesserParams {
    /// Reducción objetivo (dB, ≥ 0) para un nivel de sibilancia `x` dB: compresión dura con tope.
    pub fn reduction_db(&self, x: f64) -> f64 {
        let over = x - self.threshold_db as f64;
        if over <= 0.0 {
            0.0
        } else {
            (over * (1.0 - 1.0 / (self.ratio as f64).max(1.0))).min(self.range_db as f64)
        }
    }
}

/// Una muesca del filtro de rechazo de banda.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Notch {
    pub on: bool,
    pub freq: f32,
    pub q: f32,
    /// Cuánto baja en la frecuencia central (dB, ≥ 0).
    pub depth_db: f32,
}

/// Rechazo de banda: muescas estrechas, para un zumbido y sus armónicos.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NotchParams {
    pub notches: Vec<Notch>,
}

pub const NOTCH_COUNT: usize = 8;
pub const NOTCH_Q_RANGE: (f32, f32) = (1.0, 100.0);
pub const NOTCH_DEPTH_RANGE: (f32, f32) = (0.0, 60.0);

impl Default for NotchParams {
    /// Zumbido de red de 60 Hz (Colombia): la fundamental y tres armónicos.
    fn default() -> Self {
        let mut p = NotchParams { notches: vec![Notch { on: false, freq: 60.0, q: 30.0, depth_db: 30.0 }; NOTCH_COUNT] };
        p.set_hum(60.0);
        for n in &mut p.notches[4..] {
            n.on = false;
        }
        p
    }
}

impl NotchParams {
    /// Pone las muescas en `base` y sus armónicos, todas encendidas.
    pub fn set_hum(&mut self, base: f32) {
        for (k, n) in self.notches.iter_mut().enumerate() {
            n.freq = (base * (k + 1) as f32).clamp(EQ_FREQ_RANGE.0, EQ_FREQ_RANGE.1);
            n.on = true;
        }
    }
    /// Muescas que cambian el sonido.
    pub fn active(&self) -> impl Iterator<Item = &Notch> {
        self.notches.iter().filter(|n| n.on && n.depth_db >= 1e-3)
    }
    /// Respuesta en frecuencia de todas las muescas en `freq` Hz (dB).
    pub fn response_db(&self, freq: f64, sr: f64) -> f64 {
        self.active().map(|n| Biquad::notch(n, sr).response_db(freq, sr)).sum()
    }
}

/// Ecualizador gráfico: bandas fijas de 1 (10), 1/2 (20) o 1/3 (30) de octava.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GraphicParams {
    /// Ganancia (dB) de cada banda; su cantidad (10, 20 o 30) es la resolución.
    pub gains: Vec<f32>,
}

pub const GRAPHIC_SIZES: [usize; 3] = [10, 20, 30];

impl Default for GraphicParams {
    fn default() -> Self {
        GraphicParams { gains: vec![0.0; GRAPHIC_SIZES[0]] }
    }
}

impl GraphicParams {
    /// Ancho de cada banda en octavas.
    fn octaves(&self) -> f64 {
        match self.gains.len() {
            30 => 1.0 / 3.0,
            20 => 0.5,
            _ => 1.0,
        }
    }
    /// Frecuencia central de la banda `i` (31 Hz–16 kHz con 10; 22 Hz–16 kHz con 20; 25 Hz–20 kHz con 30).
    pub fn freq(&self, i: usize) -> f64 {
        let (first, from_1k) = match self.gains.len() {
            30 => (i as f64, 16.0),
            20 => (i as f64, 11.0),
            _ => (i as f64, 5.0),
        };
        1_000.0 * 2f64.powf((first - from_1k) * self.octaves())
    }
    /// Las bandas con ganancia, como campanas del ancho que corresponde.
    pub fn active(&self) -> impl Iterator<Item = EqBand> + '_ {
        let w = 2f64.powf(self.octaves());
        let q = (w.sqrt() / (w - 1.0)) as f32;
        self.gains.iter().enumerate().filter(|(_, g)| g.abs() >= 1e-3).map(move |(i, &g)| EqBand { kind: BandKind::Peak, on: true, freq: self.freq(i) as f32, gain_db: g, q })
    }
    /// Respuesta en frecuencia de todas las bandas en `freq` Hz (dB).
    pub fn response_db(&self, freq: f64, sr: f64) -> f64 {
        self.active().map(|b| Biquad::design(&b, sr).response_db(freq, sr)).sum()
    }
}

/// Reducción de ruido adaptativa.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct AdaptiveParams {
    pub reduction_db: f32,
    pub sensitivity: f32,
}

pub const ADAPT_REDUCTION_RANGE: (f32, f32) = (0.0, 40.0);
pub const ADAPT_SENSITIVITY_RANGE: (f32, f32) = (0.5, 2.0);

impl Default for AdaptiveParams {
    fn default() -> Self {
        AdaptiveParams { reduction_db: 12.0, sensitivity: 1.0 }
    }
}

/// Reducción de reverberación.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DereverbParams {
    /// Cuánto dura la cola de la sala (s).
    pub t60_s: f32,
    pub reduction_db: f32,
}

pub const DEREVERB_T60_RANGE: (f32, f32) = (0.2, 3.0);
pub const DEREVERB_REDUCTION_RANGE: (f32, f32) = (0.0, 24.0);

impl Default for DereverbParams {
    fn default() -> Self {
        DereverbParams { t60_s: 0.6, reduction_db: 12.0 }
    }
}

/// Eco: la señal más repeticiones cada vez más débiles.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct EchoParams {
    pub time_ms: f32,
    /// Cuánto de cada repetición vuelve a sonar (0–0,9).
    pub feedback: f32,
    /// Nivel de las repeticiones frente al sonido directo (0–1).
    pub mix: f32,
}

pub const ECHO_TIME_RANGE: (f32, f32) = (20.0, 2000.0);
pub const ECHO_FEEDBACK_RANGE: (f32, f32) = (0.0, 0.9);
pub const ECHO_MIX_RANGE: (f32, f32) = (0.0, 1.0);
/// Lo máximo que se deja sonar la cola después de un clip (s).
pub const MAX_TAIL_S: f64 = 10.0;

impl Default for EchoParams {
    fn default() -> Self {
        EchoParams { time_ms: 350.0, feedback: 0.4, mix: 0.35 }
    }
}

impl EchoParams {
    /// Cuánto siguen sonando las repeticiones hasta quedar 60 dB abajo (s).
    pub fn tail_secs(&self) -> f64 {
        if self.mix <= 0.0 {
            return 0.0;
        }
        let n = if self.feedback > 0.0 { (0.001f64.ln() / (self.feedback as f64).ln()).ceil() } else { 1.0 };
        (self.time_ms as f64 / 1000.0 * n.max(1.0)).min(MAX_TAIL_S)
    }
}

pub fn echo_process(p: &EchoParams, sr: f64, l: &mut [f32], r: &mut [f32]) {
    let d = ((p.time_ms as f64 / 1000.0 * sr).round() as usize).max(1);
    for x in [l, r] {
        let mut line = vec![0.0f32; d];
        for (i, v) in x.iter_mut().enumerate() {
            let k = i % d;
            let echo = line[k];
            line[k] = *v + echo * p.feedback;
            *v += echo * p.mix;
        }
    }
}

/// Cuánto sigue sonando la pila después de que se acaba la señal (s).
pub fn tail_secs(slots: &[FxSlot]) -> f64 {
    slots.iter().filter(|s| s.enabled).map(|s| match &s.params {
        FxParams::Echo(p) => p.tail_secs(),
        FxParams::Delay(p) => p.tail_secs(),
        _ => 0.0,
    }).sum::<f64>().min(MAX_TAIL_S)
}

/// Retardo: un número exacto de repeticiones, fijado en milisegundos o a una figura del tempo.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DelayParams {
    pub time_ms: f32,
    pub repeats: u8,
    /// Nivel de cada repetición frente a la anterior (0–1).
    pub decay: f32,
    /// Nivel de la primera repetición frente al sonido directo (0–1).
    pub mix: f32,
}

pub const DELAY_REPEATS_RANGE: (f32, f32) = (1.0, 16.0);

impl Default for DelayParams {
    fn default() -> Self {
        DelayParams { time_ms: 500.0, repeats: 3, decay: 0.6, mix: 0.4 }
    }
}

impl DelayParams {
    pub fn tail_secs(&self) -> f64 {
        if self.mix <= 0.0 {
            return 0.0;
        }
        (self.time_ms as f64 / 1000.0 * self.repeats as f64).min(MAX_TAIL_S)
    }
}

pub fn delay_process(p: &DelayParams, sr: f64, l: &mut [f32], r: &mut [f32]) {
    let d = ((p.time_ms as f64 / 1000.0 * sr).round() as usize).max(1);
    for x in [l, r] {
        // De atrás hacia adelante: cada muestra lee las anteriores todavía sin tocar.
        for i in (d..x.len()).rev() {
            let (mut sum, mut g) = (0.0f32, p.mix);
            for k in 1..=(p.repeats as usize).min(i / d) {
                sum += x[i - k * d] * g;
                g *= p.decay;
            }
            x[i] += sum;
        }
    }
}

/// DeHummer: muescas del mismo ancho en la frecuencia de red y sus armónicos.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DehumParams {
    /// Fundamental (Hz): 60 en Colombia y América, 50 en Europa; ajustable si la grabación derivó.
    pub freq: f32,
    /// Cuántas muescas, contando la fundamental.
    pub harmonics: u8,
    pub depth_db: f32,
    /// Ancho de cada muesca (Hz).
    pub width_hz: f32,
}

pub const HUM_FREQ_RANGE: (f32, f32) = (40.0, 70.0);
pub const HUM_HARMONICS_RANGE: (f32, f32) = (1.0, 32.0);
pub const HUM_WIDTH_RANGE: (f32, f32) = (0.5, 12.0);

impl Default for DehumParams {
    fn default() -> Self {
        DehumParams { freq: 60.0, harmonics: 8, depth_db: 40.0, width_hz: 2.0 }
    }
}

impl DehumParams {
    pub fn notches(&self) -> impl Iterator<Item = Notch> {
        let p = *self;
        (1..=p.harmonics).map(move |k| {
            let freq = p.freq * k as f32;
            Notch { on: p.depth_db >= 1e-3, freq, q: freq / p.width_hz, depth_db: p.depth_db }
        }).filter(|n| n.on)
    }
    /// Respuesta en frecuencia (dB); diseña una vez y sirve para muchos puntos.
    pub fn response(&self, sr: f64) -> impl Fn(f64) -> f64 {
        let s: Vec<Biquad> = self.notches().map(|n| Biquad::notch(&n, sr)).collect();
        move |f| s.iter().map(|q| q.response_db(f, sr)).sum()
    }
}

/// Parámetros de un efecto del bastidor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FxParams {
    /// Puerta de ruido o expansor hacia abajo.
    Gate(GateParams),
    Eq(EqParams),
    Comp(CompParams),
    /// De-esser: comprime la sibilancia.
    Deesser(DeesserParams),
    /// Limitador con lookahead.
    Limiter(LimiterParams),
    /// Rechazo de banda (muescas).
    Notch(NotchParams),
    /// Ecualizador gráfico.
    Graphic(GraphicParams),
    /// Filtro científico (orden alto).
    Scientific(SciParams),
    /// Filtro FFT (curva dibujada).
    Fft(FftParams),
    /// Reducción de ruido adaptativa.
    Adaptive(AdaptiveParams),
    /// Quita el zumbido de la red y sus armónicos.
    Dehum(DehumParams),
    /// Atenúa la cola de la sala.
    Dereverb(DereverbParams),
    /// Repeticiones que se apagan.
    Echo(EchoParams),
    /// Repeticiones contadas, por tiempo o tempo.
    Delay(DelayParams),
}


fn clampf(v: f32, (lo, hi): (f32, f32), def: f32) -> f32 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        def
    }
}

impl FxParams {
    /// Efecto nuevo, con valores por defecto, a partir de su clave del catálogo (`core::catalog`).
    pub fn from_key(key: &str) -> Option<FxParams> {
        Some(match key {
            "gate" => FxParams::Gate(GateParams::default()),
            "eq" => FxParams::Eq(EqParams::default()),
            "comp" => FxParams::Comp(CompParams::default()),
            "deesser" => FxParams::Deesser(DeesserParams::default()),
            "limiter" => FxParams::Limiter(LimiterParams::default()),
            "notch" => FxParams::Notch(NotchParams::default()),
            "geq" => FxParams::Graphic(GraphicParams::default()),
            "sci" => FxParams::Scientific(SciParams::default()),
            "fft" => FxParams::Fft(FftParams::default()),
            "adaptive_nr" => FxParams::Adaptive(AdaptiveParams::default()),
            "dehum" => FxParams::Dehum(DehumParams::default()),
            "dereverb" => FxParams::Dereverb(DereverbParams::default()),
            "echo" => FxParams::Echo(EchoParams::default()),
            "delay" => FxParams::Delay(DelayParams::default()),
            _ => return None,
        })
    }
    /// Clave del efecto en el catálogo.
    pub fn key(&self) -> &'static str {
        match self {
            FxParams::Gate(_) => "gate",
            FxParams::Eq(_) => "eq",
            FxParams::Comp(_) => "comp",
            FxParams::Deesser(_) => "deesser",
            FxParams::Limiter(_) => "limiter",
            FxParams::Notch(_) => "notch",
            FxParams::Graphic(_) => "geq",
            FxParams::Scientific(_) => "sci",
            FxParams::Fft(_) => "fft",
            FxParams::Adaptive(_) => "adaptive_nr",
            FxParams::Dehum(_) => "dehum",
            FxParams::Dereverb(_) => "dereverb",
            FxParams::Echo(_) => "echo",
            FxParams::Delay(_) => "delay",
        }
    }
    /// Nombre del efecto en la lista.
    pub fn label(&self) -> &'static str {
        super::catalog::entry(self.key()).map_or("Efecto", |e| e.name)
    }
    /// Los mismos parámetros que un efecto recién agregado.
    pub fn defaults(&self) -> FxParams {
        FxParams::from_key(self.key()).unwrap_or_else(|| self.clone())
    }
    /// Parámetros por defecto según el nombre de un efecto (sesiones guardadas antes del Issue #4).
    /// `None` si el nombre no es de un efecto que procese audio (la reducción de ruido de entonces).
    pub fn from_name(name: &str) -> Option<FxParams> {
        let n = name.to_lowercase();
        if n.contains("puerta") || n.contains("gate") || n.contains("expans") {
            Self::from_key("gate")
        } else if n.contains("eq") {
            Self::from_key("eq")
        } else if n.contains("de-ess") || n.contains("deess") || n.contains("sibil") {
            Self::from_key("deesser")
        } else if n.contains("compres") {
            Self::from_key("comp")
        } else if n.contains("limit") {
            Self::from_key("limiter")
        } else {
            None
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
            FxParams::Gate(g) => {
                let d = GateParams::default();
                g.threshold_db = clampf(g.threshold_db, GATE_THRESHOLD_RANGE, d.threshold_db);
                g.hysteresis_db = clampf(g.hysteresis_db, GATE_HYSTERESIS_RANGE, d.hysteresis_db);
                g.range_db = clampf(g.range_db, GATE_RANGE_RANGE, d.range_db);
                g.ratio = clampf(g.ratio, GATE_RATIO_RANGE, d.ratio);
                g.attack_ms = clampf(g.attack_ms, GATE_ATTACK_RANGE, d.attack_ms);
                g.release_ms = clampf(g.release_ms, GATE_RELEASE_RANGE, d.release_ms);
                g.hold_ms = clampf(g.hold_ms, GATE_HOLD_RANGE, d.hold_ms);
            }
            FxParams::Deesser(d) => {
                let z = DeesserParams::default();
                d.freq = clampf(d.freq, DEESS_FREQ_RANGE, z.freq);
                d.threshold_db = clampf(d.threshold_db, DEESS_THRESHOLD_RANGE, z.threshold_db);
                d.ratio = clampf(d.ratio, DEESS_RATIO_RANGE, z.ratio);
                d.range_db = clampf(d.range_db, DEESS_RANGE_RANGE, z.range_db);
                d.attack_ms = clampf(d.attack_ms, DEESS_ATTACK_RANGE, z.attack_ms);
                d.release_ms = clampf(d.release_ms, DEESS_RELEASE_RANGE, z.release_ms);
            }
            FxParams::Limiter(lp) => {
                lp.ceiling_db = clampf(lp.ceiling_db, LIM_CEILING_RANGE, -1.0);
                lp.lookahead_ms = clampf(lp.lookahead_ms, LIM_LOOKAHEAD_RANGE, 5.0);
                lp.release_ms = clampf(lp.release_ms, LIM_RELEASE_RANGE, 100.0);
            }
            FxParams::Dehum(p) => {
                let d = DehumParams::default();
                p.freq = clampf(p.freq, HUM_FREQ_RANGE, d.freq);
                p.harmonics = p.harmonics.clamp(HUM_HARMONICS_RANGE.0 as u8, HUM_HARMONICS_RANGE.1 as u8);
                p.depth_db = clampf(p.depth_db, NOTCH_DEPTH_RANGE, d.depth_db);
                p.width_hz = clampf(p.width_hz, HUM_WIDTH_RANGE, d.width_hz);
            }
            FxParams::Delay(p) => {
                let d = DelayParams::default();
                p.time_ms = clampf(p.time_ms, ECHO_TIME_RANGE, d.time_ms);
                p.repeats = p.repeats.clamp(DELAY_REPEATS_RANGE.0 as u8, DELAY_REPEATS_RANGE.1 as u8);
                p.decay = clampf(p.decay, ECHO_MIX_RANGE, d.decay);
                p.mix = clampf(p.mix, ECHO_MIX_RANGE, d.mix);
            }
            FxParams::Echo(p) => {
                let d = EchoParams::default();
                p.time_ms = clampf(p.time_ms, ECHO_TIME_RANGE, d.time_ms);
                p.feedback = clampf(p.feedback, ECHO_FEEDBACK_RANGE, d.feedback);
                p.mix = clampf(p.mix, ECHO_MIX_RANGE, d.mix);
            }
            FxParams::Dereverb(p) => {
                let d = DereverbParams::default();
                p.t60_s = clampf(p.t60_s, DEREVERB_T60_RANGE, d.t60_s);
                p.reduction_db = clampf(p.reduction_db, DEREVERB_REDUCTION_RANGE, d.reduction_db);
            }
            FxParams::Adaptive(p) => {
                p.reduction_db = clampf(p.reduction_db, ADAPT_REDUCTION_RANGE, 12.0);
                p.sensitivity = clampf(p.sensitivity, ADAPT_SENSITIVITY_RANGE, 1.0);
            }
            FxParams::Fft(p) => {
                for x in &mut p.points {
                    x.freq = clampf(x.freq, EQ_FREQ_RANGE, 1_000.0);
                    x.db = clampf(x.db, FFT_DB_RANGE, 0.0);
                }
                p.points.sort_by(|a, b| a.freq.total_cmp(&b.freq));
                p.points.truncate(FFT_MAX_POINTS);
            }
            FxParams::Scientific(p) => {
                let d = SciParams::default();
                p.freq = clampf(p.freq, EQ_FREQ_RANGE, d.freq);
                p.freq_hi = clampf(p.freq_hi, EQ_FREQ_RANGE, d.freq_hi);
                if p.kind.is_band() {
                    p.freq = p.freq.min(EQ_FREQ_RANGE.1 / 1.05);
                    p.freq_hi = p.freq_hi.max(p.freq * 1.05);
                }
                p.order = p.order.clamp(SCI_ORDER_RANGE.0 as u8, SCI_ORDER_RANGE.1 as u8);
                p.ripple_db = clampf(p.ripple_db, SCI_RIPPLE_RANGE, d.ripple_db);
                p.atten_db = clampf(p.atten_db, SCI_ATTEN_RANGE, d.atten_db);
            }
            FxParams::Graphic(p) => {
                if !GRAPHIC_SIZES.contains(&p.gains.len()) {
                    p.gains = GraphicParams::default().gains;
                }
                for g in &mut p.gains {
                    *g = clampf(*g, EQ_GAIN_RANGE, 0.0);
                }
            }
            FxParams::Notch(p) => {
                let def = NotchParams::default();
                p.notches.truncate(NOTCH_COUNT);
                while p.notches.len() < NOTCH_COUNT {
                    p.notches.push(def.notches[p.notches.len()]);
                }
                for n in &mut p.notches {
                    n.freq = clampf(n.freq, EQ_FREQ_RANGE, 60.0);
                    n.q = clampf(n.q, NOTCH_Q_RANGE, 30.0);
                    n.depth_db = clampf(n.depth_db, NOTCH_DEPTH_RANGE, 30.0);
                }
            }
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
            FxParams::Gate(g) => match g.mode {
                GateMode::Gate => format!("Puerta · Umbral {:.0} dB · Rango {:.0} dB", g.threshold_db, g.range_db),
                GateMode::Expander => format!("Expansor 1:{:.1} · Umbral {:.0} dB", g.ratio, g.threshold_db),
            },
            FxParams::Deesser(d) => format!(
                "{} · {:.1} kHz · {:.0} dB · máx. {:.0}",
                if d.mode == DeessMode::Split { "Dividida" } else { "Ancha" },
                d.freq / 1000.0,
                d.threshold_db,
                d.range_db
            ),
            FxParams::Dehum(p) => format!("{:.1} Hz · {} armónicos · −{:.0} dB", p.freq, p.harmonics, p.depth_db),
            FxParams::Delay(p) => format!("{:.0} ms × {} · Nivel {:.0} %", p.time_ms, p.repeats, p.mix * 100.0),
            FxParams::Echo(p) => format!("{:.0} ms · Repite {:.0} % · Nivel {:.0} %", p.time_ms, p.feedback * 100.0, p.mix * 100.0),
            FxParams::Dereverb(p) => format!("Cola de {:.1} s · Reduce hasta {:.0} dB", p.t60_s, p.reduction_db),
            FxParams::Adaptive(p) => format!("Reduce hasta {:.0} dB · Sensibilidad {:.1}", p.reduction_db, p.sensitivity),
            FxParams::Fft(p) => {
                if p.is_neutral() {
                    format!("Curva plana ({} puntos)", p.points.len())
                } else {
                    format!("Curva de {} puntos", p.points.len())
                }
            }
            FxParams::Scientific(p) => {
                let f = if p.kind.is_band() { format!("{:.0}–{:.0} Hz", p.freq, p.freq_hi) } else { format!("{:.0} Hz", p.freq) };
                format!("{} {} · {f} · orden {}", p.kind.label(), p.design.label(), p.order)
            }
            FxParams::Graphic(p) => match p.active().count() {
                0 => format!("{} bandas · plano (sin cambios)", p.gains.len()),
                n => format!("{} bandas · {n} ajustadas", p.gains.len()),
            },
            FxParams::Notch(p) => {
                let active: Vec<String> = p.active().map(|n| format!("{:.0}", n.freq)).collect();
                if active.is_empty() {
                    "Sin muescas (sin cambios)".into()
                } else {
                    format!("Muescas: {} Hz", active.join(" · "))
                }
            }
            FxParams::Limiter(lp) => format!("Techo {:.1} dBFS · {:.1}/{:.0} ms", lp.ceiling_db, lp.lookahead_ms, lp.release_ms),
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

    /// Muesca que baja exactamente `depth_db` en su frecuencia: la mezcla de la señal (atenuada a
    /// esa profundidad) con un rechazo de banda total, resuelta en un solo biquad.
    fn notch(n: &Notch, sr: f64) -> Biquad {
        let f = (n.freq as f64).clamp(10.0, sr * 0.45);
        let g = 10f64.powf(-(n.depth_db as f64) / 20.0);
        let (sn, cs) = (std::f64::consts::TAU * f / sr).sin_cos();
        let alpha = sn / (2.0 * (n.q as f64).max(0.05));
        let a0 = 1.0 + alpha;
        Biquad { b0: (1.0 + g * alpha) / a0, b1: -2.0 * cs / a0, b2: (1.0 - g * alpha) / a0, a1: -2.0 * cs / a0, a2: (1.0 - alpha) / a0 }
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
        let mut st = BqState::default();
        for s in x.iter_mut() {
            *s = st.tick(self, *s as f64) as f32;
        }
    }
}

/// Estado de un biquad para filtrar muestra a muestra.
#[derive(Clone, Copy, Debug, Default)]
struct BqState {
    z1: f64,
    z2: f64,
}

impl BqState {
    fn tick(&mut self, q: &Biquad, i: f64) -> f64 {
        let o = q.b0 * i + self.z1;
        self.z1 = q.b1 * i - q.a1 * o + self.z2;
        self.z2 = q.b2 * i - q.a2 * o;
        o
    }
}

// ---------------------------------------------------------------------------
// Cadena
// ---------------------------------------------------------------------------

/// Muestras por punto del registro de reducción de ganancia (10 ms a 48 kHz).
pub const GR_BLOCK: usize = 480;

/// Reducción de ganancia (dB, ≥ 0) de un efecto: un valor máximo por bloque de `GR_BLOCK`
/// muestras, para el medidor que sigue al cabezal, y la máxima de todo lo procesado.
#[derive(Clone, Debug, Default)]
pub struct SlotMeter {
    /// Cadena del efecto (master, pista o clip) y su lugar en ella.
    pub target: FxTarget,
    pub slot: usize,
    /// Segundos de la sesión donde empieza lo medido (el inicio del clip; 0 en master y pistas).
    pub start: f64,
    pub gr_db: Vec<f32>,
    pub max_db: f32,
}

/// De quién es una cadena de efectos (Issue #110).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FxTarget {
    /// El bus master (y, en Edición de Onda, el archivo activo).
    #[default]
    Master,
    /// Una pista, por id: antes de su volumen y paneo.
    Track(u32),
    /// Un clip (id de pista, id de clip): sobre su audio, antes de su ganancia y fundidos.
    Clip(u32, u32),
}

impl SlotMeter {
    /// Reducción en el instante `t` (segundos) del audio procesado a `sr`.
    pub fn gr_at(&self, t: f64, sr: f64) -> f32 {
        let t = t - self.start;
        if t < 0.0 {
            return 0.0;
        }
        self.gr_db.get((t * sr) as usize / GR_BLOCK).copied().unwrap_or(0.0)
    }
}

/// Lo que midió la cadena al procesar: un medidor por cada compresor o limitador activo.
#[derive(Clone, Debug, Default)]
pub struct FxReport {
    pub meters: Vec<SlotMeter>,
}

impl FxReport {
    /// Medidor de un efecto del bus master.
    #[cfg(test)]
    pub fn meter(&self, slot: usize) -> Option<&SlotMeter> {
        self.meter_of(FxTarget::Master, slot)
    }
    pub fn meter_of(&self, target: FxTarget, slot: usize) -> Option<&SlotMeter> {
        self.meters.iter().find(|m| m.target == target && m.slot == slot)
    }
}

/// Acumula la reducción muestra a muestra en bloques de `GR_BLOCK`.
struct GrLog {
    blocks: Vec<f32>,
    bmax: f32,
    gmax: f32,
    i: usize,
}

impl GrLog {
    fn new(n: usize) -> Self {
        GrLog { blocks: Vec::with_capacity(n / GR_BLOCK + 1), bmax: 0.0, gmax: 0.0, i: 0 }
    }
    fn push(&mut self, gr_db: f32) {
        self.bmax = self.bmax.max(gr_db);
        self.i += 1;
        if self.i.is_multiple_of(GR_BLOCK) {
            self.blocks.push(self.bmax);
            self.gmax = self.gmax.max(self.bmax);
            self.bmax = 0.0;
        }
    }
    fn finish(mut self) -> (Vec<f32>, f32) {
        if !self.i.is_multiple_of(GR_BLOCK) {
            self.blocks.push(self.bmax);
            self.gmax = self.gmax.max(self.bmax);
        }
        (self.blocks, self.gmax)
    }
}

/// ¿Algún efecto activo cambia el sonido?
pub fn chain_active(slots: &[FxSlot]) -> bool {
    slots.iter().any(|s| {
        s.enabled
            && match &s.params {
                FxParams::Eq(eq) => !eq.is_neutral(),
                FxParams::Comp(_) | FxParams::Limiter(_) => true,
                FxParams::Gate(g) => g.range_db > 0.0,
                FxParams::Deesser(d) => d.range_db > 0.0,
                FxParams::Notch(p) => p.active().next().is_some(),
                FxParams::Graphic(p) => p.active().next().is_some(),
                FxParams::Scientific(_) => true,
                FxParams::Fft(p) => !p.is_neutral(),
                FxParams::Adaptive(p) => p.reduction_db > 0.0,
                FxParams::Dereverb(p) => p.reduction_db > 0.0,
                FxParams::Echo(p) => p.mix > 0.0,
                FxParams::Delay(p) => p.mix > 0.0,
                FxParams::Dehum(p) => p.depth_db > 0.0,
            }
    })
}

pub fn notch_process(p: &NotchParams, sr: f64, l: &mut [f32], r: &mut [f32]) {
    for n in p.active() {
        let bq = Biquad::notch(n, sr);
        bq.run(l);
        bq.run(r);
    }
}

fn sci_sections(p: &SciParams, sr: f64) -> impl Iterator<Item = Biquad> {
    scifilter::design(p, sr).into_iter().map(|[b0, b1, b2, a1, a2]| Biquad { b0, b1, b2, a1, a2 })
}

/// Respuesta en frecuencia del filtro científico (dB). Diseña una vez y sirve para muchos puntos:
/// la curva pide cientos por cuadro.
pub fn sci_response(p: &SciParams, sr: f64) -> impl Fn(f64) -> f64 {
    let s: Vec<Biquad> = sci_sections(p, sr).collect();
    move |f| s.iter().map(|q| q.response_db(f, sr)).sum()
}

pub fn sci_process(p: &SciParams, sr: f64, l: &mut [f32], r: &mut [f32]) {
    // En una sola pasada y en f64: redondear entre secciones ensucia los órdenes altos.
    let s: Vec<Biquad> = sci_sections(p, sr).collect();
    for x in [l, r] {
        let mut st = vec![BqState::default(); s.len()];
        for v in x.iter_mut() {
            *v = s.iter().zip(&mut st).fold(*v as f64, |acc, (q, st)| st.tick(q, acc)) as f32;
        }
    }
}

pub fn dehum_process(p: &DehumParams, sr: f64, l: &mut [f32], r: &mut [f32]) {
    for n in p.notches() {
        let bq = Biquad::notch(&n, sr);
        bq.run(l);
        bq.run(r);
    }
}

pub fn graphic_process(p: &GraphicParams, sr: f64, l: &mut [f32], r: &mut [f32]) {
    for b in p.active() {
        let bq = Biquad::design(&b, sr);
        bq.run(l);
        bq.run(r);
    }
}

pub fn eq_process(eq: &EqParams, sr: f64, l: &mut [f32], r: &mut [f32]) {
    for b in eq.bands.iter().filter(|b| b.on && (!b.kind.has_gain() || b.gain_db.abs() >= 1e-3)) {
        let bq = Biquad::design(b, sr);
        bq.run(l);
        bq.run(r);
    }
}

/// Coeficiente de un filtro de un polo con constante de tiempo `ms` (63 %).
fn time_coef(ms: f32, sr: f64) -> f64 {
    (-1.0 / ((ms as f64 / 1000.0) * sr).max(1e-9)).exp()
}

/// Compresor enlazado en estéreo. Devuelve la reducción de ganancia por bloque y la máxima.
pub fn comp_process(c: &CompParams, sr: f64, l: &mut [f32], r: &mut [f32]) -> (Vec<f32>, f32) {
    let (ca, cr) = (time_coef(c.attack_ms, sr), time_coef(c.release_ms, sr));
    let makeup = c.makeup_db as f64;
    let n = l.len().min(r.len());
    let mut env = 0.0f64;
    let mut log = GrLog::new(n);
    for i in 0..n {
        let peak = (l[i].abs().max(r[i].abs()) as f64).max(1e-12);
        let target = c.gain_reduction_db(20.0 * peak.log10());
        let k = if target > env { ca } else { cr };
        env = k * env + (1.0 - k) * target;
        let g = super::dsp::db_to_lin(makeup - env) as f32;
        l[i] *= g;
        r[i] *= g;
        log.push(env as f32);
    }
    log.finish()
}

/// Muestras que sostiene el detector de la puerta (al menos 1).
pub fn gate_hold(g: &GateParams, sr: f64) -> usize {
    ((g.hold_ms as f64 / 1000.0) * sr).round().max(1.0) as usize
}

/// Puerta de ruido / expansor hacia abajo, enlazado en estéreo. Devuelve la atenuación por bloque.
///
/// Detector: el pico más alto de las últimas `hold` + 1 muestras (máximo deslizante). Eso es a la
/// vez el «hold» (tras el último pico la puerta sigue abierta `hold` muestras) y lo que evita que un
/// seno grave la haga abrir y cerrar en cada cruce por cero. La atenuación se suaviza en dB con
/// la constante de apertura (`attack`) o de cierre (`release`). Empieza abierta.
pub fn gate_process(g: &GateParams, sr: f64, l: &mut [f32], r: &mut [f32]) -> (Vec<f32>, f32) {
    use std::collections::VecDeque;
    let n = l.len().min(r.len());
    let hold = gate_hold(g, sr);
    let (ca, cr) = (time_coef(g.attack_ms, sr), time_coef(g.release_ms, sr));
    let (t, t_close, range) = (g.threshold_db as f64, (g.threshold_db - g.hysteresis_db) as f64, g.range_db as f64);
    // Máximo deslizante: (índice, pico) con picos decrecientes desde el frente.
    let mut maxs: VecDeque<(usize, f32)> = VecDeque::with_capacity(hold + 1);
    let mut open = true;
    let mut env = 0.0f64;
    let mut log = GrLog::new(n);
    for i in 0..n {
        let pk = l[i].abs().max(r[i].abs());
        while maxs.back().is_some_and(|&(_, v)| v <= pk) {
            maxs.pop_back();
        }
        maxs.push_back((i, pk));
        // Ventana [i − hold, i]: tras el último pico, `hold` muestras más abierta.
        while maxs.front().is_some_and(|&(j, _)| j + hold < i) {
            maxs.pop_front();
        }
        let det = maxs.front().map_or(0.0, |&(_, v)| v) as f64;
        let level = 20.0 * det.max(1e-12).log10();
        let target = match g.mode {
            GateMode::Gate => {
                // Con menos de una ventana vista el detector no sabe si hay silencio: no cierra
                // (un seno que empieza en cero no debe cerrarla en sus primeras muestras).
                if open && level < t_close && i >= hold {
                    open = false;
                } else if !open && level >= t {
                    open = true;
                }
                if open { 0.0 } else { range }
            }
            GateMode::Expander => g.expander_db(level),
        };
        let k = if target < env { ca } else { cr };
        env = k * env + (1.0 - k) * target;
        let gain = super::dsp::db_to_lin(-env) as f32;
        l[i] *= gain;
        r[i] *= gain;
        log.push(env as f32);
    }
    log.finish()
}

/// De-esser enlazado en estéreo. Devuelve la reducción por bloque y la máxima.
///
/// Detector: pico de muestra de la señal tras un pasa altos de 2.º orden en `freq`. La reducción
/// sigue una curva de compresión dura con tope `range`, suavizada en dB con ataque y liberación.
/// En banda dividida la reducción se aplica con un estante agudo en `freq` cuya ganancia es
/// −reducción: por encima de `freq` baja casi toda la reducción, por debajo casi nada, y nunca baja
/// más que el tope (un estante no tiene sobreoscilación con Q de Butterworth).
pub fn deesser_process(d: &DeesserParams, sr: f64, l: &mut [f32], r: &mut [f32]) -> (Vec<f32>, f32) {
    let n = l.len().min(r.len());
    let hp = Biquad::design(&EqBand { kind: BandKind::HighPass, on: true, freq: d.freq, gain_db: 0.0, q: Q_BUTTERWORTH }, sr);
    let (mut hl, mut hr) = (BqState::default(), BqState::default());
    let (mut sl, mut sr_st) = (BqState::default(), BqState::default());
    let (ca, cr) = (time_coef(d.attack_ms, sr), time_coef(d.release_ms, sr));
    let mut shelf = EqBand { kind: BandKind::HighShelf, on: true, freq: d.freq, gain_db: 0.0, q: Q_BUTTERWORTH };
    let mut env = 0.0f64;
    let mut log = GrLog::new(n);
    for i in 0..n {
        let (xl, xr) = (l[i] as f64, r[i] as f64);
        let side = hl.tick(&hp, xl).abs().max(hr.tick(&hp, xr).abs());
        let target = d.reduction_db(20.0 * side.max(1e-12).log10());
        let k = if target > env { ca } else { cr };
        env = k * env + (1.0 - k) * target;
        if env > 1e-9 {
            match d.mode {
                DeessMode::Wide => {
                    let g = super::dsp::db_to_lin(-env);
                    l[i] = (xl * g) as f32;
                    r[i] = (xr * g) as f32;
                }
                DeessMode::Split => {
                    // Coeficientes al día con la reducción (los filtros cambian suave: `env` ya está suavizado).
                    shelf.gain_db = -env as f32;
                    let q = Biquad::design(&shelf, sr);
                    l[i] = sl.tick(&q, xl) as f32;
                    r[i] = sr_st.tick(&q, xr) as f32;
                }
            }
        } else {
            // Sin reducción el estante es la identidad: su estado vuelve a cero y la señal sale igual.
            sl = BqState::default();
            sr_st = BqState::default();
        }
        log.push(env as f32);
    }
    log.finish()
}

/// Muestras de lookahead del limitador a `sr`.
pub fn limiter_lookahead(p: &LimiterParams, sr: f64) -> usize {
    ((p.lookahead_ms as f64 / 1000.0) * sr).round().max(1.0) as usize
}

/// Limitador con lookahead, enlazado en estéreo. El techo se cumple en cada muestra.
///
/// Con `L` = muestras de lookahead y `req[n]` = ganancia que deja la muestra `n` en el techo:
/// 1. `h[k] = min(req[k..k+L])`: lo que pide el pico más alto de las próximas `L` muestras;
/// 2. `s[n] = media(h[n-L+1..=n])`: rampa lineal de `L` muestras (sin saltos, sin clics), y como
///    todas esas ventanas contienen `n`, `s[n] ≤ req[n]`;
/// 3. la recuperación sube con constante de tiempo `release_ms` y nunca por encima de `s`.
///
/// Se procesa en flujo (línea de retardo de `L` muestras): la memoria no depende del largo.
/// Fuera de línea no hay latencia: la salida se escribe en la posición de su entrada.
pub fn limiter_process(p: &LimiterParams, sr: f64, l: &mut [f32], r: &mut [f32]) -> (Vec<f32>, f32) {
    use std::collections::VecDeque;
    let n = l.len().min(r.len());
    let ceil = super::dsp::db_to_lin(p.ceiling_db as f64);
    let la = limiter_lookahead(p, sr);
    let cr = time_coef(p.release_ms, sr);
    let mut delay: VecDeque<(f32, f32)> = VecDeque::with_capacity(la + 1);
    // Mínimo deslizante: (índice, req) con req creciente desde el frente.
    let mut mins: VecDeque<(usize, f64)> = VecDeque::with_capacity(la + 1);
    // Últimos `L` valores de h (antes del inicio valen 1: sin reducción) y su suma.
    let mut hs: VecDeque<f64> = std::iter::repeat_n(1.0, la - 1).collect();
    let mut sum = (la - 1) as f64;
    let mut g = 1.0f64;
    let mut log = GrLog::new(n);
    for i in 0..n + la - 1 {
        let x = if i < n { (l[i], r[i]) } else { (0.0, 0.0) };
        let pk = x.0.abs().max(x.1.abs()) as f64;
        let req = if pk > ceil { ceil / pk } else { 1.0 };
        while mins.back().is_some_and(|&(_, v)| v >= req) {
            mins.pop_back();
        }
        mins.push_back((i, req));
        delay.push_back(x);
        if i + 1 < la {
            continue;
        }
        // Ya se conoce h[k] para k = i - L + 1 y, con él, la salida de la muestra k.
        let k = i + 1 - la;
        while mins.front().is_some_and(|&(j, _)| j < k) {
            mins.pop_front();
        }
        let h = mins.front().map_or(1.0, |&(_, v)| v);
        hs.push_back(h);
        sum += h;
        if hs.len() > la {
            sum -= hs.pop_front().unwrap_or(1.0);
        }
        let s = (sum / la as f64).min(1.0);
        g = if s < g { s } else { g + (s - g) * (1.0 - cr) };
        let (xl, xr) = delay.pop_front().unwrap_or((0.0, 0.0));
        if k < n {
            // Red de seguridad ante el redondeo: el techo es una garantía.
            let c = ceil as f32;
            l[k] = ((xl as f64 * g) as f32).clamp(-c, c);
            r[k] = ((xr as f64 * g) as f32).clamp(-c, c);
            log.push((-20.0 * g.max(1e-12).log10()) as f32);
        }
    }
    log.finish()
}

/// Procesa un efecto sobre (L, R). Devuelve su medidor de reducción si tiene uno.
pub fn process_one(params: &FxParams, sr: f64, l: &mut [f32], r: &mut [f32]) -> Option<(Vec<f32>, f32)> {
    match params {
        FxParams::Gate(gp) => Some(gate_process(gp, sr, l, r)),
        FxParams::Eq(eq) => {
            eq_process(eq, sr, l, r);
            None
        }
        FxParams::Comp(c) => Some(comp_process(c, sr, l, r)),
        FxParams::Deesser(d) => Some(deesser_process(d, sr, l, r)),
        FxParams::Limiter(lp) => Some(limiter_process(lp, sr, l, r)),
        FxParams::Notch(p) => {
            notch_process(p, sr, l, r);
            None
        }
        FxParams::Graphic(p) => {
            graphic_process(p, sr, l, r);
            None
        }
        FxParams::Scientific(p) => {
            sci_process(p, sr, l, r);
            None
        }
        FxParams::Dehum(p) => {
            dehum_process(p, sr, l, r);
            None
        }
        FxParams::Delay(p) => {
            if p.mix > 0.0 {
                delay_process(p, sr, l, r);
            }
            None
        }
        FxParams::Echo(p) => {
            if p.mix > 0.0 {
                echo_process(p, sr, l, r);
            }
            None
        }
        FxParams::Dereverb(p) => {
            if p.reduction_db > 0.0 {
                denoise::dereverb(p.t60_s as f64, p.reduction_db as f64, sr, l, r);
            }
            None
        }
        FxParams::Adaptive(p) => {
            if p.reduction_db > 0.0 {
                denoise::adaptive(p.reduction_db as f64, p.sensitivity as f64, sr, l, r);
            }
            None
        }
        FxParams::Fft(p) => {
            if !p.is_neutral() {
                fftfilter::process(p, sr, l, r);
            }
            None
        }
    }
}

/// La pila del bastidor sobre (L, R), en orden. Los efectos apagados (bypass) se saltan.
pub fn process_chain(slots: &[FxSlot], sr: f64, l: &mut [f32], r: &mut [f32]) -> FxReport {
    let mut rep = FxReport::default();
    for (i, s) in slots.iter().enumerate().filter(|(_, s)| s.enabled) {
        if let Some((gr_db, max_db)) = process_one(&s.params, sr, l, r) {
            rep.meters.push(SlotMeter { target: FxTarget::Master, slot: i, start: 0.0, gr_db, max_db });
        }
    }
    rep
}

/// Como `process_chain`, para la cadena de una pista o un clip: sus medidores quedan a su nombre,
/// empezando en `start` segundos de la sesión.
pub fn process_chain_of(target: FxTarget, start: f64, slots: &[FxSlot], sr: f64, l: &mut [f32], r: &mut [f32]) -> FxReport {
    let mut rep = process_chain(slots, sr, l, r);
    for m in &mut rep.meters {
        m.target = target;
        m.start = start;
    }
    rep
}

/// Bus master completo: la pila del bastidor y después la ganancia (fader × salida). Es lo único
/// que usan la reproducción y la exportación, así suenan igual.
pub fn render_master(slots: &[FxSlot], sr: f64, l: &mut [f32], r: &mut [f32], gain: f32) -> FxReport {
    let rep = process_chain(slots, sr, l, r);
    if gain != 1.0 {
        l.iter_mut().chain(r.iter_mut()).for_each(|v| *v *= gain);
    }
    rep
}
