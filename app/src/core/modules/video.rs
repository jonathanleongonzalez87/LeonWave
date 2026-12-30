//! Video en la línea de tiempo: importar (pista de video + audio enlazado), quitar, mover y
//! avanzar por cuadro. Los clips de video viven en `Project::video_clips`; el archivo original
//! nunca se toca y el audio se extrae con ffmpeg externo a un medio normal de la sesión.

use super::{f, s, u};
use crate::api::{op, Addon, AddonManifest, Registrar, Stage, API_VERSION};
use crate::core::audio_io::PROJECT_FRAMES_BUDGET;
use crate::core::project::{AudioFile, Clip, Track, VideoClip, MAX_VIDEO_LANES, PALETTE, SESSION_RATE};
use crate::core::video;

pub struct VideoModule;

pub(super) enum AudioSplit {
    /// Dividir también el audio enlazado.
    Do,
    /// El audio ya se dividió: esta es su parte derecha.
    Done(u32),
}

/// Divide un clip de video en `at` (segundos de la sesión) junto con su audio enlazado.
pub(super) fn split_video(cx: &mut crate::api::OpCx, vid: u32, at: f64, audio: AudioSplit) -> Option<Vec<u32>> {
    let i = cx.project.video_clips.iter().position(|c| c.id == vid)?;
    let c = cx.project.video_clips[i].clone();
    let min = (1.0 / c.fps).max(0.01);
    if at <= c.start + min || at >= c.end() - min || cx.project.video_clips.len() >= 4096 {
        return None;
    }
    let linked = cx.project.linked_audio(&c);
    let right_audio = match (audio, linked) {
        (AudioSplit::Done(id), _) => Some(id),
        (AudioSplit::Do, Some(ac)) => {
            let track = cx.project.tracks.iter().find(|t| t.clips.iter().any(|x| x.id == ac)).map(|t| t.id);
            track.and_then(|t| super::multitrack::split_clip(cx, t, ac, at))
        }
        _ => None,
    };
    let left = at - c.start;
    let mut right = c.clone();
    right.id = cx.project.alloc_id();
    right.title = format!("{} (Parte 2)", c.title.trim_end_matches(" (Parte 2)"));
    right.start = at;
    right.offset = c.offset + left;
    right.len = c.len - left;
    right.audio_clip = right_audio;
    let mut rights = vec![right.id];
    rights.extend(right_audio);
    cx.project.video_clips[i].len = left;
    cx.project.video_clips.insert(i + 1, right);
    Some(rights)
}

/// Las partes derechas de una división forman grupos nuevos (una por cada grupo de origen),
/// para que mover la mitad izquierda no arrastre a la derecha.
pub(super) fn regroup_rights(cx: &mut crate::api::OpCx, rights: &[u32]) {
    let mut map: Vec<(u32, u32)> = vec![];
    for id in rights {
        let Some(old) = cx.project.group_of(*id) else { continue };
        let new = match map.iter().find(|m| m.0 == old) {
            Some(m) => m.1,
            None => {
                let n = cx.project.alloc_id();
                map.push((old, n));
                n
            }
        };
        for t in cx.project.tracks.iter_mut() {
            if let Some(c) = t.clips.iter_mut().find(|c| c.id == *id) {
                c.group = Some(new);
            }
        }
        if let Some(v) = cx.project.video_clips.iter_mut().find(|v| v.id == *id) {
            v.group = Some(new);
        }
    }
}

