//! Motor espacial: lo llama `dsp::mixdown_fx`. Cada fuente se procesa sobre el bus de su pista (ya
//! con su cadena de efectos); los envíos de todas las fuentes van a UN bus de reverberación de la
//! escena, que se procesa una sola vez al final (sin instancias redundantes).
//!
//! Por fuente: retardo de propagación → atenuación por distancia → filtro de aire → paneo por
//! azimut (reemplaza al paneo de la pista) → fader de la pista. El envío sale después del retardo
//! (el reverberado también llega tarde) y antes de la atenuación (campo difuso: la cola casi no
//! depende de la distancia); así la relación directo/reverberado sale del modelo.

use super::dsp::{azimuth_gains, one_pole_coef, read_frac, Fdn};
use super::{relation, Scene, Source, SPEED_OF_SOUND};
use crate::core::dsp::{db_to_lin, fader_gain};
use crate::core::project::Track;

/// Muestras entre cálculos de la geometría; en medio, rampas lineales (sin clics).
const BLOCK: usize = 32;

/// Bus de envíos a la reverberación de la escena.
pub struct SceneBus {
    pub l: Vec<f32>,
    pub r: Vec<f32>,
    pub used: bool,
}

impl SceneBus {
    pub fn new(n: usize) -> Self {
        SceneBus { l: vec![0.0; n], r: vec![0.0; n], used: false }
    }
}

/// Mezcla directo / reverberado: 0 = solo directo, 0.5 = ambos completos, 1 = solo reverberado.
pub fn dry_wet(wet: f32) -> (f32, f32) {
    let w = wet.clamp(0.0, 1.0);
    ((2.0 * (1.0 - w)).min(1.0), (2.0 * w).min(1.0))
}

#[derive(Clone, Copy)]
struct Params {
    delay: f64,
    gain: f32,
    lpf: f32,
    gl: f32,
    gr: f32,
    fader: f32,
}

/// Coeficiente del filtro de aire, normalizado para que a 20 kHz (cerca, o con `air` = 0) sea
/// transparente: el directo a la distancia mínima es la señal original.
fn air_coef(scene: &Scene, d: f32, sr: f32) -> f32 {
    let full = one_pole_coef(20_000.0f32.min(sr * 0.45), sr);
    (one_pole_coef(scene.air_cutoff(d, sr), sr) / full).min(1.0)
}

fn params_at(scene: &Scene, src: &Source, t: &Track, time: f64, sr: f64) -> Params {
    let rel = relation(src.pos_at(time), &scene.listener.at(time));
    let (gl, gr) = azimuth_gains(rel.azimuth);
    Params {
        delay: if scene.delay { (rel.dist / SPEED_OF_SOUND) as f64 * sr } else { 0.0 },
        gain: scene.distance_gain(rel.dist),
        lpf: air_coef(scene, rel.dist, sr as f32),
        gl,
        gr,
        fader: fader_gain(t.vol_at(time)) * if t.phase { -1.0 } else { 1.0 },
    }
}

/// Procesa una fuente: suma su sonido directo a `out` y su envío a `bus`. La muestra 0 de los
/// buffers es el instante `t0` de la sesión (0 en la mezcla completa; otro en una ventana).
#[allow(clippy::too_many_arguments)]
pub fn render_source(scene: &Scene, src: &Source, t: &Track, inl: &[f32], inr: &[f32], sr: f64, t0: f64, out_l: &mut [f32], out_r: &mut [f32], bus: &mut SceneBus) {
    let n = out_l.len().min(out_r.len());
    let (dry, _) = dry_wet(scene.wet);
    let out_g = db_to_lin(scene.out_gain_db as f64) as f32;
    let sg = db_to_lin(src.gain_db as f64) as f32;
    let spread = src.spread.clamp(0.0, 1.0);
    let send = src.send.clamp(0.0, 2.0) * sg;
    let mono = (1.0 - spread) * std::f32::consts::SQRT_2;
    let (mut zl, mut zr) = (0.0f32, 0.0f32);
    // Si nada se mueve, la geometría es constante: se calcula una vez.
    let fixed = !src.automated() && !scene.listener.automated() && t.vol_env.is_empty();
    let mut a = params_at(scene, src, t, t0, sr);
    let mut b = a;
    bus.used = true;
    let mut o0 = 0;
    while o0 < n {
        let len = BLOCK.min(n - o0);
        if !fixed {
            // El final de un bloque es el principio del siguiente: una geometría por bloque.
            a = if o0 == 0 { params_at(scene, src, t, t0, sr) } else { b };
            b = params_at(scene, src, t, t0 + (o0 + len) as f64 / sr, sr);
        }
        for k in 0..len {
            let o = o0 + k;
            let f = k as f32 / len as f32;
            let lerp = |x: f32, y: f32| x + (y - x) * f;
            let d = a.delay + (b.delay - a.delay) * f as f64;
            let pos = o as f64 - d;
            let (xl, xr) = (read_frac(inl, pos), read_frac(inr, pos));
            if xl == 0.0 && xr == 0.0 && zl.abs() < 1e-9 && zr.abs() < 1e-9 {
                zl = 0.0;
                zr = 0.0;
                continue;
            }
            let fader = lerp(a.fader, b.fader);
            // Envío (antes de la atenuación por distancia).
            bus.l[o] += xl * send * fader;
            bus.r[o] += xr * send * fader;
            // Directo: paneo por azimut (con dispersión) × distancia × fuente × fader.
            let m = 0.5 * (xl + xr);
            let (gl, gr) = (lerp(a.gl, b.gl), lerp(a.gr, b.gr));
            let g = lerp(a.gain, b.gain) * sg * fader;
            let yl = (mono * gl * m + spread * xl) * g;
            let yr = (mono * gr * m + spread * xr) * g;
            // Aire: pierde agudos con la distancia.
            let c = lerp(a.lpf, b.lpf);
            zl += c * (yl - zl);
            zr += c * (yr - zr);
            out_l[o] += zl * dry * out_g;
            out_r[o] += zr * dry * out_g;
        }
        o0 += len;
    }
}

/// Reverberación de la escena: procesa el bus de envíos una vez y la suma a la mezcla. `start` es
/// la muestra de la sesión donde empiezan los buffers (0 en la mezcla completa).
pub fn finish(scene: &Scene, bus: &SceneBus, sr: f64, start: usize, l: &mut [f32], r: &mut [f32]) {
    if !bus.used {
        return;
    }
    let (_, wet) = dry_wet(scene.wet);
    let level = wet * scene.env.late_level() * db_to_lin(scene.out_gain_db as f64) as f32;
    if level <= 0.0 {
        return;
    }
    let mut fdn = Fdn::new(&scene.env, sr as f32);
    fdn.seek(start);
    fdn.process_add(&bus.l, &bus.r, l, r, level);
}
