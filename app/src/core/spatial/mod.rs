//! Odeón — espacialización acústica (Issue #125, fase 1). Diseño: `docs/espacializacion.md`.
//!
//! Separación: este módulo es el MODELO (escena, oyente, fuentes, entornos) y la geometría que se
//! deriva de él; `dsp` es el procesamiento y `render` lo conecta a `dsp::mixdown_fx`. La interfaz
//! (`editors/spatial.rs`) solo lee el modelo y pide operadores `core.odeon.*`.

pub mod dsp;
pub mod env;
pub mod persist;
pub mod render;

pub use env::{Environment, ENV_PRESETS};

use super::project::Env;

/// Velocidad del sonido de referencia (aire a 20 °C).
pub const SPEED_OF_SOUND: f32 = 343.0;
/// Límites de la escena: posiciones dentro de ±`MAX_COORD` m.
pub const MAX_COORD: f32 = 500.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DistanceCurve {
    /// Ley del inverso de la distancia: −6 dB cada vez que se duplica.
    #[default]
    Physical,
    /// −3 dB por duplicar: lo lejano se sigue entendiendo (diálogo de cine).
    Cinematic,
    /// (mín / d)^k con k editable.
    Custom,
}

impl DistanceCurve {
    pub const ALL: [DistanceCurve; 3] = [DistanceCurve::Physical, DistanceCurve::Cinematic, DistanceCurve::Custom];
    pub fn label(self) -> &'static str {
        match self {
            DistanceCurve::Physical => "Física",
            DistanceCurve::Cinematic => "Cine",
            DistanceCurve::Custom => "Personalizada",
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            DistanceCurve::Physical => "physical",
            DistanceCurve::Cinematic => "cinematic",
            DistanceCurve::Custom => "custom",
        }
    }
    pub fn from_id(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.id() == s)
    }
}

/// Oyente: posición en metros (x a la derecha, y hacia adelante, z arriba) y hacia dónde mira.
#[derive(Clone, Debug, PartialEq)]
pub struct Listener {
    pub pos: [f32; 3],
    /// Grados; 0 = mira hacia +y; positivo = gira a la derecha.
    pub yaw_deg: f32,
    /// Automatización de la posición (segundos de sesión → metros), como en las fuentes (Issue #131).
    /// Vacías = posición fija; z no se anima.
    pub x_env: Env,
    pub y_env: Env,
    /// Automatización de la orientación (grados). Los nodos se guardan «desenrollados» (pueden
    /// pasar de ±180): así de 170° a −170° gira 20° y no 340°. Ver `yaw_node`.
    pub yaw_env: Env,
}

impl Default for Listener {
    fn default() -> Self {
        Listener { pos: [0.0, 0.0, 1.6], yaw_deg: 0.0, x_env: Env::default(), y_env: Env::default(), yaw_env: Env::default() }
    }
}

/// Instantes de los keyframes de un objeto: los nodos de todas sus envolventes, juntando los que caen a menos de 0,03 s.
pub fn key_times(envs: &[&Env]) -> Vec<f64> {
    let mut v: Vec<f64> = envs.iter().flat_map(|e| e.nodes.iter().map(|n| n.0)).collect();
    v.sort_by(|a, b| a.total_cmp(b));
    v.dedup_by(|a, b| (*a - *b).abs() < KEY_TOL);
    v
}

/// Tolerancia (s) para decir que dos nodos son el mismo keyframe.
pub const KEY_TOL: f64 = 0.03;

/// Ángulo equivalente en (−180, 180].
pub fn wrap180(deg: f32) -> f32 {
    let w = (deg + 180.0).rem_euclid(360.0) - 180.0;
    if w <= -180.0 {
        180.0
    } else {
        w
    }
}

/// Límite de los nodos de orientación desenrollados (±100 vueltas).
pub const MAX_YAW_UNWRAPPED: f32 = 36_000.0;

impl Listener {
    /// Posición en el instante `t` de la sesión (con automatización, la de la envolvente).
    pub fn pos_at(&self, t: f64) -> [f32; 3] {
        [self.x_env.value_at(t).unwrap_or(self.pos[0]), self.y_env.value_at(t).unwrap_or(self.pos[1]), self.pos[2]]
    }
    /// Orientación en el instante `t`, en (−180, 180].
    pub fn yaw_at(&self, t: f64) -> f32 {
        self.yaw_env.value_at(t).map(wrap180).unwrap_or(self.yaw_deg)
    }
    /// Valor a guardar como nodo para que en `t` mire a `yaw`: el equivalente (± vueltas) más
    /// cercano a lo que la envolvente ya vale ahí, así el giro va por el camino corto.
    pub fn yaw_node(&self, t: f64, yaw: f32) -> f32 {
        match self.yaw_env.value_at(t) {
            Some(cur) => (cur + wrap180(yaw - cur)).clamp(-MAX_YAW_UNWRAPPED, MAX_YAW_UNWRAPPED),
            None => wrap180(yaw),
        }
    }
    pub fn automated(&self) -> bool {
        !self.x_env.is_empty() || !self.y_env.is_empty() || !self.yaw_env.is_empty()
    }
    /// Instantes de sus keyframes (posición y orientación).
    pub fn key_times(&self) -> Vec<f64> {
        key_times(&[&self.x_env, &self.y_env, &self.yaw_env])
    }
    /// El oyente en el instante `t`, sin automatización (para `relation` y para dibujar).
    pub fn at(&self, t: f64) -> Listener {
        Listener { pos: self.pos_at(t), yaw_deg: self.yaw_at(t), x_env: Env::default(), y_env: Env::default(), yaw_env: Env::default() }
    }
}