impl Addon for VideoModule {
    fn manifest(&self) -> AddonManifest {
        AddonManifest { id: "video".into(), name: "Video en la línea de tiempo".into(), version: "1.1.0".into(), api_version: API_VERSION, author: "LeonWave".into(), description: "Pista de video con su audio enlazado, reproducida con el cabezal (ffmpeg externo).".into(), permissions: vec![], stage: Stage::Core }
    }
    fn register(&self, r: &mut Registrar) -> Result<(), String> {
        // Encola el video: ffprobe y ffmpeg corren en un hilo (Issue #46). No toca el proyecto.
        r.operator(op("open", "Importar video a la línea de tiempo", |cx, a| {
            let path = s(a, "path").ok_or("falta la ruta del video")?;
            let path = video::validate_path(std::path::Path::new(path))?;
            video::find_tools()?;
            let start = f(a, "start").filter(|v| v.is_finite()).map(|v| v.clamp(0.0, 86_400.0));
            let n = cx.ctx.video_import.enqueue(&path, start, cx.ctx.playhead)?;
            Ok(if n > 1 { format!("Video en cola ({n} pendientes)") } else { "Importando video…".into() })
        }).ui_only().category("Video").desc("Importa un MP4/MOV/MKV a la pista de video y extrae su audio a una pista nueva, enlazados. Corre en segundo plano con ffmpeg externo; el archivo no se modifica."))?;

        // Aplica al proyecto el video ya procesado por el hilo: un solo paso deshacible.
        r.operator(op("apply", "Importar video a la línea de tiempo", |cx, _a| {
            let d = cx.ctx.video_import.pop_ready().ok_or("no hay ningún video listo")?;
            let info = d.info;
            // Primer video: al inicio. Los siguientes: en el cabezal (o donde se indique).
            let first = cx.project.video_clips.is_empty();
            let mut start = d.start.unwrap_or(if first { 0.0 } else { d.playhead });
            if cx.ctx.snap && !first {
                start = super::multitrack::snap_time(cx.project.session_len(), start);
            }
            let start = start.clamp(0.0, 86_400.0);
            if cx.project.video_clips.len() >= 4096 || cx.project.tracks.len() >= 1024 {
                return Err("demasiados clips o pistas en la sesión".into());
            }
            let stem: String = std::path::Path::new(&info.path).file_stem().and_then(|n| n.to_str()).unwrap_or("Video").chars().take(24).collect();

            // La sesión crece para que el video entre completo.
            let need = ((start + info.duration) / cx.project.bar_len()).ceil() as u32;
            cx.project.bars = cx.project.bars.max(need.min(crate::core::project::MAX_BARS));

            // Audio del video: medio nuevo + pista nueva + clip alineado al video.
            let gid = cx.project.alloc_id();
            let mut audio_clip = None;
            let mut audio_note = d.audio_note;
            if let Some((l, r)) = d.audio {
                // La memoria pudo llenarse mientras se extraía: se vuelve a comprobar.
                if l.len() > PROJECT_FRAMES_BUDGET.saturating_sub(cx.project.loaded_frames()) {
                    audio_note = " · sin audio: no hay memoria suficiente en la sesión".into();
                } else {
                    let fid = cx.project.alloc_id();
                    let color = PALETTE[cx.project.files.len() % PALETTE.len()];
                    let file = AudioFile::new(fid, &format!("{stem} (audio).wav"), color, SESSION_RATE, l, Some(r));
                    let dur = file.duration();
                    cx.project.files.push(file);
                    let tid = cx.project.alloc_id();
                    let cid = cx.project.alloc_id();
                    let len = dur.min(cx.project.session_len() - start).max(0.1);
                    cx.project.tracks.push(Track { id: tid, name: format!("{stem} · audio"), color, mute: false, solo: false, arm: false, fx: false, phase: false, input: 0, pan: 0.0, vol: 0.8, vol_env: Default::default(), pan_env: Default::default(), fx_slots: vec![], spatial: None, route: Default::default(), clips: vec![Clip { id: cid, title: format!("{stem} (audio)"), file: fid, start, offset: 0.0, len, gain: 1.0, fade_in: 0.0, fade_out: 0.0, group: Some(gid), vol_env: Default::default(), pan_env: Default::default(), fx_slots: vec![] }] });
                    cx.ctx.selected_track = Some(tid);
                    audio_clip = Some(cid);
                }
            }

            // Pista de video: la más baja donde no se solape con otro clip; si no hay, se crea una.
            let end = start + info.duration;
            let lane = (0..cx.project.lane_count().max(1)).find(|l| !cx.project.video_clips.iter().any(|c| c.lane == *l && c.start < end && c.end() > start));
            let lane = match lane {
                Some(l) => l,
                None if cx.project.lane_count() < MAX_VIDEO_LANES => cx.project.lane_count(),
                None => return Err("no hay lugar libre en las pistas de video".into()),
            };
            cx.project.video_lanes = cx.project.video_lanes.max(lane + 1);
            let id = cx.project.alloc_id();
            cx.project.video_clips.push(VideoClip { id, title: stem, path: info.path.to_string_lossy().to_string(), start, offset: 0.0, len: info.duration, src_len: info.duration, fps: info.fps, width: info.width, height: info.height, codec: info.codec.clone(), audio_clip, lane, group: audio_clip.map(|_| gid) });
            cx.ctx.selected_video_clip = Some(id);
            Ok(format!("Video importado en {start:.2} s: {}×{} a {:.3} fps, {:.1} s ({}){audio_note}", info.width, info.height, info.fps, info.duration, info.codec))
        }).category("Video"))?;

        r.operator(op("cancel_import", "Cancelar importación de video", |cx, _a| {
            cx.ctx.video_import.cancel_all();
            Ok(String::new())
        }).ui_only().category("Video"))?;

        r.operator(op("remove_clip", "Quitar clip de video", |cx, a| {
            let id = u(a, "clip").or(cx.ctx.selected_video_clip).ok_or("selecciona un clip de video")?;
            let i = cx.project.video_clips.iter().position(|c| c.id == id).ok_or("el clip de video ya no existe")?;
            let c = cx.project.video_clips.remove(i);
            if cx.ctx.selected_video_clip == Some(id) {
                cx.ctx.selected_video_clip = None;
            }
            Ok(format!("Clip de video «{}» quitado (su audio sigue en la sesión)", c.title))
        }).category("Video"))?;

        r.operator(op("move_clip", "Mover clip de video", |cx, a| {
            let id = u(a, "clip").or(cx.ctx.selected_video_clip).ok_or("selecciona un clip de video")?;
            let session = cx.project.session_len();
            let mut new_start = f(a, "start").ok_or("falta el inicio")?;
            if !new_start.is_finite() {
                return Err("inicio inválido".into());
            }
            if cx.ctx.snap {
                new_start = super::multitrack::snap_time(session, new_start);
            }
            let new_lane = u(a, "lane").map(|l| l.min(MAX_VIDEO_LANES - 1));
            if let Some(l) = new_lane {
                cx.project.video_lanes = cx.project.video_lanes.max(l + 1);
            }
            let c = cx.project.video_clips.iter_mut().find(|c| c.id == id).ok_or("el clip de video ya no existe")?;
            if let Some(l) = new_lane {
                c.lane = l;
            }
            new_start = new_start.clamp(0.0, (session - c.len).max(0.0));
            let delta = new_start - c.start;
            c.start = new_start;
            let vclone = c.clone();
            let linked = cx.project.linked_audio(&vclone);
            // El audio enlazado se mueve lo mismo, para que sigan sincronizados.
            if let Some(ac) = linked {
                for t in cx.project.tracks.iter_mut() {
                    if let Some(a) = t.clips.iter_mut().find(|c| c.id == ac) {
                        a.start = (a.start + delta).max(0.0);
                    }
                }
            }
            cx.ctx.selected_video_clip = Some(id);
            Ok("Video movido junto con su audio".into())
        }).category("Video"))?;

        r.operator(op("split", "Dividir video en el cabezal", |cx, a| {
            let at = f(a, "time").filter(|v| v.is_finite()).unwrap_or(cx.ctx.playhead);
            let ids: Vec<u32> = match u(a, "clip") {
                Some(c) => vec![c],
                None => cx.project.video_clips.iter().filter(|c| at > c.start && at < c.end()).map(|c| c.id).collect(),
            };
            let mut rights = vec![];
            let mut n = 0;
            for id in ids {
                if let Some(r) = split_video(cx, id, at, AudioSplit::Do) {
                    n += 1;
                    rights.extend(r);
                }
            }
            regroup_rights(cx, &rights);
            if n == 0 {
                return Err("Coloca el cabezal sobre un clip de video para dividirlo".into());
            }
            Ok(format!("Cuchilla: {n} clip(s) de video dividido(s) con su audio"))
        }).category("Video"))?;

        // Recorta el borde de un clip de video (y el de su audio enlazado, igual).
        r.operator(op("trim", "Recortar clip de video", |cx, a| {
            let id = u(a, "clip").or(cx.ctx.selected_video_clip).ok_or("selecciona un clip de video")?;
            let edge = s(a, "edge").ok_or("falta el borde")?;
            let mut time = f(a, "time").filter(|v| v.is_finite()).ok_or("falta el tiempo")?;
            if cx.ctx.snap {
                time = super::multitrack::snap_time(cx.project.session_len(), time);
            }
            let v = cx.project.video_clips.iter().find(|c| c.id == id).ok_or("el clip de video ya no existe")?.clone();
            let min = (1.0 / v.fps).max(0.05);
            let ac = cx.project.linked_audio(&v);
            let audio = ac.and_then(|ac| cx.project.tracks.iter().flat_map(|t| t.clips.iter()).find(|c| c.id == ac).cloned());
            let afile_len = audio.as_ref().and_then(|c| cx.project.file(c.file)).map(|f| f.duration());
            // delta = cuánto se mueve el borde (segundos).
            let delta = match edge {
                "start" => {
                    let lo = (-v.offset.min(audio.as_ref().map(|c| c.offset).unwrap_or(f64::MAX))).max(-v.start);
                    (time - v.start).clamp(lo, v.len - min)
                }
                "end" => {
                    let max_len = (v.src_len - v.offset).min(afile_len.zip(audio.as_ref()).map(|(d, c)| d - c.offset).unwrap_or(f64::MAX));
                    (time - v.start).clamp(min, max_len.max(min)) - v.len
                }
                _ => return Err("borde inválido".into()),
            };
            let apply = |start: &mut f64, offset: &mut f64, len: &mut f64| {
                if edge == "start" {
                    *start += delta;
                    *offset += delta;
                    *len -= delta;
                } else {
                    *len += delta;
                }
            };
            if let Some(c) = cx.project.video_clips.iter_mut().find(|c| c.id == id) {
                apply(&mut c.start, &mut c.offset, &mut c.len);
            }
            if let Some(ac) = ac {
                for t in cx.project.tracks.iter_mut() {
                    if let Some(c) = t.clips.iter_mut().find(|c| c.id == ac) {
                        apply(&mut c.start, &mut c.offset, &mut c.len);
                        if edge == "start" {
                            c.vol_env.shift_origin(delta);
                            c.pan_env.shift_origin(delta);
                        }
                        c.fade_in = c.fade_in.min(c.len);
                        c.fade_out = c.fade_out.min(c.len);
                    }
                }
            }
            cx.ctx.selected_video_clip = Some(id);
            Ok("Video recortado junto con su audio".into())
        }).category("Video"))?;

        r.operator(op("add_lane", "Añadir pista de video", |cx, _a| {
            if cx.project.lane_count() >= MAX_VIDEO_LANES {
                return Err(format!("máximo {MAX_VIDEO_LANES} pistas de video"));
            }
            cx.project.video_lanes = cx.project.lane_count() + 1;
            Ok(format!("Pista de video V{} creada", cx.project.video_lanes))
        }).category("Video").shortcut("Ctrl+Shift+Q"))?;

        r.operator(op("remove_lane", "Quitar pista de video vacía", |cx, _a| {
            let n = cx.project.lane_count();
            if n == 0 || cx.project.video_clips.iter().any(|c| c.lane == n - 1) {
                return Err("la última pista de video tiene clips: quítalos o muévelos antes".into());
            }
            cx.project.video_lanes = n - 1;
            Ok(format!("Pista de video V{n} quitada"))
        }).category("Video"))?;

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
