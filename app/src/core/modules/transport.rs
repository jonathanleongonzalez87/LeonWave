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
            if !cx.ctx.recording && cx.ctx.punch {
                if cx.ctx.mode != crate::core::context::EditMode::NonDestructive {
                    return Err("El punch in/out se usa en la Multipista (apágalo para grabar en Edición de Onda)".into());
                }
                if !cx.ctx.has_selection() {
                    return Err("Punch: marca con el ratón el rango de tiempo donde se grabará".into());
                }
            }
            if !cx.ctx.recording && cx.ctx.mode == crate::core::context::EditMode::NonDestructive && !cx.project.tracks.iter().any(|t| t.arm) {
                return Err("Arma una pista para grabar (botón R de la pista)".into());
            }
            cx.ctx.recording = !cx.ctx.recording;
            Ok(if cx.ctx.recording { "Grabando…" } else { "Grabación detenida" }.into())
        }).ui_only().category("Transporte").shortcut("Shift+R"))?;
        r.operator(op("metronome", "Metrónomo", |cx, _| {
            cx.ctx.metronome = !cx.ctx.metronome;
            Ok(if cx.ctx.metronome { "Metrónomo activado" } else { "Metrónomo desactivado" }.into())
        }).ui_only().category("Transporte").shortcut("Ctrl+Shift+M"))?;
        r.operator(op("monitor", "Monitoreo de entrada", |cx, _| {
            cx.ctx.monitor = !cx.ctx.monitor;
            Ok(if cx.ctx.monitor { "Monitoreo activado: oyes la entrada al grabar (usa audífonos para evitar acople)" } else { "Monitoreo desactivado" }.into())
        }).ui_only().category("Transporte"))?;
        r.operator(op("punch", "Punch in/out (grabar solo en la selección)", |cx, _| {
            cx.ctx.punch = !cx.ctx.punch;
            Ok(if cx.ctx.punch { "Punch activado: se graba solo dentro de la selección de tiempo" } else { "Punch desactivado" }.into())
        }).ui_only().category("Transporte"))?;
        r.operator(op("count_in", "Cuenta previa (0, 1 o 2 compases)", |cx, _| {
            cx.ctx.count_in = (cx.ctx.count_in + 1) % 3;
            Ok(if cx.ctx.count_in == 0 { "Sin cuenta previa".to_string() } else { format!("Cuenta previa: {} compás(es)", cx.ctx.count_in) })
        }).ui_only().category("Transporte"))?;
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
        r.operator(op("snap_frames", "Ajuste por cuadro", |cx, _| {
            cx.ctx.snap_frames = !cx.ctx.snap_frames;
            Ok(if cx.ctx.snap_frames { "El ajuste va al cuadro" } else { "El ajuste va a la cuadrícula de compases" }.into())
        }).ui_only().category("Herramientas"))?;
        r.operator(op("time_display", "Contador: segundos / timecode", |cx, _| {
            cx.ctx.show_timecode = !cx.ctx.show_timecode;
            Ok(if cx.ctx.show_timecode { "Contador y regla en timecode" } else { "Contador y regla en segundos" }.into())
        }).ui_only().category("Transporte"))?;
        r.operator(op("set_timecode", "Tasa de cuadros e inicio de sesión", |cx, a| {
            let rate = match s(a, "fps") {
                Some(l) => crate::core::timecode::FrameRate::from_label(l).ok_or_else(|| format!("tasa desconocida: {l}"))?,
                None => cx.project.frame_rate,
            };
            // Las posiciones de la sesión están en segundos reales: cambiar de tasa no mueve nada.
            let start = match s(a, "start") {
                Some(t) => crate::core::timecode::parse(rate, t)?,
                None if cx.project.tc_start[3] as i64 >= rate.timebase() => crate::core::timecode::DEFAULT_START,
                None => cx.project.tc_start,
            };
            cx.project.frame_rate = rate;
            cx.project.tc_start = start;
            Ok(format!("Timecode a {} fps, inicio {}", rate.label(), rate.format(start)))
        }).category("Transporte"))?;
        r.operator(op("goto_timecode", "Ir a un timecode", |cx, a| {
            let rate = cx.project.frame_rate;
            let tc = crate::core::timecode::parse(rate, s(a, "tc").ok_or("falta el timecode")?)?;
            let t = rate.from_tc(tc, if cx.ctx.mode == crate::core::context::EditMode::Destructive { [0; 4] } else { cx.project.tc_start });
            let end = if cx.ctx.mode == crate::core::context::EditMode::Destructive { cx.project.file(cx.ctx.active_file).map(|f| f.duration()).unwrap_or(0.0) } else { cx.project.session_len() };
            if t < 0.0 || t > end {
                return Err("ese timecode queda fuera del material".into());
            }
            cx.ctx.playhead = t;
            Ok(format!("Cabezal en {}", rate.format(tc)))
        }).ui_only().category("Transporte"))?;
        r.operator(op("snap", "Ajuste magnético", |cx, _| {
            cx.ctx.snap = !cx.ctx.snap;
            Ok(if cx.ctx.snap { "Ajuste a cuadrícula activado" } else { "Ajuste desactivado" }.into())
        }).ui_only().category("Herramientas").shortcut("F8"))?;
        Ok(())
    }
}