/// Una pista convertida en fuente sonora. La posición es la única verdad: distancia y azimut se
/// derivan de ella y del oyente (nunca se guardan).
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub pos: [f32; 3],
    pub gain_db: f32,
    /// Dispersión 0..1: 0 = punto (paneo por azimut puro), 1 = conserva el estéreo original.
    pub spread: f32,
    /// Envío a la reverberación de la escena, 0..1 (1 = lo que pide el entorno).
    pub send: f32,
    /// Automatización de la posición (tiempos de la sesión). Con nodos, mandan sobre `pos`.
    pub x_env: Env,
    pub y_env: Env,
}

impl Default for Source {
    fn default() -> Self {
        Source { pos: [0.0, 2.0, 1.6], gain_db: 0.0, spread: 0.0, send: 1.0, x_env: Env::default(), y_env: Env::default() }
    }
}

impl Source {
    /// Posición en el instante `t` de la sesión (con su automatización).
    pub fn pos_at(&self, t: f64) -> [f32; 3] {
        [self.x_env.value_at(t).unwrap_or(self.pos[0]), self.y_env.value_at(t).unwrap_or(self.pos[1]), self.pos[2]]
    }
    pub fn automated(&self) -> bool {
        !self.x_env.is_empty() || !self.y_env.is_empty()
    }
    /// Instantes de sus keyframes de posición.
    pub fn key_times(&self) -> Vec<f64> {
        key_times(&[&self.x_env, &self.y_env])
    }
}

/// Escena acústica de la sesión: un entorno compartido por todas las fuentes y un oyente.
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    /// Bypass global: apagada, las pistas suenan como si no fueran fuentes.
    pub enabled: bool,
    pub env: Environment,
    pub listener: Listener,
    pub curve: DistanceCurve,
    /// Exponente de la curva personalizada.
    pub curve_k: f32,
    /// Por debajo de esta distancia no sube más la ganancia (nunca infinita).
    pub min_dist: f32,
    /// Más allá de esta distancia la ganancia ya no baja.
    pub max_dist: f32,
    /// Retardo de propagación (343 m/s) encendido.
    pub delay: bool,
    /// Exageración narrativa de la pérdida de agudos por distancia (0 = nada, 1 = natural, 3 = mucho).
    pub air: f32,
    /// Mezcla directo/reverberado: 0 = solo directo, 0.5 = ambos al 100 %, 1 = solo reverberación.
    pub wet: f32,
    pub out_gain_db: f32,
}

impl Default for Scene {
    fn default() -> Self {
        Scene {
            enabled: true,
            env: ENV_PRESETS[2].build(),
            listener: Listener::default(),
            curve: DistanceCurve::Physical,
            curve_k: 1.0,
            min_dist: 1.0,
            max_dist: 100.0,
            delay: true,
            air: 1.0,
            wet: 0.5,
            out_gain_db: 0.0,
        }
    }
}

/// Relación fuente–oyente, derivada de las posiciones.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Relation {
    /// Distancia en metros.
    pub dist: f32,
    /// Azimut en grados: 0 = al frente, 90 = a la derecha, −90 = a la izquierda, ±180 = detrás.
    pub azimuth: f32,
    /// Elevación en grados.
    pub elevation: f32,
}

pub fn relation(src: [f32; 3], lis: &Listener) -> Relation {
    let (dx, dy, dz) = (src[0] - lis.pos[0], src[1] - lis.pos[1], src[2] - lis.pos[2]);
    // Al marco del oyente: girar −yaw.
    let a = -lis.yaw_deg.to_radians();
    let (s, c) = a.sin_cos();
    let rx = dx * c + dy * s;
    let ry = -dx * s + dy * c;
    let horiz = (rx * rx + ry * ry).sqrt();
    let dist = (horiz * horiz + dz * dz).sqrt();
    let azimuth = if horiz < 1e-6 { 0.0 } else { rx.atan2(ry).to_degrees() };
    let elevation = if dist < 1e-6 { 0.0 } else { dz.atan2(horiz).to_degrees() };
    Relation { dist, azimuth, elevation }
}

impl Scene {
    /// Ganancia lineal por distancia según la curva (≤ 1, nunca infinita).
    pub fn distance_gain(&self, d: f32) -> f32 {
        let lo = self.min_dist.max(0.05);
        let d = d.clamp(lo, self.max_dist.max(lo));
        let k = match self.curve {
            DistanceCurve::Physical => 1.0,
            DistanceCurve::Cinematic => 0.5,
            DistanceCurve::Custom => self.curve_k.clamp(0.0, 4.0),
        };
        (lo / d).powf(k).min(1.0)
    }

    /// Frecuencia de corte del filtro de aire a la distancia `d` (Hz). Aproximación perceptual:
    /// ~20 kHz cerca, ~10 kHz a 20 m con `air` = 1. Siempre por debajo de Nyquist.
    pub fn air_cutoff(&self, d: f32, sr: f32) -> f32 {
        let fc = 20_000.0 * (-self.air.clamp(0.0, 4.0) * d.max(0.0) / 30.0).exp();
        fc.clamp(200.0, sr * 0.45)
    }
}

/// Una pista suena espacializada si la escena está encendida y la pista es fuente.
pub fn is_source(p: &super::project::Project, t: &super::project::Track) -> bool {
    p.spatial.enabled && t.spatial.is_some()
}
