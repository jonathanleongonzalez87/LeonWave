//! Edición de Onda (destructiva): cada operador cambia las muestras del archivo activo,
//! sobre la selección o, si no hay, sobre todo el archivo.

use serde_json::{json, Value};

use super::{f, s, u};
use crate::api::{op, Addon, AddonManifest, OpCx, Registrar, Stage, API_VERSION};
use crate::core::declick;
use crate::core::denoise;
use crate::core::dsp;
use crate::core::loudness;
use crate::core::project::{AudioFile, Marker, PALETTE};

pub struct WaveModule;

/// Audio previo a la selección que se procesa (y no se escribe) al aplicar un efecto, para que los
/// filtros y detectores lleguen asentados al inicio de la selección (estimado).
pub const FX_APPLY_PREROLL_S: f64 = 0.5;

/// Archivo y rango (muestras) que toca un operador: argumentos explícitos o el contexto.
fn target<'a>(cx: &'a mut OpCx, a: &Value) -> Result<(&'a mut AudioFile, usize, usize, bool), String> {
    let id = u(a, "file").unwrap_or(cx.ctx.active_file);
    let (cs, ce) = cx.ctx.sel_sorted();
    let st = f(a, "start").unwrap_or(cs);
    let en = f(a, "end").unwrap_or(ce);
    let file = cx.project.file_mut(id).ok_or("no hay un archivo activo")?;
    if let Some(msg) = file.locked() {
        return Err(msg.into());
    }
    let (s0, e0, has) = dsp::range_or_all(file, st, en);
    Ok((file, s0, e0, has))
}

/// Material a medir: el archivo activo (selección o todo) en Edición de Onda, la mezcla en Multipista.
fn loudness_source(cx: &mut OpCx, a: &Value) -> Result<(String, u32, Vec<f32>, Vec<f32>), String> {
    if cx.ctx.mode == crate::core::context::EditMode::Destructive {
        let (file, s0, e0, has) = target(cx, a)?;
        let name = if has { format!("{} (selección)", file.name) } else { file.name.clone() };
        Ok((name, file.sample_rate, file.l[s0..e0].to_vec(), file.r[s0..e0].to_vec()))
    } else {
        // Medir mezcla la sesión entera en memoria: con horas de material no cabe.
        if dsp::session_samples(cx.project) > crate::core::audio_io::LONG_FRAMES {
            return Err("la sesión es demasiado larga para medirla de una vez (más de 41 minutos)".into());
        }
        let (l, r) = dsp::mixdown(cx.project);
        Ok((cx.project.session_name.clone(), crate::core::project::SESSION_RATE, l, r))
    }
}

/// Escribe en [s0, e0) lo procesado (que empieza en la muestra `a0`), fundiendo en los bordes de la
/// selección que no sean los del archivo, para que no haya clic.
fn write_faded(file: &mut AudioFile, (s0, e0, total, fade): (usize, usize, usize, usize), a0: usize, l: &[f32], r: &[f32]) {
    let (fl, fr) = file.channels_mut();
    for i in s0..e0 {
        let mut k = 1.0f32;
        if s0 > 0 && i - s0 < fade {
            k = (i - s0) as f32 / fade as f32;
        }
        if e0 < total && e0 - i <= fade {
            k = k.min((e0 - i) as f32 / fade as f32);
        }
        fl[i] += (l[i - a0] - fl[i]) * k;
        fr[i] += (r[i - a0] - fr[i]) * k;
    }
    file.relink_mono();
}

fn where_(has: bool) -> &'static str {
    if has {
        "la selección"
    } else {
        "todo el archivo"
    }
}

