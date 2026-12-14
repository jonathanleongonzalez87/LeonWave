//! Odeón — escena acústica (Issue #125): operadores `core.odeon.*`. Todos se deshacen (el despachador
//! guarda el proyecto antes); un arrastre en el visor usa `coalesce` y queda en un solo paso.

use serde_json::Value;

use super::{b, f, s, u};
use crate::api::{op, Addon, AddonManifest, OpCx, Registrar, Stage, API_VERSION};
use crate::core::spatial::{env, DistanceCurve, Scene, Source, MAX_COORD};

pub struct OdeonModule;

fn num(a: &Value, k: &str, lo: f32, hi: f32) -> Result<f32, String> {
    let v = f(a, k).ok_or_else(|| format!("falta \"{k}\""))?;
    if !v.is_finite() {
        return Err(format!("\"{k}\" no es un número válido"));
    }
    Ok((v as f32).clamp(lo, hi))
}

/// Altura máxima (±) de fuentes y oyente, en metros.
const MAX_HEIGHT: f32 = 50.0;

/// Posición [x, y] o [x, y, z] en metros (la vista 3D y las vistas Frontal y Lateral mandan la altura).
fn position(v: Option<&Value>) -> Result<Vec<f32>, String> {
    let arr = v.and_then(|v| v.as_array()).ok_or("falta la posición [x, y] o [x, y, z]")?;
    let p: Vec<f32> = arr.iter().filter_map(|v| v.as_f64()).filter(|v| v.is_finite()).map(|v| v as f32).collect();
    if p.len() != arr.len() || !(2..=3).contains(&p.len()) {
        return Err("posición inválida: se esperan [x, y] o [x, y, z] en metros".into());
    }
    Ok(p.iter().enumerate().map(|(i, v)| if i < 2 { v.clamp(-MAX_COORD, MAX_COORD) } else { v.clamp(-MAX_HEIGHT, MAX_HEIGHT) }).collect())
}

fn source_mut<'a>(cx: &'a mut OpCx, a: &Value) -> Result<(String, &'a mut Source), String> {
    let id = u(a, "track").or(cx.ctx.selected_track).ok_or("Selecciona una pista")?;
    let t = cx.project.track_mut(id).ok_or("pista inexistente")?;
    let name = t.name.clone();
    let src = t.spatial.as_mut().ok_or_else(|| format!("{name} no es una fuente de la escena"))?;
    Ok((name, src))
}

/// Envolventes de un objeto (el oyente o la fuente de la pista `track`) para editar sus keyframes.
fn key_envs<'a>(cx: &'a mut OpCx, a: &Value) -> Result<(String, Vec<&'a mut crate::core::project::Env>), String> {
    if b(a, "listener") == Some(true) {
        let l = &mut cx.project.spatial.listener;
        return Ok(("Oyente".into(), vec![&mut l.x_env, &mut l.y_env, &mut l.yaw_env]));
    }
    let (name, s) = source_mut(cx, a)?;
    Ok((name, vec![&mut s.x_env, &mut s.y_env]))
}

/// Índice del nodo más cercano a `t` (a menos de la tolerancia de keyframe).
fn near_node(env: &crate::core::project::Env, t: f64) -> Option<usize> {
    env.nodes.iter().enumerate().filter(|(_, n)| (n.0 - t).abs() <= crate::core::spatial::KEY_TOL).min_by(|a, b| (a.1 .0 - t).abs().total_cmp(&(b.1 .0 - t).abs())).map(|(i, _)| i)
}

