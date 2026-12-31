//! Multipista (no destructiva): pistas, clips, mezcla y bastidor. Los archivos no se tocan.

use serde_json::Value;

use super::{b, f, s, u};
use crate::api::{op, Addon, AddonManifest, OpCx, Registrar, Stage, API_VERSION};
use crate::core::dsp;
use crate::core::audio_io;
use crate::core::fx::FxTarget;
use crate::core::project::{fx_unique_name, AudioFile, Clip, FxSlot, Route, Send, Track, MAX_FX_SLOTS, MAX_SENDS, PALETTE};

pub struct MultitrackModule;

/// Cadena a la que apunta un operador del bastidor (Issue #110): {"track"} es la de esa pista,
/// {"track", "clip"} la de ese clip, y sin ninguno, la del master.
fn fx_target(a: &Value) -> Result<FxTarget, String> {
    Ok(match (u(a, "track"), u(a, "clip")) {
        (Some(t), Some(c)) => FxTarget::Clip(t, c),
        (Some(t), None) => FxTarget::Track(t),
        (None, Some(_)) => return Err("falta la pista del clip (\"track\")".into()),
        (None, None) => FxTarget::Master,
    })
}

/// La cadena de efectos que nombran los argumentos.
fn fx_chain<'a>(cx: &'a mut OpCx, a: &Value) -> Result<&'a mut Vec<FxSlot>, String> {
    let t = fx_target(a)?;
    cx.project.chain_mut(t).ok_or_else(|| "esa pista o ese clip ya no existe".to_string())
}

/// Margen mínimo desde cada borde para dividir un clip.
pub const SPLIT_MARGIN_S: f64 = 0.05;
/// Fundido no destructivo por defecto de un clip (estimado).
pub const CLIP_FADE_DEFAULT_S: f64 = 1.0;

fn sel_clip(cx: &OpCx, a: &Value) -> Result<(u32, u32), String> {
    match (u(a, "track"), u(a, "clip")) {
        (Some(t), Some(c)) => Ok((t, c)),
        _ => cx.ctx.selected_clip.ok_or_else(|| "Selecciona un clip primero".to_string()),
    }
}

fn clip_mut<'a>(cx: &'a mut OpCx, a: &Value) -> Result<&'a mut Clip, String> {
    let (t, c) = sel_clip(cx, a)?;
    cx.project.clip_mut(t, c).ok_or_else(|| "El clip ya no existe".to_string())
}

/// Ajuste magnético: al cuadro de la sesión o a la cuadrícula de compases.
pub fn snap_pos(p: &crate::core::project::Project, by_frame: bool, t: f64) -> f64 {
    if by_frame {
        p.frame_rate.snap(t)
    } else {
        snap_time(p, t)
    }
}

/// Al pulso más cercano. No depende del largo de la sesión: en una de horas el imán sigue siendo fino.
pub fn snap_time(p: &crate::core::project::Project, t: f64) -> f64 {
    let step = p.bar_len() / 4.0;
    (t / step).round() * step
}

/// Divide un clip de audio en `at`; devuelve el id de la parte derecha.
pub(super) fn split_clip(cx: &mut OpCx, track: u32, clip: u32, at: f64) -> Option<u32> {
    let margin = SPLIT_MARGIN_S;
    let new_id = cx.project.alloc_id();
    let t = cx.project.track_mut(track)?;
    let idx = t.clips.iter().position(|c| c.id == clip)?;
    let c = t.clips[idx].clone();
    if at <= c.start + margin || at >= c.end() - margin {
        return None;
    }
    let left_len = at - c.start;
    let mut right = c.clone();
    right.id = new_id;
    right.title = format!("{} (Parte 2)", c.title.trim_end_matches(" (Parte 2)"));
    right.start = at;
    right.offset = c.offset + left_len;
    right.len = c.len - left_len;
    right.fade_in = 0.0;
    let (lv, rv) = c.vol_env.split(left_len);
    let (lp, rp) = c.pan_env.split(left_len);
    t.clips[idx].vol_env = lv;
    t.clips[idx].pan_env = lp;
    right.vol_env = rv;
    right.pan_env = rp;
    t.clips[idx].len = left_len;
    t.clips[idx].fade_out = 0.0;
    t.clips.insert(idx + 1, right);
    Some(new_id)
}

