//! Escena acústica dentro de la sesión `.lwx`. Esquema versionado (`version`); todo valor que llega
//! del archivo se valida y se acota (dato externo). Las sesiones sin escena abren con la de fábrica.

use serde::{Deserialize, Serialize};

use super::{DistanceCurve, Environment, Listener, Scene, Source, MAX_COORD};
use crate::core::project::Env;

/// Versión del esquema de la escena.
pub const SCENE_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
pub struct SceneDto {
    version: u32,
    enabled: bool,
    env: EnvDto,
    listener: [f32; 3],
    listener_yaw: f32,
    /// Automatización de la posición del oyente (Issue #131); las sesiones anteriores no la tienen.
    #[serde(default)]
    listener_x_env: Vec<(f64, f32)>,
    #[serde(default)]
    listener_y_env: Vec<(f64, f32)>,
    #[serde(default)]
    listener_yaw_env: Vec<(f64, f32)>,
    curve: String,
    curve_k: f32,
    min_dist: f32,
    max_dist: f32,
    delay: bool,
    air: f32,
    wet: f32,
    out_gain_db: f32,
}

#[derive(Serialize, Deserialize)]
struct EnvDto {
    name: String,
    size: [f32; 3],
    rt60: [f32; 3],
    predelay_ms: f32,
    diffusion: f32,
    width: f32,
    modulation: f32,
    openness: f32,
    late: f32,
}

#[derive(Serialize, Deserialize)]
pub struct SourceDto {
    pos: [f32; 3],
    gain_db: f32,
    spread: f32,
    send: f32,
    #[serde(default)]
    x_env: Vec<(f64, f32)>,
    #[serde(default)]
    y_env: Vec<(f64, f32)>,
}

fn num(v: f32, lo: f32, hi: f32, def: f32) -> f32 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        def
    }
}

fn coord(p: [f32; 3]) -> [f32; 3] {
    p.map(|v| num(v, -MAX_COORD, MAX_COORD, 0.0))
}

pub fn scene_to_dto(s: &Scene) -> SceneDto {
    let e = &s.env;
    SceneDto {
        version: SCENE_VERSION,
        enabled: s.enabled,
        env: EnvDto { name: e.name.clone(), size: e.size, rt60: e.rt60, predelay_ms: e.predelay_ms, diffusion: e.diffusion, width: e.width, modulation: e.modulation, openness: e.openness, late: e.late },
        listener: s.listener.pos,
        listener_yaw: s.listener.yaw_deg,
        listener_x_env: s.listener.x_env.nodes.clone(),
        listener_y_env: s.listener.y_env.nodes.clone(),
        listener_yaw_env: s.listener.yaw_env.nodes.clone(),
        curve: s.curve.id().into(),
        curve_k: s.curve_k,
        min_dist: s.min_dist,
        max_dist: s.max_dist,
        delay: s.delay,
        air: s.air,
        wet: s.wet,
        out_gain_db: s.out_gain_db,
    }
}

pub fn scene_from_dto(d: &SceneDto) -> Result<Scene, String> {
    if d.version > SCENE_VERSION {
        return Err(format!("la escena acústica usa la versión {} y este LeonWave entiende hasta la {SCENE_VERSION}", d.version));
    }
    let e = &d.env;
    let min_dist = num(d.min_dist, 0.05, 50.0, 1.0);
    Ok(Scene {
        enabled: d.enabled,
        env: Environment {
            name: e.name.chars().take(64).collect(),
            size: e.size.map(|v| num(v, 0.0, 1000.0, 0.0)),
            rt60: e.rt60.map(|v| num(v, 0.05, 30.0, 1.0)),
            predelay_ms: num(e.predelay_ms, 0.0, 500.0, 0.0),
            diffusion: num(e.diffusion, 0.0, 1.0, 0.7),
            width: num(e.width, 0.0, 1.5, 1.0),
            modulation: num(e.modulation, 0.0, 1.0, 0.3),
            openness: num(e.openness, 0.0, 1.0, 0.0),
            late: num(e.late, 0.0, 2.0, 1.0),
        },
        listener: Listener {
            pos: coord(d.listener),
            yaw_deg: num(d.listener_yaw, -180.0, 180.0, 0.0),
            x_env: Env::sanitize(&d.listener_x_env, -MAX_COORD, MAX_COORD),
            y_env: Env::sanitize(&d.listener_y_env, -MAX_COORD, MAX_COORD),
            yaw_env: Env::sanitize(&d.listener_yaw_env, -super::MAX_YAW_UNWRAPPED, super::MAX_YAW_UNWRAPPED),
        },
        curve: DistanceCurve::from_id(&d.curve).unwrap_or_default(),
        curve_k: num(d.curve_k, 0.0, 4.0, 1.0),
        min_dist,
        max_dist: num(d.max_dist, min_dist, 2000.0, 100.0),
        delay: d.delay,
        air: num(d.air, 0.0, 4.0, 1.0),
        wet: num(d.wet, 0.0, 1.0, 0.5),
        out_gain_db: num(d.out_gain_db, -48.0, 12.0, 0.0),
    })
}

pub fn source_to_dto(s: &Source) -> SourceDto {
    SourceDto { pos: s.pos, gain_db: s.gain_db, spread: s.spread, send: s.send, x_env: s.x_env.nodes.clone(), y_env: s.y_env.nodes.clone() }
}

pub fn source_from_dto(d: &SourceDto) -> Source {
    Source {
        pos: coord(d.pos),
        gain_db: num(d.gain_db, -48.0, 12.0, 0.0),
        spread: num(d.spread, 0.0, 1.0, 0.0),
        send: num(d.send, 0.0, 2.0, 1.0),
        x_env: Env::sanitize(&d.x_env, -MAX_COORD, MAX_COORD),
        y_env: Env::sanitize(&d.y_env, -MAX_COORD, MAX_COORD),
    }
}