impl Addon for OdeonModule {
    fn manifest(&self) -> AddonManifest {
        AddonManifest { id: "odeon".into(), name: "Odeón".into(), version: "1.0.0".into(), api_version: API_VERSION, author: "LeonWave".into(), description: "Espacialización: fuentes, oyente y entorno acústico de la sesión.".into(), permissions: vec![], stage: Stage::Core }
    }
    fn register(&self, r: &mut Registrar) -> Result<(), String> {
        // Convierte una pista en fuente (o deja de serlo). Las nuevas se reparten alrededor del oyente.
        r.operator(op("make_source", "Hacer fuente de la escena", |cx, a| {
            let id = u(a, "track").or(cx.ctx.selected_track).ok_or("Selecciona una pista")?;
            let lis = cx.project.spatial.listener.pos_at(cx.ctx.playhead);
            let count = cx.project.tracks.iter().filter(|t| t.spatial.is_some()).count();
            let t = cx.project.track_mut(id).ok_or("pista inexistente")?;
            let on = b(a, "value").unwrap_or(t.spatial.is_none());
            if on == t.spatial.is_some() {
                return Ok(format!("{}: sin cambios", t.name));
            }
            if on {
                // Abanico al frente: 0°, +35°, −35°, +70°… a 2,5 m.
                let k = count as f32;
                let side = if count % 2 == 1 { 1.0 } else { -1.0 };
                let ang = (35.0 * ((k + 1.0) / 2.0).floor() * side).to_radians();
                t.spatial = Some(Source { pos: [lis[0] + 2.5 * ang.sin(), lis[1] + 2.5 * ang.cos(), lis[2]], ..Default::default() });
                Ok(format!("{} es ahora una fuente de la escena", t.name))
            } else {
                t.spatial = None;
                Ok(format!("{} ya no es fuente: vuelve a su paneo", t.name))
            }
        }))?;

        // Un parámetro de la fuente. "pos" = [x, y] (arrastre en el visor). Con automatización de
        // posición, mover la fuente edita el nodo bajo el cabezal (como el fader con envolvente).
        r.operator(op("set_source", "Ajustar fuente", |cx, a| {
            let playhead = cx.ctx.playhead;
            let field = s(a, "field").ok_or("falta el campo")?.to_string();
            let (name, src) = source_mut(cx, a)?;
            let set_axis = |env: &mut crate::core::project::Env, fixed: &mut f32, v: f32| {
                if env.is_empty() {
                    *fixed = v;
                } else {
                    env.set_node(playhead, v, 0.05);
                }
            };
            let msg = match field.as_str() {
                "pos" => {
                    let xyz = position(a.get("value"))?;
                    set_axis(&mut src.x_env, &mut src.pos[0], xyz[0]);
                    set_axis(&mut src.y_env, &mut src.pos[1], xyz[1]);
                    if let Some(z) = xyz.get(2) {
                        src.pos[2] = *z;
                    }
                    format!("{name}: posición {:.2}, {:.2}, {:.2} m", xyz[0], xyz[1], src.pos[2])
                }
                "x" => {
                    let v = num(a, "value", -MAX_COORD, MAX_COORD)?;
                    set_axis(&mut src.x_env, &mut src.pos[0], v);
                    format!("{name}: X {v:.2} m")
                }
                "y" => {
                    let v = num(a, "value", -MAX_COORD, MAX_COORD)?;
                    set_axis(&mut src.y_env, &mut src.pos[1], v);
                    format!("{name}: Y {v:.2} m")
                }
                "z" => {
                    src.pos[2] = num(a, "value", -MAX_HEIGHT, MAX_HEIGHT)?;
                    format!("{name}: Z {:.2} m", src.pos[2])
                }
                "gain_db" => {
                    src.gain_db = num(a, "value", -48.0, 12.0)?;
                    format!("{name}: ganancia {:+.1} dB", src.gain_db)
                }
                "spread" => {
                    src.spread = num(a, "value", 0.0, 1.0)?;
                    format!("{name}: dispersión {:.0} %", src.spread * 100.0)
                }
                "send" => {
                    src.send = num(a, "value", 0.0, 2.0)?;
                    format!("{name}: envío a reverberación {:.0} %", src.send * 100.0)
                }
                other => return Err(format!("campo de fuente desconocido: {other}")),
            };
            Ok(msg)
        }))?;

        // Automatización de la posición: guarda la posición actual como nodo en el cabezal, o la borra.
        // Con {"listener": true}, la del oyente (Issue #131).
        r.operator(op("key_pos", "Fijar posición en el cabezal", |cx, a| {
            let playhead = cx.ctx.playhead;
            if b(a, "listener") == Some(true) {
                // El oyente guarda su pose completa: posición y orientación.
                let l = &mut cx.project.spatial.listener;
                let p = l.pos_at(playhead);
                let yaw = l.yaw_node(playhead, l.yaw_at(playhead));
                l.x_env.set_node(playhead, p[0], 0.01);
                l.y_env.set_node(playhead, p[1], 0.01);
                l.yaw_env.set_node(playhead, yaw, 0.01);
                return Ok(format!("Oyente: posición y orientación fijadas en {playhead:.2} s"));
            }
            let (name, src) = source_mut(cx, a)?;
            let p = src.pos_at(playhead);
            src.x_env.set_node(playhead, p[0], 0.01);
            src.y_env.set_node(playhead, p[1], 0.01);
            Ok(format!("{name}: posición fijada en {playhead:.2} s"))
        }))?;
        r.operator(op("clear_pos_auto", "Borrar automatización de posición", |cx, a| {
            let playhead = cx.ctx.playhead;
            if b(a, "listener") == Some(true) {
                let l = &mut cx.project.spatial.listener;
                l.pos = l.pos_at(playhead);
                l.yaw_deg = l.yaw_at(playhead);
                l.x_env.nodes.clear();
                l.y_env.nodes.clear();
                l.yaw_env.nodes.clear();
                return Ok("Oyente: sin automatización de posición ni orientación".into());
            }
            let (name, src) = source_mut(cx, a)?;
            // La posición fija queda donde estaba la fuente en el cabezal.
            src.pos = src.pos_at(playhead);
            src.x_env.nodes.clear();
            src.y_env.nodes.clear();
            Ok(format!("{name}: sin automatización de posición"))
        }))?;

        // Keyframes en la línea de tiempo: cambian el tiempo de un keyframe (sin tocar su valor) o lo quitan.
        // Objeto: {"listener": true} o {"track": id}; el keyframe se busca por su tiempo (`from` / `time`).
        r.operator(op("move_key", "Mover keyframe", |cx, a| {
            let (from, to) = (f(a, "from").ok_or("falta \"from\"")?, f(a, "to").ok_or("falta \"to\"")?);
            if !from.is_finite() || !to.is_finite() {
                return Err("tiempo inválido".into());
            }
            let (name, envs) = key_envs(cx, a)?;
            let mut moved = false;
            for env in envs {
                if let Some(i) = near_node(env, from) {
                    let (_, v) = env.nodes.remove(i);
                    env.set_node(to, v, 1e-4);
                    moved = true;
                }
            }
            if !moved {
                return Err(format!("{name}: no hay un keyframe en {from:.2} s"));
            }
            Ok(format!("{name}: keyframe movido a {:.2} s", to.max(0.0)))
        }))?;
        r.operator(op("remove_key", "Quitar keyframe", |cx, a| {
            let t = f(a, "time").filter(|t| t.is_finite()).ok_or("falta \"time\"")?;
            let mut hit = false;
            if b(a, "listener") == Some(true) {
                let l = &mut cx.project.spatial.listener;
                // Al quitar el último nodo de un eje, el objeto se queda donde ese nodo lo ponía.
                if let Some(i) = near_node(&l.x_env, t) {
                    if l.x_env.nodes.len() == 1 {
                        l.pos[0] = l.x_env.nodes[0].1;
                    }
                    l.x_env.nodes.remove(i);
                    hit = true;
                }
                if let Some(i) = near_node(&l.y_env, t) {
                    if l.y_env.nodes.len() == 1 {
                        l.pos[1] = l.y_env.nodes[0].1;
                    }
                    l.y_env.nodes.remove(i);
                    hit = true;
                }
                if let Some(i) = near_node(&l.yaw_env, t) {
                    if l.yaw_env.nodes.len() == 1 {
                        l.yaw_deg = crate::core::spatial::wrap180(l.yaw_env.nodes[0].1);
                    }
                    l.yaw_env.nodes.remove(i);
                    hit = true;
                }
                if !hit {
                    return Err(format!("Oyente: no hay un keyframe en {t:.2} s"));
                }
                return Ok(format!("Oyente: keyframe de {t:.2} s quitado"));
            }
            let (name, src) = source_mut(cx, a)?;
            if let Some(i) = near_node(&src.x_env, t) {
                if src.x_env.nodes.len() == 1 {
                    src.pos[0] = src.x_env.nodes[0].1;
                }
                src.x_env.nodes.remove(i);
                hit = true;
            }
            if let Some(i) = near_node(&src.y_env, t) {
                if src.y_env.nodes.len() == 1 {
                    src.pos[1] = src.y_env.nodes[0].1;
                }
                src.y_env.nodes.remove(i);
                hit = true;
            }
            if !hit {
                return Err(format!("{name}: no hay un keyframe en {t:.2} s"));
            }
            Ok(format!("{name}: keyframe de {t:.2} s quitado"))
        }))?;

        // Con automatización de posición, mover X/Y edita el nodo bajo el cabezal (como las fuentes).
        r.operator(op("set_listener", "Mover oyente", |cx, a| {
            let playhead = cx.ctx.playhead;
            let l = &mut cx.project.spatial.listener;
            let set_axis = |env: &mut crate::core::project::Env, fixed: &mut f32, v: f32| {
                if env.is_empty() {
                    *fixed = v;
                } else {
                    env.set_node(playhead, v, 0.05);
                }
            };
            if a.get("pos").is_some() {
                let xyz = position(a.get("pos"))?;
                set_axis(&mut l.x_env, &mut l.pos[0], xyz[0]);
                set_axis(&mut l.y_env, &mut l.pos[1], xyz[1]);
                if let Some(z) = xyz.get(2) {
                    l.pos[2] = *z;
                }
            }
            // Con automatización de orientación, girar edita el nodo bajo el cabezal (camino corto).
            let set_yaw = |l: &mut crate::core::spatial::Listener, v: f32| {
                if l.yaw_env.is_empty() {
                    l.yaw_deg = v;
                } else {
                    let n = l.yaw_node(playhead, v);
                    l.yaw_env.set_node(playhead, n, 0.05);
                }
            };
            if a.get("yaw").is_some() {
                set_yaw(l, num(a, "yaw", -180.0, 180.0)?);
            }
            // Un solo campo (los controles numéricos del panel): {"field": "x"|"y"|"yaw", "value"}.
            match s(a, "field") {
                Some("x") => set_axis(&mut l.x_env, &mut l.pos[0], num(a, "value", -MAX_COORD, MAX_COORD)?),
                Some("y") => set_axis(&mut l.y_env, &mut l.pos[1], num(a, "value", -MAX_COORD, MAX_COORD)?),
                Some("z") => l.pos[2] = num(a, "value", -MAX_HEIGHT, MAX_HEIGHT)?,
                Some("yaw") => set_yaw(l, num(a, "value", -180.0, 180.0)?),
                Some(other) => return Err(format!("campo del oyente desconocido: {other}")),
                None => {}
            }
            let p = l.pos_at(playhead);
            Ok(format!("Oyente: {:.2}, {:.2} m · {:.0}°", p[0], p[1], l.yaw_at(playhead)))
        }))?;

        // Parámetros de la escena (distancia, mezcla, salida).
        r.operator(op("set_scene", "Ajustar escena", |cx, a| {
            let sc = &mut cx.project.spatial;
            let field = s(a, "field").ok_or("falta el campo")?;
            let msg = match field {
                "enabled" => {
                    sc.enabled = b(a, "value").unwrap_or(!sc.enabled);
                    format!("Escena acústica {}", if sc.enabled { "encendida" } else { "en bypass" })
                }
                "delay" => {
                    sc.delay = b(a, "value").unwrap_or(!sc.delay);
                    format!("Retardo de propagación {}", if sc.delay { "encendido" } else { "apagado" })
                }
                "curve" => {
                    sc.curve = s(a, "value").and_then(DistanceCurve::from_id).ok_or("curva desconocida (physical, cinematic, custom)")?;
                    format!("Curva de distancia: {}", sc.curve.label())
                }
                "curve_k" => {
                    sc.curve_k = num(a, "value", 0.0, 4.0)?;
                    format!("Exponente de la curva: {:.2}", sc.curve_k)
                }
                "min_dist" => {
                    sc.min_dist = num(a, "value", 0.05, 50.0)?;
                    sc.max_dist = sc.max_dist.max(sc.min_dist);
                    format!("Distancia mínima: {:.2} m", sc.min_dist)
                }
                "max_dist" => {
                    sc.max_dist = num(a, "value", sc.min_dist, 2000.0)?;
                    format!("Distancia máxima: {:.0} m", sc.max_dist)
                }
                "air" => {
                    sc.air = num(a, "value", 0.0, 4.0)?;
                    format!("Absorción del aire: ×{:.2}", sc.air)
                }
                "wet" => {
                    sc.wet = num(a, "value", 0.0, 1.0)?;
                    format!("Dry/Wet: {:.0} %", sc.wet * 100.0)
                }
                "out_gain_db" => {
                    sc.out_gain_db = num(a, "value", -48.0, 12.0)?;
                    format!("Salida de la escena: {:+.1} dB", sc.out_gain_db)
                }
                other => return Err(format!("campo de escena desconocido: {other}")),
            };
            Ok(msg)
        }))?;

        // Propiedades del entorno (la copia editable de la escena; el preset de fábrica no cambia).
        r.operator(op("set_env", "Ajustar entorno", |cx, a| {
            let e = &mut cx.project.spatial.env;
            let field = s(a, "field").ok_or("falta el campo")?;
            let (label, v) = match field {
                "size_x" => ("Ancho", &mut e.size[0]),
                "size_y" => ("Largo", &mut e.size[1]),
                "size_z" => ("Alto", &mut e.size[2]),
                "rt60_lo" => ("RT60 graves", &mut e.rt60[0]),
                "rt60_mid" => ("RT60 medios", &mut e.rt60[1]),
                "rt60_hi" => ("RT60 agudos", &mut e.rt60[2]),
                "predelay_ms" => ("Pre-delay", &mut e.predelay_ms),
                "diffusion" => ("Difusión", &mut e.diffusion),
                "width" => ("Amplitud", &mut e.width),
                "modulation" => ("Modulación", &mut e.modulation),
                "openness" => ("Apertura", &mut e.openness),
                "late" => ("Nivel de cola", &mut e.late),
                other => return Err(format!("campo de entorno desconocido: {other}")),
            };
            let (lo, hi) = match field {
                "size_x" | "size_y" | "size_z" => (0.0, 1000.0),
                "rt60_lo" | "rt60_mid" | "rt60_hi" => (0.05, 30.0),
                "predelay_ms" => (0.0, 500.0),
                "width" => (0.0, 1.5),
                "late" => (0.0, 2.0),
                _ => (0.0, 1.0),
            };
            *v = num(a, "value", lo, hi)?;
            let shown = *v;
            if !e.name.ends_with(" (editado)") {
                e.name = format!("{} (editado)", e.name);
            }
            Ok(format!("{label}: {shown:.2}"))
        }))?;

        r.operator(op("load_env", "Cargar entorno", |cx, a| {
            let name = s(a, "preset").ok_or("falta el entorno (\"preset\")")?;
            let p = env::preset(name).ok_or_else(|| format!("entorno desconocido: {name}"))?;
            cx.project.spatial.env = p.build();
            Ok(format!("Entorno: {}", p.name))
        }))?;

        // Vuelve la escena a la de fábrica; las fuentes conservan su posición.
        r.operator(op("reset", "Restablecer escena", |cx, _| {
            cx.project.spatial = Scene::default();
            Ok("Escena acústica restablecida".into())
        }))?;
        Ok(())
    }
}
