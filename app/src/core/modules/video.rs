//! Video de referencia: abrir, cerrar, avanzar por cuadro y desfase. El video vive en
//! `ext["core.video"]` ({path, offset}): se guarda con la sesión y el archivo original nunca se toca.

use serde_json::{json, Value};

use super::{f, s};
use crate::api::{op, Addon, AddonManifest, Registrar, Stage, API_VERSION};
use crate::core::video;

pub struct VideoModule;

pub const KEY: &str = "core.video";

/// Ruta y desfase del video de la sesión, si hay.
pub fn current(ext: &std::collections::BTreeMap<String, Value>) -> Option<(String, f64)> {
    let v = ext.get(KEY)?;
    // El desfase viene de un archivo de sesión: se acota igual que en `set_offset`.
    let off = v.get("offset").and_then(|o| o.as_f64()).filter(|o| o.is_finite() && o.abs() <= 24.0 * 3600.0).unwrap_or(0.0);
    Some((v.get("path")?.as_str()?.to_string(), off))
}

impl Addon for VideoModule {
    fn manifest(&self) -> AddonManifest {
        AddonManifest { id: "video".into(), name: "Video de referencia".into(), version: "1.0.0".into(), api_version: API_VERSION, author: "LeonWave".into(), description: "Video de referencia para sonorizar: abrir, reproducir con el cabezal y avanzar por cuadro (ffmpeg externo).".into(), permissions: vec![], stage: Stage::Core }
    }
    fn register(&self, r: &mut Registrar) -> Result<(), String> {
        r.operator(op("open", "Abrir video de referencia", |cx, a| {
            let path = s(a, "path").ok_or("falta la ruta del video")?;
            let tools = video::find_tools()?;
            let info = video::probe(&tools, std::path::Path::new(path))?;
            let offset = cx.project.ext.get(KEY).and_then(|v| v.get("offset")).and_then(|o| o.as_f64()).unwrap_or(0.0);
            cx.project.ext.insert(KEY.into(), json!({"path": info.path.to_string_lossy(), "offset": offset}));
            Ok(format!("Video abierto: {}×{} a {:.3} fps, {:.1} s ({})", info.width, info.height, info.fps, info.duration, info.codec))
        }).category("Video").desc("Abre un MP4/MOV/MKV como referencia. Usa ffmpeg/ffprobe externos; el archivo no se modifica."))?;

        r.operator(op("close", "Quitar el video de referencia", |cx, _| {
            cx.project.ext.remove(KEY).ok_or("no hay video abierto")?;
            Ok("Video quitado de la sesión".into())
        }).category("Video"))?;

        r.operator(op("set_offset", "Desfase del video", |cx, a| {
            let off = f(a, "seconds").ok_or("falta el desfase en segundos")?;
            if !off.is_finite() || off.abs() > 24.0 * 3600.0 {
                return Err("desfase fuera de rango".into());
            }
            let v = cx.project.ext.get_mut(KEY).ok_or("no hay video abierto")?;
            v["offset"] = json!(off);
            Ok(format!("Desfase del video: {off:+.3} s"))
        }).category("Video").desc("Segundos que el video empieza después (+) o antes (−) que la sesión."))?;

        r.operator(op("step", "Avanzar / retroceder cuadros", |cx, a| {
            let n = f(a, "frames").ok_or("faltan los cuadros")?.round();
            let fps = f(a, "fps").filter(|v| *v >= 1.0 && *v <= 240.0).ok_or("falta la tasa de cuadros")?;
            // Se alinea al cuadro más cercano y luego se mueve: así el cabezal queda siempre en un cuadro.
            let cur = (cx.ctx.playhead * fps).round();
            cx.ctx.playhead = ((cur + n).max(0.0)) / fps;
            Ok(String::new())
        }).ui_only().category("Video"))?;
        Ok(())
    }
}
