//! Envolventes con nodos de volumen y paneo (Issue #63): en clips (tiempo relativo al clip) y en
//! pistas (tiempo de la sesión, enlazadas al fader y al paneo de la pista). Teclas: V / P muestran
//! la envolvente de la pista seleccionada; Mayús+V / Mayús+P la quitan.

use super::{f, s, u};
use crate::api::{op, Addon, AddonManifest, OpCx, Registrar, Stage, API_VERSION};
use crate::core::context::EnvKind;
use crate::core::project::Env;
use serde_json::Value;

pub struct EnvModule;

fn kind_of(a: &Value) -> Result<EnvKind, String> {
    match s(a, "kind") {
        Some("vol") => Ok(EnvKind::Vol),
        Some("pan") => Ok(EnvKind::Pan),
        _ => Err("tipo de envolvente inválido (vol o pan)".into()),
    }
}

/// Envolvente pedida, su rango de valores y el tiempo máximo del objeto.
fn target<'a>(cx: &'a mut OpCx, a: &Value, kind: EnvKind) -> Result<(&'a mut Env, f32, f32, f64), String> {
    let id = u(a, "id").ok_or("falta el objeto")?;
    let session = cx.project.session_len();
    let (lo, hi) = match (s(a, "target"), kind) {
        (Some("clip"), EnvKind::Vol) => (0.0, 2.0),
        (Some("track"), EnvKind::Vol) => (0.0, 1.0),
        (Some("clip" | "track"), EnvKind::Pan) => (-100.0, 100.0),
        _ => return Err("objetivo inválido (clip o track)".into()),
    };
    if s(a, "target") == Some("track") {
        let t = cx.project.track_mut(id).ok_or("la pista ya no existe")?;
        let env = if kind == EnvKind::Vol { &mut t.vol_env } else { &mut t.pan_env };
        Ok((env, lo, hi, session))
    } else {
        let c = cx.project.tracks.iter_mut().flat_map(|t| t.clips.iter_mut()).find(|c| c.id == id).ok_or("el clip ya no existe")?;
        let len = c.len;
        let env = if kind == EnvKind::Vol { &mut c.vol_env } else { &mut c.pan_env };
        Ok((env, lo, hi, len))
    }
}

impl Addon for EnvModule {
    fn manifest(&self) -> AddonManifest {
        AddonManifest { id: "env".into(), name: "Envolventes".into(), version: "1.0.0".into(), api_version: API_VERSION, author: "LeonWave".into(), description: "Envolventes de volumen y paneo con nodos, en clips y pistas.".into(), permissions: vec![], stage: Stage::Core }
    }
    fn register(&self, r: &mut Registrar) -> Result<(), String> {
        // Añade un nodo (sin `index`) o mueve el nodo `index` (arrastre).
        r.operator(op("set_node", "Editar nodo de envolvente", |cx, a| {
            let kind = kind_of(a)?;
            let t = f(a, "t").filter(|v| v.is_finite()).ok_or("falta el tiempo")?;
            let v = f(a, "value").filter(|v| v.is_finite()).ok_or("falta el valor")? as f32;
            let index = u(a, "index");
            let (env, lo, hi, tmax) = target(cx, a, kind)?;
            let (t, v) = (t.clamp(0.0, tmax), v.clamp(lo, hi));
            match index {
                Some(i) => {
                    if !env.move_node(i as usize, t, v) {
                        return Err("el nodo ya no existe".into());
                    }
                }
                None => {
                    if env.set_node(t, v, 0.01).is_none() {
                        return Err("demasiados nodos en la envolvente".into());
                    }
                }
            }
            Ok(String::new())
        }).category("Envolventes"))?;

        r.operator(op("remove_node", "Quitar nodo de envolvente", |cx, a| {
            let kind = kind_of(a)?;
            let i = u(a, "index").ok_or("falta el nodo")? as usize;
            let (env, ..) = target(cx, a, kind)?;
            if i >= env.nodes.len() {
                return Err("el nodo ya no existe".into());
            }
            env.nodes.remove(i);
            Ok("Nodo quitado".into())
        }).category("Envolventes"))?;

        r.operator(op("clear", "Quitar envolvente", |cx, a| {
            let kind = kind_of(a)?;
            let (env, ..) = target(cx, a, kind)?;
            if env.is_empty() {
                return Err("No hay envolvente que quitar".into());
            }
            env.nodes.clear();
            Ok("Envolvente quitada".into())
        }).category("Envolventes"))?;

        // V / P: mostrar u ocultar la envolvente de la pista seleccionada.
        for (id, label, kind, key) in [("view_vol", "Envolvente de volumen (clip o pista)", EnvKind::Vol, "V"), ("view_pan", "Envolvente de paneo (clip o pista)", EnvKind::Pan, "P")] {
            r.operator(op(id, label, move |cx, _| {
                // Con clips seleccionados la envolvente es de cada clip; si no, de la pista.
                let clips = cx.ctx.selected_ids();
                if !clips.is_empty() {
                    let all_on = clips.iter().all(|c| cx.ctx.clip_env_view.get(c) == Some(&kind));
                    for c in clips {
                        if all_on {
                            cx.ctx.clip_env_view.remove(&c);
                        } else {
                            cx.ctx.clip_env_view.insert(c, kind);
                        }
                    }
                    return Ok(String::new());
                }
                let t = cx.ctx.selected_track.ok_or("Selecciona un clip o una pista primero")?;
                if cx.ctx.track_env_view.get(&t) == Some(&kind) {
                    cx.ctx.track_env_view.remove(&t);
                } else {
                    cx.ctx.track_env_view.insert(t, kind);
                }
                Ok(String::new())
            }).ui_only().category("Envolventes").shortcut(key))?;
        }
        for (id, label, kind, key) in [("remove_vol", "Quitar envolvente de volumen de la pista", "vol", "Shift+V"), ("remove_pan", "Quitar envolvente de paneo de la pista", "pan", "Shift+P")] {
            r.operator(op(id, label, move |cx, _| {
                let t = cx.ctx.selected_track.ok_or("Selecciona una pista primero")?;
                let msg = cx.call("core.env.clear", &serde_json::json!({"target": "track", "id": t, "kind": kind}))?;
                cx.ctx.track_env_view.remove(&t);
                Ok(msg)
            }).category("Envolventes").shortcut(key))?;
        }
        Ok(())
    }
}
