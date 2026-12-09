//! Transporte y herramientas: operadores sin deshacer (no cambian datos del proyecto).

use serde_json::Value;

use super::{f, s};
use crate::api::{op, Addon, AddonManifest, Registrar, Stage, API_VERSION};
use crate::core::context::Tool;

pub struct TransportModule;

impl Addon for TransportModule {
    fn manifest(&self) -> AddonManifest {
        AddonManifest { id: "transport".into(), name: "Transporte y herramientas".into(), version: "1.0.0".into(), api_version: API_VERSION, author: "LeonWave".into(), description: "Reproducir, bucle, grabar, cabezal y herramientas.".into(), permissions: vec![], stage: Stage::Core }
    }
    fn register(&self, r: &mut Registrar) -> Result<(), String> {
        r.operator(op("play", "Reproducir / Pausar", |cx, _| {
            // Con la grabación en curso, Espacio la detiene.
            if cx.ctx.recording {
                cx.ctx.recording = false;
                cx.ctx.playing = false;
                return Ok("Grabación detenida".into());
            }
            cx.ctx.playing = !cx.ctx.playing;
            Ok(if cx.ctx.playing { "Reproduciendo" } else { "Pausa" }.into())
        }).ui_only().category("Transporte").shortcut("Space"))?;
        r.operator(op("stop", "Detener", |cx, _| {
            cx.ctx.playing = false;
            cx.ctx.recording = false;
            cx.ctx.playhead = 0.0;
            Ok("Detenido".into())
        }).ui_only().category("Transporte"))?;
        r.operator(op("to_start", "Ir al inicio", |cx, _| {
            cx.ctx.playhead = 0.0;
            Ok("Cabezal al inicio".into())
        }).ui_only().category("Transporte").shortcut("Home"))?;
        r.operator(op("loop", "Bucle de reproducción", |cx, _| {
            cx.ctx.looping = !cx.ctx.looping;
            Ok(if cx.ctx.looping { "Bucle activado" } else { "Bucle desactivado" }.into())
        }).ui_only().category("Transporte").shortcut("L"))?;
        r.operator(op("record", "Grabar", |cx, _| {
            // Edición de Onda no usa pistas: graba sobre un archivo. Solo la Multipista pide una pista armada.
            if !cx.ctx.recording && cx.ctx.mode == crate::core::context::EditMode::NonDestructive && !cx.project.tracks.iter().any(|t| t.arm) {
                return Err("Arma una pista para grabar (botón R de la pista)".into());
            }
            cx.ctx.recording = !cx.ctx.recording;
            if cx.ctx.recording && cx.ctx.mode == crate::core::context::EditMode::NonDestructive {
                // En la Multipista se oye el resto de la sesión mientras se graba; en Edición de Onda se escribe sobre el archivo.
                cx.ctx.playing = true;
            }
            Ok(if cx.ctx.recording { "Grabando…" } else { "Grabación detenida" }.into())
        }).ui_only().category("Transporte").shortcut("Shift+R"))?;
        r.operator(op("seek", "Mover cabezal", |cx, a: &Value| {
            cx.ctx.playhead = f(a, "time").unwrap_or(0.0).max(0.0);
            Ok(String::new())
        }).ui_only().category("Transporte"))?;
        r.operator(op("tool", "Elegir herramienta", |cx, a| {
            cx.ctx.tool = match s(a, "tool").unwrap_or("select") {
                "move" => Tool::Move,
                "razor" => Tool::Razor,
                _ => Tool::Select,
            };
            Ok(String::new())
        }).ui_only().category("Herramientas"))?;
        r.operator(op("tool_select", "Herramienta: Selección de tiempo", |cx, _| {
            cx.ctx.tool = Tool::Select;
            Ok("Selección de tiempo".into())
        }).ui_only().category("Herramientas").shortcut("T"))?;
        r.operator(op("tool_move", "Herramienta: Mover", |cx, _| {
            cx.ctx.tool = Tool::Move;
            Ok("Mover / desplazar".into())
        }).ui_only().category("Herramientas").shortcut("Ctrl+D"))?;
        r.operator(op("tool_razor", "Herramienta: Cuchilla", |cx, _| {
            cx.ctx.tool = Tool::Razor;
            Ok("Cuchilla".into())
        }).ui_only().category("Herramientas").shortcut("R"))?;
        r.operator(op("snap", "Ajuste magnético", |cx, _| {
            cx.ctx.snap = !cx.ctx.snap;
            Ok(if cx.ctx.snap { "Ajuste a cuadrícula activado" } else { "Ajuste desactivado" }.into())
        }).ui_only().category("Herramientas").shortcut("F8"))?;
        Ok(())
    }
}