impl Addon for MultitrackModule {
    fn manifest(&self) -> AddonManifest {
        AddonManifest { id: "mt".into(), name: "Multipista y mezcla".into(), version: "1.0.0".into(), api_version: API_VERSION, author: "LeonWave".into(), description: "Pistas, clips no destructivos, mezclador y bastidor de efectos.".into(), permissions: vec![], stage: Stage::Core }
    }
    fn register(&self, r: &mut Registrar) -> Result<(), String> {
        // Inserta la toma terminada (ctx.take) como medio nuevo y clip en la pista armada.
        r.operator(op("add_take", "Insertar toma grabada", |cx, _| {
            let takes = std::mem::take(&mut cx.ctx.takes);
            let Some(first) = takes.first() else { return Err("no hay toma pendiente".into()) };
            let rate = first.rate;
            let truncated = takes.iter().any(|t| t.truncated);
            let shortest = takes.iter().map(|t| t.l.len()).min().unwrap_or(0);
            if shortest < rate as usize / 20 {
                return Err("La toma es demasiado corta; se descartó".into());
            }
            let in_memory: usize = takes.iter().filter(|t| !t.l.on_disk()).map(|t| t.l.len()).sum();
            if in_memory > audio_io::MEMORY_FRAMES_BUDGET.saturating_sub(cx.project.memory_frames()) {
                return Err("No hay memoria suficiente en la sesión para la toma".into());
            }
            if cx.project.files.len() + takes.len() > 4096 {
                return Err("demasiados archivos en la sesión".into());
            }
            // Cada toma va a la pista que la pidió; sin ella, a la armada.
            let fallback = cx.ctx.selected_track.filter(|id| cx.project.tracks.iter().any(|t| t.id == *id && t.arm)).or_else(|| cx.project.tracks.iter().find(|t| t.arm).map(|t| t.id));
            // Si la pista de una toma ya no existe, el audio entra igual como archivo, sin clip.
            let targets: Vec<Option<u32>> = takes.iter().map(|t| t.track.or(fallback).filter(|id| cx.project.tracks.iter().any(|x| x.id == *id))).collect();
            if targets.iter().all(Option::is_none) {
                return Err("No hay pista armada para la toma".into());
            }
            // Punch y latencia se aplican al clip: el archivo de la toma queda entero.
            // Punch: la toma termina en el punto de salida y reemplaza lo que había en el rango.
            let punch = cx.ctx.punch_end.take().map(|end| (cx.ctx.rec_start, end));
            let mut usable = shortest;
            if let Some((s, e)) = punch {
                usable = usable.min((((e - s).max(0.0)) * rate as f64) as usize);
                if usable < rate as usize / 20 {
                    return Err("La toma del punch es demasiado corta; se descartó".into());
                }
            }
            // Compensación de latencia de entrada: la toma se adelanta lo que tardó en llegar el sonido.
            let lat = (cx.ctx.input_latency_ms.clamp(0.0, 500.0) as f64) / 1000.0;
            let mut start = cx.ctx.rec_start.clamp(0.0, 86_400.0) - lat;
            let mut cut = 0;
            if start < 0.0 {
                cut = ((-start * rate as f64) as usize).min(usable);
                start = 0.0;
                if usable - cut < rate as usize / 20 {
                    return Err("La toma es demasiado corta tras compensar la latencia; se descartó".into());
                }
            }
            let (mut offset, mut dur) = (cut as f64 / rate as f64, (usable - cut) as f64 / rate as f64);
            // Grabación en bucle: queda la última vuelta completa; las demás se eligen en el clip.
            let mut loop_takes = None;
            if let Some((ls, le)) = cx.ctx.rec_loop.take().filter(|(a, b)| b - a >= 0.05) {
                let len = le - ls;
                let first = ls - (cx.ctx.rec_start.clamp(0.0, 86_400.0) - lat);
                let avail = usable as f64 / rate as f64;
                // Parada antes de llegar al bucle: se deja como una toma corriente.
                if avail > first + 0.05 {
                    let full = ((avail - first) / len).floor().max(0.0);
                    let at = first + (full - 1.0).max(0.0) * len;
                    offset = at.max(0.0);
                    start = ls + (offset - at);
                    dur = (len - (offset - at)).min(avail - offset);
                    let t = crate::core::project::Takes { first, len };
                    loop_takes = (t.count(avail) > 1).then_some(t);
                }
            }
            let count = takes.len();
            let mut done = vec![];
            for (take, tid) in takes.into_iter().zip(targets) {
                let n = cx.project.files.len() + 1;
                let fid = cx.project.alloc_id();
                let color = PALETTE[cx.project.files.len() % PALETTE.len()];
                let name = take.name.clone().unwrap_or_else(|| format!("Toma {n}.wav"));
                let title: String = name.trim_end_matches(".wav").to_string();
                let right = take.stereo.then_some(take.r);
                cx.project.files.push(AudioFile::new(fid, &name, color, take.rate, take.l, right));
                let Some(tid) = tid else { continue };
                let need = ((start + dur) / cx.project.bar_len()).ceil() as u32;
                cx.project.bars = cx.project.bars.max(need.min(crate::core::project::MAX_BARS));
                let cid = cx.project.alloc_id();
                let extra = cx.project.alloc_id();
                let tr = cx.project.track_mut(tid).ok_or("pista inexistente")?;
                if let Some((s, e)) = punch {
                    punch_cut(tr, start, start + dur.min(e - s), extra);
                }
                tr.clips.push(Clip { id: cid, title, file: fid, start, offset, len: dur, gain: 1.0, fade_in: 0.0, fade_out: 0.0, group: None, vol_env: Default::default(), pan_env: Default::default(), fx_slots: vec![], takes: loop_takes });
                done.push((tid, cid, tr.name.clone()));
            }
            cx.ctx.selected_clip = done.first().map(|d| (d.0, d.1));
            let note = if truncated { " · cortada en el tamaño máximo de un WAV" } else { "" };
            let lost = count - done.len();
            let note = if lost > 0 { format!("{note} · {lost} sin pista: quedaron en la lista de archivos") } else { note.to_string() };
            let note = match loop_takes {
                Some(t) => format!("{note} · {} tomas en bucle: clic en «Toma» para elegir", t.count(shortest as f64 / rate as f64)),
                None => note,
            };
            Ok(match done.as_slice() {
                [(_, _, name)] if count == 1 => format!("Toma grabada en «{name}» ({dur:.1} s){note}"),
                _ => format!("{count} tomas grabadas ({dur:.1} s){note}"),
            })
        }).category("Clip"))?;

        r.operator(op("add_track", "Añadir pista", |cx, _| {
            let n = cx.project.tracks.len() + 1;
            let id = cx.project.alloc_id();
            let color = PALETTE[(n - 1) % PALETTE.len()];
            cx.project.tracks.push(Track { id, name: format!("Audio {n}"), color, mute: false, solo: false, arm: false, fx: false, phase: false, input: 0, pan: 0.0, vol: 0.8, vol_env: Default::default(), pan_env: Default::default(), fx_slots: vec![], spatial: None, route: Default::default(), clips: vec![] });
            cx.ctx.selected_track = Some(id);
            Ok(format!("Nueva pista creada: P{n} (sincronizada con el mezclador)"))
        }).category("Multipista").shortcut("Ctrl+Q"))?;

        r.operator(op("drop_audio", "Soltar audio en la sesión", |cx, a| {
            // Fuentes: rutas de disco (se leen) y/o medios que ya están en la sesión.
            let paths: Vec<String> = a.get("paths").and_then(|v| v.as_array()).map(|v| v.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
            let files: Vec<u32> = a.get("files").and_then(|v| v.as_array()).map(|v| v.iter().filter_map(|x| x.as_u64().map(|n| n as u32)).collect()).unwrap_or_default();
            if paths.is_empty() && files.is_empty() {
                return Err("no hay archivos para añadir".into());
            }
            if paths.len() + files.len() > 32 {
                return Err("demasiados archivos a la vez (máximo 32)".into());
            }
            // «sequence»: todos uno tras otro en una sola pista; si no, una pista por archivo.
            let sequence = a.get("layout").and_then(|v| v.as_str()) == Some("sequence");
            let mut start = f(a, "time").unwrap_or(0.0).max(0.0);
            if cx.ctx.snap {
                start = snap_pos(cx.project, cx.ctx.snap_frames, start);
            }
            let mut target = u(a, "track").filter(|t| cx.project.track(*t).is_some());
            let mut shared_track: Option<u32> = None;
            let (mut ok, mut fails) = (0, vec![]);
            let sources: Vec<Result<u32, String>> = files.into_iter().map(Ok).chain(paths.into_iter().map(Err)).collect();
            for src in sources {
                let (fid, stem, color, dur) = match src {
                    Ok(fid) => match cx.project.file(fid) {
                        Some(f) => (fid, f.name.rsplit_once('.').map(|x| x.0).unwrap_or(&f.name).chars().take(24).collect::<String>(), f.color, f.duration()),
                        None => {
                            fails.push("el medio ya no existe".to_string());
                            continue;
                        }
                    },
                    Err(p) => {
                        let path = std::path::Path::new(&p);
                        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("audio").to_string();
                        let d = match audio_io::read(path) {
                            Ok(d) => d,
                            Err(e) => {
                                fails.push(format!("{name}: {e}"));
                                continue;
                            }
                        };
                        if cx.project.loaded_frames() + d.l.len() > audio_io::PROJECT_FRAMES_BUDGET {
                            fails.push(format!("{name}: no hay memoria suficiente para más audio"));
                            continue;
                        }
                        let fid = cx.project.alloc_id();
                        let color = PALETTE[cx.project.files.len() % PALETTE.len()];
                        let (src_channels, src_note) = (d.channels, d.note.clone());
                        let file = AudioFile::new(fid, &name, color, d.sample_rate, d.l, d.r);
                        let dur = file.duration();
                        cx.ctx.register_source(fid, path, file.version, src_channels, src_note);
                        cx.project.files.push(file);
                        (fid, path.file_stem().and_then(|n| n.to_str()).unwrap_or("Audio").chars().take(24).collect::<String>(), color, dur)
                    }
                };
                // La sesión crece (hasta MAX_BARS compases) para que el audio entre completo.
                let need = ((start + dur) / cx.project.bar_len()).ceil() as u32;
                cx.project.bars = cx.project.bars.max(need.min(crate::core::project::MAX_BARS));
                let tid = match if sequence { shared_track.or(target.take()) } else { target.take() } {
                    Some(t) => t,
                    None => {
                        let tid = cx.project.alloc_id();
                        cx.project.tracks.push(Track { id: tid, name: stem.clone(), color, mute: false, solo: false, arm: false, fx: false, phase: false, input: 0, pan: 0.0, vol: 0.8, vol_env: Default::default(), pan_env: Default::default(), fx_slots: vec![], spatial: None, route: Default::default(), clips: vec![] });
                        tid
                    }
                };
                shared_track = Some(tid);
                let len = dur.min(cx.project.session_len() - start).max(0.1);
                let cid = cx.project.alloc_id();
                if let Some(t) = cx.project.track_mut(tid) {
                    t.clips.push(Clip { id: cid, title: stem, file: fid, start, offset: 0.0, len, gain: 1.0, fade_in: 0.0, fade_out: 0.0, group: None, vol_env: Default::default(), pan_env: Default::default(), fx_slots: vec![], takes: None });
                }
                if sequence {
                    start += len;
                }
                cx.ctx.selected_track = Some(tid);
                cx.ctx.selected_clip = Some((tid, cid));
                ok += 1;
            }
            if ok == 0 {
                return Err(fails.join(" · "));
            }
            Ok(if fails.is_empty() { format!("{ok} archivo(s) añadido(s) a la sesión") } else { format!("{ok} añadido(s) · no se pudo abrir: {}", fails.join(" · ")) })
        }).category("Multipista"))?;

        r.operator(op("add_clip", "Insertar clip del archivo activo", |cx, a| {
            let file_id = u(a, "file").unwrap_or(cx.ctx.active_file);
            let file = cx.project.file(file_id).ok_or("No hay archivo activo")?;
            let (title, dur) = (file.name.trim_end_matches(".wav").to_string(), file.duration());
            let track = u(a, "track").or(cx.ctx.selected_track).or(cx.project.tracks.first().map(|t| t.id)).ok_or("Añade una pista primero")?;
            let session = cx.project.session_len();
            let mut start = f(a, "start").unwrap_or(cx.ctx.playhead).clamp(0.0, session);
            if cx.ctx.snap {
                start = snap_pos(cx.project, cx.ctx.snap_frames, start);
            }
            let len = dur.min(session - start).max(0.1);
            let id = cx.project.alloc_id();
            let t = cx.project.track_mut(track).ok_or("La pista no existe")?;
            if t.route.bus {
                return Err(format!("{} es un bus: no admite clips", t.name));
            }
            t.clips.push(Clip { id, title: title.clone(), file: file_id, start, offset: 0.0, len, gain: 1.0, fade_in: 0.0, fade_out: 0.0, group: None, vol_env: Default::default(), pan_env: Default::default(), fx_slots: vec![], takes: None });
            let tname = t.name.clone();
            cx.ctx.selected_clip = Some((track, id));
            Ok(format!("Clip «{title}» añadido a {tname} (no destructivo)"))
        }).category("Multipista"))?;

        r.operator(op("move_clip", "Mover clip", |cx, a| {
            let (tid, cid) = sel_clip(cx, a)?;
            let session = cx.project.session_len();
            let to_track = u(a, "to_track").unwrap_or(tid);
            let mut start = f(a, "start").ok_or("falta el inicio")?;
            if cx.ctx.snap && !b(a, "free").unwrap_or(false) {
                start = snap_pos(cx.project, cx.ctx.snap_frames, start);
            }
            let src = cx.project.track_mut(tid).ok_or("pista inexistente")?;
            let idx = src.clips.iter().position(|c| c.id == cid).ok_or("clip inexistente")?;
            let mut clip = src.clips.remove(idx);
            clip.start = start.clamp(0.0, (session - clip.len).max(0.0));
            // Un bus no admite clips: si el destino es un bus, el clip se queda en su pista.
            let dest = if cx.project.track(to_track).is_some_and(|t| !t.route.bus) { to_track } else { tid };
            let dst = cx.project.track_mut(dest).ok_or("pista inexistente")?;
            let dst_id = dst.id;
            dst.clips.push(clip);
            dst.clips.sort_by(|x, y| x.start.total_cmp(&y.start));
            cx.ctx.selected_clip = Some((dst_id, cid));
            Ok("Clip movido".into())
        }).category("Clip"))?;

        r.operator(op("split", "Dividir clips en el cabezal", |cx, a| {
            let at = f(a, "time").unwrap_or(cx.ctx.playhead);
            let targets: Vec<(u32, u32)> = match (u(a, "track"), u(a, "clip")) {
                (Some(t), Some(c)) => vec![(t, c)],
                _ => cx.project.tracks.iter().flat_map(|t| t.clips.iter().map(move |c| (t.id, c.id))).collect(),
            };
            let all = u(a, "clip").is_none();
            let mut n = 0;
            // Mapa audio dividido -> su parte derecha, para dividir también el video enlazado.
            let mut done: Vec<(u32, u32)> = vec![];
            for (t, c) in targets {
                if let Some(new_id) = split_clip(cx, t, c, at) {
                    n += 1;
                    done.push((c, new_id));
                }
            }
            let mut rights: Vec<u32> = done.iter().map(|d| d.1).collect();
            let vids: Vec<(u32, Option<u32>)> = cx.project.video_clips.iter().filter(|v| at > v.start && at < v.end()).filter_map(|v| match cx.project.linked_audio(v).and_then(|ac| done.iter().find(|d| d.0 == ac)) {
                Some(d) => Some((v.id, Some(d.1))),
                None if all => Some((v.id, None)),
                None => None,
            }).collect();
            for (vid, right_audio) in vids {
                let mode = match right_audio {
                    Some(id) => super::video::AudioSplit::Done(id),
                    None => super::video::AudioSplit::Do,
                };
                if let Some(r) = super::video::split_video(cx, vid, at, mode) {
                    n += 1;
                    // La parte derecha del audio ya está en `rights`; solo se suma el video.
                    rights.push(r[0]);
                }
            }
            super::video::regroup_rights(cx, &rights);
            if n == 0 {
                return Err("Coloca el cabezal sobre un clip para dividirlo".into());
            }
            Ok(format!("Cuchilla: {n} clip(s) dividido(s) sin alterar el original"))
        }).category("Clip").shortcut("S"))?;

        r.operator(op("delete_clip", "Quitar clip", |cx, a| {
            let (t, c) = sel_clip(cx, a)?;
            let tr = cx.project.track_mut(t).ok_or("pista inexistente")?;
            tr.clips.retain(|x| x.id != c);
            cx.ctx.selected_clip = None;
            Ok("Clip quitado de la sesión (el archivo sigue intacto)".into())
        }).category("Clip"))?;

        // ---- Buses, salidas y envíos (Issue #5) ----
        // Un bus es una pista sin clips: suma lo que se le rutea o envía, lo procesa con su cadena
        // de efectos y su fader/paneo, y sale al master o a otro bus.
        r.operator(op("add_bus", "Añadir bus", |cx, _| {
            let k = cx.project.tracks.iter().filter(|t| t.route.bus).count() + 1;
            if cx.project.tracks.len() >= 256 {
                return Err("demasiadas pistas".into());
            }
            let n = cx.project.tracks.len() + 1;
            let id = cx.project.alloc_id();
            let color = PALETTE[(n - 1) % PALETTE.len()];
            cx.project.tracks.push(Track { id, name: format!("Bus {k}"), color, mute: false, solo: false, arm: false, fx: true, phase: false, input: 0, pan: 0.0, vol: 0.8, vol_env: Default::default(), pan_env: Default::default(), fx_slots: vec![], spatial: None, route: Route { bus: true, ..Default::default() }, clips: vec![] });
            cx.ctx.selected_track = Some(id);
            Ok(format!("Bus «Bus {k}» creado: rutea pistas a él o envíales señal"))
        }).category("Mezcla"))?;
        r.operator(op("remove_bus", "Quitar bus", |cx, a| {
            let id = u(a, "track").or(cx.ctx.selected_track).ok_or("Selecciona un bus")?;
            let t = cx.project.track(id).ok_or("pista inexistente")?;
            if !t.route.bus {
                return Err(format!("{} no es un bus", t.name));
            }
            let name = t.name.clone();
            cx.project.tracks.retain(|x| x.id != id);
            // Lo que iba a ese bus vuelve al master / deja de enviarle.
            for x in &mut cx.project.tracks {
                if x.route.output == Some(id) {
                    x.route.output = None;
                }
                x.route.sends.retain(|s| s.bus != id);
            }
            if cx.ctx.selected_track == Some(id) {
                cx.ctx.selected_track = None;
            }
            Ok(format!("Bus «{name}» quitado"))
        }).category("Mezcla"))?;
        // Salida de una pista o bus: {"track", "output": id del bus | null (master)}.
        r.operator(op("set_output", "Ruta de salida de la pista", |cx, a| {
            let id = u(a, "track").or(cx.ctx.selected_track).ok_or("Selecciona una pista")?;
            let to = match a.get("output") {
                None | Some(Value::Null) => None,
                Some(v) => Some(v.as_u64().filter(|n| *n <= u32::MAX as u64).ok_or("bus inválido")? as u32),
            };
            if let Some(b) = to {
                if !cx.project.track(b).is_some_and(|t| t.route.bus) {
                    return Err("el destino no es un bus".into());
                }
                if cx.project.route_would_cycle(id, b) {
                    return Err("esa ruta crearía un ciclo (el bus acabaría mandándose señal a sí mismo)".into());
                }
            }
            let t = cx.project.track_mut(id).ok_or("pista inexistente")?;
            t.route.output = to;
            let name = t.name.clone();
            let dest = to.and_then(|b| cx.project.track(b)).map(|b| b.name.clone()).unwrap_or_else(|| "Master".into());
            Ok(format!("{name}: sale a {dest}"))
        }).category("Mezcla"))?;
        // Envío de una pista a un bus: {"track", "bus", "level"?: 0..1, "pre"?: bool, "remove"?: true}.
        r.operator(op("set_send", "Ajustar envío a un bus", |cx, a| {
            let id = u(a, "track").or(cx.ctx.selected_track).ok_or("Selecciona una pista")?;
            let bus = u(a, "bus").ok_or("falta el bus")?;
            if !cx.project.track(bus).is_some_and(|t| t.route.bus) {
                return Err("el destino no es un bus".into());
            }
            let remove = b(a, "remove") == Some(true);
            if !remove && cx.project.route_would_cycle(id, bus) {
                return Err("ese envío crearía un ciclo (el bus acabaría mandándose señal a sí mismo)".into());
            }
            let bus_name = cx.project.track(bus).map(|t| t.name.clone()).unwrap_or_default();
            let t = cx.project.track_mut(id).ok_or("pista inexistente")?;
            if remove {
                t.route.sends.retain(|s| s.bus != bus);
                return Ok(format!("{}: sin envío a {bus_name}", t.name));
            }
            let i = match t.route.sends.iter().position(|s| s.bus == bus) {
                Some(i) => i,
                None => {
                    if t.route.sends.len() >= MAX_SENDS {
                        return Err(format!("máximo {MAX_SENDS} envíos por pista"));
                    }
                    t.route.sends.push(Send { bus, level: 0.6, pre: false });
                    t.route.sends.len() - 1
                }
            };
            let s = &mut t.route.sends[i];
            if let Some(l) = f(a, "level") {
                if !l.is_finite() {
                    return Err("nivel inválido".into());
                }
                s.level = l.clamp(0.0, 1.0) as f32;
            }
            if let Some(p) = b(a, "pre") {
                s.pre = p;
            }
            Ok(format!("{}: envío a {bus_name} {} · {}", t.name, dsp::fmt_db(dsp::fader_db(s.level)), if s.pre { "pre-fader" } else { "post-fader" }))
        }).category("Mezcla"))?;

        r.operator(op("set_track", "Ajustar pista", |cx, a| {
            let id = u(a, "track").or(cx.ctx.selected_track).ok_or("Selecciona una pista")?;
            let playhead = cx.ctx.playhead;
            let t = cx.project.track_mut(id).ok_or("pista inexistente")?;
            let field = s(a, "field").ok_or("falta el campo")?;
            let toggle = |x: &mut bool| {
                *x = b(a, "value").unwrap_or(!*x);
                *x
            };
            if t.route.bus && matches!(field, "solo" | "arm") {
                return Err(format!("{} es un bus: no tiene solo ni grabación", t.name));
            }
            let msg = match field {
                "mute" => format!("{}: mute {}", t.name, if toggle(&mut t.mute) { "ON" } else { "OFF" }),
                "solo" => format!("{}: solo {}", t.name, if toggle(&mut t.solo) { "ON" } else { "OFF" }),
                "arm" => format!("{}: grabación {}", t.name, if toggle(&mut t.arm) { "armada" } else { "desarmada" }),
                "fx" => format!("{}: inserciones {}", t.name, if toggle(&mut t.fx) { "ON" } else { "en bypass" }),
                "phase" => format!("{}: fase {}", t.name, if toggle(&mut t.phase) { "invertida" } else { "normal" }),
                "vol" => {
                    let v = f(a, "value").ok_or("falta valor")?.clamp(0.0, 1.0) as f32;
                    // Con envolvente, mover el fader edita el nodo bajo el cabezal (el fader sigue a la línea).
                    if t.vol_env.is_empty() {
                        t.vol = v;
                    } else {
                        t.vol_env.set_node(playhead, v, 0.05);
                    }
                    format!("{}: {}", t.name, dsp::fmt_db(dsp::fader_db(v)))
                }
                "pan" => {
                    let v = f(a, "value").ok_or("falta valor")?.clamp(-100.0, 100.0) as f32;
                    if t.pan_env.is_empty() {
                        t.pan = v;
                    } else {
                        t.pan_env.set_node(playhead, v, 0.05);
                    }
                    format!("{}: paneo {:.0}", t.name, v)
                }
                "color" => {
                    let arr = a.get("value").and_then(|v| v.as_array()).ok_or("falta el color [r,g,b]")?;
                    let c: Vec<u8> = arr.iter().filter_map(|x| x.as_u64().filter(|n| *n <= 255).map(|n| n as u8)).collect();
                    if c.len() != 3 || arr.len() != 3 {
                        return Err("color inválido: se esperan 3 valores 0–255".into());
                    }
                    t.color = [c[0], c[1], c[2]];
                    format!("{}: color cambiado", t.name)
                }
                "input" => {
                    let n = f(a, "value").ok_or("falta el canal")?;
                    if !(0.0..=32.0).contains(&n) {
                        return Err("canal de entrada fuera de rango (0–32)".into());
                    }
                    t.input = n as u8;
                    if t.input == 0 { format!("{}: entrada automática (1+2)", t.name) } else { format!("{}: entrada canal {}", t.name, t.input) }
                }
                "name" => {
                    t.name = s(a, "value").ok_or("falta valor")?.to_string();
                    format!("Pista renombrada: {}", t.name)
                }
                other => return Err(format!("campo desconocido: {other}")),
            };
            Ok(msg)
        }).category("Mezcla"))?;

        r.operator(op("set_clip", "Ajustar clip", |cx, a| {
            let c = clip_mut(cx, a)?;
            if let Some(g) = f(a, "gain_db") {
                c.gain = if g <= -96.0 { 0.0 } else { dsp::db_to_lin(g) as f32 };
            }
            if let Some(v) = f(a, "fade_in") {
                c.fade_in = v.clamp(0.0, c.len);
            }
            if let Some(v) = f(a, "fade_out") {
                c.fade_out = v.clamp(0.0, c.len);
            }
            if let Some(v) = s(a, "title") {
                c.title = v.to_string();
            }
            Ok(format!("Clip «{}» ajustado", c.title))
        }).category("Clip"))?;

        r.operator(op("set_clip_take", "Elegir toma del clip", |cx, a| {
            let (t, cid) = sel_clip(cx, a)?;
            let c = cx.project.clip(t, cid).ok_or("clip inexistente")?;
            let file = cx.project.file(c.file).ok_or("archivo inexistente")?;
            let (cur, n) = c.take_index(file.duration()).ok_or("el clip no tiene tomas")?;
            let takes = c.takes.ok_or("el clip no tiene tomas")?;
            // `take` empieza en 1; sin él se pasa a la siguiente.
            let new = match u(a, "take") {
                Some(k) if k >= 1 && (k as usize) <= n => k as usize - 1,
                Some(_) => return Err(format!("el clip tiene {n} tomas")),
                None => (cur + 1) % n,
            };
            let offset = (c.offset + (new as f64 - cur as f64) * takes.len).max(0.0);
            cx.project.clip_mut(t, cid).ok_or("clip inexistente")?.offset = offset;
            Ok(format!("Toma {} de {n}", new + 1))
        }).category("Clip"))?;

        r.operator(op("clip_normalize", "Normalizar clip (no destructivo)", |cx, a| {
            let target_db = f(a, "target_db").unwrap_or(dsp::NORMALIZE_DEFAULT_DB);
            let (t, cid) = sel_clip(cx, a)?;
            let c = cx.project.clip(t, cid).ok_or("clip inexistente")?.clone();
            let file = cx.project.file(c.file).ok_or("archivo inexistente")?;
            let a0 = file.to_index(c.offset);
            let b0 = file.to_index(c.offset + c.len);
            let pk = dsp::peak(file, a0, b0).max(dsp::NORMALIZE_MIN_PEAK);
            let g = dsp::db_to_lin(target_db) / pk;
            let cm = cx.project.clip_mut(t, cid).ok_or("clip inexistente")?;
            cm.gain = g as f32;
            Ok(format!("Ganancia del clip {:+.1} dB (pico a {:.1} dBFS, archivo intacto)", dsp::lin_to_db(g), target_db))
        }).category("Clip"))?;

        r.operator(op("clip_fade_in", "Fundido de entrada del clip", |cx, a| {
            let len = f(a, "seconds").unwrap_or(CLIP_FADE_DEFAULT_S);
            let c = clip_mut(cx, a)?;
            c.fade_in = len.min(c.len);
            Ok(format!("Fundido de entrada de {:.1} s (no destructivo)", c.fade_in))
        }).category("Clip"))?;

        r.operator(op("clip_fade_out", "Fundido de salida del clip", |cx, a| {
            let len = f(a, "seconds").unwrap_or(CLIP_FADE_DEFAULT_S);
            let c = clip_mut(cx, a)?;
            c.fade_out = len.min(c.len);
            Ok(format!("Fundido de salida de {:.1} s (no destructivo)", c.fade_out))
        }).category("Clip"))?;

        r.operator(op("clip_silence", "Silenciar clip", |cx, a| {
            let c = clip_mut(cx, a)?;
            c.gain = 0.0;
            Ok(format!("Clip «{}» silenciado (-∞ dB)", c.title))
        }).category("Clip"))?;

        r.operator(op("set_master", "Ajustar master", |cx, a| {
            if let Some(v) = f(a, "vol") {
                cx.project.master_vol = v.clamp(0.0, 1.0) as f32;
            }
            if let Some(v) = f(a, "out_gain_db") {
                cx.project.out_gain_db = v.clamp(-24.0, 12.0) as f32;
            }
            Ok(format!("Master {} · salida {:+.1} dB", dsp::fmt_db(dsp::fader_db(cx.project.master_vol)), cx.project.out_gain_db))
        }).category("Mezcla"))?;

        r.operator(op("fx_toggle", "Activar/omitir efecto del bastidor", |cx, a| {
            let i = u(a, "slot").ok_or("falta el slot")? as usize;
            let slot = fx_chain(cx, a)?.get_mut(i).ok_or("slot inexistente")?;
            slot.enabled = !slot.enabled;
            Ok(format!("{}: {}", slot.name, if slot.enabled { "activado en cadena" } else { "en bypass" }))
        }).category("Efectos"))?;

        // Parámetros de un efecto. EQ: {"slot", "band", "on"?, "freq"?, "gain_db"?, "q"?}.
        // Compresor: {"slot", "threshold_db"?, "ratio"?, "attack_ms"?, "release_ms"?, "knee_db"?, "makeup_db"?}.
        // Limitador: {"slot", "ceiling_db"?, "lookahead_ms"?, "release_ms"?}.
        // Puerta: {"slot", "mode"? ("gate" | "expander"), "threshold_db"?, "hysteresis_db"?, "range_db"?,
        //          "ratio"?, "attack_ms"?, "release_ms"?, "hold_ms"?}.
        // EQ gráfico: {"slot", "bands" (10 | 20 | 30: empieza plano)} o {"slot", "band", "gain_db"}.
        // Filtro científico: {"slot", "mode"? ("low_pass" | "high_pass" | "band_pass" | "band_stop"),
        //          "design"? ("butterworth" | "chebyshev" | "bessel" | "elliptic"), "freq"?, "freq_hi"?,
        //          "order"?, "ripple_db"?, "atten_db"?}.
        // DeHummer: {"slot", "freq"?, "harmonics"?, "depth_db"?, "width_hz"?}.
        // Reducción adaptativa: {"slot", "reduction_db"?, "sensitivity"?}.
        // Filtro FFT: {"slot", "points": [[Hz, dB], …]} (reemplaza la curva).
        // Rechazo de banda: {"slot", "hum"? (Hz: pone la fundamental y sus armónicos)} o
        //          {"slot", "band", "on"?, "freq"?, "q"?, "depth_db"?}.
        // De-esser: {"slot", "mode"? ("split" | "wide"), "freq"?, "threshold_db"?, "ratio"?, "range_db"?,
        //            "attack_ms"?, "release_ms"?}.
        r.operator(op("fx_set", "Ajustar efecto del bastidor", |cx, a| {
            use crate::core::fx::{DeessMode, FxParams, GateMode};
            let i = u(a, "slot").ok_or("falta el slot")? as usize;
            let tempo = cx.project.tempo.max(20.0);
            let slot = fx_chain(cx, a)?.get_mut(i).ok_or("slot inexistente")?;
            let num = |k: &str| f(a, k).filter(|v| v.is_finite()).map(|v| v as f32);
            match &mut slot.params {
                FxParams::Eq(eq) => {
                    let bi = u(a, "band").ok_or("falta la banda")? as usize;
                    let band = eq.bands.get_mut(bi).ok_or("banda inexistente")?;
                    if let Some(v) = b(a, "on") {
                        band.on = v;
                    }
                    if let Some(v) = num("freq") {
                        band.freq = v;
                    }
                    if let Some(v) = num("gain_db") {
                        band.gain_db = v;
                    }
                    if let Some(v) = num("q") {
                        band.q = v;
                    }
                }
                FxParams::Graphic(p) => {
                    if let Some(n) = u(a, "bands") {
                        let n = n as usize;
                        if !crate::core::fx::GRAPHIC_SIZES.contains(&n) {
                            return Err("las bandas son 10, 20 o 30".into());
                        }
                        if n != p.gains.len() {
                            p.gains = vec![0.0; n];
                        }
                    } else {
                        let bi = u(a, "band").ok_or("falta la banda")? as usize;
                        let g = p.gains.get_mut(bi).ok_or("banda inexistente")?;
                        if let Some(v) = num("gain_db") {
                            *g = v;
                        }
                    }
                }
                FxParams::Dehum(p) => {
                    if let Some(v) = num("harmonics") {
                        p.harmonics = v.round().clamp(0.0, 255.0) as u8;
                    }
                    for (k, dst) in [("freq", &mut p.freq), ("depth_db", &mut p.depth_db), ("width_hz", &mut p.width_hz)] {
                        if let Some(v) = num(k) {
                            *dst = v;
                        }
                    }
                }
                // Retardo: {"slot", "time_ms"? | "beats"?, "repeats"?, "decay"?, "mix"?}; "beats" son
                // tiempos al tempo de la sesión (1 = negra).
                FxParams::Delay(p) => {
                    if let Some(v) = num("beats") {
                        p.time_ms = 60_000.0 / tempo * v;
                    }
                    if let Some(v) = num("repeats") {
                        p.repeats = v.round().clamp(0.0, 255.0) as u8;
                    }
                    for (k, dst) in [("time_ms", &mut p.time_ms), ("decay", &mut p.decay), ("mix", &mut p.mix)] {
                        if let Some(v) = num(k) {
                            *dst = v;
                        }
                    }
                }
                // Eco: {"slot", "time_ms"?, "feedback"?, "mix"?}.
                FxParams::Echo(p) => {
                    for (k, dst) in [("time_ms", &mut p.time_ms), ("feedback", &mut p.feedback), ("mix", &mut p.mix)] {
                        if let Some(v) = num(k) {
                            *dst = v;
                        }
                    }
                }
                // Reverberación: {"slot", "t60_s"?, "reduction_db"?}.
                FxParams::Dereverb(p) => {
                    for (k, dst) in [("t60_s", &mut p.t60_s), ("reduction_db", &mut p.reduction_db)] {
                        if let Some(v) = num(k) {
                            *dst = v;
                        }
                    }
                }
                FxParams::Adaptive(p) => {
                    for (k, dst) in [("reduction_db", &mut p.reduction_db), ("sensitivity", &mut p.sensitivity)] {
                        if let Some(v) = num(k) {
                            *dst = v;
                        }
                    }
                }
                FxParams::Fft(p) => {
                    let list = a.get("points").and_then(|v| v.as_array()).ok_or("faltan los puntos")?;
                    p.points = list
                        .iter()
                        .map(|q| Some(crate::core::fftfilter::CurvePoint { freq: q.get(0)?.as_f64()? as f32, db: q.get(1)?.as_f64()? as f32 }))
                        .collect::<Option<Vec<_>>>()
                        .ok_or("cada punto es [Hz, dB]")?;
                }
                FxParams::Scientific(p) => {
                    use crate::core::scifilter::{SciDesign, SciKind};
                    if let Some(m) = s(a, "mode") {
                        p.kind = SciKind::ALL.into_iter().find(|k| k.key() == m).ok_or_else(|| format!("tipo de filtro desconocido: {m}"))?;
                    }
                    if let Some(m) = s(a, "design") {
                        p.design = SciDesign::ALL.into_iter().find(|d| d.key() == m).ok_or_else(|| format!("aproximación desconocida: {m}"))?;
                    }
                    if let Some(v) = num("order") {
                        p.order = v.round().clamp(0.0, 255.0) as u8;
                    }
                    for (k, dst) in [("freq", &mut p.freq), ("freq_hi", &mut p.freq_hi), ("ripple_db", &mut p.ripple_db), ("atten_db", &mut p.atten_db)] {
                        if let Some(v) = num(k) {
                            *dst = v;
                        }
                    }
                }
                FxParams::Notch(p) => {
                    if let Some(v) = num("hum") {
                        p.set_hum(v);
                    } else {
                        let bi = u(a, "band").ok_or("falta la banda")? as usize;
                        let n = p.notches.get_mut(bi).ok_or("banda inexistente")?;
                        if let Some(v) = b(a, "on") {
                            n.on = v;
                        }
                        for (k, dst) in [("freq", &mut n.freq), ("q", &mut n.q), ("depth_db", &mut n.depth_db)] {
                            if let Some(v) = num(k) {
                                *dst = v;
                            }
                        }
                    }
                }
                FxParams::Comp(c) => {
                    for (k, dst) in [("threshold_db", &mut c.threshold_db), ("ratio", &mut c.ratio), ("attack_ms", &mut c.attack_ms), ("release_ms", &mut c.release_ms), ("knee_db", &mut c.knee_db), ("makeup_db", &mut c.makeup_db)] {
                        if let Some(v) = num(k) {
                            *dst = v;
                        }
                    }
                }
                FxParams::Gate(gp) => {
                    match s(a, "mode") {
                        Some("gate") => gp.mode = GateMode::Gate,
                        Some("expander") => gp.mode = GateMode::Expander,
                        Some(m) => return Err(format!("modo de puerta desconocido: {m}")),
                        None => {}
                    }
                    for (k, dst) in [("threshold_db", &mut gp.threshold_db), ("hysteresis_db", &mut gp.hysteresis_db), ("range_db", &mut gp.range_db), ("ratio", &mut gp.ratio), ("attack_ms", &mut gp.attack_ms), ("release_ms", &mut gp.release_ms), ("hold_ms", &mut gp.hold_ms)] {
                        if let Some(v) = num(k) {
                            *dst = v;
                        }
                    }
                }
                FxParams::Deesser(d) => {
                    match s(a, "mode") {
                        Some("split") => d.mode = DeessMode::Split,
                        Some("wide") => d.mode = DeessMode::Wide,
                        Some(m) => return Err(format!("modo de de-esser desconocido: {m}")),
                        None => {}
                    }
                    for (k, dst) in [("freq", &mut d.freq), ("threshold_db", &mut d.threshold_db), ("ratio", &mut d.ratio), ("range_db", &mut d.range_db), ("attack_ms", &mut d.attack_ms), ("release_ms", &mut d.release_ms)] {
                        if let Some(v) = num(k) {
                            *dst = v;
                        }
                    }
                }
                FxParams::Limiter(lp) => {
                    for (k, dst) in [("ceiling_db", &mut lp.ceiling_db), ("lookahead_ms", &mut lp.lookahead_ms), ("release_ms", &mut lp.release_ms)] {
                        if let Some(v) = num(k) {
                            *dst = v;
                        }
                    }
                }
            }
            slot.params.sanitize();
            Ok(format!("{}: {}", slot.name, slot.detail()))
        }).category("Efectos"))?;

        r.operator(op("fx_reset", "Restablecer efecto del bastidor", |cx, a| {
            let i = u(a, "slot").ok_or("falta el slot")? as usize;
            let slot = fx_chain(cx, a)?.get_mut(i).ok_or("slot inexistente")?;
            slot.params = slot.params.defaults();
            Ok(format!("{}: valores por defecto", slot.name))
        }).category("Efectos"))?;

        // Pila del bastidor (como los modificadores de Blender): agregar, quitar, mover y duplicar.
        r.operator(op("fx_add", "Agregar efecto al bastidor", |cx, a| {
            use crate::core::{catalog, fx::FxParams};
            let key = s(a, "kind").ok_or("falta el tipo de efecto")?;
            let params = FxParams::from_key(key).ok_or_else(|| {
                if catalog::entry(key).is_some() {
                    return format!("«{key}» es un proceso de Edición de Onda, no un efecto del bastidor");
                }
                let keys: Vec<&str> = catalog::effects().map(|e| e.key).collect();
                format!("efecto desconocido: {key} (hay: {})", keys.join(", "))
            })?;
            let slots = &mut fx_chain(cx, a)?;
            if slots.len() >= MAX_FX_SLOTS {
                return Err(format!("El bastidor admite hasta {MAX_FX_SLOTS} efectos"));
            }
            let name = fx_unique_name(slots, params.label());
            let at = u(a, "at").map_or(slots.len(), |v| (v as usize).min(slots.len()));
            slots.insert(at, FxSlot { name: name.clone(), enabled: true, params });
            // La cadena de una pista suena con su botón FX: agregar un efecto lo enciende.
            let target = fx_target(a)?;
            if let FxTarget::Track(tid) = target {
                if let Some(t) = cx.project.track_mut(tid) {
                    t.fx = true;
                }
            }
            Ok(format!("{name} agregado a {}", cx.project.chain_label(target)))
        }).category("Efectos"))?;

        r.operator(op("fx_remove", "Quitar efecto del bastidor", |cx, a| {
            let i = u(a, "slot").ok_or("falta el slot")? as usize;
            if i >= fx_chain(cx, a)?.len() {
                return Err("slot inexistente".into());
            }
            let s = fx_chain(cx, a)?.remove(i);
            Ok(format!("{} quitado del bastidor", s.name))
        }).category("Efectos"))?;

        r.operator(op("fx_move", "Mover efecto en el bastidor", |cx, a| {
            let i = u(a, "slot").ok_or("falta el slot")? as usize;
            let slots = &mut fx_chain(cx, a)?;
            if i >= slots.len() {
                return Err("slot inexistente".into());
            }
            // "to": posición final; o "delta": -1 sube, +1 baja.
            let to = match (u(a, "to"), f(a, "delta")) {
                (Some(t), _) => t as usize,
                (None, Some(d)) => (i as i64 + d as i64).max(0) as usize,
                _ => return Err("falta \"to\" o \"delta\"".into()),
            }
            .min(slots.len() - 1);
            if to == i {
                return Ok(String::new());
            }
            let s = slots.remove(i);
            let name = s.name.clone();
            slots.insert(to, s);
            Ok(format!("{name}: posición {} de {}", to + 1, slots.len()))
        }).category("Efectos"))?;

        r.operator(op("fx_duplicate", "Duplicar efecto del bastidor", |cx, a| {
            let i = u(a, "slot").ok_or("falta el slot")? as usize;
            let slots = &mut fx_chain(cx, a)?;
            let mut s = slots.get(i).cloned().ok_or("slot inexistente")?;
            if slots.len() >= MAX_FX_SLOTS {
                return Err(format!("El bastidor admite hasta {MAX_FX_SLOTS} efectos"));
            }
            s.name = fx_unique_name(slots, s.params.label());
            let name = s.name.clone();
            slots.insert(i + 1, s);
            Ok(format!("{name} (copia) agregado debajo"))
        }).category("Efectos"))?;
        Ok(())
    }
}

/// Quita de la pista lo que hay en [s, e): recorta, parte o elimina los clips que lo cruzan (el audio original no se toca).
/// `new_id` es el id para la mitad derecha si un clip queda partido en dos.
pub fn punch_cut(t: &mut Track, s: f64, e: f64, new_id: u32) {
    let mut out: Vec<Clip> = vec![];
    for c in t.clips.drain(..) {
        if c.end() <= s || c.start >= e {
            out.push(c);
            continue;
        }
        if c.start < s {
            let mut left = c.clone();
            left.len = s - c.start;
            left.fade_out = 0.0;
            left.vol_env = c.vol_env.split(s - c.start).0;
            left.pan_env = c.pan_env.split(s - c.start).0;
            out.push(left);
        }
        if c.end() > e {
            let mut right = c.clone();
            if c.start < s {
                right.id = new_id;
            }
            let cut = (e - c.start).max(0.0);
            right.start = e.max(c.start);
            right.offset = c.offset + cut.max(0.0);
            right.len = c.end() - right.start;
            right.fade_in = 0.0;
            right.vol_env = c.vol_env.split(cut).1;
            right.pan_env = c.pan_env.split(cut).1;
            out.push(right);
        }
    }
    t.clips = out;
}
