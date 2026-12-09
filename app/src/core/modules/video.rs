//! Video en la línea de tiempo: importar (pista de video + audio enlazado), quitar, mover y
//! avanzar por cuadro. Los clips de video viven en `Project::video_clips`; el archivo original
//! nunca se toca y el audio se extrae con ffmpeg externo a un medio normal de la sesión.

use super::{f, s, u};
use crate::api::{op, Addon, AddonManifest, Registrar, Stage, API_VERSION};
use crate::core::audio_io::PROJECT_FRAMES_BUDGET;
use crate::core::project::{AudioFile, Clip, Track, VideoClip, PALETTE, SESSION_RATE};
use crate::core::video;

pub struct VideoModule;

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
            cx.project.bars = cx.project.bars.max(need.min(1024));

            // Audio del video: medio nuevo + pista nueva + clip alineado al video.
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
                    cx.project.tracks.push(Track { id: tid, name: format!("{stem} · audio"), color, mute: false, solo: false, arm: false, fx: false, phase: false, pan: 0.0, vol: 0.8, clips: vec![Clip { id: cid, title: format!("{stem} (audio)"), file: fid, start, offset: 0.0, len, gain: 1.0, fade_in: 0.0, fade_out: 0.0 }] });
                    cx.ctx.selected_track = Some(tid);
                    audio_clip = Some(cid);
                }
            }

            let id = cx.project.alloc_id();
            cx.project.video_clips.push(VideoClip { id, title: stem, path: info.path.to_string_lossy().to_string(), start, offset: 0.0, len: info.duration, src_len: info.duration, fps: info.fps, width: info.width, height: info.height, codec: info.codec.clone(), audio_clip });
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
            let c = cx.project.video_clips.iter_mut().find(|c| c.id == id).ok_or("el clip de video ya no existe")?;
            new_start = new_start.clamp(0.0, (session - c.len).max(0.0));
            let delta = new_start - c.start;
            c.start = new_start;
            let linked = c.audio_clip;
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