impl Addon for WaveModule {
    fn manifest(&self) -> AddonManifest {
        AddonManifest { id: "wave".into(), name: "Edición de Onda".into(), version: "1.0.0".into(), api_version: API_VERSION, author: "LeonWave".into(), description: "Procesos destructivos sobre muestras: amplitud, fundidos, recorte.".into(), permissions: vec![], stage: Stage::Core }
    }
    fn register(&self, r: &mut Registrar) -> Result<(), String> {
        r.operator(op("normalize", "Normalizar", |cx, a| {
            let target_db = f(a, "target_db").unwrap_or(dsp::NORMALIZE_DEFAULT_DB);
            let (file, s0, e0, has) = target(cx, a)?;
            let g = dsp::normalize(file, s0, e0, target_db)?;
            Ok(format!("Normalizado {} a {:.1} dBFS (ganancia {:+.2} dB)", where_(has), target_db, dsp::lin_to_db(g)))
        }).category("Efectos").desc("Lleva el pico a un nivel objetivo (por defecto -1.0 dBFS). L/R por igual."))?;

        r.operator(op("loudness_measure", "Medir loudness", |cx, a| {
            let (name, sr, l, r) = loudness_source(cx, a)?;
            let m = loudness::analyze(&l, &r, sr);
            let msg = match m.integrated {
                Some(i) => format!("Loudness de {name}: {i:.1} LUFS integrado, {:.1} dBTP de true peak", m.true_peak_db),
                None => format!("{name}: sin señal por encima de −70 LUFS"),
            };
            cx.ctx.loudness = Some((name, m));
            Ok(msg)
        }).category("Medición").desc("LUFS integrado, momentáneo, corto plazo, LRA y true peak (BS.1770-4). No modifica el audio."))?;

        r.operator(op("loudness_normalize", "Normalizar a LUFS", |cx, a| {
            let preset = loudness::PRESETS.get(cx.ctx.loudness_preset).copied().unwrap_or(loudness::PRESETS[0]);
            let objetivo = f(a, "target_lufs").unwrap_or(preset.lufs);
            let (name, sr, l, r) = loudness_source(cx, a)?;
            let m = loudness::analyze(&l, &r, sr);
            let gain = loudness::gain_to_target(&m, objetivo).ok_or("no hay señal que medir")?;
            if cx.ctx.mode == crate::core::context::EditMode::Destructive {
                let (file, s0, e0, _) = target(cx, a)?;
                dsp::apply_gain(file, s0, e0, dsp::db_to_lin(gain) as f32);
            } else {
                let g = (cx.project.out_gain_db as f64 + gain).clamp(-24.0, 12.0);
                cx.project.out_gain_db = g as f32;
            }
            cx.ctx.loudness = None;
            let tp = m.true_peak_db + gain;
            let aviso = if tp > preset.tp_max { format!(" · atención: el true peak queda en {tp:.1} dBTP (techo {:.0})", preset.tp_max) } else { String::new() };
            Ok(format!("{name} llevado a {objetivo:.1} LUFS (ganancia {gain:+.2} dB){aviso}"))
        }).category("Medición").desc("Aplica la ganancia necesaria para que el integrado llegue al objetivo; en Multipista ajusta la ganancia de salida."))?;

        r.operator(op("loudness_report", "Exportar informe de loudness", |cx, a| {
            let path = s(a, "path").ok_or("falta la ruta del informe")?;
            let (name, m) = cx.ctx.loudness.clone().ok_or("primero mide el loudness")?;
            let preset = loudness::PRESETS.get(cx.ctx.loudness_preset).copied().unwrap_or(loudness::PRESETS[0]);
            let mut p = std::path::PathBuf::from(path);
            p.set_extension("txt");
            std::fs::write(&p, loudness::report(&name, &m, &preset)).map_err(|e| format!("no se pudo escribir el informe: {e}"))?;
            Ok(format!("Informe guardado en {}", p.display()))
        }).category("Medición"))?;

        // «Aplicar» de la pila del bastidor (como en Blender): escribe un efecto en el archivo, sobre la
        // selección o todo, y lo quita de la pila. Un solo paso de deshacer.
        r.operator(op("fx_apply", "Aplicar efecto del bastidor", |cx, a| {
            if cx.ctx.mode != crate::core::context::EditMode::Destructive {
                return Err("«Aplicar» escribe en el archivo: solo en Edición de Onda".into());
            }
            let i = u(a, "slot").ok_or("falta el slot")? as usize;
            let slot = cx.project.fx_slots.get(i).cloned().ok_or("slot inexistente")?;
            // ¿Había efectos encendidos antes? Entonces lo que se oía no es este efecto solo.
            let after_others = cx.project.fx_slots[..i].iter().any(|s| s.enabled);
            let (file, s0, e0, has) = target(cx, a)?;
            if e0 <= s0 {
                return Err("No hay audio que procesar".into());
            }
            let sr = file.sample_rate as f64;
            // Pre-roll: filtros y detectores arrancan antes de la selección; solo se escribe [s0, e0).
            let secs = if matches!(slot.params, crate::core::fx::FxParams::Adaptive(_)) { denoise::ADAPT_WINDOW_S + 0.5 } else { FX_APPLY_PREROLL_S };
            let pre = if has { s0.min((secs * sr) as usize) } else { 0 };
            let (mut l, mut r) = (file.l[s0 - pre..e0].to_vec(), file.r[s0 - pre..e0].to_vec());
            crate::core::fx::process_one(&slot.params, sr, &mut l, &mut r);
            let (fl, fr) = file.channels_mut();
            fl[s0..e0].copy_from_slice(&l[pre..]);
            fr[s0..e0].copy_from_slice(&r[pre..]);
            file.relink_mono();
            cx.project.fx_slots.remove(i);
            let aviso = if after_others { " · atención: no era el primero de la pila, así que puede sonar distinto de lo que se oía" } else { "" };
            Ok(format!("{} aplicado a {} y quitado del bastidor{aviso}", slot.name, where_(has)))
        }).category("Efectos").desc("Escribe un efecto del bastidor en el archivo (selección o todo) y lo quita de la pila."))?;

        r.operator(op("noise_capture", "Capturar huella de ruido", |cx, a| {
            let (file, s0, e0, has) = target(cx, a)?;
            if !has {
                return Err("Selecciona un trozo que solo tenga ruido".into());
            }
            let print = denoise::capture(&file.l[s0..e0], &file.r[s0..e0], file.sample_rate)?;
            cx.ctx.noise_print = Some(print);
            Ok("Huella de ruido capturada: elige qué limpiar y usa «Reducir ruido»".into())
        }).category("Efectos").desc("Mide el ruido de la selección, para reducirlo después. No modifica el audio."))?;

        r.operator(op("noise_reduce", "Reducir ruido (huella)", |cx, a| {
            let print = cx.ctx.noise_print.clone().ok_or("primero captura la huella en un trozo que solo tenga ruido")?;
            let db = f(a, "reduction_db").unwrap_or(cx.ctx.noise_db as f64);
            let sens = f(a, "sensitivity").unwrap_or(2.0);
            let (file, s0, e0, has) = target(cx, a)?;
            if print.sample_rate != file.sample_rate {
                return Err("la huella es de un archivo con otra frecuencia de muestreo: captúrala de nuevo".into());
            }
            if e0 <= s0 {
                return Err("No hay audio que procesar".into());
            }
            // Se analiza con audio a los lados y en los bordes de la selección se funde, sin clic.
            let (a0, a1) = (s0.saturating_sub(denoise::FRAME * 4), (e0 + denoise::FRAME).min(file.l.len()));
            let (mut l, mut r) = (file.l[a0..a1].to_vec(), file.r[a0..a1].to_vec());
            denoise::reduce(&print, db, sens, &mut l, &mut r);
            let fade = (file.sample_rate as usize / 100).min((e0 - s0) / 2);
            let total = file.l.len();
            write_faded(file, (s0, e0, total, fade), a0, &l, &r);
            Ok(format!("Ruido reducido hasta {db:.0} dB en {}", where_(has)))
        }).category("Efectos").desc("Atenúa lo que no sobresale de la huella de ruido capturada."))?;

        r.operator(op("dehiss", "Reducir siseo", |cx, a| {
            let db = f(a, "reduction_db").unwrap_or(cx.ctx.noise_db as f64);
            let from = f(a, "from_hz").unwrap_or(4_000.0);
            let (file, s0, e0, has) = target(cx, a)?;
            if e0 <= s0 {
                return Err("No hay audio que procesar".into());
            }
            let sr = file.sample_rate as f64;
            // Con audio a los lados, para que el estimador llegue asentado.
            let pre = ((denoise::ADAPT_WINDOW_S + 0.5) * sr) as usize;
            let (a0, a1) = (s0.saturating_sub(pre), (e0 + denoise::FRAME).min(file.l.len()));
            let (mut l, mut r) = (file.l[a0..a1].to_vec(), file.r[a0..a1].to_vec());
            denoise::dehiss(db, from, sr, &mut l, &mut r);
            let fade = (file.sample_rate as usize / 100).min((e0 - s0) / 2);
            let total = file.l.len();
            write_faded(file, (s0, e0, total, fade), a0, &l, &r);
            Ok(format!("Siseo reducido hasta {db:.0} dB en {}", where_(has)))
        }).category("Efectos").desc("Baja el siseo desde 4 kHz hacia arriba, sin huella."))?;

        r.operator(op("declick", "Quitar clics", |cx, a| {
            let sens = f(a, "sensitivity").unwrap_or(1.0);
            let (file, s0, e0, has) = target(cx, a)?;
            if e0 <= s0 {
                return Err("No hay audio que procesar".into());
            }
            // Con audio a los lados, para poder reparar también en los bordes de la selección.
            let (a0, a1) = (s0.saturating_sub(4_096), (e0 + 4_096).min(file.l.len()));
            let (mut l, mut r) = (file.l[a0..a1].to_vec(), file.r[a0..a1].to_vec());
            let n = declick::process(&mut l, sens).max(declick::process(&mut r, sens));
            if l[s0 - a0..e0 - a0] == file.l[s0..e0] && r[s0 - a0..e0 - a0] == file.r[s0..e0] {
                return Err(format!("No se encontraron clics en {}", where_(has)));
            }
            let (fl, fr) = file.channels_mut();
            fl[s0..e0].copy_from_slice(&l[s0 - a0..e0 - a0]);
            fr[s0..e0].copy_from_slice(&r[s0 - a0..e0 - a0]);
            file.relink_mono();
            Ok(format!("Clics reparados en {}: {n}", where_(has)))
        }).category("Efectos").desc("Detecta clics y chasquidos y reconstruye solo esas muestras."))?;

        r.operator(op("restore", "Restauración automática", |cx, a| {
            let db = f(a, "reduction_db").unwrap_or(cx.ctx.noise_db as f64);
            let print = cx.ctx.noise_print.clone();
            let (file, s0, e0, has) = target(cx, a)?;
            if e0 <= s0 {
                return Err("No hay audio que procesar".into());
            }
            let sr = file.sample_rate as f64;
            // Con audio a los lados: el estimador de ruido llega asentado y los bordes se reparan.
            let pre = ((denoise::ADAPT_WINDOW_S + 0.5) * sr) as usize;
            let (a0, a1) = (s0.saturating_sub(pre), (e0 + denoise::FRAME).min(file.l.len()));
            let (mut l, mut r) = (file.l[a0..a1].to_vec(), file.r[a0..a1].to_vec());
            // Primero los clics; la segunda pasada, más sensible, recoge la crepitación que tapaban.
            // El ruido va al final, para que los impulsos no ensucien su estimación.
            let mut clicks = 0;
            for sens in [1.0, 1.5] {
                clicks += declick::process(&mut l, sens).max(declick::process(&mut r, sens));
            }
            match print.filter(|p| p.sample_rate == file.sample_rate) {
                Some(p) => denoise::reduce(&p, db, 2.0, &mut l, &mut r),
                None => denoise::adaptive(db, 1.0, sr, &mut l, &mut r),
            }
            let fade = (file.sample_rate as usize / 100).min((e0 - s0) / 2);
            let total = file.l.len();
            write_faded(file, (s0, e0, total, fade), a0, &l, &r);
            Ok(format!("Restaurado {}: {clicks} clics reparados y ruido reducido hasta {db:.0} dB", where_(has)))
        }).category("Efectos").desc("Quita clics, crepitaciones y ruido de una vez. Usa la huella si la capturaste."))?;

        r.operator(op("amplify", "Amplificar", |cx, a| {
            let db = f(a, "gain_db").unwrap_or(3.0);
            let (file, s0, e0, has) = target(cx, a)?;
            dsp::apply_gain(file, s0, e0, dsp::db_to_lin(db) as f32);
            Ok(format!("Amplificado {} {:+.1} dB", where_(has), db))
        }).category("Efectos").desc("Ganancia constante; +3 dB = 141.254 % como el preset original."))?;

        r.operator(op("fade_in", "Fundido de entrada", |cx, a| {
            let (file, s0, e0, has) = target(cx, a)?;
            dsp::fade(file, s0, e0, true);
            Ok(format!("Fundido de entrada en {}", where_(has)))
        }).category("Efectos"))?;

        r.operator(op("fade_out", "Fundido de salida", |cx, a| {
            let (file, s0, e0, has) = target(cx, a)?;
            dsp::fade(file, s0, e0, false);
            Ok(format!("Fundido de salida en {}", where_(has)))
        }).category("Efectos"))?;

        r.operator(op("silence", "Silenciar", |cx, a| {
            let (file, s0, e0, has) = target(cx, a)?;
            dsp::silence(file, s0, e0);
            Ok(format!("Silenciado {} (-∞ dB)", where_(has)))
        }).category("Efectos"))?;

        r.operator(op("reverse", "Invertir en el tiempo", |cx, a| {
            let (file, s0, e0, has) = target(cx, a)?;
            dsp::reverse(file, s0, e0);
            Ok(format!("Invertido {}", where_(has)))
        }).category("Efectos"))?;

        r.operator(op("invert", "Invertir fase", |cx, a| {
            let (file, s0, e0, has) = target(cx, a)?;
            dsp::invert(file, s0, e0);
            Ok(format!("Fase invertida en {}", where_(has)))
        }).category("Efectos"))?;

        r.operator(
            op("crop", "Recortar a la selección", |cx, a| {
                let (file, s0, e0, has) = target(cx, a)?;
                if !has {
                    return Err("Selecciona primero la parte que quieres conservar".into());
                }
                dsp::crop(file, s0, e0);
                let d = file.duration();
                cx.ctx.selection = (0.0, 0.0);
                cx.ctx.playhead = cx.ctx.playhead.min(d);
                Ok(format!("Archivo recortado a {}", dsp::fmt_time(d)))
            })
            .category("Edición")
            .poll(|_, c| if c.has_selection() { Ok(()) } else { Err("Necesita una selección".into()) }),
        )?;

        r.operator(
            op("delete", "Borrar selección", |cx, a| {
                let (file, s0, e0, has) = target(cx, a)?;
                if !has {
                    return Err("No hay selección para borrar".into());
                }
                dsp::delete(file, s0, e0);
                let start = s0 as f64 / file.sample_rate as f64;
                cx.ctx.selection = (start, start);
                cx.ctx.playhead = start;
                Ok("Selección borrada".into())
            })
            .category("Edición")
            .shortcut("Delete")
            .poll(|_, c| if c.has_selection() { Ok(()) } else { Err("Necesita una selección".into()) }),
        )?;

        r.operator(op("add_marker", "Añadir marcador en el cabezal", |cx, a| {
            let id = u(a, "file").unwrap_or(cx.ctx.active_file);
            let t = f(a, "time").unwrap_or(cx.ctx.playhead);
            let file = cx.project.file_mut(id).ok_or("no hay archivo activo")?;
            let n = file.markers.len() + 1;
            let name = s(a, "name").map(|x| x.to_string()).unwrap_or(format!("M{:02} · Marcador", n));
            file.markers.push(Marker { name: name.clone(), time: t });
            file.markers.sort_by(|x, y| x.time.total_cmp(&y.time));
            Ok(format!("{name} en {}", dsp::fmt_time(t)))
        }).category("Edición").shortcut("M"))?;

        // Archivo > Nuevo audio: un archivo vacío (estéreo) listo para editar o para grabar sobre él.
        r.operator(op("new_audio", "Nuevo audio", |cx, a| {
            if cx.project.files.len() >= 4096 {
                return Err("demasiados archivos en la sesión".into());
            }
            let rate = f(a, "rate").map(|v| v as u32).filter(|v| (8_000..=384_000).contains(v)).unwrap_or(crate::core::project::SESSION_RATE);
            let n = cx.project.files.len() + 1;
            let name = format!("Audio nuevo {n}.wav");
            let id = cx.project.alloc_id();
            let color = PALETTE[cx.project.files.len() % PALETTE.len()];
            cx.project.files.push(AudioFile::new(id, &name, color, rate, vec![], Some(vec![])));
            cx.ctx.active_file = id;
            cx.ctx.selection = (0.0, 0.0);
            cx.ctx.playhead = 0.0;
            Ok(format!("{name}: archivo vacío ({rate} Hz); graba con Shift+R o pega audio"))
        }).category("Archivo"))?;

        r.operator(op("import", "Importar audio", |cx, a| {
            let path = s(a, "path").ok_or("falta la ruta")?;
            let w = crate::core::audio_io::read(std::path::Path::new(path))?;
            if cx.project.loaded_frames() + w.l.len() > crate::core::audio_io::PROJECT_FRAMES_BUDGET {
                return Err("No hay memoria suficiente para abrir más audio: cierra archivos o abre una sesión nueva".into());
            }
            let (src_channels, src_note) = (w.channels, w.note.clone());
            let name = std::path::Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or("audio").to_string();
            let id = cx.project.alloc_id();
            let color = PALETTE[cx.project.files.len() % PALETTE.len()];
            let file = AudioFile::new(id, &name, color, w.sample_rate, w.l, w.r);
            let d = file.duration();
            cx.ctx.register_source(id, std::path::Path::new(path), file.version, src_channels, src_note);
            cx.project.files.push(file);
            cx.ctx.active_file = id;
            cx.ctx.selection = (0.0, 0.0);
            cx.ctx.playhead = 0.0;
            Ok(format!("Importado {name} ({})", dsp::fmt_time(d)))
        }).category("Archivo"))?;

        r.operator(op("set_selection", "Fijar selección", |cx, a| {
            let st = f(a, "start").unwrap_or(0.0);
            let en = f(a, "end").unwrap_or(st);
            cx.ctx.selection = (st, en);
            Ok(json!({"start": st, "end": en}).to_string())
        }).ui_only().category("Edición"))?;
        Ok(())
    }
}
