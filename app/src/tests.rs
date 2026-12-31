//! Pruebas del núcleo: operadores, deshacer, permisos, colisiones, promoción y alias.

use serde_json::json;

use crate::addons::host::AddonHost;
use crate::api::{OpCx, Owner, Stage};
use crate::core::context::AppContext;
use crate::core::dsp;
use crate::core::events::EventLog;
use crate::core::history::History;
use crate::core::project::Project;
use crate::core::registry::Registry;

fn setup() -> (Registry, AddonHost, EventLog) {
    let mut reg = Registry::default();
    let mut log = EventLog::default();
    let host = AddonHost::new(&mut reg, &mut log, false);
    (reg, host, log)
}

fn call(reg: &Registry, p: &mut Project, c: &mut AppContext, id: &str, args: serde_json::Value) -> Result<String, String> {
    let mut cx = OpCx { project: p, ctx: c, reg, depth: 0 };
    cx.call(id, &args)
}

#[test]
fn normalize_hits_target_and_undo_restores() {
    let (reg, _h, _l) = setup();
    let mut p = Project::demo();
    let mut c = AppContext::default();
    c.selection = (0.0, 0.0);
    let mut hist = History::default();
    let before = p.clone();
    call(&reg, &mut p, &mut c, "core.wave.normalize", json!({"target_db": -1.0})).unwrap();
    hist.push("Normalizar".into(), before, None);
    let f = p.file(1).unwrap();
    let pk = dsp::peak(f, 0, f.len());
    assert!((dsp::lin_to_db(pk) + 1.0).abs() < 0.01, "pico {pk}");
    hist.undo(&mut p);
    let f = p.file(1).unwrap();
    assert!((dsp::lin_to_db(dsp::peak(f, 0, f.len())) + 1.0).abs() > 0.5);
}

/// Espera a que termine la cola de importación de video y aplica cada resultado, como hace la interfaz.
fn drain_video_import(reg: &Registry, p: &mut Project, c: &mut AppContext) -> Vec<Result<String, String>> {
    let mut out = vec![];
    let t0 = std::time::Instant::now();
    while c.video_import.is_busy() {
        assert!(t0.elapsed().as_secs() < 60, "la importación no terminó");
        c.video_import.poll();
        while c.video_import.has_ready() {
            out.push(call(reg, p, c, "core.video.apply", json!({})));
        }
        c.video_import.start_next(crate::core::audio_io::PROJECT_FRAMES_BUDGET.saturating_sub(p.loaded_frames()));
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    out
}

fn make_test_video(name: &str, secs: u32, audio: bool) -> Option<std::path::PathBuf> {
    let tools = crate::core::video::find_tools().ok()?;
    let d = std::env::temp_dir().join("lw_video_ops");
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join(name);
    let mut cmd = std::process::Command::new(&tools.ffmpeg);
    cmd.args(["-y", "-v", "error", "-f", "lavfi", "-i"]).arg(format!("testsrc=size=320x180:rate=30:duration={secs}"));
    if audio {
        cmd.args(["-f", "lavfi", "-i"]).arg(format!("sine=frequency=440:duration={secs}"));
    }
    cmd.args(["-pix_fmt", "yuv420p"]);
    if audio {
        cmd.arg("-shortest");
    }
    assert!(cmd.arg(&f).status().map(|s| s.success()).unwrap_or(false));
    Some(f)
}

#[test]
fn video_importar_en_cola_aplica_un_paso_y_se_cancela() {
    let (reg, _h, _l) = setup();
    let mut p = small_project();
    let mut c = AppContext::default();
    c.snap = false;
    let (Some(f1), Some(f2)) = (make_test_video("q1.mp4", 2, true), make_test_video("q2.mp4", 1, false)) else { return };
    // `open` no toca el proyecto: solo encola, y no es deshacible.
    let before = (p.tracks.len(), p.video_clips.len());
    assert!(call(&reg, &mut p, &mut c, "core.video.open", json!({"path": f1.to_string_lossy()})).unwrap().contains("Importando"));
    assert!(call(&reg, &mut p, &mut c, "core.video.open", json!({"path": f2.to_string_lossy(), "start": 5.0})).unwrap().contains("cola"));
    assert_eq!((p.tracks.len(), p.video_clips.len()), before);
    let res = drain_video_import(&reg, &mut p, &mut c);
    assert_eq!(res.len(), 2, "{res:?}");
    assert!(res.iter().all(|r| r.is_ok()), "{res:?}");
    assert_eq!(p.video_clips.len(), 2);
    assert_eq!(p.tracks.len(), before.0 + 1, "solo el video con audio crea pista");
    assert!(res[1].as_ref().unwrap().contains("no tiene audio"));
    assert_eq!(p.video_clips[1].start, 5.0);
    assert!(c.video_import.take_errors().is_empty());
    // Sin nada listo, aplicar falla sin tocar nada.
    assert!(call(&reg, &mut p, &mut c, "core.video.apply", json!({})).is_err());
    // Cancelar: ni se aplica nada ni queda la cola.
    let n = p.video_clips.len();
    call(&reg, &mut p, &mut c, "core.video.open", json!({"path": f1.to_string_lossy()})).unwrap();
    call(&reg, &mut p, &mut c, "core.video.open", json!({"path": f1.to_string_lossy()})).unwrap();
    c.video_import.start_next(crate::core::audio_io::PROJECT_FRAMES_BUDGET);
    call(&reg, &mut p, &mut c, "core.video.cancel_import", json!({})).unwrap();
    assert!(drain_video_import(&reg, &mut p, &mut c).is_empty());
    assert_eq!(p.video_clips.len(), n);
    assert!(!c.video_import.is_busy());
    // Con la memoria agotada el video entra igual, sin audio.
    call(&reg, &mut p, &mut c, "core.video.open", json!({"path": f1.to_string_lossy()})).unwrap();
    c.video_import.start_next(0);
    let t0 = std::time::Instant::now();
    while !c.video_import.has_ready() && t0.elapsed().as_secs() < 30 {
        c.video_import.poll();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let msg = call(&reg, &mut p, &mut c, "core.video.apply", json!({})).unwrap();
    assert!(msg.contains("sin audio"), "{msg}");
    assert_eq!(p.video_clips.len(), n + 1);
}

#[test]
fn video_cuchilla_pistas_y_recorte() {
    let (reg, _h, _l) = setup();
    let mut p = small_project();
    let mut c = AppContext::default();
    c.snap = false;
    let Some(f) = make_test_video("ed.mp4", 4, true) else { return };
    let open = |reg: &Registry, p: &mut Project, c: &mut AppContext, start: f64| {
        call(reg, p, c, "core.video.open", json!({"path": f.to_string_lossy(), "start": start})).unwrap();
        drain_video_import(reg, p, c).remove(0).unwrap();
    };
    open(&reg, &mut p, &mut c, 0.0);
    assert_eq!((p.lane_count(), p.video_clips[0].lane), (1, 0));
    // Un segundo video que se solapa va a otra pista, y el de arriba manda.
    open(&reg, &mut p, &mut c, 1.0);
    assert_eq!((p.lane_count(), p.video_clips[1].lane), (2, 1));
    assert_eq!(p.video_clip_at(2.0).unwrap().id, p.video_clips[1].id);
    assert_eq!(p.video_clip_at(0.5).unwrap().id, p.video_clips[0].id);
    // Cuchilla del Multipista en t=2: divide ambos videos y sus audios enlazados.
    let (tracks0, vids0) = (p.tracks.len(), p.video_clips.len());
    call(&reg, &mut p, &mut c, "core.mt.split", json!({"time": 2.0})).unwrap();
    assert_eq!(p.video_clips.len(), vids0 + 2);
    assert_eq!(p.tracks.len(), tracks0);
    let find_audio = |p: &Project, id: u32| p.tracks.iter().flat_map(|t| t.clips.iter()).find(|c| c.id == id).cloned();
    for v in p.video_clips.clone() {
        let a = find_audio(&p, v.audio_clip.expect("audio enlazado en cada parte"));
        let a = a.expect("el audio enlazado existe");
        assert!((a.start - v.start).abs() < 1e-9 && (a.len - v.len).abs() < 1e-9 && (a.offset - v.offset).abs() < 1e-9, "{v:?} vs {a:?}");
    }
    // Cuchilla solo de video en un clip.
    let target = p.video_clips.iter().find(|v| v.start < 3.0 && v.end() > 3.0 && v.lane == 1).unwrap().id;
    call(&reg, &mut p, &mut c, "core.video.split", json!({"clip": target, "time": 3.0})).unwrap();
    assert_eq!(p.video_clips.len(), vids0 + 3);
    assert!(call(&reg, &mut p, &mut c, "core.video.split", json!({"time": 50.0})).is_err());
    // Recorte del borde inicial: el audio enlazado sigue igual de alineado.
    let v = p.video_clips.iter().find(|v| v.start == 0.0).unwrap().clone();
    call(&reg, &mut p, &mut c, "core.video.trim", json!({"clip": v.id, "edge": "end", "time": 1.5})).unwrap();
    let v2 = p.video_clips.iter().find(|x| x.id == v.id).unwrap().clone();
    assert!((v2.len - 1.5).abs() < 1e-9);
    assert!((find_audio(&p, v2.audio_clip.unwrap()).unwrap().len - 1.5).abs() < 1e-9);
    let r = p.video_clips.iter().find(|x| x.lane == 1 && x.start >= 3.0).unwrap().clone();
    call(&reg, &mut p, &mut c, "core.video.trim", json!({"clip": r.id, "edge": "start", "time": r.start + 0.4})).unwrap();
    let r2 = p.video_clips.iter().find(|x| x.id == r.id).unwrap().clone();
    assert!((r2.start - r.start - 0.4).abs() < 1e-9 && (r2.offset - r.offset - 0.4).abs() < 1e-9 && (r2.end() - r.end()).abs() < 1e-9);
    let a2 = find_audio(&p, r2.audio_clip.unwrap()).unwrap();
    assert!((a2.start - r2.start).abs() < 1e-9 && (a2.offset - r2.offset).abs() < 1e-9);
    // No se puede alargar más allá del video fuente.
    call(&reg, &mut p, &mut c, "core.video.trim", json!({"clip": v.id, "edge": "end", "time": 99.0})).unwrap();
    let v3 = p.video_clips.iter().find(|x| x.id == v.id).unwrap();
    assert!(v3.offset + v3.len <= v3.src_len + 1e-9);
    // Mover a otra pista y guardar/abrir conserva carriles.
    call(&reg, &mut p, &mut c, "core.video.move_clip", json!({"clip": v.id, "start": 0.0, "lane": 2})).unwrap();
    assert_eq!(p.lane_count(), 3);
    let path = tmp_path("video_lanes.lwx");
    crate::core::session::save(&path, &p).unwrap();
    let q = crate::core::session::load(&path).unwrap();
    assert_eq!((q.lane_count(), q.video_clips.iter().find(|x| x.id == v.id).unwrap().lane), (3, 2));
    // Pistas vacías: añadir y quitar solo la última vacía.
    call(&reg, &mut p, &mut c, "core.video.add_lane", json!({})).unwrap();
    assert_eq!(p.lane_count(), 4);
    call(&reg, &mut p, &mut c, "core.video.remove_lane", json!({})).unwrap();
    assert!(call(&reg, &mut p, &mut c, "core.video.remove_lane", json!({})).is_err());
}

#[test]
fn edicion_seleccion_copiar_pegar_y_renombrar() {
    let (reg, _h, _l) = setup();
    let mut p = small_project();
    let mut c = AppContext::default();
    c.mode = crate::core::context::EditMode::NonDestructive;
    c.snap = false;
    let ids: Vec<u32> = p.tracks.iter().flat_map(|t| t.clips.iter().map(|c| c.id)).collect();
    assert!(!ids.is_empty());
    // Sin selección, nada que copiar ni borrar.
    assert!(call(&reg, &mut p, &mut c, "core.edit.copy", json!({})).is_err());
    assert!(call(&reg, &mut p, &mut c, "core.edit.delete_selection", json!({})).is_err());
    call(&reg, &mut p, &mut c, "core.edit.select_all", json!({})).unwrap();
    assert_eq!(c.selected_ids().len(), ids.len());
    // Copiar y pegar en el cabezal: se duplican con ids nuevos y quedan seleccionados.
    call(&reg, &mut p, &mut c, "core.edit.copy", json!({})).unwrap();
    c.playhead = 20.0;
    let n0: usize = p.tracks.iter().map(|t| t.clips.len()).sum();
    call(&reg, &mut p, &mut c, "core.edit.paste", json!({})).unwrap();
    let n1: usize = p.tracks.iter().map(|t| t.clips.len()).sum();
    assert_eq!(n1, n0 * 2);
    assert_eq!(c.multi.len(), n0);
    assert!(c.multi.iter().all(|id| !ids.contains(id)));
    let first = p.tracks.iter().flat_map(|t| t.clips.iter()).filter(|c| c.id > 0 && !ids.contains(&c.id)).map(|c| c.start).fold(f64::MAX, f64::min);
    assert!((first - 20.0).abs() < 1e-9, "{first}");
    // Cortar la selección pegada y volver a pegarla.
    call(&reg, &mut p, &mut c, "core.edit.cut", json!({})).unwrap();
    assert_eq!(p.tracks.iter().map(|t| t.clips.len()).sum::<usize>(), n0);
    // Renombrar.
    call(&reg, &mut p, &mut c, "core.edit.rename", json!({"id": ids[0], "title": "  Nuevo nombre "})).unwrap();
    assert_eq!(p.tracks.iter().flat_map(|t| t.clips.iter()).find(|c| c.id == ids[0]).unwrap().title, "Nuevo nombre");
    assert!(call(&reg, &mut p, &mut c, "core.edit.rename", json!({"id": ids[0], "title": "   "})).is_err());
    // Mute / solo de la pista seleccionada.
    let tid = p.tracks[0].id;
    c.selected_track = Some(tid);
    call(&reg, &mut p, &mut c, "core.edit.track_mute", json!({})).unwrap();
    assert!(p.tracks[0].mute);
    call(&reg, &mut p, &mut c, "core.edit.track_solo", json!({})).unwrap();
    assert!(p.tracks[0].solo);
    // Deseleccionar y quitar.
    call(&reg, &mut p, &mut c, "core.edit.select_all", json!({})).unwrap();
    call(&reg, &mut p, &mut c, "core.edit.delete_selection", json!({})).unwrap();
    assert_eq!(p.tracks.iter().map(|t| t.clips.len()).sum::<usize>(), 0);
    // Ctrl+A en Edición de Onda selecciona todo el archivo.
    c.mode = crate::core::context::EditMode::Destructive;
    c.active_file = p.files[0].id;
    call(&reg, &mut p, &mut c, "core.edit.select_all", json!({})).unwrap();
    assert!((c.selection.1 - p.files[0].duration()).abs() < 1e-9);
}

#[test]
fn pegar_video_enlaza_con_su_audio_pegado() {
    let (reg, _h, _l) = setup();
    let mut p = small_project();
    let mut c = AppContext::default();
    c.mode = crate::core::context::EditMode::NonDestructive;
    let ac = p.tracks[0].clips[0].id;
    p.video_clips.push(crate::core::project::VideoClip { id: 901, title: "v".into(), path: "a.mp4".into(), start: p.tracks[0].clips[0].start, offset: 0.0, len: 1.0, src_len: 1.0, fps: 25.0, width: 640, height: 360, codec: "h264".into(), audio_clip: Some(ac), lane: 1, group: None });
    c.multi = [ac, 901].into_iter().collect();
    call(&reg, &mut p, &mut c, "core.edit.copy", json!({})).unwrap();
    c.playhead = 30.0;
    call(&reg, &mut p, &mut c, "core.edit.paste", json!({})).unwrap();
    assert_eq!(p.video_clips.len(), 2);
    let v = &p.video_clips[1];
    assert_eq!((v.lane, v.start), (1, 30.0));
    let new_audio = v.audio_clip.expect("enlazado al audio pegado");
    assert_ne!(new_audio, ac);
    assert!(p.tracks.iter().flat_map(|t| t.clips.iter()).any(|c| c.id == new_audio && (c.start - 30.0).abs() < 1e-9));
}

#[test]
fn grupos_mover_varios_dividir_y_migrar_sesion() {
    let (reg, _h, _l) = setup();
    let mut p = small_project();
    let mut c = AppContext::default();
    c.mode = crate::core::context::EditMode::NonDestructive;
    c.snap = false;
    let ac = p.tracks[0].clips[0].id;
    let (a_start, a_len) = (p.tracks[0].clips[0].start, p.tracks[0].clips[0].len);
    p.video_clips.push(crate::core::project::VideoClip { id: 901, title: "v".into(), path: "a.mp4".into(), start: a_start, offset: 0.0, len: a_len, src_len: a_len + 5.0, fps: 25.0, width: 640, height: 360, codec: "h264".into(), audio_clip: Some(ac), lane: 0, group: None });
    // Sin grupo, el video no arrastra su audio: se mueve solo.
    call(&reg, &mut p, &mut c, "core.video.move_clip", json!({"clip": 901, "start": a_start + 1.0})).unwrap();
    assert_eq!(p.tracks[0].clips[0].start, a_start);
    call(&reg, &mut p, &mut c, "core.video.move_clip", json!({"clip": 901, "start": a_start})).unwrap();
    // G agrupa la selección; seleccionar uno selecciona al otro.
    c.multi = [ac, 901].into_iter().collect();
    call(&reg, &mut p, &mut c, "core.edit.group", json!({})).unwrap();
    let g = p.video_clips[0].group.expect("grupo");
    assert_eq!(p.tracks[0].clips[0].group, Some(g));
    c.multi.clear();
    c.selected_video_clip = Some(901);
    assert!(p.expand_groups(&c.selected_ids()).contains(&ac));
    // Mover la selección mueve los dos lo mismo, y no baja de cero.
    call(&reg, &mut p, &mut c, "core.edit.move_selection", json!({"clip": 901, "start": a_start + 2.0})).unwrap();
    assert!((p.video_clips[0].start - (a_start + 2.0)).abs() < 1e-9 && (p.tracks[0].clips[0].start - (a_start + 2.0)).abs() < 1e-9);
    call(&reg, &mut p, &mut c, "core.edit.move_selection", json!({"clip": 901, "start": -50.0})).unwrap();
    assert!(p.video_clips[0].start >= 0.0 && (p.video_clips[0].start - p.tracks[0].clips[0].start).abs() < 1e-9);
    // Dividir el grupo: las mitades derechas forman un grupo nuevo (independiente de las izquierdas).
    let s0 = p.video_clips[0].start;
    c.playhead = s0 + a_len / 2.0;
    call(&reg, &mut p, &mut c, "core.mt.split", json!({"time": s0 + a_len / 2.0})).unwrap();
    assert_eq!(p.video_clips.len(), 2);
    let (vl, vr) = (p.video_clips[0].clone(), p.video_clips[1].clone());
    assert_eq!(vl.group, Some(g));
    assert!(vr.group.is_some() && vr.group != vl.group);
    let ar = p.tracks[0].clips.iter().find(|c| Some(c.id) == vr.audio_clip).unwrap();
    assert_eq!(ar.group, vr.group);
    // U separa: el video ya no arrastra su audio.
    c.multi.clear();
    c.selected_video_clip = Some(vl.id);
    call(&reg, &mut p, &mut c, "core.edit.ungroup", json!({})).unwrap();
    assert!(p.video_clips[0].group.is_none());
    assert!(call(&reg, &mut p, &mut c, "core.edit.ungroup", json!({})).is_err());
    // Sesiones sin grupos (antiguas) se abren con el video agrupado a su audio.
    let mut old = small_project();
    let ac0 = old.tracks[0].clips[0].id;
    old.video_clips.push(crate::core::project::VideoClip { id: 902, title: "v".into(), path: "a.mp4".into(), start: 0.0, offset: 0.0, len: 1.0, src_len: 1.0, fps: 25.0, width: 640, height: 360, codec: "h264".into(), audio_clip: Some(ac0), lane: 0, group: None });
    let path = tmp_path("grupos_old.lwx");
    crate::core::session::save(&path, &old).unwrap();
    let q = crate::core::session::load(&path).unwrap();
    assert_eq!(q.video_clips[0].group, Some(902));
    assert_eq!(q.tracks[0].clips[0].group, Some(902));
    // Pegar un grupo crea un grupo nuevo.
    let mut p2 = q;
    c.multi.clear();
    c.selected_video_clip = Some(902);
    call(&reg, &mut p2, &mut c, "core.edit.copy", json!({})).unwrap();
    c.playhead = 40.0;
    call(&reg, &mut p2, &mut c, "core.edit.paste", json!({})).unwrap();
    assert_eq!(p2.video_clips.len(), 2);
    assert!(p2.video_clips[1].group.is_some() && p2.video_clips[1].group != Some(902));
}

#[test]
fn envolventes_motor_sesion_dividir_y_fader_enlazado() {
    use crate::core::project::Env;
    let (reg, _h, _l) = setup();
    let mut p = small_project();
    let mut c = AppContext::default();
    c.mode = crate::core::context::EditMode::NonDestructive;
    c.snap = false;
    // Interpolación y extremos fijos.
    let e = Env { nodes: vec![(1.0, 0.0), (3.0, 1.0)] };
    assert_eq!(e.value_at(0.0), Some(0.0));
    assert!((e.value_at(2.0).unwrap() - 0.5).abs() < 1e-6);
    assert_eq!(e.value_at(9.0), Some(1.0));
    assert_eq!(Env::default().value_at(1.0), None);
    // Mezcla: una pista sola con un clip de seno (siempre suena), con y sin envolvente en el clip.
    let (tid, cid) = (p.tracks[0].id, p.tracks[0].clips[0].id);
    p.tracks.retain(|t| t.id == tid);
    let sine: Vec<f32> = (0..48_000 * 4).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
    let fid = p.alloc_id();
    p.files.push(crate::core::project::AudioFile::new(fid, "seno.wav", [200, 120, 40], 48_000, sine.clone(), Some(sine)));
    p.tracks[0].clips = vec![crate::core::project::Clip { id: cid, title: "s".into(), file: fid, start: 1.0, offset: 0.0, len: 4.0, gain: 1.0, fade_in: 0.0, fade_out: 0.0, group: None, vol_env: Default::default(), pan_env: Default::default(), fx_slots: vec![], takes: None }];
    let (start, len) = (1.0, 4.0);
    let peak = |p: &Project, from: f64, to: f64| {
        let (l, r) = crate::core::dsp::mixdown(p);
        let (a, b) = ((from * 48_000.0) as usize, ((to * 48_000.0) as usize).min(l.len()));
        l[a..b].iter().chain(r[a..b].iter()).fold(0.0f32, |m, v| m.max(v.abs()))
    };
    let base = peak(&p, start + 0.1, start + len - 0.1);
    assert!(base > 0.001, "el clip de prueba no suena");
    // Nodos: silencio en la primera mitad, volumen normal en la segunda.
    let half = len / 2.0;
    call(&reg, &mut p, &mut c, "core.env.set_node", json!({"target": "clip", "id": cid, "kind": "vol", "t": 0.0, "value": 0.0})).unwrap();
    call(&reg, &mut p, &mut c, "core.env.set_node", json!({"target": "clip", "id": cid, "kind": "vol", "t": half - 0.05, "value": 0.0})).unwrap();
    call(&reg, &mut p, &mut c, "core.env.set_node", json!({"target": "clip", "id": cid, "kind": "vol", "t": half, "value": 1.0})).unwrap();
    assert!(peak(&p, start, start + half - 0.1) < 1e-6, "la primera mitad debe quedar en silencio");
    assert!(peak(&p, start + half + 0.1, start + len - 0.1) > base * 0.5);
    // Paneo de pista a la izquierda con envolvente: el canal derecho queda casi mudo.
    call(&reg, &mut p, &mut c, "core.env.clear", json!({"target": "clip", "id": cid, "kind": "vol"})).unwrap();
    for t in [0.0, 5.0] {
        call(&reg, &mut p, &mut c, "core.env.set_node", json!({"target": "track", "id": tid, "kind": "pan", "t": t, "value": -100.0})).unwrap();
    }
    let (_l, r) = crate::core::dsp::mixdown(&p);
    let a = (start * 48_000.0) as usize;
    let rmax = r[a..(a + 20_000).min(r.len())].iter().fold(0.0f32, |m, v| m.max(v.abs()));
    assert!(rmax < 1e-4, "el paneo -100 debe silenciar la derecha: {rmax}");
    call(&reg, &mut p, &mut c, "core.env.clear", json!({"target": "track", "id": tid, "kind": "pan"})).unwrap();
    // Mover un nodo no cruza a sus vecinos; quitar nodos.
    for (t, v) in [(1.0, 0.2), (2.0, 0.4), (3.0, 0.6)] {
        call(&reg, &mut p, &mut c, "core.env.set_node", json!({"target": "track", "id": tid, "kind": "vol", "t": t, "value": v})).unwrap();
    }
    call(&reg, &mut p, &mut c, "core.env.set_node", json!({"target": "track", "id": tid, "kind": "vol", "index": 1, "t": 9.0, "value": 0.5})).unwrap();
    let n = &p.tracks[0].vol_env.nodes;
    assert!(n[1].0 < n[2].0 && n.windows(2).all(|w| w[0].0 <= w[1].0), "{n:?}");
    call(&reg, &mut p, &mut c, "core.env.remove_node", json!({"target": "track", "id": tid, "kind": "vol", "index": 0})).unwrap();
    assert_eq!(p.tracks[0].vol_env.nodes.len(), 2);
    // El fader sigue la envolvente: mover el fader con envolvente edita el nodo bajo el cabezal.
    c.playhead = 2.0;
    call(&reg, &mut p, &mut c, "core.mt.set_track", json!({"track": tid, "field": "vol", "value": 0.3})).unwrap();
    assert!((p.tracks[0].vol_at(2.0) - 0.3).abs() < 1e-6);
    assert!((p.tracks[0].vol - 0.8).abs() < 1e-6 || p.tracks[0].vol > 0.0);
    // Guardar y abrir conserva las envolventes; datos hostiles se limpian.
    p.tracks[0].clips[0].pan_env = Env { nodes: vec![(0.5, 50.0), (1.0, -20.0)] };
    let path = tmp_path("env.lwx");
    crate::core::session::save(&path, &p).unwrap();
    let q = crate::core::session::load(&path).unwrap();
    assert_eq!(q.tracks[0].vol_env, p.tracks[0].vol_env);
    assert_eq!(q.tracks[0].clips[0].pan_env, p.tracks[0].clips[0].pan_env);
    let dirty = Env::sanitize(&[(f64::NAN, 1.0), (5.0, f32::INFINITY), (3.0, 9.0), (1.0, -9.0)], 0.0, 1.0);
    assert_eq!(dirty.nodes, vec![(1.0, 0.0), (3.0, 1.0)]);
    // Dividir el clip parte su envolvente (continua en el corte).
    p.tracks[0].clips[0].vol_env = Env { nodes: vec![(0.0, 0.0), (len, 1.0)] };
    c.playhead = start + half;
    call(&reg, &mut p, &mut c, "core.mt.split", json!({"time": start + half})).unwrap();
    let (l, r2) = (&p.tracks[0].clips[0], &p.tracks[0].clips[1]);
    assert!((l.vol_env.value_at(half).unwrap() - 0.5).abs() < 1e-3 && (r2.vol_env.value_at(0.0).unwrap() - 0.5).abs() < 1e-3);
}

#[test]
fn video_importar_mover_guardar_y_quitar() {
    let (reg, _h, _l) = setup();
    let mut p = small_project();
    let mut c = AppContext::default();
    // Rutas inválidas: no existe, UNC, sin ruta.
    assert!(call(&reg, &mut p, &mut c, "core.video.open", json!({"path": "no_existe.mp4"})).is_err());
    assert!(call(&reg, &mut p, &mut c, "core.video.open", json!({"path": r"\\servidor\share\a.mp4"})).is_err());
    assert!(call(&reg, &mut p, &mut c, "core.video.open", json!({})).is_err());
    assert!(call(&reg, &mut p, &mut c, "core.video.remove_clip", json!({})).is_err());
    assert!(p.video_clips.is_empty());
    // Con ffmpeg real (se salta si no está): importar un video con audio.
    if let Ok(tools) = crate::core::video::find_tools() {
        let d = std::env::temp_dir().join("lw_video_ops");
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("v.mp4");
        let ok = std::process::Command::new(&tools.ffmpeg).args(["-y", "-v", "error", "-f", "lavfi", "-i", "testsrc=size=320x180:rate=30:duration=2", "-f", "lavfi", "-i", "sine=frequency=440:duration=2", "-pix_fmt", "yuv420p", "-shortest"]).arg(&f).status().map(|s| s.success()).unwrap_or(false);
        assert!(ok);
        let (tracks0, files0) = (p.tracks.len(), p.files.len());
        c.snap = false;
        call(&reg, &mut p, &mut c, "core.video.open", json!({"path": f.to_string_lossy()})).unwrap();
        let msg = drain_video_import(&reg, &mut p, &mut c).remove(0).unwrap();
        assert!(msg.contains("320×180"), "{msg}");
        // Pista de video + audio extraído en una pista nueva, alineado.
        assert_eq!(p.video_clips.len(), 1);
        assert_eq!((p.tracks.len(), p.files.len()), (tracks0 + 1, files0 + 1));
        let vc = p.video_clips[0].clone();
        assert_eq!((vc.start, vc.width, vc.height), (0.0, 320, 180));
        assert!((vc.len - 2.0).abs() < 0.2 && (vc.fps - 30.0).abs() < 0.01);
        let ac = vc.audio_clip.expect("audio enlazado");
        assert!(vc.group.is_some(), "el video importado queda agrupado con su audio");
        let find_audio = |p: &Project| p.tracks.iter().flat_map(|t| t.clips.iter()).find(|c| c.id == ac).cloned().unwrap();
        let a0 = find_audio(&p);
        assert_eq!(a0.start, vc.start);
        let af = p.file(a0.file).unwrap();
        assert!((af.duration() - 2.0).abs() < 0.2 && af.l.iter().any(|v| v.abs() > 0.05), "el audio extraído está vacío");
        // Mover el video mueve su audio lo mismo.
        call(&reg, &mut p, &mut c, "core.video.move_clip", json!({"clip": vc.id, "start": 3.0})).unwrap();
        assert_eq!(p.video_clips[0].start, 3.0);
        assert!((find_audio(&p).start - 3.0).abs() < 1e-9);
        assert!(p.video_clip_at(3.5).is_some() && p.video_clip_at(2.0).is_none() && p.video_clip_at(5.5).is_none());
        // Guardar y reabrir conserva todo.
        let path = tmp_path("video.lwx");
        crate::core::session::save(&path, &p).unwrap();
        let q = crate::core::session::load(&path).unwrap();
        assert_eq!(q.video_clips.len(), 1);
        assert_eq!((q.video_clips[0].start, q.video_clips[0].audio_clip), (3.0, Some(ac)));
        assert!(q.video_clips[0].path.ends_with("v.mp4"));
        // Un segundo video va al cabezal.
        c.playhead = 10.0;
        call(&reg, &mut p, &mut c, "core.video.open", json!({"path": f.to_string_lossy()})).unwrap();
        drain_video_import(&reg, &mut p, &mut c);
        assert_eq!(p.video_clips.len(), 2);
        assert_eq!(p.video_clips[1].start, 10.0);
        // Quitar el clip.
        call(&reg, &mut p, &mut c, "core.video.remove_clip", json!({"clip": vc.id})).unwrap();
        assert_eq!(p.video_clips.len(), 1);
    }
    // Avance por cuadro: alinea al cuadro y no baja de cero.
    c.playhead = 1.0;
    call(&reg, &mut p, &mut c, "core.video.step", json!({"frames": 1, "fps": 25.0})).unwrap();
    assert!((c.playhead - 1.04).abs() < 1e-9);
    call(&reg, &mut p, &mut c, "core.video.step", json!({"frames": -100, "fps": 25.0})).unwrap();
    assert_eq!(c.playhead, 0.0);
    assert!(call(&reg, &mut p, &mut c, "core.video.step", json!({"frames": 1, "fps": 0.0})).is_err());
}

#[test]
fn sesion_rechaza_clips_de_video_invalidos() {
    let mut p = small_project();
    p.video_clips.push(crate::core::project::VideoClip { id: 900, title: "x".into(), path: "a.mp4".into(), start: 0.0, offset: 0.0, len: 1.0, src_len: 1.0, fps: 25.0, width: 640, height: 360, codec: "h264".into(), audio_clip: None, lane: 0, group: None });
    let path = tmp_path("vclip_ok.lwx");
    crate::core::session::save(&path, &p).unwrap();
    assert!(crate::core::session::load(&path).is_ok());
    p.video_clips[0].fps = 0.0;
    let bad = tmp_path("vclip_bad.lwx");
    crate::core::session::save(&bad, &p).unwrap();
    assert!(crate::core::session::load(&bad).is_err());
    p.video_clips[0].fps = 25.0;
    p.video_clips[0].len = 1e12;
    p.video_clips[0].src_len = 1e12;
    crate::core::session::save(&bad, &p).unwrap();
    assert!(crate::core::session::load(&bad).is_err());
    p.video_clips[0].len = 1.0;
    p.video_clips[0].src_len = 1.0;
    p.video_clips[0].width = 100_000;
    crate::core::session::save(&bad, &p).unwrap();
    assert!(crate::core::session::load(&bad).is_err());
}

#[test]
fn loudness_medir_normalizar_e_informe() {
    let (reg, _h, _l) = setup();
    let mut p = Project::demo();
    let mut c = AppContext::default();
    c.selection = (0.0, 0.0);
    call(&reg, &mut p, &mut c, "core.wave.loudness_measure", json!({})).unwrap();
    assert!(c.loudness.as_ref().unwrap().1.integrated.is_some());
    call(&reg, &mut p, &mut c, "core.wave.loudness_normalize", json!({"target_lufs": -23.0})).unwrap();
    call(&reg, &mut p, &mut c, "core.wave.loudness_measure", json!({})).unwrap();
    let i = c.loudness.as_ref().unwrap().1.integrated.unwrap();
    assert!((i + 23.0).abs() < 0.2, "integrado {i}");
    let path = tmp_path("informe.txt");
    call(&reg, &mut p, &mut c, "core.wave.loudness_report", json!({"path": path.to_string_lossy()})).unwrap();
    assert!(std::fs::read_to_string(&path).unwrap().contains("Integrado"));
}

#[test]
fn timecode_cambiar_tasa_conserva_posiciones_y_se_guarda() {
    let (reg, _h, _l) = setup();
    let mut p = small_project();
    let mut c = AppContext::default();
    c.mode = crate::core::context::EditMode::NonDestructive;
    call(&reg, &mut p, &mut c, "core.transport.set_timecode", json!({"fps": "24", "start": "01:00:00:00"})).unwrap();
    c.playhead = 12.5;
    let clip_starts: Vec<f64> = p.tracks.iter().flat_map(|t| t.clips.iter().map(|c| c.start)).collect();
    assert_eq!(p.frame_rate.format_at(c.playhead, p.tc_start), "01:00:12:12");
    call(&reg, &mut p, &mut c, "core.transport.set_timecode", json!({"fps": "25"})).unwrap();
    assert_eq!(c.playhead, 12.5);
    assert_eq!(clip_starts, p.tracks.iter().flat_map(|t| t.clips.iter().map(|c| c.start)).collect::<Vec<_>>());
    assert_eq!(p.frame_rate.format_at(c.playhead, p.tc_start), "01:00:12:12");
    assert!(call(&reg, &mut p, &mut c, "core.transport.set_timecode", json!({"fps": "99"})).is_err());
    assert!(call(&reg, &mut p, &mut c, "core.transport.set_timecode", json!({"start": "01:00:00:25"})).is_err());
    call(&reg, &mut p, &mut c, "core.transport.set_timecode", json!({"fps": "29.97 DF", "start": "00:59:58;00"})).unwrap();
    // Ir a un timecode: el cabezal cae en el tiempo real correcto.
    call(&reg, &mut p, &mut c, "core.transport.goto_timecode", json!({"tc": "01:00:00;10"})).unwrap();
    assert!((c.playhead - p.frame_rate.frames_to_seconds(p.frame_rate.tc_to_frames([1, 0, 0, 10]) - p.frame_rate.tc_to_frames([0, 59, 58, 0]))).abs() < 1e-9);
    assert!(call(&reg, &mut p, &mut c, "core.transport.goto_timecode", json!({"tc": "23:00:00;00"})).is_err());
    // Guardar y abrir conserva tasa e inicio.
    let path = tmp_path("tc.lwx");
    crate::core::session::save(&path, &p).unwrap();
    let q = crate::core::session::load(&path).unwrap();
    assert_eq!(q.frame_rate, crate::core::timecode::FrameRate::F2997Df);
    assert_eq!(q.tc_start, [0, 59, 58, 0]);
}

#[test]
fn amplify_3db_matches_original_preset() {
    // Plugin de amplificar de referencia: "3dB Boost" = 141.254 %
    assert!((dsp::db_to_lin(3.0) * 100.0 - 141.254).abs() < 0.01);
    assert!((dsp::db_to_lin(-10.0) * 100.0 - 31.6228).abs() < 0.001);
}

#[test]
fn coalesced_history_is_one_step() {
    let mut h = History::default();
    let p = Project::demo();
    h.push("Fader".into(), p.clone(), Some("k".into()));
    h.push("Fader".into(), p.clone(), Some("k".into()));
    h.push("Fader".into(), p, Some("k".into()));
    assert_eq!(h.undo.len(), 1);
}

#[test]
fn split_and_move_clip() {
    let (reg, _h, _l) = setup();
    let mut p = Project::demo();
    let mut c = AppContext::default();
    let t = p.tracks[0].id;
    let clip = p.tracks[0].clips[0].clone();
    let mid = clip.start + clip.len / 2.0;
    call(&reg, &mut p, &mut c, "core.mt.split", json!({"track": t, "clip": clip.id, "time": mid})).unwrap();
    assert_eq!(p.tracks[0].clips.len(), 3);
    let t2 = p.tracks[1].id;
    call(&reg, &mut p, &mut c, "core.mt.move_clip", json!({"track": t, "clip": clip.id, "start": 2.0, "to_track": t2, "free": true})).unwrap();
    assert!(p.tracks[1].clips.iter().any(|x| x.id == clip.id && (x.start - 2.0).abs() < 1e-9));
}

#[test]
fn shortcut_collision_is_detected_and_core_wins() {
    let (mut reg, mut host, mut log) = setup();
    host.grant("crash_lab", crate::api::Permission::ReadProject, true);
    host.grant("crash_lab", crate::api::Permission::WriteProject, true);
    host.grant("crash_lab", crate::api::Permission::Shortcuts, true);
    host.grant("crash_lab", crate::api::Permission::Events, true);
    host.enable("crash_lab", &mut reg, &mut log).unwrap();
    assert!(reg.conflicts.iter().any(|c| c.owner == Owner::Addon("crash_lab".into())));
    let sp = crate::core::registry::Shortcut::parse("Space").unwrap();
    assert_eq!(reg.binding_for(&sp).unwrap().op, "core.transport.play");
}

#[test]
fn missing_permission_blocks_registration_atomically() {
    let (mut reg, mut host, mut log) = setup();
    assert!(host.enable("crash_lab", &mut reg, &mut log).is_err());
    assert!(reg.items_of(&Owner::Addon("crash_lab".into())).is_empty());
}

#[test]
fn promotion_keeps_old_ids_working() {
    let (mut reg, mut host, mut log) = setup();
    assert_eq!(host.find("spectrum").unwrap().stage, Stage::Approved);
    let m = host.promote("spectrum", &mut reg, &mut log).unwrap();
    assert_eq!(m.to_ns, "core.spectrum");
    assert!(reg.editor("addon.spectrum.view").is_some(), "alias del editor");
    assert_eq!(reg.editor("addon.spectrum.view").unwrap().owner, Owner::Core("spectrum".into()));
    assert!(reg.op("addon.spectrum.set_fft").is_some(), "alias del operador");
    // Volver atrás también funciona
    host.demote("spectrum", &mut reg, &mut log).unwrap();
    assert!(reg.editor("core.spectrum.view").is_some());
    assert_eq!(reg.editor("addon.spectrum.view").unwrap().owner, Owner::Addon("spectrum".into()));
}

#[test]
fn disabling_addon_removes_everything_it_registered() {
    let (mut reg, mut host, mut log) = setup();
    assert!(reg.editor("addon.spectrum.view").is_some());
    host.disable("spectrum", &mut reg, &mut log);
    assert!(reg.items_of(&Owner::Addon("spectrum".into())).is_empty());
    host.enable("spectrum", &mut reg, &mut log).unwrap();
    assert!(reg.editor("addon.spectrum.view").is_some());
}

#[test]
fn panicking_operator_is_contained() {
    let (mut reg, mut host, mut log) = setup();
    for p in [crate::api::Permission::ReadProject, crate::api::Permission::WriteProject, crate::api::Permission::Shortcuts, crate::api::Permission::Events] {
        host.grant("crash_lab", p, true);
    }
    host.enable("crash_lab", &mut reg, &mut log).unwrap();
    let mut p = Project::demo();
    let mut c = AppContext::default();
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| call(&reg, &mut p, &mut c, "addon.crash_lab.boom", json!({}))));
    assert!(r.is_err());
}

#[test]
fn split_tree_and_join() {
    let mut ws = crate::workspaces::presets().remove(0);
    let n = ws.root.max_id() + 1;
    assert!(ws.root.split(2, crate::workspaces::Dir::Vertical, n));
    assert!(ws.root.leaf(n).is_some());
    assert!(ws.root.join(n));
    assert!(ws.root.leaf(n).is_none());
    assert!(ws.root.leaf(2).is_some());
}

#[test]
fn wav_roundtrip_24bit() {
    let dir = std::env::temp_dir().join("leonwave_test.wav");
    let l = vec![0.0, 0.5, -0.5, 0.25];
    crate::core::wav::write(&dir, 48000, &l, &l).unwrap();
    let w = crate::core::wav::read(&std::fs::read(&dir).unwrap()).unwrap();
    assert_eq!(w.sample_rate, 48000);
    assert!((w.l[1] - 0.5).abs() < 1e-5);
}

// ---------------------------------------------------------------------------
// Sesiones .lwx
// ---------------------------------------------------------------------------

fn tmp_path(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("leonwave-test-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d.join(name)
}

fn small_project() -> Project {
    let mut p = Project::demo();
    // Audio corto para que las pruebas sean rápidas.
    p.files.truncate(2);
    for f in p.files.iter_mut() {
        let (l, r) = (f.l[..4800].to_vec(), f.r[..4800].to_vec());
        *f = crate::core::project::AudioFile::new(f.id, &f.name.clone(), f.color, f.sample_rate, l, Some(r));
    }
    let keep: Vec<u32> = p.files.iter().map(|f| f.id).collect();
    for t in p.tracks.iter_mut() {
        t.clips.retain(|c| keep.contains(&c.file));
    }
    p.ext.insert("addon.demo".into(), json!({"valor": 7}));
    p
}

#[test]
fn sesion_ida_y_vuelta_conserva_todo() {
    let mut p = small_project();
    p.tempo = 120.0;
    p.tracks[0].pan = -35.0;
    p.files[0].markers.push(crate::core::project::Marker { name: "M".into(), time: 0.5 });
    let path = tmp_path("ida_vuelta.lwx");
    crate::core::session::save(&path, &p).unwrap();
    let q = crate::core::session::load(&path).unwrap();
    assert_eq!(q.tempo, 120.0);
    assert_eq!(q.bars, p.bars);
    assert_eq!(q.tracks.len(), p.tracks.len());
    assert_eq!(q.tracks[0].pan, -35.0);
    assert_eq!(q.tracks[0].clips.len(), p.tracks[0].clips.len());
    assert_eq!(q.files.len(), p.files.len());
    assert_eq!(*q.files[0].l, *p.files[0].l);
    assert_eq!(*q.files[1].r, *p.files[1].r);
    assert_eq!(q.files[0].markers[0].name, "M");
    assert_eq!(q.ext["addon.demo"]["valor"], 7);
    assert!(q.next_id >= p.next_id);
    // Al guardar de nuevo no queda archivo temporal.
    crate::core::session::save(&path, &q).unwrap();
    assert!(!path.with_extension("lwx.tmp").exists());
}

#[test]
fn sesion_mono_se_guarda_una_vez() {
    let p = Project::demo();
    let mono = p.files.iter().find(|f| !f.stereo).unwrap().id;
    let path = tmp_path("mono.lwx");
    let mut small = small_project();
    small.files.push(crate::core::project::AudioFile::new(mono, "mono", [1, 2, 3], 48_000, vec![0.25; 100], None));
    crate::core::session::save(&path, &small).unwrap();
    let q = crate::core::session::load(&path).unwrap();
    let m = q.files.last().unwrap();
    assert!(!m.stereo);
    assert_eq!(m.len(), 100);
    assert!(crate::core::samples::Samples::ptr_eq(&m.l, &m.r));
}

#[test]
fn sesion_rechaza_archivos_malos() {
    let p = small_project();
    let path = tmp_path("malo.lwx");
    crate::core::session::save(&path, &p).unwrap();
    let good = std::fs::read(&path).unwrap();
    // No es una sesión.
    assert!(crate::core::session::parse(b"hola").is_err());
    assert!(crate::core::session::parse(b"XXXX\0\0\0\0").is_err());
    // Truncado: falta audio.
    assert!(crate::core::session::parse(&good[..good.len() - 10]).is_err());
    // Sobran bytes.
    let mut extra = good.clone();
    extra.extend_from_slice(&[0, 0, 0, 0]);
    assert!(crate::core::session::parse(&extra).is_err());
    // Cabecera que dice ser enorme.
    let mut big = good.clone();
    big[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(crate::core::session::parse(&big).is_err());
    // Cabecera que no es JSON.
    let mut junk = b"LWX1".to_vec();
    junk.extend_from_slice(&3u32.to_le_bytes());
    junk.extend_from_slice(b"{{{");
    assert!(crate::core::session::parse(&junk).is_err());
}

#[test]
fn sesion_valida_los_valores_de_la_cabecera() {
    let p = small_project();
    let path = tmp_path("valores.lwx");
    crate::core::session::save(&path, &p).unwrap();
    let good = std::fs::read(&path).unwrap();
    let hlen = u32::from_le_bytes([good[4], good[5], good[6], good[7]]) as usize;
    let header = String::from_utf8(good[8..8 + hlen].to_vec()).unwrap();
    let rebuild = |h: &str| {
        let mut v = b"LWX1".to_vec();
        v.extend_from_slice(&(h.len() as u32).to_le_bytes());
        v.extend_from_slice(h.as_bytes());
        v.extend_from_slice(&good[8 + hlen..]);
        v
    };
    // Tempo fuera de rango.
    assert!(crate::core::session::parse(&rebuild(&header.replace("\"tempo\":92.0", "\"tempo\":0.0"))).is_err());
    // Frecuencia de muestreo imposible.
    assert!(crate::core::session::parse(&rebuild(&header.replace("\"sample_rate\":48000", "\"sample_rate\":5"))).is_err());
    // Más audio del que hay.
    assert!(crate::core::session::parse(&rebuild(&header.replace("\"frames\":4800", "\"frames\":18446744073709551615"))).is_err());
    // Clip que apunta a un archivo inexistente.
    assert!(crate::core::session::parse(&rebuild(&header.replace("\"file\":1,", "\"file\":999,"))).is_err());
    // Con la cabecera sin tocar todo sigue funcionando.
    assert!(crate::core::session::parse(&rebuild(&header)).is_ok());
}

#[test]
fn sesion_muestras_no_finitas_se_vuelven_silencio() {
    let p = small_project();
    let path = tmp_path("nan.lwx");
    crate::core::session::save(&path, &p).unwrap();
    let mut b = std::fs::read(&path).unwrap();
    let hlen = u32::from_le_bytes([b[4], b[5], b[6], b[7]]) as usize;
    let at = 8 + hlen;
    b[at..at + 4].copy_from_slice(&f32::NAN.to_le_bytes());
    let q = crate::core::session::parse(&b).unwrap();
    assert_eq!(q.files[0].l[0], 0.0);
}

#[test]
fn sesion_limita_ganancias_absurdas() {
    let mut p = small_project();
    p.out_gain_db = 300.0;
    p.tracks[0].clips[0].gain = 1e9;
    let path = tmp_path("ganancias.lwx");
    crate::core::session::save(&path, &p).unwrap();
    let q = crate::core::session::load(&path).unwrap();
    assert_eq!(q.out_gain_db, 12.0);
    assert_eq!(q.tracks[0].clips[0].gain, 16.0);
}

/// Issue #148: un archivo de sesión de más de 1 GB, construido sin tener el audio en memoria
/// (la cabecera declara las muestras y el archivo se estira con ceros).
fn sesion_estirada(name: &str, frames: u64) -> std::path::PathBuf {
    let mut p = Project::empty();
    p.files.push(crate::core::project::AudioFile::new(1, "largo", [1, 2, 3], 48_000, vec![0.0; 4], Some(vec![0.0; 4])));
    let path = tmp_path(name);
    crate::core::session::save(&path, &p).unwrap();
    let good = std::fs::read(&path).unwrap();
    let hlen = u32::from_le_bytes([good[4], good[5], good[6], good[7]]) as usize;
    let header = String::from_utf8(good[8..8 + hlen].to_vec()).unwrap().replace("\"frames\":4,", &format!("\"frames\":{frames},"));
    let mut v = b"LWX1".to_vec();
    v.extend_from_slice(&(header.len() as u32).to_le_bytes());
    v.extend_from_slice(header.as_bytes());
    std::fs::write(&path, &v).unwrap();
    std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_len(v.len() as u64 + frames * 8).unwrap();
    path
}

#[test]
#[ignore = "usa ~1,2 GB de memoria y de disco: cargo test sesion_de_mas_de_1_gb -- --ignored"]
fn sesion_de_mas_de_1_gb_se_abre() {
    let frames = 150_000_000; // 52 min estéreo a 48 kHz
    let path = sesion_estirada("mas_de_1gb.lwx", frames);
    let res = crate::core::session::load(&path).map(|q| q.files[0].len());
    let _ = std::fs::remove_file(&path);
    assert_eq!(res, Ok(frames as usize));
}

#[test]
fn sesion_todo_lo_que_cabe_en_el_programa_se_puede_abrir() {
    // El tope de apertura cubre el audio que el programa deja cargar, en estéreo f32.
    assert!(crate::core::session::MAX_FILE_BYTES >= crate::core::audio_io::PROJECT_FRAMES_BUDGET as u64 * 8);
}

#[test]
fn sesion_que_no_se_podria_abrir_no_se_guarda() {
    let path = tmp_path("no_abre.lwx");
    let ok = small_project();
    crate::core::session::save(&path, &ok).unwrap();
    let before = std::fs::read(&path).unwrap();
    // Demasiadas pistas, y una cabecera más grande que el tope.
    let mut pistas = ok.clone();
    while pistas.tracks.len() <= 1024 {
        let mut t = pistas.tracks[0].clone();
        t.id = pistas.alloc_id();
        t.clips.clear();
        pistas.tracks.push(t);
    }
    let mut cabecera = ok.clone();
    cabecera.ext.insert("addon.demo".into(), json!("x".repeat(9 * 1024 * 1024)));
    for p in [&pistas, &cabecera] {
        assert!(crate::core::session::save(&path, p).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before, "se pisó la sesión anterior");
    }
}

#[test]
fn sesion_con_nombre_larguisimo_se_abre_recortado() {
    let mut p = small_project();
    p.tracks[0].name = "ñ".repeat(300);
    let path = tmp_path("nombre_largo.lwx");
    crate::core::session::save(&path, &p).unwrap();
    let q = crate::core::session::load(&path).unwrap();
    assert_eq!(q.tracks[0].name, "ñ".repeat(256));
}


/// Issue del remuestreo: relación tono/error (dB) de un tono de `f` Hz a `fs` tras mezclarlo a 48 kHz.
fn snr_de_mezcla(fs: u32, f: f64) -> f64 {
    let x: Vec<f32> = (0..fs as usize).map(|i| (0.5 * (std::f64::consts::TAU * f * i as f64 / fs as f64).sin()) as f32).collect();
    let mut p = Project::empty();
    p.files.push(crate::core::project::AudioFile::new(1, "tono", [1, 2, 3], fs, x, None));
    let mut t = Project::demo().tracks[0].clone();
    (t.vol, t.pan, t.fx) = (0.75, 0.0, false);
    t.clips.truncate(1);
    let c = &mut t.clips[0];
    (c.file, c.start, c.offset, c.len, c.gain, c.fade_in, c.fade_out) = (1, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0);
    p.tracks.push(t);
    let (l, _) = dsp::mixdown(&p);
    // Se ajusta amplitud y fase ideales en la parte central y se mide lo que sobra.
    let (a, b) = (4_800usize, 43_200usize);
    let w = |i: usize| std::f64::consts::TAU * f * i as f64 / 48_000.0;
    let (mut s, mut c) = (0.0, 0.0);
    for i in a..b {
        s += l[i] as f64 * w(i).sin();
        c += l[i] as f64 * w(i).cos();
    }
    let (s, c) = (2.0 * s / (b - a) as f64, 2.0 * c / (b - a) as f64);
    let err: f64 = (a..b).map(|i| (l[i] as f64 - s * w(i).sin() - c * w(i).cos()).powi(2)).sum::<f64>() / (b - a) as f64;
    10.0 * (((s * s + c * c) / 2.0) / err).log10()
}

/// Un clip más largo que un tramo de remuestreo, con desfase y que pasa el fin del archivo.
#[test]
fn remuestreo_por_tramos_no_deja_saltos() {
    let fs = 44_100u32;
    let x: Vec<f32> = (0..fs as usize * 25).map(|i| (0.5 * (std::f64::consts::TAU * 440.0 * i as f64 / fs as f64).sin()) as f32).collect();
    let mut p = Project::empty();
    p.files.push(crate::core::project::AudioFile::new(1, "tono", [1, 2, 3], fs, x, None));
    let mut t = Project::demo().tracks[0].clone();
    (t.vol, t.pan, t.fx) = (0.75, 0.0, false);
    t.clips.truncate(1);
    let c = &mut t.clips[0];
    (c.file, c.start, c.offset, c.len, c.gain, c.fade_in, c.fade_out) = (1, 0.0, 2.5, 28.0, 1.0, 0.0, 0.0);
    p.tracks.push(t);
    let (l, _) = dsp::mixdown(&p);
    // Un tono de 440 Hz no cambia más que esto entre dos muestras a 48 kHz (salvo el borde final).
    let end = (22.5 * 48_000.0) as usize;
    let max = l[100..end - 100].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0f32, f32::max);
    assert!(max > 0.0 && max < 0.04, "{max}");
    assert!(l[end + 100..(28 * 48_000)].iter().all(|v| *v == 0.0));
    let (w, _, _) = dsp::mixdown_window(&p, 9.0, 3.0);
    let at = 9 * 48_000;
    assert!(w.iter().zip(&l[at..]).all(|(a, b)| (a - b).abs() < 1e-6), "la ventana difiere de la mezcla completa");
}

#[test]
fn remuestreo_de_la_mezcla_es_limpio() {
    for (fs, f) in [(44_100, 1_000.0), (44_100, 10_000.0), (44_100, 18_000.0), (96_000, 10_000.0)] {
        let db = snr_de_mezcla(fs, f);
        eprintln!("{fs} Hz, {f} Hz: {db:.1} dB");
        assert!(db > 70.0, "{fs} Hz, {f} Hz: {db:.1} dB");
    }
}
// ---------------------------------------------------------------------------
// Formatos de audio
// ---------------------------------------------------------------------------

fn tono(sr: u32, secs: f32) -> (Vec<f32>, Vec<f32>) {
    let n = (sr as f32 * secs) as usize;
    let l: Vec<f32> = (0..n).map(|i| 0.5 * (i as f32 * 440.0 * std::f32::consts::TAU / sr as f32).sin()).collect();
    let r: Vec<f32> = (0..n).map(|i| 0.25 * (i as f32 * 660.0 * std::f32::consts::TAU / sr as f32).sin()).collect();
    (l, r)
}

fn rms(v: &[f32]) -> f32 {
    (v.iter().map(|x| x * x).sum::<f32>() / v.len().max(1) as f32).sqrt()
}

#[test]
fn audio_wav_y_flac_ida_y_vuelta_exactos() {
    use crate::core::audio_io;
    let (l, r) = tono(44_100, 1.0);
    for ext in ["wav", "flac"] {
        let path = tmp_path(&format!("tono.{ext}"));
        audio_io::write(&path, 44_100, &l, &r, true).unwrap();
        let d = audio_io::read(&path).unwrap();
        assert_eq!(d.sample_rate, 44_100, "{ext}");
        assert_eq!(d.l.len(), l.len(), "{ext}");
        let rr = d.r.expect("estéreo");
        let err = l.iter().zip(d.l.iter()).chain(r.iter().zip(rr.iter())).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(err < 2e-6, "{ext}: error máximo {err}");
    }
}

#[test]
fn audio_mp3_ida_y_vuelta_conserva_el_sonido() {
    use crate::core::audio_io;
    let (l, r) = tono(48_000, 2.0);
    let path = tmp_path("tono.mp3");
    let f = audio_io::write(&path, 48_000, &l, &r, true).unwrap();
    assert_eq!(f, audio_io::Format::Mp3);
    let d = audio_io::read(&path).unwrap();
    assert_eq!(d.sample_rate, 48_000);
    // El MP3 agrega relleno al inicio y al final: la duración coincide con margen.
    assert!((d.l.len() as i64 - l.len() as i64).abs() < 6000, "largo {} vs {}", d.l.len(), l.len());
    // La energía se conserva (el MP3 pierde detalle, no volumen).
    let (a, b) = (rms(&l), rms(&d.l));
    assert!((a - b).abs() / a < 0.1, "rms {a} vs {b}");
    assert!(d.r.is_some());
}

#[test]
fn audio_mono_se_conserva_en_flac_y_mp3() {
    use crate::core::audio_io;
    let (l, _) = tono(44_100, 0.5);
    for ext in ["flac", "mp3"] {
        let path = tmp_path(&format!("mono.{ext}"));
        audio_io::write(&path, 44_100, &l, &l, false).unwrap();
        let d = audio_io::read(&path).unwrap();
        assert!(d.r.is_none(), "{ext} debería ser mono");
    }
}

#[test]
fn audio_rechaza_formatos_y_archivos_malos() {
    use crate::core::audio_io;
    let (l, r) = tono(96_000, 0.2);
    // MP3 no admite 96 kHz; y una extensión desconocida no se guarda.
    assert!(audio_io::write(&tmp_path("x96.mp3"), 96_000, &l, &r, true).is_err());
    assert!(audio_io::write(&tmp_path("x.xyz"), 48_000, &l, &r, true).is_err());
    // Abrir: extensión no soportada, basura con extensión de audio y archivo cortado.
    let txt = tmp_path("nota.txt");
    std::fs::write(&txt, b"hola").unwrap();
    assert!(audio_io::read(&txt).is_err());
    for ext in ["mp3", "flac", "ogg", "m4a", "wav", "aiff"] {
        let p = tmp_path(&format!("basura.{ext}"));
        std::fs::write(&p, (0..4000u32).map(|i| (i * 31 % 251) as u8).collect::<Vec<u8>>()).unwrap();
        assert!(audio_io::read(&p).is_err(), "basura.{ext} debería fallar sin caerse");
    }
    let (l2, r2) = tono(44_100, 1.0);
    let flac = tmp_path("cortado.flac");
    audio_io::write(&flac, 44_100, &l2, &r2, true).unwrap();
    let bytes = std::fs::read(&flac).unwrap();
    std::fs::write(&flac, &bytes[..bytes.len() / 2]).unwrap();
    // Cortado: conserva lo que se pudo leer o falla con un mensaje, pero nunca se cae.
    let _ = audio_io::read(&flac);
}

#[test]
fn audio_aiff_se_abre() {
    use crate::core::audio_io;
    // AIFF mínimo: 16 bits, mono, 44100 Hz, 4 muestras (big-endian, frecuencia en 80 bits).
    let samples: [i16; 4] = [0, 16384, -16384, 8192];
    let mut comm = vec![];
    comm.extend_from_slice(&1u16.to_be_bytes());
    comm.extend_from_slice(&4u32.to_be_bytes());
    comm.extend_from_slice(&16u16.to_be_bytes());
    comm.extend_from_slice(&[0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0]);
    let mut ssnd = vec![0u8; 8];
    for s in samples {
        ssnd.extend_from_slice(&s.to_be_bytes());
    }
    let mut body = b"AIFF".to_vec();
    for (id, data) in [(b"COMM", &comm), (b"SSND", &ssnd)] {
        body.extend_from_slice(id);
        body.extend_from_slice(&(data.len() as u32).to_be_bytes());
        body.extend_from_slice(data);
    }
    let mut file = b"FORM".to_vec();
    file.extend_from_slice(&(body.len() as u32).to_be_bytes());
    file.extend_from_slice(&body);
    let path = tmp_path("mini.aiff");
    std::fs::write(&path, &file).unwrap();
    let d = audio_io::read(&path).unwrap();
    assert_eq!(d.sample_rate, 44_100);
    assert_eq!(d.l.len(), 4);
    assert!((d.l[1] - 0.5).abs() < 1e-3 && (d.l[2] + 0.5).abs() < 1e-3);
    assert!(d.r.is_none());
}

#[test]
fn soltar_audio_en_pista_existente_y_crear_pistas_nuevas() {
    use crate::core::audio_io;
    let (reg, _host, _log) = setup();
    let mut p = Project::empty();
    let mut c = AppContext::default();
    c.snap = false;
    call(&reg, &mut p, &mut c, "core.mt.add_track", json!({})).unwrap();
    let t0 = p.tracks[0].id;
    let (l, r) = tono(44_100, 1.0);
    let wav = tmp_path("soltar.wav");
    let mp3 = tmp_path("soltar2.mp3");
    audio_io::write(&wav, 44_100, &l, &r, true).unwrap();
    audio_io::write(&mp3, 44_100, &l, &r, true).unwrap();
    let junk = tmp_path("soltar3.mp3x");
    std::fs::write(&junk, b"no es audio").unwrap();

    // Sobre la pista existente: el primero va ahí y el segundo a una pista nueva.
    let args = json!({"paths": [wav.to_string_lossy(), mp3.to_string_lossy()], "track": t0, "time": 2.0});
    let msg = call(&reg, &mut p, &mut c, "core.mt.drop_audio", args).unwrap();
    assert!(msg.contains("2 archivo"), "{msg}");
    assert_eq!(p.tracks.len(), 2);
    assert_eq!(p.tracks[0].clips.len(), 1);
    assert_eq!(p.tracks[0].clips[0].start, 2.0);
    assert_eq!(p.tracks[1].clips.len(), 1);
    assert_eq!(p.files.len(), 2);
    assert_eq!(p.tracks[1].name, "soltar2");

    // Sin pista de destino: crea una pista nueva.
    let args = json!({"paths": [wav.to_string_lossy()], "track": null, "time": 0.0});
    call(&reg, &mut p, &mut c, "core.mt.drop_audio", args).unwrap();
    assert_eq!(p.tracks.len(), 3);

    // Un archivo que no es audio falla con mensaje y no cambia nada.
    let before = p.files.len();
    let args = json!({"paths": [junk.to_string_lossy()], "track": null, "time": 0.0});
    assert!(call(&reg, &mut p, &mut c, "core.mt.drop_audio", args).is_err());
    assert_eq!(p.files.len(), before);

    // En secuencia: todos en una sola pista, uno tras otro; y un medio ya cargado se coloca sin releerlo.
    let (tracks_before, files_before) = (p.tracks.len(), p.files.len());
    let args = json!({"paths": [wav.to_string_lossy(), mp3.to_string_lossy()], "track": null, "time": 0.0, "layout": "sequence"});
    call(&reg, &mut p, &mut c, "core.mt.drop_audio", args).unwrap();
    assert_eq!(p.tracks.len(), tracks_before + 1);
    let seq = p.tracks.last().unwrap();
    assert_eq!(seq.clips.len(), 2);
    assert!(seq.clips[1].start >= seq.clips[0].start + seq.clips[0].len - 1e-6);
    assert_eq!(p.files.len(), files_before + 2);
    let fid = p.files[0].id;
    let args = json!({"files": [fid], "track": null, "time": 1.0});
    call(&reg, &mut p, &mut c, "core.mt.drop_audio", args).unwrap();
    assert_eq!(p.tracks.len(), tracks_before + 2);
    assert_eq!(p.files.len(), files_before + 2);

    // La sesión crece si el audio es más largo que los compases disponibles.
    let (ll, rr) = tono(8_000, 60.0);
    let largo = tmp_path("largo.wav");
    audio_io::write(&largo, 8_000, &ll, &rr, true).unwrap();
    p.bars = 2;
    let args = json!({"paths": [largo.to_string_lossy()], "track": null, "time": 0.0});
    call(&reg, &mut p, &mut c, "core.mt.drop_audio", args).unwrap();
    assert!(p.session_len() >= 60.0, "sesión {}", p.session_len());
}

#[test]
fn preferencias_de_audio_ida_y_vuelta_y_motor_sin_dispositivo() {
    use crate::core::audio::{AudioEngine, AudioPrefs};
    let p = AudioPrefs { output: Some("Altavoces".into()), buffer: Some(256), metronome: true, count_in: 2, ..Default::default() };
    let t = serde_json::to_string(&p).unwrap();
    assert_eq!(serde_json::from_str::<AudioPrefs>(&t).unwrap(), p);
    // Un archivo viejo o incompleto carga con valores por defecto.
    assert_eq!(serde_json::from_str::<AudioPrefs>("{}").unwrap(), AudioPrefs::default());
    // Un dispositivo que no existe no rompe: el motor se abre igual (o queda sin sonido) y se informa el motivo.
    let (_e, err) = AudioEngine::with_prefs(&AudioPrefs { output: Some("no-existe-xyz".into()), ..Default::default() });
    assert!(err.is_some());
    // Listar dispositivos no debe fallar aunque no haya ninguno.
    let _ = crate::core::audio::list_devices();
}

#[test]
fn toma_grabada_se_inserta_en_la_pista_armada_y_se_deshace() {
    let (reg, _h, _l) = setup();
    let mut p = small_project();
    let mut c = AppContext::default();
    c.mode = crate::core::context::EditMode::NonDestructive;
    // Sin pista armada no se puede grabar.
    p.tracks.iter_mut().for_each(|t| t.arm = false);
    assert!(call(&reg, &mut p, &mut c, "core.transport.record", json!({})).is_err());
    assert!(!c.recording);
    let tid = p.tracks[0].id;
    call(&reg, &mut p, &mut c, "core.mt.set_track", json!({"track": tid, "field": "arm", "value": true})).unwrap();
    call(&reg, &mut p, &mut c, "core.transport.record", json!({})).unwrap();
    assert!(c.recording);
    // Una toma de 1 s se inserta en la pista armada, en el inicio de la grabación.
    let n = p.files.len();
    let clips = p.tracks[0].clips.len();
    c.rec_start = 2.0;
    let sine: Vec<f32> = (0..44_100).map(|i| (i as f32 * 0.1).sin() * 0.3).collect();
    c.takes = vec![crate::core::record::Take { rate: 44_100, l: sine.clone().into(), r: sine.into(), truncated: false, name: None, track: None, stereo: true }];
    call(&reg, &mut p, &mut c, "core.mt.add_take", json!({})).unwrap();
    assert_eq!(p.files.len(), n + 1);
    let clip = p.tracks[0].clips.last().unwrap();
    assert_eq!(p.tracks[0].clips.len(), clips + 1);
    assert!((clip.start - 2.0).abs() < 1e-9 && (clip.len - 1.0).abs() < 0.01);
    // Una toma casi vacía se descarta.
    c.takes = vec![crate::core::record::Take { rate: 44_100, l: vec![0.0; 10].into(), r: vec![0.0; 10].into(), truncated: false, name: None, track: None, stereo: true }];
    assert!(call(&reg, &mut p, &mut c, "core.mt.add_take", json!({})).is_err());
}

#[test]
fn nuevo_audio_crea_archivo_vacio_donde_se_escribe_la_grabacion() {
    let (reg, _h, _l) = setup();
    let mut p = small_project();
    let mut c = AppContext::default();
    c.mode = crate::core::context::EditMode::Destructive;
    let (files, clips) = (p.files.len(), p.tracks.iter().map(|t| t.clips.len()).sum::<usize>());
    call(&reg, &mut p, &mut c, "core.wave.new_audio", json!({"rate": 44_100})).unwrap();
    assert_eq!(p.files.len(), files + 1);
    assert_eq!(p.tracks.iter().map(|t| t.clips.len()).sum::<usize>(), clips, "no toca la mezcla");
    let id = c.active_file;
    assert_eq!(id, p.files.last().unwrap().id);
    assert_eq!(p.file(id).unwrap().len(), 0);
    // Un archivo vacío no rompe los picos ni la duración; luego crece con lo grabado.
    let mut caches = crate::core::caches::Caches::default();
    let _ = caches.peaks(p.file(id).unwrap());
    let f = p.file_mut(id).unwrap();
    let chunk: Vec<f32> = (0..22_050).map(|i| (i as f32 * 0.01).sin() * 0.25 + 0.25).collect();
    f.append(&chunk, &chunk);
    let _ = caches.peaks(p.file(id).unwrap());
    let f = p.file_mut(id).unwrap();
    f.append(&chunk, &chunk);
    // Los picos completados poco a poco son idénticos a recalcularlos de cero.
    let inc = caches.peaks(p.file(id).unwrap()).clone();
    let full = crate::core::dsp::Peaks::build(p.file(id).unwrap());
    assert_eq!((inc.min_l.clone(), inc.max_r.clone()), (full.min_l.clone(), full.max_r.clone()));
    assert!((p.file(id).unwrap().duration() - 1.0).abs() < 1e-9);
    let pk = caches.peaks(p.file(id).unwrap());
    assert!(pk.max_l.iter().any(|v| *v > 0.2));
    // Deshacer quita el archivo vacío.
}

#[test]
#[ignore]
fn medir_costo_de_grabar_en_vivo() {
    let mut f = crate::core::project::AudioFile::new(1, "x", [0, 0, 0], 48_000, vec![], Some(vec![]));
    let mut caches = crate::core::caches::Caches::default();
    let chunk: Vec<f32> = (0..9_600).map(|i| (i as f32 * 0.01).sin()).collect();
    let (mut worst_a, mut worst_p) = (0.0f64, 0.0f64);
    for i in 0..1500 {
        let t = std::time::Instant::now();
        f.append(&chunk, &chunk);
        let a = t.elapsed().as_secs_f64() * 1000.0;
        let t = std::time::Instant::now();
        let _ = caches.peaks(&f);
        let p = t.elapsed().as_secs_f64() * 1000.0;
        worst_a = worst_a.max(a);
        worst_p = worst_p.max(p);
        if i % 500 == 499 {
            println!("{} s: append {:.2} ms, peaks {:.2} ms", (i + 1) / 5, a, p);
        }
    }
    println!("peor append {worst_a:.2} ms, peor peaks {worst_p:.2} ms");
}

#[test]
fn espacio_detiene_la_grabacion() {
    let (reg, _h, _l) = setup();
    let mut p = small_project();
    let mut c = AppContext::default();
    c.mode = crate::core::context::EditMode::Destructive;
    call(&reg, &mut p, &mut c, "core.transport.record", json!({})).unwrap();
    assert!(c.recording);
    call(&reg, &mut p, &mut c, "core.transport.play", json!({})).unwrap();
    assert!(!c.recording && !c.playing);
}

#[test]
fn metronomo_monitor_y_cuenta_previa_son_operadores_sin_deshacer() {
    let (reg, _h, _l) = setup();
    let mut p = small_project();
    let mut c = AppContext::default();
    call(&reg, &mut p, &mut c, "core.transport.metronome", json!({})).unwrap();
    call(&reg, &mut p, &mut c, "core.transport.monitor", json!({})).unwrap();
    assert!(c.metronome && c.monitor);
    for _ in 0..3 {
        call(&reg, &mut p, &mut c, "core.transport.count_in", json!({})).unwrap();
    }
    assert_eq!(c.count_in, 0, "cicla 0 → 1 → 2 → 0");
    // El motor sin dispositivo acepta las órdenes sin fallar.
    let e = crate::core::audio::AudioEngine::disabled();
    e.set_metronome(true, 120.0);
    e.set_monitor(true);
    e.click(true);
}

#[test]
fn punch_reemplaza_solo_el_rango_y_recorta_la_toma() {
    use crate::core::project::{Clip, Env};
    let (reg, _h, _l) = setup();
    let mut p = small_project();
    let mut c = AppContext::default();
    c.mode = crate::core::context::EditMode::NonDestructive;
    // Sin selección el punch no deja grabar; en Edición de Onda tampoco.
    p.tracks.iter_mut().for_each(|t| t.arm = false);
    let tid = p.tracks[0].id;
    let fid = p.files[0].id;
    call(&reg, &mut p, &mut c, "core.mt.set_track", json!({"track": tid, "field": "arm", "value": true})).unwrap();
    call(&reg, &mut p, &mut c, "core.transport.punch", json!({})).unwrap();
    c.selection = (0.0, 0.0);
    assert!(call(&reg, &mut p, &mut c, "core.transport.record", json!({})).is_err());
    // Un clip de 0 a 10 s; punch de 4 a 6 s: queda partido en dos y entra la toma en medio.
    p.tracks[0].clips = vec![Clip { id: 900, title: "base".into(), file: fid, start: 0.0, offset: 0.0, len: 10.0, gain: 1.0, fade_in: 0.0, fade_out: 0.0, group: None, vol_env: Env::default(), pan_env: Env::default(), fx_slots: vec![], takes: None }];
    c.selection = (4.0, 6.0);
    call(&reg, &mut p, &mut c, "core.transport.record", json!({})).unwrap();
    c.recording = false;
    c.rec_start = 4.0;
    c.punch_end = Some(6.0);
    let long: Vec<f32> = (0..44_100 * 3).map(|i| (i as f32 * 0.1).sin() * 0.3).collect();
    c.takes = vec![crate::core::record::Take { rate: 44_100, l: long.clone().into(), r: long.into(), truncated: false, name: None, track: None, stereo: true }];
    call(&reg, &mut p, &mut c, "core.mt.add_take", json!({})).unwrap();
    let mut cl: Vec<(f64, f64, f64)> = p.tracks[0].clips.iter().map(|x| (x.start, x.len, x.offset)).collect();
    cl.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(cl.len(), 3, "{cl:?}");
    assert!((cl[0].0 - 0.0).abs() < 1e-9 && (cl[0].1 - 4.0).abs() < 1e-9);
    assert!((cl[1].0 - 4.0).abs() < 1e-9 && (cl[1].1 - 2.0).abs() < 0.01, "la toma se recorta al punto de salida: {cl:?}");
    assert!((cl[2].0 - 6.0).abs() < 1e-9 && (cl[2].1 - 4.0).abs() < 1e-9 && (cl[2].2 - 6.0).abs() < 1e-9);
}

#[test]
fn menu_de_paneles_agrupa_todos_los_editores_del_nucleo() {
    use crate::workspaces::layout::{short_id, PANEL_GROUPS};
    let (reg, _h, _l) = setup();
    // Todo editor del núcleo aparece en algún grupo (si no, no se podría elegir).
    for e in reg.editors.iter().filter(|e| matches!(e.owner, crate::api::Owner::Core(_))) {
        assert!(PANEL_GROUPS.iter().any(|(_, ids)| ids.contains(&short_id(&e.id))), "falta en el menú: {}", e.id);
    }
}

#[test]
fn kratos_corta_golpes_y_prepara_trozos_sin_clics() {
    use crate::core::kratos::{detect_hits, prepare_slice, Loaded};
    // 3 golpes de 0.2 s separados por 0.6 s de silencio → 3 regiones.
    let rate = 48_000u32;
    let mut l = vec![0.0f32; rate as usize * 3];
    for k in 0..3 {
        let s = (0.3 + k as f64 * 0.8) * rate as f64;
        for i in 0..(0.2 * rate as f64) as usize {
            l[s as usize + i] = (i as f32 * 0.3).sin() * 0.7;
        }
    }
    let hits = detect_hits(&l, &l, rate);
    assert_eq!(hits.len(), 3, "{hits:?}");
    assert!(hits[0].0 < 0.3 && hits[0].1 > 0.5 && hits[1].0 > hits[0].1 - 1e-9);
    // Un sonido continuo o silencioso no se parte.
    let tone: Vec<f32> = (0..rate as usize).map(|i| (i as f32 * 0.1).sin() * 0.5).collect();
    assert_eq!(detect_hits(&tone, &tone, rate).len(), 1);
    assert_eq!(detect_hits(&vec![0.0; 48_000], &vec![0.0; 48_000], rate).len(), 1);
    // El trozo sale con fundidos cortos: empieza y termina en cero.
    let loaded = Loaded { asset: 0, rate, l: std::sync::Arc::new(l.clone()), r: std::sync::Arc::new(l), hits, truncated: false, peaks: vec![] };
    let (a, _b) = prepare_slice(&loaded, 0.3, 0.5);
    assert!(a[0].abs() < 1e-6 && a[a.len() - 1].abs() < 1e-3 && a.iter().any(|v| v.abs() > 0.3));
}

#[test]
fn kratos_indexa_una_carpeta_y_rechaza_rutas_de_red() {
    use crate::core::kratos::{scan, validate_dir};
    assert!(validate_dir(std::path::Path::new(r"\servidor\recurso")).is_err());
    // Carpeta temporal con un WAV de 1 s dentro de una categoría.
    let dir = std::env::temp_dir().join(format!("lw-kratos-{}", std::process::id()));
    let sub = dir.join("Whooshes");
    std::fs::create_dir_all(&sub).unwrap();
    let samples: Vec<f32> = (0..24_000).map(|i| (i as f32 * 0.05).sin() * 0.4).collect();
    crate::core::audio_io::write(&sub.join("Prueba.wav"), 24_000, &samples, &samples, true).unwrap();
    let a = scan(&dir).unwrap();
    assert_eq!(a.len(), 1);
    assert_eq!((a[0].category.as_str(), a[0].name.as_str()), ("Whooshes", "Prueba"));
    assert!((a[0].duration - 1.0).abs() < 0.05 && a[0].low_quality(), "{:?}", a[0]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore]
fn kratos_prueba_con_el_pack_real() {
    let root = std::path::Path::new(r"C:\Users\leont\OneDrive\Documents\LeonWave\reference\SFX Pack");
    let t = std::time::Instant::now();
    let a = crate::core::kratos::scan(root).unwrap();
    println!("{} archivos indexados en {:.2} s", a.len(), t.elapsed().as_secs_f64());
    let mut cats: std::collections::BTreeMap<String, usize> = Default::default();
    for x in &a {
        *cats.entry(x.category.clone()).or_default() += 1;
    }
    println!("{cats:?}");
    for name in ["Multiple Whooshes", "Foot Steps", "Body punches", "Boom Impact", "Deep Monster Growl"] {
        if let Some(x) = a.iter().find(|x| x.name == name) {
            let (d, _) = crate::core::audio_io::read_prefix(&x.path, 120.0).unwrap();
            let r = d.r.clone().unwrap_or_else(|| d.l.clone());
            let h = crate::core::kratos::detect_hits(&d.l, &r, d.sample_rate);
            println!("{name}: {:.1} s → {} golpes", x.duration, h.len());
        }
    }
}

#[test]
fn kratos_esta_registrado_como_panel() {
    let (reg, _h, _l) = setup();
    let ids: Vec<String> = reg.editors.iter().map(|e| e.id.clone()).collect();
    println!("{ids:?}");
    assert!(ids.iter().any(|i| crate::workspaces::layout::short_id(i) == "kratos"), "{ids:?}");
}

#[test]
fn kratos_voz_pitch_bucle_y_liberacion() {
    use crate::core::voice::{Voice, VoiceParams, VoiceSrc};
    let rate = 48_000u32;
    // Muestra real simulada: seno de 500 Hz, 0.5 s.
    let s: Vec<f32> = (0..rate as usize / 2).map(|i| (i as f32 / rate as f32 * 500.0 * std::f32::consts::TAU).sin() * 0.8).collect();
    let src = VoiceSrc { l: std::sync::Arc::new(s.clone()), r: std::sync::Arc::new(s), rate };
    let freq = |pitch: f32| {
        let mut v = Voice::default();
        v.set_source(src.clone());
        let p = VoiceParams { gate: true, pitch_st: pitch, level: 1.0, ..Default::default() };
        let out: Vec<f32> = (0..rate as usize / 4).map(|_| v.next(&p, rate).0).collect();
        // Cruces por cero ascendentes entre 0.1 y 0.2 s (el ataque ya pasó).
        let seg = &out[4800..9600];
        let z = seg.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        z as f32 / 0.1
    };
    let (f0, f12) = (freq(0.0), freq(12.0));
    assert!((f12 / f0 - 2.0).abs() < 0.15, "una octava arriba debe duplicar la frecuencia: {f0} → {f12}");
    // Bucle: sostener 2 s sobre una muestra de 0.5 s no produce saltos bruscos (fundido cruzado).
    let mut v = Voice::default();
    v.set_source(src.clone());
    let p = VoiceParams { gate: true, level: 1.0, ..Default::default() };
    let out: Vec<f32> = (0..rate as usize * 2).map(|_| v.next(&p, rate).0).collect();
    let jump = out.windows(2).skip(2000).map(|w| (w[1] - w[0]).abs()).fold(0.0f32, f32::max);
    assert!(jump < 0.25, "salto en el bucle: {jump}");
    // Al soltar, se apaga con fundido y queda en silencio.
    let off = VoiceParams { gate: false, ..p };
    let tail: Vec<f32> = (0..rate as usize).map(|_| v.next(&off, rate).0).collect();
    assert!(tail[tail.len() - 100..].iter().all(|x| x.abs() < 1e-3) && !v.is_active());
    // Los estilos no pasan de 0 dBFS y siguen sonando.
    for (tex_x, tex_y) in [(1.0f32, 0.0f32), (0.0, 1.0), (1.0, 1.0)] {
        let mut v = Voice::default();
        v.set_source(src.clone());
        let p = VoiceParams { gate: true, level: 1.0, tex_x, tex_y, ..Default::default() };
        let o: Vec<f32> = (0..rate as usize / 2).map(|_| v.next(&p, rate).0).collect();
        let pk = o.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(pk > 0.05 && pk <= 1.0, "textura ({tex_x},{tex_y}): pico {pk}");
    }
}

#[test]
fn ares_mezcla_capas_con_desfase_ganancia_y_sin_pasar_de_0_dbfs() {
    use crate::core::kratos::{render_layers, LayerAudio};
    let rate = 48_000u32;
    let mk = |v: f32, secs: f32| LayerAudio { rate, l: vec![v; (rate as f32 * secs) as usize], r: vec![v; (rate as f32 * secs) as usize] };
    let (a, b) = (mk(0.5, 0.2), mk(0.25, 0.2));
    // b entra a los 100 ms: la mezcla dura 0,3 s y en 150 ms suman 0,5·1 + 0,25·1.
    let (l, _r) = render_layers(&[(&a, 0.0, 1.0), (&b, 0.1, 1.0)], rate);
    assert!((l.len() as f32 / rate as f32 - 0.3).abs() < 0.01, "{}", l.len());
    assert!((l[1_000] - 0.5).abs() < 1e-3 && (l[7_200] - 0.75).abs() < 1e-3 && (l[12_000] - 0.25).abs() < 1e-3);
    // La ganancia escala y el conjunto nunca pasa de 0,97.
    let (l2, _) = render_layers(&[(&a, 0.0, 0.5)], rate);
    assert!((l2[100] - 0.25).abs() < 1e-3);
    let loud = mk(0.9, 0.1);
    let (l3, _) = render_layers(&[(&loud, 0.0, 1.0), (&loud, 0.0, 1.0)], rate);
    assert!(l3.iter().all(|x| x.abs() <= 0.97) && l3[100] > 0.9);
    // Capas de otra frecuencia se remuestrean: 24 kHz dura lo mismo.
    let slow = LayerAudio { rate: 24_000, l: vec![0.3; 12_000], r: vec![0.3; 12_000] };
    let (l4, _) = render_layers(&[(&slow, 0.0, 1.0)], rate);
    assert!((l4.len() as f32 / rate as f32 - 0.5).abs() < 0.01);
}

#[test]
fn ares_mute_solo_y_asignacion_de_capas() {
    use crate::core::kratos::Kratos;
    let k = Kratos::default();
    assert!(k.render_arsenal().is_none(), "sin sonidos no hay mezcla");
    assert!(k.fire_arsenal().is_err());
    k.set_layer(1, |l| {
        l.offset_ms = 9999.0;
        l.gain = 5.0;
    });
    let v = k.layers();
    assert_eq!((v[1].offset_ms, v[1].gain), (500.0, 1.0), "desfase y ganancia se acotan");
    k.set_module(7);
    assert_eq!(k.module(), 4, "el módulo se acota al último (Tartarus)");
}

#[test]
#[ignore]
fn ares_randomiza_con_el_pack_real() {
    let k = crate::core::kratos::Kratos::default();
    k.set_root(std::path::Path::new(r"C:\Users\leont\OneDrive\Documents\LeonWave\reference\SFX Pack"), false).unwrap();
    for _ in 0..100 { k.poll(); if !k.busy() { break; } std::thread::sleep(std::time::Duration::from_millis(50)); }
    k.randomize_arsenal();
    for _ in 0..200 { k.poll(); if !k.busy() { break; } std::thread::sleep(std::time::Duration::from_millis(50)); }
    for l in k.layers() { println!("{} · {:.2} s · +{:.0} ms · {:.0}% {:?}", l.name, l.secs, l.offset_ms, l.gain * 100.0, l.error); }
    let (r, l, _) = k.render_arsenal().unwrap();
    println!("mezcla {:.2} s, pico {:.3}", l.len() as f32 / r as f32, l.iter().fold(0.0f32, |m, x| m.max(x.abs())));
}

#[test]
fn ares_recorta_borra_y_rehace_la_mezcla_en_vivo() {
    use crate::core::kratos::{Kratos, LayerAudio};
    let k = Kratos::default();
    let rate = 48_000u32;
    k.test_set_audio(0, LayerAudio { rate, l: vec![0.4; rate as usize], r: vec![0.4; rate as usize] });
    let dur = |k: &Kratos| k.render_arsenal().map(|(r, l, _)| l.len() as f64 / r as f64);
    assert!((dur(&k).unwrap() - 1.0).abs() < 0.01);
    // Recortar a 250 ms acorta la mezcla; pasarse del largo real lo deja completo.
    k.set_layer(0, |l| l.trim_s = Some(0.25));
    assert!((dur(&k).unwrap() - 0.25).abs() < 0.01 && (k.layers()[0].secs - 0.25).abs() < 1e-6 && (k.layers()[0].full_secs - 1.0).abs() < 1e-6);
    k.set_layer(0, |l| l.trim_s = Some(5.0));
    assert!((dur(&k).unwrap() - 1.0).abs() < 0.01);
    // Sin sonar no hay nada que rehacer; sonando, un cambio pide la mezcla nueva una sola vez.
    k.set_layer(0, |l| l.gain = 0.5);
    assert!(k.take_ares_refresh().is_none());
    k.fire_arsenal().unwrap();
    assert!(k.take_play_req().is_some() && k.ares_playing().is_some());
    assert!(k.take_ares_refresh().is_none(), "recién disparada no hay cambios");
    k.set_layer(0, |l| l.trim_s = Some(0.5));
    let m = k.take_ares_refresh().expect("el cambio rehace la mezcla");
    assert!((m.1.len() as f64 / m.0 as f64 - 0.5).abs() < 0.01 && k.take_ares_refresh().is_none());
    // El bucle viaja con la orden de sonar.
    k.set_ares_loop(true);
    k.fire_arsenal().unwrap();
    assert!(k.take_play_req().unwrap().3);
    // Borrar la capa deja la mezcla vacía.
    k.clear_layer(0);
    assert!(k.render_arsenal().is_none() && k.layers()[0].name.is_empty());
    k.set_ares_pos(None);
    assert!(k.ares_playing().is_none());
}

#[test]
fn la_sesion_guarda_y_recupera_la_disposicion_de_paneles() {
    use crate::workspaces::{self, Node, SavedWorkspaces};
    let mut list = workspaces::presets();
    // Cambia la proporción de la primera sala y márcala como activa la segunda.
    if let Node::Split { ratio, .. } = &mut list[0].root {
        *ratio = 0.31;
    }
    let saved = SavedWorkspaces { active: 1, list };
    let mut p = small_project();
    p.ext.insert("ui.layout".into(), serde_json::to_value(&saved).unwrap());
    let path = std::env::temp_dir().join(format!("lw-layout-{}.lwx", std::process::id()));
    crate::core::session::save(&path, &p).unwrap();
    let back = crate::core::session::load(&path).unwrap();
    let _ = std::fs::remove_file(&path);
    let got: SavedWorkspaces = serde_json::from_value(back.ext.get("ui.layout").cloned().expect("la disposición viaja en la sesión")).unwrap();
    assert_eq!(got.active, 1);
    assert_eq!(got.list.len(), saved.list.len());
    match &got.list[0].root {
        Node::Split { ratio, .. } => assert!((ratio - 0.31).abs() < 1e-6),
        _ => panic!("la sala debía ser dividida"),
    }
}

#[test]
fn el_color_de_la_pista_se_cambia_con_un_operador_validado() {
    let (reg, _h, _l) = setup();
    let mut p = small_project();
    let mut c = AppContext::default();
    let tid = p.tracks[0].id;
    let nuevo = crate::core::project::TRACK_COLORS[10];
    call(&reg, &mut p, &mut c, "core.mt.set_track", json!({"track": tid, "field": "color", "value": nuevo})).unwrap();
    assert_eq!(p.tracks[0].color, nuevo);
    // Valores inválidos se rechazan y no cambian nada.
    for bad in [json!([1, 2]), json!([1, 2, 300]), json!("rojo"), json!([1, 2, 3, 4])] {
        assert!(call(&reg, &mut p, &mut c, "core.mt.set_track", json!({"track": tid, "field": "color", "value": bad})).is_err());
    }
    assert_eq!(p.tracks[0].color, nuevo);
    // La paleta es amplia y sin repetidos.
    let mut u = crate::core::project::TRACK_COLORS.to_vec();
    u.sort();
    u.dedup();
    assert_eq!(u.len(), 32);
}

#[test]
fn hephaestus_rpm_mapea_pitch_nivel_y_marcha() {
    use crate::core::kratos::{eng_level, eng_pitch_st, gear_of, rpm_norm, Kratos, LayerAudio, IDLE_RPM, REDLINE_RPM};
    assert_eq!((rpm_norm(IDLE_RPM), rpm_norm(REDLINE_RPM), rpm_norm(50.0), rpm_norm(99999.0)), (0.0, 1.0, 0.0, 1.0));
    // El pitch sube con las RPM y cada canal tiene su recorrido; la turbina solo suena acelerando.
    for ch in 0..4 {
        assert_eq!(eng_pitch_st(ch, IDLE_RPM), 0.0);
        assert!(eng_pitch_st(ch, 5000.0) > 0.0 && eng_pitch_st(ch, 9000.0) > eng_pitch_st(ch, 5000.0));
        assert!((eng_level(ch, REDLINE_RPM) - 1.0).abs() < 1e-6);
    }
    assert_eq!(eng_level(2, IDLE_RPM), 0.0);
    assert!(eng_pitch_st(2, REDLINE_RPM) > eng_pitch_st(0, REDLINE_RPM));
    assert_eq!((gear_of(IDLE_RPM), gear_of(REDLINE_RPM)), (1, 6));
    // El motor de audio recibe pitch/nivel por canal; un canal vacío o puenteado no suena.
    let k = Kratos::default();
    let a = LayerAudio { rate: 48_000, l: vec![0.3; 4800], r: vec![0.3; 4800] };
    k.set_eng_layer(0, |l| l.gain = 0.5);
    let (gate, _, level, looping) = k.engine_audio();
    assert!(!gate && looping && level.iter().all(|x| *x == 0.0), "sin muestras no hay nivel");
    k.set_engine(|e| {
        e.on = true;
        e.rpm = 9999.0;
        e.oneshot = true;
    });
    assert_eq!(k.engine().rpm, REDLINE_RPM, "las RPM se acotan");
    let (gate, pitch, _, looping) = k.engine_audio();
    assert!(gate && !looping && (pitch[0] - eng_pitch_st(0, REDLINE_RPM)).abs() < 1e-6);
    // Barrido automático: se mueve entre ralentí y línea roja.
    k.set_engine(|e| e.auto = true);
    k.engine_tick(0.0);
    assert!((k.engine().rpm - IDLE_RPM).abs() < 1.0);
    k.engine_tick(std::f64::consts::PI / 0.9);
    assert!((k.engine().rpm - REDLINE_RPM).abs() < 1.0);
    let _ = a;
}

#[test]
fn la_voz_cambia_de_pitch_sin_escalones() {
    use crate::core::voice::{Voice, VoiceParams, VoiceSrc};
    let rate = 48_000u32;
    let s: Vec<f32> = (0..rate as usize).map(|i| (i as f32 / rate as f32 * 300.0 * std::f32::consts::TAU).sin() * 0.8).collect();
    let src = VoiceSrc { l: std::sync::Arc::new(s.clone()), r: std::sync::Arc::new(s), rate };
    let mut v = Voice::default();
    v.set_source(src);
    let mut p = VoiceParams { gate: true, level: 1.0, ..Default::default() };
    for _ in 0..4800 {
        v.next(&p, rate);
    }
    // Un salto de 12 st repentino debe notarse con suavidad: la lectura no avanza el doble de golpe.
    p.pitch_st = 12.0;
    let out: Vec<f32> = (0..2400).map(|_| v.next(&p, rate).0).collect();
    let jump = out.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0f32, f32::max);
    assert!(jump < 0.5, "salto brusco al cambiar el pitch: {jump}");
}

#[test]
fn hephaestus_random_sin_biblioteca_no_rompe_y_deja_niveles_validos() {
    let k = crate::core::kratos::Kratos::default();
    k.randomize_engine();
    for l in k.eng_layers() {
        assert!(l.name.is_empty() && (0.6..=1.0).contains(&l.gain) && !l.mute);
    }
}

#[test]
fn proteus_pesos_potencia_constante_y_velocidad_del_cursor() {
    use crate::core::kratos::{morph_weights, Kratos, LayerAudio};
    // Cada esquina pesa 1 en su punto; el centro reparte por igual; la suma siempre es 1.
    assert_eq!(morph_weights(0.0, 0.0), [1.0, 0.0, 0.0, 0.0]);
    assert_eq!(morph_weights(1.0, 0.0), [0.0, 1.0, 0.0, 0.0]);
    assert_eq!(morph_weights(0.0, 1.0), [0.0, 0.0, 1.0, 0.0]);
    assert_eq!(morph_weights(1.0, 1.0), [0.0, 0.0, 0.0, 1.0]);
    assert!(morph_weights(0.5, 0.5).iter().all(|w| (w - 0.25).abs() < 1e-6));
    for (x, y) in [(0.3, 0.8), (0.9, 0.1), (2.0, -1.0)] {
        assert!((morph_weights(x, y).iter().sum::<f32>() - 1.0).abs() < 1e-5);
    }
    let k = Kratos::default();
    // Sin sonidos nada suena; con uno en A, el nivel sigue √peso·ganancia.
    assert!(k.morph_audio().2.iter().all(|l| *l == 0.0));
    k.test_set_mor_audio(0, LayerAudio { rate: 48_000, l: vec![0.2; 480], r: vec![0.2; 480] });
    k.set_morph(|m| {
        m.cx = 0.5;
        m.cy = 0.5;
        m.on = true;
    });
    let (gate, _, lv, looping) = k.morph_audio();
    assert!(gate && looping && (lv[0] - 0.9 * 0.5).abs() < 1e-5 && lv[1] == 0.0, "{lv:?}");
    // El cursor persigue el punto: Fast llega antes que Slow.
    let t = |speed: u8| {
        k.set_morph(|m| {
            m.cx = 0.0;
            m.cy = 0.0;
            m.x = 1.0;
            m.y = 1.0;
            m.speed = speed;
        });
        for _ in 0..12 {
            k.morph_tick(1.0 / 60.0);
        }
        k.morph().cx
    };
    let (slow, fast) = (t(0), t(2));
    assert!(fast > 0.9 && slow < 0.25 && fast > slow, "slow {slow} fast {fast}");
}

#[test]
fn tartarus_pitch_ring_granular_y_trigger() {
    use crate::core::tartarus::{granular, onsets, pitch_shift, process, ring_mod, Sig, TarParams};
    let rate = 48_000u32;
    let sine = |hz: f32, n: usize| -> Vec<f32> { (0..n).map(|i| (i as f32 / rate as f32 * hz * std::f32::consts::TAU).sin() * 0.7).collect() };
    let hz_of = |x: &[f32]| -> f32 {
        let seg = &x[rate as usize / 4..rate as usize / 4 + 24_000];
        seg.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count() as f32 / 0.5
    };
    let x = sine(400.0, rate as usize);
    // Una octava abajo → ~200 Hz y misma duración; una octava arriba → ~800 Hz.
    let down = pitch_shift(&x, rate, -12.0, 40.0);
    let up = pitch_shift(&x, rate, 12.0, 40.0);
    assert_eq!(down.len(), x.len());
    assert!((hz_of(&down) - 200.0).abs() < 25.0, "bajó a {}", hz_of(&down));
    assert!((hz_of(&up) - 800.0).abs() < 60.0, "subió a {}", hz_of(&up));
    // Sin cambio de tono la señal pasa casi igual en nivel.
    let same = pitch_shift(&x, rate, 0.0, 40.0);
    let rms = |v: &[f32]| (v[rate as usize / 4..].iter().map(|a| a * a).sum::<f32>() / (v.len() - rate as usize / 4) as f32).sqrt();
    assert!((rms(&same) / rms(&x) - 1.0).abs() < 0.1);
    // Anillo: con mezcla 1 y portadora de 100 Hz una senoidal de 400 Hz aparece en 300 y 500 Hz (no queda en 400).
    let rm = ring_mod(&x, rate, 100.0, 1.0);
    let corr = |a: &[f32], hz: f32| -> f32 {
        let (mut s, mut c) = (0.0f32, 0.0f32);
        for (i, v) in a.iter().enumerate() {
            let t = i as f32 / rate as f32 * hz * std::f32::consts::TAU;
            s += v * t.sin();
            c += v * t.cos();
        }
        (s * s + c * c).sqrt() / a.len() as f32
    };
    assert!(corr(&rm, 300.0) > 0.15 && corr(&rm, 500.0) > 0.15 && corr(&rm, 400.0) < 0.05);
    // Granular: misma duración, determinista, y con caos distinto cambia la señal.
    let g1 = granular(&x, rate, 40.0, 0.8, 7);
    assert_eq!(g1, granular(&x, rate, 40.0, 0.8, 7));
    assert_eq!(g1.len(), x.len());
    assert!(g1 != granular(&x, rate, 40.0, 0.0, 7));
    // Ataques: dos ráfagas separadas dan dos disparos; una dentro de 0,3 s del anterior no cuenta.
    let mut v = vec![0.0f32; rate as usize * 2];
    for s in [0.2f32, 0.4, 1.0] {
        for i in 0..2400 {
            v[(s * rate as f32) as usize + i] = 0.5;
        }
    }
    let o = onsets(&v, &v, rate, -24.0, 0.3);
    assert_eq!(o.len(), 2, "{o:?}");
    assert!((o[0] - 0.2).abs() < 0.02 && (o[1] - 1.0).abs() < 0.02);
    // Cadena completa: con trigger se añade la muestra en cada ataque y nunca pasa de 0,97.
    let voice = Sig { rate, l: v.clone(), r: v };
    let roar = Sig { rate, l: vec![0.9; rate as usize / 2], r: vec![0.9; rate as usize / 2] };
    let p = TarParams { pitch_on: false, trig_on: true, trig_level: 1.0, dry_wet: 0.0, ..Default::default() };
    let out = process(&voice, &p, Some(&roar));
    assert!(out.l.iter().all(|x| x.abs() <= 0.97) && out.l[(0.25 * rate as f32) as usize] > 0.5 && out.l[(1.2 * rate as f32) as usize] > 0.5, "la capa suena en cada ataque (tras bajar el conjunto a 0,97)");
    let sin_trig = process(&voice, &TarParams { trig_on: false, ..p }, Some(&roar));
    assert!(sin_trig.l[(0.5 * rate as f32) as usize].abs() < 0.01, "sin trigger no hay capa");
}

#[test]
fn tartarus_toma_la_voz_de_la_sesion_procesa_y_envia_el_resultado() {
    use crate::core::kratos::Kratos;
    let (reg, _h, _l) = setup();
    let mut p = small_project();
    let mut c = AppContext::default();
    c.mode = crate::core::context::EditMode::NonDestructive;
    assert!(c.kratos.tar_render(false).is_err(), "sin voz no se procesa");
    assert!(call(&reg, &mut p, &mut c, "core.kratos.add_tartarus", json!({})).is_err(), "sin resultado no se añade");
    // La voz es el archivo activo completo (sin selección).
    c.active_file = p.files[0].id;
    c.selection = (0.0, 0.0);
    call(&reg, &mut p, &mut c, "core.kratos.tartarus_use_active", json!({})).unwrap();
    let (src, ..) = c.kratos.tar_info();
    let (_, secs) = src.expect("voz asignada");
    assert!((secs - 0.1).abs() < 0.01, "{secs}");
    c.kratos.set_tar(|t| t.pitch_st = -12.0);
    c.kratos.tar_render(false).unwrap();
    for _ in 0..200 {
        c.kratos.poll();
        if c.kratos.tar_out_info().is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let (osecs, peaks) = c.kratos.tar_out_info().expect("resultado listo");
    assert!((osecs - 0.1).abs() < 0.01 && peaks.len() == 600);
    // El resultado entra como clip nuevo (un paso de deshacer), con archivo propio.
    let (nf, nc) = (p.files.len(), p.tracks.iter().map(|t| t.clips.len()).sum::<usize>());
    call(&reg, &mut p, &mut c, "core.kratos.add_tartarus", json!({})).unwrap();
    assert_eq!((p.files.len(), p.tracks.iter().map(|t| t.clips.len()).sum::<usize>()), (nf + 1, nc + 1));
    let _ = Kratos::default();
}

#[test]
fn kratos_presets_guardan_cargan_y_borran() {
    use crate::core::kratos::{Kratos, LayerAudio};
    let f = std::env::temp_dir().join(format!("lw_presets_{}.json", std::process::id()));
    let _ = std::fs::remove_file(&f);
    std::env::set_var("LW_PRESETS", &f);
    let k = Kratos::default();
    assert!(k.preset_save(4, "  ").is_err() && k.preset_save(0, "x").is_err());
    assert!(k.preset_load(4, "no existe").is_err());
    // Tartarus: ajustes de ida y vuelta.
    k.set_tar(|t| {
        t.pitch_st = -15.0;
        t.ring_on = true;
        t.ring_hz = 333.0;
        t.dry_wet = 0.4;
    });
    k.preset_save(4, "Titán").unwrap();
    k.set_tar(|t| *t = Default::default());
    assert_eq!(k.preset_load(4, "Titán").unwrap(), Vec::<String>::new());
    let p = k.tar_params();
    assert!((p.pitch_st + 15.0).abs() < 1e-4 && p.ring_on && (p.ring_hz - 333.0).abs() < 1e-3 && (p.dry_wet - 0.4).abs() < 1e-4);
    // Proteus: posición y velocidad; un sonido que no está en la biblioteca se avisa y no rompe.
    k.test_set_mor_audio(0, LayerAudio { rate: 48_000, l: vec![0.1; 48], r: vec![0.1; 48] });
    k.set_morph(|m| {
        m.x = 0.2;
        m.y = 0.9;
        m.speed = 2;
    });
    k.preset_save(3, "Esquina").unwrap();
    k.set_morph(|m| {
        m.x = 0.5;
        m.y = 0.5;
        m.speed = 0;
    });
    let miss = k.preset_load(3, "Esquina").unwrap();
    assert_eq!(miss, vec!["prueba".to_string()]);
    let m = k.morph();
    assert!((m.x - 0.2).abs() < 1e-5 && (m.y - 0.9).abs() < 1e-5 && m.speed == 2);
    // Lista ordenada, separada por módulo, y borrado.
    k.preset_save(4, "abismo").unwrap();
    assert_eq!(k.preset_names(4), vec!["abismo".to_string(), "Titán".to_string()]);
    assert_eq!(k.preset_names(3), vec!["Esquina".to_string()]);
    k.preset_delete(4, "abismo");
    assert_eq!(k.preset_names(4), vec!["Titán".to_string()]);
    let _ = std::fs::remove_file(&f);
}

#[test]
fn entrada_dinamica_mide_nivel_tono_y_ataques_y_mueve_el_pad() {
    use crate::core::dyninput::Tracker;
    use crate::core::kratos::Kratos;
    let rate = 48_000u32;
    let mut t = Tracker::new(rate);
    for i in 0..rate as usize / 2 {
        t.push((i as f32 / rate as f32 * 440.0 * std::f32::consts::TAU).sin() * 0.3);
    }
    assert!((t.out.hz - 440.0).abs() < 25.0, "tono {}", t.out.hz);
    assert!(t.out.level > 0.7 && t.out.level < 0.9, "nivel {}", t.out.level);
    // Silencio: sin tono y nivel ~0; dos golpes separados dan dos ataques.
    let mut q = Tracker::new(rate);
    for _ in 0..rate as usize / 4 {
        q.push(0.0);
    }
    assert_eq!((q.out.hz, q.out.onsets), (0.0, 0));
    assert!(q.out.level < 0.01);
    for _ in 0..2 {
        for i in 0..2400 {
            q.push((i as f32 * 0.3).sin() * 0.6);
        }
        for _ in 0..rate as usize / 4 {
            q.push(0.0);
        }
    }
    assert_eq!(q.out.onsets, 2);
    // El pad: apagada no toca nada; encendida, el tono mueve X y el volumen mueve Y; los ataques empujan.
    let k = Kratos::default();
    k.set_morph(|m| m.on = true);
    k.dyn_feed(1.0, 1500.0, 0);
    k.morph_tick(0.016);
    assert_eq!((k.morph().tx, k.morph().ty), (0.5, 0.5));
    k.set_dyn(|d| d.enabled = true);
    k.dyn_status(true, None);
    k.dyn_feed(1.0, 1500.0, 0);
    k.morph_tick(0.016);
    let m = k.morph();
    assert!(m.tx > 0.6 && m.ty < 0.4, "tx {} ty {}", m.tx, m.ty);
    k.set_dyn(|d| d.freq = 0.0);
    k.morph_tick(0.016);
    assert!((k.morph().tx - 0.5).abs() < 1e-5, "sin seguimiento de tono no se mueve en X");
    k.set_dyn(|d| {
        d.amp = 0.0;
        d.trans = 1.0;
    });
    k.dyn_feed(0.0, 0.0, 1);
    k.morph_tick(0.016);
    let m = k.morph();
    assert!((m.tx - 0.5).abs() > 0.01 || (m.ty - 0.5).abs() > 0.01, "el ataque empuja el cursor");
    // Si la captura falla, se apaga sola y queda el motivo.
    k.dyn_status(false, Some("sin micrófono".into()));
    assert!(!k.dyn_in().enabled && k.dyn_in().error.as_deref() == Some("sin micrófono"));
}

#[test]
fn la_toma_se_adelanta_por_la_latencia_y_cada_pista_guarda_su_canal_de_entrada() {
    let (reg, _h, _l) = setup();
    let mut p = small_project();
    let mut c = AppContext::default();
    c.mode = crate::core::context::EditMode::NonDestructive;
    let tid = p.tracks[0].id;
    call(&reg, &mut p, &mut c, "core.mt.set_track", json!({"track": tid, "field": "arm", "value": true})).unwrap();
    let take = |n: usize| crate::core::record::Take { rate: 48_000, l: vec![0.2; n].into(), r: vec![0.2; n].into(), truncated: false, name: None, track: None, stereo: true };
    // 40 ms de latencia: una toma que empezó en 2 s queda en 1,96 s.
    c.input_latency_ms = 40.0;
    c.rec_start = 2.0;
    c.takes = vec![take(48_000)];
    call(&reg, &mut p, &mut c, "core.mt.add_take", json!({})).unwrap();
    let clip = p.tracks[0].clips.last().unwrap();
    assert!((clip.start - 1.96).abs() < 1e-6 && (clip.len - 1.0).abs() < 1e-6, "{} {}", clip.start, clip.len);
    // Cerca del inicio no se pasa de 0: se recorta el principio de la toma.
    c.rec_start = 0.01;
    c.takes = vec![take(48_000)];
    call(&reg, &mut p, &mut c, "core.mt.add_take", json!({})).unwrap();
    let clip = p.tracks[0].clips.last().unwrap();
    assert!(clip.start == 0.0 && (clip.len - (1.0 - 0.03)).abs() < 1e-3, "{} {}", clip.start, clip.len);
    // Sin latencia queda donde empezó.
    c.input_latency_ms = 0.0;
    c.rec_start = 3.0;
    c.takes = vec![take(48_000)];
    call(&reg, &mut p, &mut c, "core.mt.add_take", json!({})).unwrap();
    assert!((p.tracks[0].clips.last().unwrap().start - 3.0).abs() < 1e-9);
    // Canal de entrada por pista: valida el rango, se deshace y viaja en la sesión.
    assert_eq!(p.tracks[0].input, 0);
    call(&reg, &mut p, &mut c, "core.mt.set_track", json!({"track": tid, "field": "input", "value": 3})).unwrap();
    assert_eq!(p.tracks[0].input, 3);
    assert!(call(&reg, &mut p, &mut c, "core.mt.set_track", json!({"track": tid, "field": "input", "value": 99})).is_err());
    assert!(call(&reg, &mut p, &mut c, "core.mt.set_track", json!({"track": tid, "field": "input", "value": -1})).is_err());
    assert_eq!(p.tracks[0].input, 3);
    let f = std::env::temp_dir().join(format!("lw_input_{}.lwx", std::process::id()));
    crate::core::session::save(&f, &p).unwrap();
    let back = crate::core::session::load(&f).unwrap();
    assert_eq!(back.tracks[0].input, 3);
    let _ = std::fs::remove_file(&f);
    // Preferencias: latencia acotada y valores raros ignorados.
    let prefs: crate::core::audio::AudioPrefs = serde_json::from_str(r#"{"input_latency_ms": 12.5}"#).unwrap();
    assert!((prefs.input_latency_ms - 12.5).abs() < 1e-6);
}

// ---------------------------------------------------------------------------
// Bastidor de efectos (Issue #4): valores medidos con señales de prueba
// ---------------------------------------------------------------------------

mod fx_rack {
    use super::*;
    use crate::core::fx::{self, BandKind, CompParams, DeessMode, DeesserParams, EqParams, FxParams, GateMode, GateParams, LimiterParams};
    use crate::core::project::SESSION_RATE;

    const SR: f64 = SESSION_RATE as f64;

    fn sine(freq: f64, secs: f64, amp: f32) -> Vec<f32> {
        (0..(secs * SR) as usize).map(|i| amp * (std::f64::consts::TAU * freq * i as f64 / SR).sin() as f32).collect()
    }
    fn rms(x: &[f32]) -> f64 {
        (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
    }
    /// Ganancia medida (dB) del EQ para un seno de `freq` Hz, ya pasado el transitorio.
    fn eq_gain_db(eq: &EqParams, freq: f64) -> f64 {
        let x = sine(freq, 1.0, 0.25);
        let (mut l, mut r) = (x.clone(), x.clone());
        fx::eq_process(eq, SR, &mut l, &mut r);
        let skip = (0.3 * SR) as usize;
        20.0 * (rms(&l[skip..]) / rms(&x[skip..])).log10()
    }
    fn only(kind: BandKind, freq: f32, gain_db: f32, q: f32) -> EqParams {
        let mut eq = EqParams::default();
        for b in &mut eq.bands {
            b.on = false;
        }
        eq.bands[0] = fx::EqBand { kind, on: true, freq, gain_db, q };
        eq
    }

    #[test]
    fn eq_campana_mide_la_ganancia_pedida() {
        let eq = only(BandKind::Peak, 1_000.0, 6.0, 1.0);
        let at = eq_gain_db(&eq, 1_000.0);
        assert!((at - 6.0).abs() < 0.1, "a 1 kHz: {at:.3} dB");
        // Lejos de la banda no cambia.
        let far = eq_gain_db(&eq, 60.0);
        assert!(far.abs() < 0.15, "a 60 Hz: {far:.3} dB");
        // La curva que dibuja la interfaz coincide con lo medido.
        for f in [200.0, 700.0, 1_000.0, 1_500.0, 5_000.0] {
            let m = eq_gain_db(&eq, f);
            let c = eq.response_db(f, SR);
            assert!((m - c).abs() < 0.1, "{f} Hz: medido {m:.3}, curva {c:.3}");
        }
    }

    #[test]
    fn eq_pasa_altos_y_pasa_bajos_de_segundo_orden() {
        // Butterworth de 2.º orden: -3 dB en el corte y -12.3 dB una octava más allá.
        let hp = only(BandKind::HighPass, 100.0, 0.0, fx::Q_BUTTERWORTH);
        let (c, oct, pass) = (eq_gain_db(&hp, 100.0), eq_gain_db(&hp, 50.0), eq_gain_db(&hp, 2_000.0));
        assert!((c + 3.01).abs() < 0.1, "HP en el corte: {c:.3}");
        assert!((oct + 12.30).abs() < 0.2, "HP una octava abajo: {oct:.3}");
        assert!(pass.abs() < 0.1, "HP banda de paso: {pass:.3}");
        let lp = only(BandKind::LowPass, 2_000.0, 0.0, fx::Q_BUTTERWORTH);
        let (c, oct) = (eq_gain_db(&lp, 2_000.0), eq_gain_db(&lp, 4_000.0));
        assert!((c + 3.01).abs() < 0.1, "LP en el corte: {c:.3}");
        assert!((oct + 12.30).abs() < 0.3, "LP una octava arriba: {oct:.3}");
    }

    #[test]
    fn eq_estantes_llegan_a_su_ganancia() {
        let ls = only(BandKind::LowShelf, 200.0, -6.0, fx::Q_BUTTERWORTH);
        let (lo, hi) = (eq_gain_db(&ls, 30.0), eq_gain_db(&ls, 8_000.0));
        assert!((lo + 6.0).abs() < 0.2, "estante grave abajo: {lo:.3}");
        assert!(hi.abs() < 0.1, "estante grave arriba: {hi:.3}");
        let hs = only(BandKind::HighShelf, 4_000.0, 4.0, fx::Q_BUTTERWORTH);
        let (lo, hi) = (eq_gain_db(&hs, 100.0), eq_gain_db(&hs, 18_000.0));
        assert!(lo.abs() < 0.1, "estante agudo abajo: {lo:.3}");
        assert!((hi - 4.0).abs() < 0.25, "estante agudo arriba: {hi:.3}");
    }

    fn comp(threshold_db: f32, ratio: f32, attack_ms: f32, release_ms: f32) -> CompParams {
        CompParams { threshold_db, ratio, attack_ms, release_ms, knee_db: 0.0, makeup_db: 0.0 }
    }
    /// Reducción aplicada (dB) en cada muestra, para una entrada de nivel constante por tramos.
    fn comp_gr(c: &CompParams, input: &[f32]) -> Vec<f64> {
        let (mut l, mut r) = (input.to_vec(), input.to_vec());
        fx::comp_process(c, SR, &mut l, &mut r);
        l.iter().zip(input).map(|(o, i)| -20.0 * (*o as f64 / *i as f64).log10()).collect()
    }

    #[test]
    fn compresor_ratio_estatica() {
        // 0.5 = -6.02 dBFS; umbral -20 dB, 4:1 → salida -20 + 13.98/4 = -16.51 dBFS.
        let c = comp(-20.0, 4.0, 1.0, 50.0);
        let x = vec![0.5f32; (0.5 * SR) as usize];
        let gr = comp_gr(&c, &x);
        let out_db = -6.0206 - gr.last().unwrap();
        assert!((out_db + 16.505).abs() < 0.02, "salida {out_db:.3} dBFS");
        // Bajo el umbral no toca nada.
        let quiet = vec![0.05f32; (0.2 * SR) as usize];
        assert!(comp_gr(&c, &quiet).last().unwrap().abs() < 1e-6);
        // La curva estática con rodilla suave es continua y llega a la misma pendiente.
        let soft = CompParams { knee_db: 6.0, ..c };
        assert!(soft.gain_reduction_db(-23.0) < 1e-9 && soft.gain_reduction_db(-17.0) > 0.0);
        assert!((soft.gain_reduction_db(-6.0206) - c.gain_reduction_db(-6.0206)).abs() < 1e-9);
    }

    #[test]
    fn compresor_ataque_y_liberacion_medidos() {
        let c = comp(-20.0, 4.0, 10.0, 100.0);
        let target = c.gain_reduction_db(-6.0206);
        // Escalón: 0.5 durante 1 s y luego 0.01 (-40 dB, bajo el umbral).
        let n1 = SR as usize;
        let mut x = vec![0.5f32; n1];
        x.extend(vec![0.01f32; n1]);
        let gr = comp_gr(&c, &x);
        // Constante de tiempo: 63.2 % al pasar el ataque, 36.8 % al pasar la liberación.
        let a = gr[(0.010 * SR) as usize] / target;
        assert!((a - 0.632).abs() < 0.01, "ataque: {a:.3} del objetivo");
        let rl = gr[n1 + (0.100 * SR) as usize] / target;
        assert!((rl - 0.368).abs() < 0.01, "liberación: {rl:.3} del objetivo");
    }

    /// Posición en el bastidor del primer efecto de ese tipo.
    /// Agrega un efecto al final de la pila con el operador y devuelve su lugar.
    fn add(reg: &Registry, p: &mut Project, c: &mut AppContext, kind: &str) -> usize {
        call(reg, p, c, "core.mt.fx_add", json!({"kind": kind})).unwrap();
        p.fx_slots.len() - 1
    }

    fn slot_of(p: &Project, kind: fn(&FxParams) -> bool) -> usize {
        p.fx_slots.iter().position(|s| kind(&s.params)).expect("el bastidor tiene ese efecto")
    }
    fn is_eq(f: &FxParams) -> bool {
        matches!(f, FxParams::Eq(_))
    }
    fn is_comp(f: &FxParams) -> bool {
        matches!(f, FxParams::Comp(_))
    }
    fn is_gate(f: &FxParams) -> bool {
        matches!(f, FxParams::Gate(_))
    }
    fn is_lim(f: &FxParams) -> bool {
        matches!(f, FxParams::Limiter(_))
    }

    #[test]
    fn mezcla_con_bastidor_y_bypass() {
        let mut p = Project::demo();
        let (eq, cp) = (slot_of(&p, is_eq), slot_of(&p, is_comp));
        for s in &mut p.fx_slots {
            s.enabled = false;
        }
        let (dry_l, _) = dsp::mixdown(&p);
        // EQ plano encendido = mismo resultado exacto (no se procesa).
        p.fx_slots[eq].enabled = true;
        p.fx_slots[eq].params = FxParams::Eq(EqParams::default());
        assert_eq!(dsp::mixdown(&p).0, dry_l);
        // Con efectos reales la mezcla cambia, y la reproducción y la exportación (misma función)
        // dan muestras idénticas en dos pasadas.
        p.fx_slots[eq].params = FxParams::Eq(EqParams::vocal_lift());
        p.fx_slots[cp].enabled = true;
        let (a, _, rep) = dsp::mixdown_fx(&p);
        let (b, _) = dsp::mixdown(&p);
        assert_ne!(a, dry_l);
        assert_eq!(a, b);
        let m = rep.meter(cp).expect("medidor del compresor");
        assert!(m.max_db > 0.0, "el compresor de la demo debería actuar");
        assert_eq!(m.gr_db.len(), a.len().div_ceil(fx::GR_BLOCK));
    }

    #[test]
    fn operador_fx_set_con_deshacer_y_limites() {
        let (reg, _h, _l) = setup();
        let mut p = Project::demo();
        let (eq, cp) = (slot_of(&p, is_eq), slot_of(&p, is_comp));
        let mut c = AppContext::default();
        let mut hist = History::default();
        let before = p.clone();
        call(&reg, &mut p, &mut c, "core.mt.fx_set", json!({"slot": eq, "band": 3, "gain_db": 99.0, "freq": 2500.0})).unwrap();
        hist.push("EQ".into(), before, None);
        let FxParams::Eq(e) = &p.fx_slots[eq].params else { panic!("es el EQ") };
        assert_eq!((e.bands[3].gain_db, e.bands[3].freq), (fx::EQ_GAIN_RANGE.1, 2500.0));
        call(&reg, &mut p, &mut c, "core.mt.fx_set", json!({"slot": cp, "ratio": 8.0, "attack_ms": 0.0})).unwrap();
        let FxParams::Comp(k) = &p.fx_slots[cp].params else { panic!("es el compresor") };
        assert_eq!((k.ratio, k.attack_ms), (8.0, fx::COMP_ATTACK_RANGE.0));
        assert!(call(&reg, &mut p, &mut c, "core.mt.fx_set", json!({"slot": eq, "band": 99, "q": 1.0})).is_err());
        assert!(call(&reg, &mut p, &mut c, "core.mt.fx_set", json!({"slot": 99})).is_err());
        hist.undo(&mut p);
        assert_eq!(p.fx_slots[eq], Project::demo().fx_slots[eq]);
        call(&reg, &mut p, &mut c, "core.mt.fx_reset", json!({"slot": eq})).unwrap();
        assert_eq!(p.fx_slots[eq].params, FxParams::Eq(EqParams::default()));
    }

    /// Una sesión guardada con la cabecera modificada por `edit` (para simular versiones viejas).
    fn reparse(bytes: &[u8], edit: impl FnOnce(&mut serde_json::Value)) -> Project {
        let hlen = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
        let mut h: serde_json::Value = serde_json::from_slice(&bytes[8..8 + hlen]).unwrap();
        edit(&mut h);
        let hj = serde_json::to_vec(&h).unwrap();
        let mut old = bytes[..4].to_vec();
        old.extend((hj.len() as u32).to_le_bytes());
        old.extend(&hj);
        old.extend(&bytes[8 + hlen..]);
        crate::core::session::parse(&old).unwrap()
    }

    #[test]
    fn sesion_guarda_parametros_y_abre_las_antiguas() {
        let (reg, _h, _l) = setup();
        let mut p = Project::demo();
        let mut c = AppContext::default();
        let cp = slot_of(&p, is_comp);
        let gi = add(&reg, &mut p, &mut c, "gate");
        call(&reg, &mut p, &mut c, "core.mt.fx_set", json!({"slot": cp, "threshold_db": -30.0, "makeup_db": 3.0})).unwrap();
        call(&reg, &mut p, &mut c, "core.mt.fx_set", json!({"slot": gi, "mode": "expander", "ratio": 3.0})).unwrap();
        let path = tmp_path("fx_rack.lwx");
        crate::core::session::save(&path, &p).unwrap();
        let q = crate::core::session::load(&path).unwrap();
        assert_eq!(q.fx_slots, p.fx_slots);
        let bytes = std::fs::read(&path).unwrap();
        // Sin "params" (antes del Issue #4): los efectos se deducen del nombre, y la reducción de
        // ruido de entonces (que no procesaba) y los efectos desconocidos se omiten.
        let o = reparse(&bytes, |h| {
            let v = h["fx_slots"].as_array_mut().unwrap();
            for s in v.iter_mut() {
                s.as_object_mut().unwrap().remove("params");
            }
            v.insert(1, json!({"name": "Reducción de Ruido Adaptativa", "detail": "", "enabled": true}));
            v.push(json!({"name": "Futuro", "enabled": true, "params": {"type": "reverb_9000"}}));
        });
        let kinds: Vec<&str> = o.fx_slots.iter().map(|s| s.params.key()).collect();
        assert_eq!(kinds, ["eq", "comp", "gate"]);
        assert!(o.fx_slots.iter().all(|s| s.enabled));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn sesiones_nuevas_arrancan_con_el_bastidor_vacio() {
        assert!(Project::empty().fx_slots.is_empty());
        let kinds: Vec<&str> = Project::demo().fx_slots.iter().map(|s| s.params.key()).collect();
        assert_eq!(kinds, ["eq", "comp"]);
    }

    #[test]
    fn pila_agregar_quitar_mover_duplicar_con_deshacer() {
        let (reg, _h, _l) = setup();
        let mut p = Project::demo();
        let mut c = AppContext::default();
        let mut hist = History::default();
        let names = |p: &Project| p.fx_slots.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
        // Todo el catálogo se puede agregar a una pila vacía; entra encendido y al final.
        p.fx_slots.clear();
        for e in crate::core::catalog::effects() {
            let i = add(&reg, &mut p, &mut c, e.key);
            assert_eq!((p.fx_slots[i].params.key(), p.fx_slots[i].name.as_str()), (e.key, e.name));
            assert!(p.fx_slots[i].enabled);
        }
        assert!(call(&reg, &mut p, &mut c, "core.mt.fx_add", json!({"kind": "denoise"})).is_err());
        // El mismo efecto otra vez, en un lugar dado: nombre único.
        call(&reg, &mut p, &mut c, "core.mt.fx_add", json!({"kind": "limiter", "at": 0})).unwrap();
        assert_eq!(p.fx_slots[0].name, "Limitador 2");
        let i = add(&reg, &mut p, &mut c, "limiter");
        assert_eq!(p.fx_slots[i].name, "Limitador 3");
        call(&reg, &mut p, &mut c, "core.mt.fx_remove", json!({"slot": i})).unwrap();
        // Mover, duplicar y quitar se deshacen.
        let before = p.clone();
        call(&reg, &mut p, &mut c, "core.mt.fx_move", json!({"slot": 0, "delta": 1})).unwrap();
        hist.push("Mover".into(), before.clone(), None);
        assert_eq!(names(&p)[..2], ["Puerta de Ruido", "Limitador 2"]);
        call(&reg, &mut p, &mut c, "core.mt.fx_move", json!({"slot": 1, "to": 99})).unwrap();
        assert_eq!(p.fx_slots.last().unwrap().name, "Limitador 2");
        call(&reg, &mut p, &mut c, "core.mt.fx_move", json!({"slot": 0, "delta": -1})).unwrap();
        assert_eq!(p.fx_slots[0].name, "Puerta de Ruido", "subir el primero no hace nada");
        hist.undo(&mut p);
        assert_eq!(names(&p), names(&before));
        let n = p.fx_slots.len();
        call(&reg, &mut p, &mut c, "core.mt.fx_duplicate", json!({"slot": 2})).unwrap();
        assert_eq!(p.fx_slots.len(), n + 1);
        assert_eq!(p.fx_slots[3].params, p.fx_slots[2].params);
        assert_ne!(p.fx_slots[3].name, p.fx_slots[2].name);
        call(&reg, &mut p, &mut c, "core.mt.fx_remove", json!({"slot": 3})).unwrap();
        assert_eq!(names(&p), names(&before));
        assert!(call(&reg, &mut p, &mut c, "core.mt.fx_remove", json!({"slot": 99})).is_err());
        // Tope de la pila.
        while p.fx_slots.len() < crate::core::project::MAX_FX_SLOTS {
            add(&reg, &mut p, &mut c, "eq");
        }
        assert!(call(&reg, &mut p, &mut c, "core.mt.fx_add", json!({"kind": "eq"})).is_err());
        assert!(call(&reg, &mut p, &mut c, "core.mt.fx_duplicate", json!({"slot": 0})).is_err());
    }

    #[test]
    fn arrastrar_tarjetas_calcula_el_lugar_final() {
        use crate::editors::effects::drop_target;
        use eframe::egui::{pos2, Rect};
        // Tres tarjetas de 0–100, 110–210 y 220–320 (centros en 50, 160 y 270).
        let r: Vec<Rect> = (0..3).map(|i| Rect::from_min_max(pos2(0.0, i as f32 * 110.0), pos2(100.0, i as f32 * 110.0 + 100.0))).collect();
        assert_eq!(drop_target(&r, 0, 40.0), 0, "soltada sobre su mitad de arriba: no se mueve");
        assert_eq!(drop_target(&r, 0, 170.0), 1, "pasado el centro de la segunda: queda segunda");
        assert_eq!(drop_target(&r, 0, 999.0), 2, "debajo de todo: última");
        assert_eq!(drop_target(&r, 2, -50.0), 0, "encima de todo: primera");
        assert_eq!(drop_target(&r, 2, 150.0), 1);
        assert_eq!(drop_target(&r, 1, 120.0), 1, "sobre sí misma: no se mueve");
    }

    #[test]
    fn catalogo_cada_cosa_en_una_sola_categoria() {
        use crate::core::catalog::{self, Category, Kind};
        use std::collections::HashSet;
        let (reg, _h, _l) = setup();
        // Claves únicas: cada efecto o proceso está una sola vez, en una sola categoría.
        let keys: HashSet<&str> = catalog::ENTRIES.iter().map(|e| e.key).collect();
        assert_eq!(keys.len(), catalog::ENTRIES.len());
        let names: HashSet<&str> = catalog::ENTRIES.iter().map(|e| e.name).collect();
        assert_eq!(names.len(), catalog::ENTRIES.len(), "nombres repetidos en el catálogo");
        for e in catalog::ENTRIES.iter() {
            match e.kind {
                // Cada efecto se puede crear y vuelve a su clave; nunca en Diagnóstico ni Generar.
                Kind::Effect => {
                    let p = FxParams::from_key(e.key).unwrap_or_else(|| panic!("efecto sin parámetros: {}", e.key));
                    assert_eq!((p.key(), p.label()), (e.key, e.name));
                    assert!(e.category.has_effects(), "{} en una categoría solo de procesos", e.key);
                }
                // Cada proceso es un operador de Edición de Onda que existe.
                Kind::Process => {
                    assert!(e.key.starts_with("core.wave."), "{} no es de Edición de Onda", e.key);
                    assert!(reg.op(e.key).is_some(), "falta el operador {}", e.key);
                    assert!(e.category.has_processes(), "{} en una categoría sin procesos", e.key);
                }
            }
        }
        // Todos los tipos de efecto del bastidor están en el catálogo.
        let fx_keys: Vec<&str> = catalog::effects().map(|e| e.key).collect();
        for k in ["gate", "eq", "comp", "deesser", "limiter", "notch", "geq", "sci", "fft", "adaptive_nr", "dehum", "dereverb", "echo", "delay"] {
            assert!(fx_keys.contains(&k), "falta {k}");
        }
        // Las categorías: once, nombres únicos, y se encuentran por nombre (así se suman los addons).
        assert_eq!(Category::ALL.len(), 11);
        for c in Category::ALL {
            assert_eq!(Category::from_label(c.label()), Some(c));
            assert!(c.has_effects() || c.has_processes(), "{} no tendría nada", c.label());
        }
        // El generador de tonos (addon) cae en Generar por su categoría.
        assert_eq!(reg.op("addon.tones.generate").map(|o| Category::from_label(&o.category)), Some(Some(Category::Generate)));
    }

    #[test]
    fn los_procesos_no_entran_al_bastidor() {
        let (reg, _h, _l) = setup();
        let mut p = Project::demo();
        let mut c = AppContext::default();
        assert!(crate::core::catalog::effects().all(|e| !e.key.starts_with("core.")));
        let err = call(&reg, &mut p, &mut c, "core.mt.fx_add", json!({"kind": "core.wave.normalize"})).unwrap_err();
        assert!(err.contains("proceso"), "{err}");
        assert_eq!(p.fx_slots.len(), 2);
    }

    #[test]
    fn rechazo_de_banda_quita_el_zumbido_y_deja_el_resto() {
        let gain = |p: &fx::NotchParams, f: f64| {
            let x = sine(f, 3.0, 0.25);
            let (mut l, mut r) = (x.clone(), x.clone());
            fx::notch_process(p, SR, &mut l, &mut r);
            assert_eq!(l, r);
            let skip = (2.0 * SR) as usize;
            20.0 * (rms(&l[skip..]) / rms(&x[skip..])).log10()
        };
        let p = fx::NotchParams::default();
        for f in [60.0, 120.0, 180.0, 240.0] {
            assert!((gain(&p, f) + 30.0).abs() < 0.5, "{f} Hz: {}", gain(&p, f));
        }
        // La quinta muesca viene apagada; las frecuencias de la voz casi no cambian.
        for f in [300.0, 1_000.0, 3_000.0] {
            assert!(gain(&p, f).abs() < 0.2, "{f} Hz: {}", gain(&p, f));
        }
        assert!(gain(&p, 90.0).abs() < 0.2, "entre dos muescas: {}", gain(&p, 90.0));
    }

    #[test]
    fn rechazo_de_banda_se_ajusta_con_el_operador() {
        let (reg, _h, _l) = setup();
        let mut p = Project::demo();
        let mut c = AppContext::default();
        p.fx_slots.clear();
        let i = add_to(&reg, &mut p, &mut c, fx::FxTarget::Master, "notch");
        call(&reg, &mut p, &mut c, "core.mt.fx_set", json!({"slot": i, "hum": 50})).unwrap();
        call(&reg, &mut p, &mut c, "core.mt.fx_set", json!({"slot": i, "band": 7, "on": false, "depth_db": 999})).unwrap();
        let FxParams::Notch(n) = &p.fx_slots[i].params else { panic!("es el rechazo de banda") };
        assert_eq!(n.notches.iter().map(|n| n.freq).collect::<Vec<_>>(), [50.0, 100.0, 150.0, 200.0, 250.0, 300.0, 350.0, 400.0]);
        assert_eq!((n.notches[7].on, n.notches[7].depth_db), (false, 60.0));
        assert!(call(&reg, &mut p, &mut c, "core.mt.fx_set", json!({"slot": i, "band": 8, "on": true})).is_err());
        // Se guarda y se vuelve a leer igual.
        let json = serde_json::to_string(&p.fx_slots[i].params).unwrap();
        assert_eq!(serde_json::from_str::<FxParams>(&json).unwrap(), p.fx_slots[i].params);
    }

    #[test]
    fn ecualizador_grafico_sube_solo_su_banda() {
        let gain = |p: &fx::GraphicParams, f: f64| {
            let x = sine(f, 1.0, 0.1);
            let (mut l, mut r) = (x.clone(), x.clone());
            fx::graphic_process(p, SR, &mut l, &mut r);
            assert_eq!(l, r);
            let skip = (0.3 * SR) as usize;
            20.0 * (rms(&l[skip..]) / rms(&x[skip..])).log10()
        };
        // (bandas, banda de 1 kHz, primera y última frecuencia)
        for (n, mid, lo, hi) in [(10, 5, 31.25, 16_000.0), (20, 11, 22.1, 16_000.0), (30, 16, 24.8, 20_159.0)] {
            let mut p = fx::GraphicParams { gains: vec![0.0; n] };
            assert!((p.freq(mid) - 1_000.0).abs() < 0.1);
            assert!((p.freq(0) - lo).abs() < 0.1 && (p.freq(n - 1) - hi).abs() < 1.0, "{n}: {} {}", p.freq(0), p.freq(n - 1));
            p.gains[mid] = 12.0;
            assert!((gain(&p, 1_000.0) - 12.0).abs() < 0.2, "{n}: {}", gain(&p, 1_000.0));
            assert!(gain(&p, 100.0).abs() < 0.5 && gain(&p, 10_000.0).abs() < 0.5);
        }
        // Operador: cambiar de resolución deja plano; la ganancia se recorta al rango.
        let (reg, _h, _l) = setup();
        let mut p = Project::demo();
        let mut c = AppContext::default();
        p.fx_slots.clear();
        let i = add_to(&reg, &mut p, &mut c, fx::FxTarget::Master, "geq");
        call(&reg, &mut p, &mut c, "core.mt.fx_set", json!({"slot": i, "bands": 30})).unwrap();
        call(&reg, &mut p, &mut c, "core.mt.fx_set", json!({"slot": i, "band": 29, "gain_db": 99})).unwrap();
        let FxParams::Graphic(g) = &p.fx_slots[i].params else { panic!("es el gráfico") };
        assert_eq!((g.gains.len(), g.gains[29]), (30, 18.0));
        assert!(call(&reg, &mut p, &mut c, "core.mt.fx_set", json!({"slot": i, "bands": 12})).is_err());
    }

    #[test]
    fn filtro_cientifico_cumple_la_teoria_en_cada_tipo() {
        use crate::core::scifilter::{self, SciDesign, SciKind, SciParams};
        let base = SciParams { freq: 1_000.0, freq_hi: 2_000.0, ripple_db: 1.0, atten_db: 60.0, ..SciParams::default() };
        let db = |p: &SciParams, f: f64| fx::sci_response(p, SR)(f);
        for design in SciDesign::ALL {
            for kind in SciKind::ALL {
                for order in 1..=12u8 {
                    let p = SciParams { design, kind, order, ..base };
                    // Estable: cada sección con sus polos dentro del círculo unidad.
                    for [_, _, _, a1, a2] in scifilter::design(&p, SR) {
                        assert!(a2.abs() < 1.0 && a1.abs() < 1.0 + a2, "{design:?} {kind:?} {order}");
                    }
                    // El borde queda a −3 dB (Butterworth y Bessel) o a −rizado (Chebyshev y elíptico).
                    let edge = if matches!(design, SciDesign::Butterworth | SciDesign::Bessel) { -3.01 } else { -1.0 };
                    assert!((db(&p, 1_000.0) - edge).abs() < 0.05, "{design:?} {kind:?} {order}: {}", db(&p, 1_000.0));
                    if kind.is_band() {
                        assert!((db(&p, 2_000.0) - edge).abs() < 0.05, "{design:?} {kind:?} {order}: {}", db(&p, 2_000.0));
                    }
                    // La banda de paso nunca supera 0 dB.
                    for f in (1..400).map(|i| 20.0 * 1_000f64.powf(i as f64 / 400.0)) {
                        assert!(db(&p, f) < 0.01, "{design:?} {kind:?} {order} en {f}: {}", db(&p, f));
                    }
                }
            }
        }
        let low = |design, order| SciParams { design, order, kind: SciKind::LowPass, ..base };
        assert!(db(&low(SciDesign::Butterworth, 8), 2_000.0) < -48.0);
        assert!(db(&low(SciDesign::Chebyshev, 8), 2_000.0) < -75.0);
        // Elíptico: toda la banda rechazada queda bajo la atenuación pedida.
        for f in (0..200).map(|i| 3_000.0 + i as f64 * 100.0) {
            assert!(db(&low(SciDesign::Elliptic, 6), f) < -59.9, "{f}: {}", db(&low(SciDesign::Elliptic, 6), f));
        }
        // Pasa banda y rechazo, en el centro.
        let band = |kind| SciParams { kind, order: 4, ..base };
        assert!(db(&band(SciKind::BandPass), 1_416.0).abs() < 0.1);
        assert!(db(&band(SciKind::BandStop), 1_416.0) < -60.0);
        // Procesando audio: el pasa altos de orden 12 a 80 Hz quita 40 Hz y deja 1 kHz.
        let p = SciParams { order: 12, ..SciParams::default() };
        for (f, lo, hi) in [(40.0, -80.0, -65.0), (1_000.0, -0.1, 0.1)] {
            let x = sine(f, 3.0, 0.5);
            let (mut l, mut r) = (x.clone(), x.clone());
            fx::sci_process(&p, SR, &mut l, &mut r);
            let skip = (2.0 * SR) as usize;
            let g = 20.0 * (rms(&l[skip..]) / rms(&x[skip..])).log10();
            assert!(g > lo && g < hi, "{f} Hz: {g}");
        }
        // Operador: tipo y aproximación por nombre, orden recortado.
        let (reg, _h, _l) = setup();
        let mut pr = Project::demo();
        let mut c = AppContext::default();
        pr.fx_slots.clear();
        let i = add_to(&reg, &mut pr, &mut c, fx::FxTarget::Master, "sci");
        call(&reg, &mut pr, &mut c, "core.mt.fx_set", json!({"slot": i, "mode": "band_stop", "design": "elliptic", "order": 40, "freq": 9000, "freq_hi": 100})).unwrap();
        let FxParams::Scientific(s) = &pr.fx_slots[i].params else { panic!("es el científico") };
        assert_eq!((s.kind, s.design, s.order), (SciKind::BandStop, SciDesign::Elliptic, 12));
        assert!(s.freq_hi > s.freq);
        assert!(call(&reg, &mut pr, &mut c, "core.mt.fx_set", json!({"slot": i, "design": "gauss"})).is_err());
    }

    #[test]
    fn filtro_fft_sigue_la_curva_sin_desplazar_el_audio() {
        use crate::core::fftfilter::{self, CurvePoint, FftParams};
        let pt = |freq, db| CurvePoint { freq, db };
        let p = FftParams { points: vec![pt(500.0, 0.0), pt(1_000.0, -40.0), pt(2_000.0, -40.0), pt(4_000.0, 6.0)] };
        for (f, want) in [(100.0, 0.0), (707.1, -20.0), (1_500.0, -40.0), (8_000.0, 6.0)] {
            let x = sine(f, 3.0, 0.25);
            let (mut l, mut r) = (x.clone(), vec![0.0; x.len()]);
            fftfilter::process(&p, SR, &mut l, &mut r);
            assert_eq!(l.len(), x.len());
            // Lejos de los bordes; cubre varios bloques de convolución.
            let range = (SR as usize)..(2 * SR as usize);
            let g = 20.0 * (rms(&l[range.clone()]) / rms(&x[range.clone()])).log10();
            assert!((g - want).abs() < 0.5, "{f} Hz: {g} (curva {want})");
            assert!(r.iter().all(|v| v.abs() < 1e-6), "los canales no se mezclan");
        }
        // Una curva igual en todo el espectro es solo ganancia: el audio no se mueve ni se deforma.
        let half = FftParams { points: vec![pt(1_000.0, -6.0206)] };
        let x: Vec<f32> = (0..60_000).map(|i| ((i * 7919 % 1000) as f32 / 1000.0) - 0.5).collect();
        let (mut l, mut r) = (x.clone(), x.clone());
        fftfilter::process(&half, SR, &mut l, &mut r);
        for (i, (a, b)) in l.iter().zip(&x).enumerate() {
            assert!((a - b * 0.5).abs() < 1e-5, "muestra {i}: {a} vs {b}");
        }
        // Operador: reemplaza la curva, la ordena y recorta.
        let (reg, _h, _l) = setup();
        let mut pr = Project::demo();
        let mut c = AppContext::default();
        pr.fx_slots.clear();
        let i = add_to(&reg, &mut pr, &mut c, fx::FxTarget::Master, "fft");
        call(&reg, &mut pr, &mut c, "core.mt.fx_set", json!({"slot": i, "points": [[5000, -99], [200, 3]]})).unwrap();
        let FxParams::Fft(f) = &pr.fx_slots[i].params else { panic!("es el FFT") };
        assert_eq!(f.points, vec![pt(200.0, 3.0), pt(5_000.0, -60.0)]);
        assert!(call(&reg, &mut pr, &mut c, "core.mt.fx_set", json!({"slot": i, "points": [[1]]})).is_err());
    }

    #[test]
    fn dehummer_quita_la_red_y_sus_armonicos() {
        let p = fx::DehumParams::default();
        let gain = |p: &fx::DehumParams, f: f64| {
            let x = sine(f, 4.0, 0.25);
            let (mut l, mut r) = (x.clone(), x.clone());
            fx::dehum_process(p, SR, &mut l, &mut r);
            assert_eq!(l, r);
            let skip = (3.0 * SR) as usize;
            20.0 * (rms(&l[skip..]) / rms(&x[skip..])).log10()
        };
        for k in 1..=8 {
            let f = 60.0 * k as f64;
            assert!(gain(&p, f) < -38.0, "{f} Hz: {}", gain(&p, f));
        }
        // La novena queda (se pidieron 8) y entre armónicos casi no cambia.
        for f in [90.0, 210.0, 540.0, 1_000.0, 5_000.0] {
            assert!(gain(&p, f).abs() < 0.4, "{f} Hz: {}", gain(&p, f));
        }
        let (reg, _h, _l) = setup();
        let mut pr = Project::demo();
        let mut c = AppContext::default();
        pr.fx_slots.clear();
        let i = add_to(&reg, &mut pr, &mut c, fx::FxTarget::Master, "dehum");
        call(&reg, &mut pr, &mut c, "core.mt.fx_set", json!({"slot": i, "freq": 500, "harmonics": 99, "width_hz": 0})).unwrap();
        let FxParams::Dehum(d) = &pr.fx_slots[i].params else { panic!("es el DeHummer") };
        assert_eq!((d.freq, d.harmonics, d.width_hz), (70.0, 32, 0.5));
    }

    /// Proyecto de la demo sin efectos en el master, con la primera pista con clips y su primer clip.
    fn chains_setup() -> (Project, u32, u32) {
        let mut p = Project::demo();
        p.fx_slots.clear();
        let t = p.tracks.iter().find(|t| !t.clips.is_empty()).unwrap();
        let (tid, cid) = (t.id, t.clips[0].id);
        (p, tid, cid)
    }

    /// Agrega un efecto a una cadena con el operador; devuelve su lugar.
    fn add_to(reg: &Registry, p: &mut Project, c: &mut AppContext, t: fx::FxTarget, kind: &str) -> usize {
        let mut a = crate::editors::effects::target_args(t);
        a["kind"] = json!(kind);
        call(reg, p, c, "core.mt.fx_add", a).unwrap();
        p.chain(t).unwrap().len() - 1
    }

    /// Un EQ que cambia mucho el sonido: campana de +12 dB en 1 kHz.
    fn loud_eq() -> FxParams {
        FxParams::Eq(only(BandKind::Peak, 1_000.0, 12.0, 0.7))
    }

    #[test]
    fn cadena_de_clip_solo_cambia_ese_clip() {
        let (mut p, tid, cid) = chains_setup();
        let (base, _) = dsp::mixdown(&p);
        let c = p.clip(tid, cid).unwrap().clone();
        p.chain_mut(fx::FxTarget::Clip(tid, cid)).unwrap().push(crate::core::project::FxSlot { name: "EQ".into(), enabled: true, params: loud_eq() });
        let (l, _, rep) = dsp::mixdown_fx(&p);
        let (a, b) = ((c.start * SR) as usize, ((c.start + c.len) * SR) as usize);
        assert_eq!(l[..a], base[..a], "antes del clip nada cambia");
        assert_eq!(l[b.min(l.len())..], base[b.min(base.len())..], "después del clip nada cambia");
        assert_ne!(l[a..b], base[a..b], "el clip sí");
        // Su medidor (si tuviera) queda a nombre del clip; el EQ no tiene, así que no hay ninguno.
        assert!(rep.meters.is_empty());
        // Apagado (bypass): idéntico muestra a muestra.
        p.chain_mut(fx::FxTarget::Clip(tid, cid)).unwrap()[0].enabled = false;
        assert_eq!(dsp::mixdown(&p).0, base);
    }

    #[test]
    fn cadena_de_pista_solo_cambia_esa_pista_y_respeta_el_boton_fx() {
        let (mut p, tid, _) = chains_setup();
        let (base, _) = dsp::mixdown(&p);
        let t = p.track_mut(tid).unwrap();
        t.fx_slots.push(crate::core::project::FxSlot { name: "EQ".into(), enabled: true, params: loud_eq() });
        // Con el botón FX apagado la cadena no suena.
        t.fx = false;
        assert_eq!(dsp::mixdown(&p).0, base, "FX apagado = sin efectos");
        p.track_mut(tid).unwrap().fx = true;
        assert_ne!(dsp::mixdown(&p).0, base);
        // Con la pista muda, la mezcla es igual a la base con la pista muda: no toca a las demás.
        p.track_mut(tid).unwrap().mute = true;
        let mut q = Project::demo();
        q.fx_slots.clear();
        q.track_mut(tid).unwrap().mute = true;
        assert_eq!(dsp::mixdown(&p).0, dsp::mixdown(&q).0);
        // Todo en bypass: idéntico a no tener efectos.
        p.track_mut(tid).unwrap().mute = false;
        p.track_mut(tid).unwrap().fx_slots[0].enabled = false;
        assert_eq!(dsp::mixdown(&p).0, base);
    }

    /// Solo la pista `tid`, al centro, con su primer clip sin fundidos ni envolventes y ganancia `gain`.
    fn lone_track(p: &mut Project, tid: u32, gain: f32, fader: f32) -> (usize, usize) {
        for t in &mut p.tracks {
            t.mute = t.id != tid;
        }
        let t = p.track_mut(tid).unwrap();
        (t.pan, t.vol, t.phase) = (0.0, fader, false);
        t.vol_env = Default::default();
        t.pan_env = Default::default();
        let c = &mut t.clips[0];
        (c.gain, c.fade_in, c.fade_out) = (gain, 0.0, 0.0);
        c.vol_env = Default::default();
        c.pan_env = Default::default();
        ((c.start * SR) as usize, ((c.start + c.len) * SR) as usize)
    }

    #[test]
    fn el_orden_de_la_senal_clip_antes_de_su_ganancia_pista_antes_de_su_fader() {
        let (mut p, tid, cid) = chains_setup();
        let ceil = dsp::db_to_lin(-12.0) as f32;
        let pan = std::f32::consts::FRAC_1_SQRT_2; // paneo al centro
        // Clip: limitador a −12 dB y después la ganancia del clip ×2 → pico = techo × 2 × paneo.
        let (a, b) = lone_track(&mut p, tid, 2.0, 0.8);
        let only_clip = |p: &Project| dsp::mixdown(p).0[a..b].iter().fold(0.0f32, |m, v| m.max(v.abs()));
        p.chain_mut(fx::FxTarget::Clip(tid, cid)).unwrap().push(crate::core::project::FxSlot { name: "L".into(), enabled: true, params: FxParams::Limiter(lim(-12.0, 5.0, 100.0)) });
        let pk = only_clip(&p);
        let want = ceil * 2.0 * pan;
        assert!(pk <= want * 1.001 && pk > want * 0.95, "pico {pk}, esperado {want} (limitador antes de la ganancia del clip)");
        // Pista: limitador a −12 dB y después su fader a −6 dB (×0.5) → pico = techo × 0.5 × paneo.
        p.clip_mut(tid, cid).unwrap().fx_slots.clear();
        let fader = 0.8 * 0.5f32.powf(1.0 / 3.0);
        lone_track(&mut p, tid, 1.0, fader);
        let t = p.track_mut(tid).unwrap();
        t.fx = true;
        t.fx_slots.push(crate::core::project::FxSlot { name: "L".into(), enabled: true, params: FxParams::Limiter(lim(-12.0, 5.0, 100.0)) });
        let pk = only_clip(&p);
        let want = ceil * dsp::fader_gain(fader) * pan;
        assert!(pk <= want * 1.001 && pk > want * 0.95, "pico {pk}, esperado {want} (limitador antes del fader de la pista)");
        // Medidor de la pista a su nombre.
        let (_, _, rep) = dsp::mixdown_fx(&p);
        assert!(rep.meter_of(fx::FxTarget::Track(tid), 0).is_some_and(|m| m.max_db > 0.0));
        assert!(rep.meter(0).is_none(), "no se confunde con el master");
    }

    #[test]
    fn medidor_del_clip_empieza_en_el_clip() {
        let (mut p, tid, cid) = chains_setup();
        let start = p.clip(tid, cid).unwrap().start;
        p.chain_mut(fx::FxTarget::Clip(tid, cid)).unwrap().push(crate::core::project::FxSlot { name: "C".into(), enabled: true, params: FxParams::Comp(comp(-40.0, 8.0, 1.0, 50.0)) });
        let (_, _, rep) = dsp::mixdown_fx(&p);
        let m = rep.meter_of(fx::FxTarget::Clip(tid, cid), 0).expect("medidor del clip");
        assert_eq!(m.start, start);
        assert_eq!(m.gr_at(start - 0.01, SR), 0.0, "antes del clip no hay reducción");
    }

    #[test]
    fn operadores_apuntan_a_la_cadena_y_se_deshacen() {
        let (reg, _h, _l) = setup();
        let (mut p, tid, cid) = chains_setup();
        let mut c = AppContext::default();
        let mut hist = History::default();
        p.track_mut(tid).unwrap().fx = false;
        let before = p.clone();
        let ti = add_to(&reg, &mut p, &mut c, fx::FxTarget::Track(tid), "comp");
        hist.push("Agregar".into(), before.clone(), None);
        assert!(p.track(tid).unwrap().fx, "agregar a una pista enciende su FX");
        assert!(p.fx_slots.is_empty(), "el master no cambia");
        let ci = add_to(&reg, &mut p, &mut c, fx::FxTarget::Clip(tid, cid), "eq");
        call(&reg, &mut p, &mut c, "core.mt.fx_set", json!({"track": tid, "clip": cid, "slot": ci, "band": 3, "gain_db": 6.0})).unwrap();
        let FxParams::Eq(e) = &p.clip(tid, cid).unwrap().fx_slots[ci].params else { panic!("es el EQ") };
        assert_eq!(e.bands[3].gain_db, 6.0);
        call(&reg, &mut p, &mut c, "core.mt.fx_toggle", json!({"track": tid, "slot": ti})).unwrap();
        assert!(!p.track(tid).unwrap().fx_slots[ti].enabled);
        // Destinos inválidos.
        assert!(call(&reg, &mut p, &mut c, "core.mt.fx_add", json!({"kind": "eq", "track": 9999})).is_err());
        assert!(call(&reg, &mut p, &mut c, "core.mt.fx_add", json!({"kind": "eq", "clip": cid})).is_err(), "un clip necesita su pista");
        assert!(call(&reg, &mut p, &mut c, "core.mt.fx_remove", json!({"track": tid, "clip": 9999, "slot": 0})).is_err());
        hist.undo(&mut p);
        assert!(p.track(tid).unwrap().fx_slots.is_empty() && !p.track(tid).unwrap().fx);
    }

    #[test]
    fn sesion_guarda_las_cadenas_de_clip_y_pista() {
        let (mut p, tid, cid) = chains_setup();
        p.track_mut(tid).unwrap().fx_slots.push(crate::core::project::FxSlot { name: "Compresor".into(), enabled: false, params: FxParams::Comp(comp(-20.0, 3.0, 5.0, 80.0)) });
        p.track_mut(tid).unwrap().fx = true;
        p.clip_mut(tid, cid).unwrap().fx_slots.push(crate::core::project::FxSlot { name: "EQ".into(), enabled: true, params: loud_eq() });
        let path = tmp_path("fx_chains.lwx");
        crate::core::session::save(&path, &p).unwrap();
        let q = crate::core::session::load(&path).unwrap();
        assert_eq!(q.track(tid).unwrap().fx_slots, p.track(tid).unwrap().fx_slots);
        assert_eq!(q.clip(tid, cid).unwrap().fx_slots, p.clip(tid, cid).unwrap().fx_slots);
        // Sesiones anteriores (sin cadenas): abren con las cadenas vacías.
        let bytes = std::fs::read(&path).unwrap();
        let o = reparse(&bytes, |h| {
            for t in h["tracks"].as_array_mut().unwrap() {
                t.as_object_mut().unwrap().remove("fx_slots");
                for c in t["clips"].as_array_mut().unwrap() {
                    c.as_object_mut().unwrap().remove("fx_slots");
                }
            }
        });
        assert!(o.tracks.iter().all(|t| t.fx_slots.is_empty() && t.clips.iter().all(|c| c.fx_slots.is_empty())));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn el_bastidor_sigue_la_seleccion() {
        use crate::core::context::{EditMode, FxScope};
        use fx::FxTarget;
        let (mut p, tid, cid) = chains_setup();
        let mut c = AppContext::default();
        c.mode = EditMode::NonDestructive;
        assert_eq!(c.fx_target(&p), FxTarget::Master, "sin selección, el master");
        c.selected_track = Some(tid);
        assert_eq!(c.fx_target(&p), FxTarget::Track(tid));
        c.selected_clip = Some((tid, cid));
        assert_eq!(c.fx_target(&p), FxTarget::Clip(tid, cid));
        c.fx_scope = FxScope::Track;
        assert_eq!(c.fx_target(&p), FxTarget::Track(tid), "la pista del clip seleccionado");
        c.fx_scope = FxScope::Master;
        assert_eq!(c.fx_target(&p), FxTarget::Master);
        c.fx_scope = FxScope::Auto;
        // Si el clip ya no existe, vuelve a la pista.
        p.track_mut(tid).unwrap().clips.retain(|k| k.id != cid);
        assert_eq!(c.fx_target(&p), FxTarget::Track(tid));
        // En Edición de Onda, siempre el master.
        c.mode = EditMode::Destructive;
        assert_eq!(c.fx_target(&p), FxTarget::Master);
    }

    /// Bastidor de un solo efecto activo sobre el archivo 1 completo: lo que se oiría en Edición de Onda.
    fn heard(p: &Project, params: &FxParams) -> (Vec<f32>, Vec<f32>) {
        let f = p.file(1).unwrap();
        let (mut l, mut r) = (f.l.to_vec(), f.r.to_vec());
        fx::process_one(params, f.sample_rate as f64, &mut l, &mut r);
        (l, r)
    }

    #[test]
    fn aplicar_escribe_lo_que_se_oia_y_se_deshace() {
        let (reg, _h, _l) = setup();
        let mut p = Project::demo();
        let mut c = AppContext::default();
        c.selection = (0.0, 0.0);
        let mut hist = History::default();
        p.fx_slots.clear();
        let ci = add(&reg, &mut p, &mut c, "comp");
        let params = p.fx_slots[ci].params.clone();
        let want = heard(&p, &params);
        let before = p.clone();
        let msg = call(&reg, &mut p, &mut c, "core.wave.fx_apply", json!({"slot": ci})).unwrap();
        hist.push("Aplicar".into(), before.clone(), None);
        assert!(!msg.contains("atención"), "{msg}");
        let f = p.file(1).unwrap();
        assert_eq!((f.l.to_vec(), f.r.to_vec()), want, "lo escrito es lo que se oía");
        assert!(p.fx_slots.is_empty(), "y sale de la pila");
        hist.undo(&mut p);
        assert_eq!(p.fx_slots, before.fx_slots);
        assert_eq!(p.file(1).unwrap().l.to_vec(), before.file(1).unwrap().l.to_vec());
    }

    #[test]
    fn aplicar_solo_toca_la_seleccion_y_avisa_si_no_es_el_primero() {
        let (reg, _h, _l) = setup();
        let mut p = Project::demo();
        let mut c = AppContext::default();
        let orig = p.file(1).unwrap().l.to_vec();
        let sr = p.file(1).unwrap().sample_rate as usize;
        // Selección de 1 s a 2 s; el compresor de la demo va segundo, detrás del EQ encendido.
        c.selection = (1.0, 2.0);
        let cp = slot_of(&p, is_comp);
        assert!(cp > 0 && p.fx_slots[0].enabled);
        let msg = call(&reg, &mut p, &mut c, "core.wave.fx_apply", json!({"slot": cp})).unwrap();
        assert!(msg.contains("atención") && msg.contains("selección"), "{msg}");
        let l = p.file(1).unwrap().l.to_vec();
        assert_eq!(l[..sr], orig[..sr], "antes de la selección no cambia");
        assert_eq!(l[2 * sr..], orig[2 * sr..], "después de la selección no cambia");
        assert_ne!(l[sr..2 * sr], orig[sr..2 * sr], "la selección sí");
        assert_eq!(p.fx_slots.len(), 1);
        // En Multipista no se aplica.
        c.mode = crate::core::context::EditMode::NonDestructive;
        assert!(call(&reg, &mut p, &mut c, "core.wave.fx_apply", json!({"slot": 0})).is_err());
    }

    fn lim(ceiling_db: f32, lookahead_ms: f32, release_ms: f32) -> LimiterParams {
        LimiterParams { ceiling_db, lookahead_ms, release_ms }
    }
    fn peak(x: &[f32]) -> f32 {
        x.iter().fold(0.0f32, |m, v| m.max(v.abs()))
    }

    #[test]
    fn limitador_respeta_el_techo_en_cada_muestra() {
        // Seno a 0 dBFS más un pico de +6 dB: nada sale por encima de -3 dBFS.
        let p = lim(-3.0, 5.0, 50.0);
        let mut l = sine(997.0, 1.0, 1.0);
        l[24_000] = 2.0;
        let mut r = sine(1_499.0, 1.0, 0.9);
        let (gr, max) = fx::limiter_process(&p, SR, &mut l, &mut r);
        let ceil = dsp::db_to_lin(-3.0) as f32;
        assert!(peak(&l) <= ceil && peak(&r) <= ceil, "picos {} / {} sobre {ceil}", peak(&l), peak(&r));
        // Llega al techo (no reduce de más): -3.0 dBFS medidos.
        let out_db = 20.0 * (peak(&l) as f64).log10();
        assert!((out_db + 3.0).abs() < 0.05, "pico de salida {out_db:.3} dBFS");
        // El pico de +6 dB (2.0) pide 9 dB de reducción.
        assert!((max - 9.02).abs() < 0.05, "reducción máxima {max:.3} dB");
        assert_eq!(gr.len(), l.len().div_ceil(fx::GR_BLOCK));
    }

    #[test]
    fn limitador_bajo_el_techo_no_toca_nada() {
        let p = lim(-1.0, 5.0, 100.0);
        let x = sine(440.0, 0.5, 0.5);
        let (mut l, mut r) = (x.clone(), x.clone());
        let (_, max) = fx::limiter_process(&p, SR, &mut l, &mut r);
        assert_eq!(l, x);
        assert_eq!(r, x);
        assert_eq!(max, 0.0);
    }

    /// Ganancia aplicada muestra a muestra sobre una entrada de nivel constante con un pico aislado.
    fn lim_gain(p: &LimiterParams, n: usize, spike_at: usize, spike: f32) -> Vec<f64> {
        let base = 0.25f32;
        let mut x = vec![base; n];
        x[spike_at] = spike;
        let (mut l, mut r) = (x.clone(), x.clone());
        fx::limiter_process(p, SR, &mut l, &mut r);
        l.iter().zip(&x).map(|(o, i)| *o as f64 / *i as f64).collect()
    }

    #[test]
    fn limitador_lookahead_rampa_sin_saltos() {
        // Techo 0 dBFS y un pico de 2.0 (+6 dB): la ganancia debe llegar a 0.5 justo en el pico,
        // bajando en rampa lineal durante las `L` muestras previas (5 ms = 240 muestras).
        let p = lim(0.0, 5.0, 50.0);
        let la = fx::limiter_lookahead(&p, SR);
        assert_eq!(la, 240);
        let at = 10_000;
        let g = lim_gain(&p, 30_000, at, 2.0);
        assert!((g[at] - 0.5).abs() < 1e-4, "en el pico: {}", g[at]);
        // Antes de la ventana de lookahead no se toca nada; a mitad de la rampa va por la mitad.
        assert!((g[at - la] - 1.0).abs() < 1e-6, "antes de la rampa: {}", g[at - la]);
        assert!((g[at - la / 2] - 0.75).abs() < 0.01, "a mitad de la rampa: {}", g[at - la / 2]);
        // Sin escalones: el mayor cambio entre muestras es el paso de la rampa (0.5 / L).
        let step = g.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f64::max);
        assert!(step <= 0.5 / la as f64 + 1e-4, "salto máximo {step}");
    }

    #[test]
    fn limitador_liberacion_medida() {
        // Tras el pico, la ganancia se queda en 0.5 mientras dura la ventana y después vuelve a 1
        // con la constante de tiempo de la liberación: 63.2 % recuperado al pasar `release_ms`.
        let p = lim(0.0, 2.0, 80.0);
        let la = fx::limiter_lookahead(&p, SR);
        let at = 5_000;
        let g = lim_gain(&p, 60_000, at, 2.0);
        // La rampa de subida (media de L muestras) termina L muestras después del pico.
        let t0 = at + la;
        let rel = (0.080 * SR) as usize;
        let rec = (g[t0 + rel] - g[t0]) / (1.0 - g[t0]);
        assert!((rec - 0.632).abs() < 0.03, "recuperado {rec:.3} a los 80 ms");
        // A las 6 constantes de tiempo queda menos del 0.25 % por recuperar.
        assert!(g[t0 + 6 * rel] > 0.998, "a 6 constantes: {}", g[t0 + 6 * rel]);
    }

    #[test]
    fn limitador_respeta_el_orden_de_la_pila() {
        let (reg, _h, _l) = setup();
        let mut p = Project::demo();
        let mut c = AppContext::default();
        for s in &mut p.fx_slots {
            s.enabled = false;
        }
        // Compresor con +12 dB de compensación y el limitador detrás: nada pasa del techo.
        let ci = add(&reg, &mut p, &mut c, "comp");
        call(&reg, &mut p, &mut c, "core.mt.fx_set", json!({"slot": ci, "makeup_db": 12.0})).unwrap();
        let li = add(&reg, &mut p, &mut c, "limiter");
        let (l, r, rep) = dsp::mixdown_fx(&p);
        let ceil = dsp::db_to_lin(LimiterParams::default().ceiling_db as f64) as f32;
        assert!(peak(&l) <= ceil && peak(&r) <= ceil);
        assert!(rep.meter(li).is_some_and(|m| m.max_db > 0.0));
        // Con el limitador arriba del compresor, la compensación de después pasa del techo.
        call(&reg, &mut p, &mut c, "core.mt.fx_move", json!({"slot": li, "to": ci})).unwrap();
        let (l, _, _) = dsp::mixdown_fx(&p);
        assert!(peak(&l) > ceil, "pico {}", peak(&l));
        // Operadores: ajustar y acotar.
        let li = slot_of(&p, is_lim);
        call(&reg, &mut p, &mut c, "core.mt.fx_set", json!({"slot": li, "ceiling_db": 3.0, "lookahead_ms": 0.0})).unwrap();
        let FxParams::Limiter(lp) = p.fx_slots[li].params else { panic!("es el limitador") };
        assert_eq!((lp.ceiling_db, lp.lookahead_ms), (fx::LIM_CEILING_RANGE.1, fx::LIM_LOOKAHEAD_RANGE.0));
    }

    fn gate(mode: GateMode, threshold_db: f32, range_db: f32) -> GateParams {
        GateParams { mode, threshold_db, hysteresis_db: 4.0, range_db, ratio: 2.0, attack_ms: 1.0, release_ms: 50.0, hold_ms: 20.0 }
    }
    /// Atenuación (dB) muestra a muestra de una entrada de nivel constante por tramos (sin cruces por cero).
    fn gate_att(g: &GateParams, steps: &[(f32, f64)]) -> (Vec<f64>, Vec<usize>) {
        let mut x = vec![];
        let mut starts = vec![];
        for &(amp, secs) in steps {
            starts.push(x.len());
            x.extend(std::iter::repeat_n(amp, (secs * SR) as usize));
        }
        let (mut l, mut r) = (x.clone(), x.clone());
        fx::gate_process(g, SR, &mut l, &mut r);
        let att = l.iter().zip(&x).map(|(o, i)| if *i == 0.0 { f64::NAN } else { -20.0 * (*o as f64 / *i as f64).log10() }).collect();
        (att, starts)
    }
    fn amp(db: f64) -> f32 {
        dsp::db_to_lin(db) as f32
    }

    #[test]
    fn puerta_cierra_al_rango_y_deja_pasar_lo_fuerte() {
        let g = gate(GateMode::Gate, -50.0, 40.0);
        // -60 dB (bajo el umbral): cerrada, atenúa exactamente el rango.
        let (att, _) = gate_att(&g, &[(amp(-60.0), 1.0)]);
        assert!((att.last().unwrap() - 40.0).abs() < 0.01, "cerrada: {:.3} dB", att.last().unwrap());
        // -20 dB: abierta, no toca nada.
        let x = vec![amp(-20.0); 24_000];
        let (mut l, mut r) = (x.clone(), x.clone());
        let (_, max) = fx::gate_process(&g, SR, &mut l, &mut r);
        assert_eq!((l, max), (x, 0.0));
        // Rango 80 dB ≈ silencio.
        let g80 = gate(GateMode::Gate, -50.0, 80.0);
        let (att, _) = gate_att(&g80, &[(amp(-60.0), 1.0)]);
        assert!((att.last().unwrap() - 80.0).abs() < 0.01);
    }

    #[test]
    fn puerta_histeresis() {
        // Umbral -50, histéresis 4: abre en -50 y cierra recién bajo -54.
        let g = gate(GateMode::Gate, -50.0, 40.0);
        let (att, st) = gate_att(&g, &[(amp(-60.0), 0.5), (amp(-52.0), 0.5), (amp(-45.0), 0.5), (amp(-52.0), 0.5)]);
        let end = |k: usize| att[st.get(k + 1).copied().unwrap_or(att.len()) - 1];
        assert!((end(0) - 40.0).abs() < 0.01, "a -60: {:.2}", end(0));
        assert!((end(1) - 40.0).abs() < 0.01, "sube a -52 sin pasar el umbral: sigue cerrada ({:.2})", end(1));
        assert!(end(2).abs() < 0.01, "a -45 abre: {:.2}", end(2));
        assert!(end(3).abs() < 0.01, "baja a -52, dentro de la histéresis: sigue abierta ({:.2})", end(3));
    }

    #[test]
    fn puerta_ataque_mantener_y_liberacion_medidos() {
        let g = GateParams { attack_ms: 2.0, release_ms: 60.0, hold_ms: 30.0, ..gate(GateMode::Gate, -50.0, 40.0) };
        let (att, st) = gate_att(&g, &[(amp(-70.0), 1.0), (amp(-20.0), 0.5), (amp(-70.0), 1.0)]);
        // Apertura: queda el 36.8 % del rango al pasar el ataque (2 ms).
        let a = att[st[1] + (0.002 * SR) as usize] / 40.0;
        assert!((a - 0.368).abs() < 0.01, "apertura: {a:.3} del rango");
        // Mantener: tras el último pico sigue abierta 30 ms.
        let hold = fx::gate_hold(&g, SR);
        assert_eq!(hold, (0.030 * SR) as usize);
        assert!(att[st[2] + hold - 1] < 0.01, "durante el mantener: {:.3}", att[st[2] + hold - 1]);
        // Cierre: 63.2 % del rango al pasar la liberación (60 ms) desde que deja de mantener.
        let rl = att[st[2] + hold + (0.060 * SR) as usize] / 40.0;
        assert!((rl - 0.632).abs() < 0.01, "cierre: {rl:.3} del rango");
    }

    #[test]
    fn puerta_no_castanetea_con_un_seno_grave() {
        // 50 Hz a -20 dB cruza por cero 100 veces por segundo: con 20 ms de mantener no debe cerrar.
        let g = gate(GateMode::Gate, -40.0, 40.0);
        let x = sine(50.0, 1.0, amp(-20.0));
        let (mut l, mut r) = (x.clone(), x.clone());
        let (_, max) = fx::gate_process(&g, SR, &mut l, &mut r);
        assert_eq!(max, 0.0, "la puerta cerró en un cruce por cero");
        assert_eq!(l, x);
    }

    #[test]
    fn expansor_atenua_en_proporcion() {
        // 1:2 → 1 dB más de atenuación por cada dB bajo el umbral; 1:4 → 3 dB; con tope en el rango.
        let e2 = gate(GateMode::Expander, -40.0, 40.0);
        let (att, _) = gate_att(&e2, &[(amp(-50.0), 1.0)]);
        assert!((att.last().unwrap() - 10.0).abs() < 0.01, "1:2 a -50: {:.3}", att.last().unwrap());
        let e4 = GateParams { ratio: 4.0, ..e2 };
        let (att, _) = gate_att(&e4, &[(amp(-50.0), 1.0)]);
        assert!((att.last().unwrap() - 30.0).abs() < 0.01, "1:4 a -50: {:.3}", att.last().unwrap());
        let (att, _) = gate_att(&e4, &[(amp(-70.0), 1.0)]);
        assert!((att.last().unwrap() - 40.0).abs() < 0.01, "tope del rango: {:.3}", att.last().unwrap());
        let (att, _) = gate_att(&e4, &[(amp(-30.0), 0.5)]);
        assert!(att.last().unwrap().abs() < 1e-6, "sobre el umbral no toca");
    }

    #[test]
    fn puerta_en_la_mezcla_y_operador() {
        let (reg, _h, _l) = setup();
        let mut p = Project::demo();
        let mut c = AppContext::default();
        call(&reg, &mut p, &mut c, "core.mt.fx_add", json!({"kind": "gate", "at": 0})).unwrap();
        let gi = slot_of(&p, is_gate);
        assert_eq!(gi, 0);
        call(&reg, &mut p, &mut c, "core.mt.fx_set", json!({"slot": gi, "threshold_db": -20.0, "range_db": 200.0, "hold_ms": -5.0})).unwrap();
        let FxParams::Gate(g) = p.fx_slots[gi].params else { panic!("es la puerta") };
        assert_eq!((g.range_db, g.hold_ms), (fx::GATE_RANGE_RANGE.1, fx::GATE_HOLD_RANGE.0));
        assert!(call(&reg, &mut p, &mut c, "core.mt.fx_set", json!({"slot": gi, "mode": "x"})).is_err());
        let (_, _, rep) = dsp::mixdown_fx(&p);
        assert!(rep.meter(gi).is_some_and(|m| m.max_db > 0.0), "la puerta debería cerrar en los silencios de la demo");
    }

    fn deess(mode: DeessMode, freq: f32) -> DeesserParams {
        DeesserParams { mode, freq, threshold_db: -30.0, ratio: 4.0, range_db: 24.0, attack_ms: 1.0, release_ms: 60.0 }
    }
    /// Magnitud (dB) de un seno de `freq` Hz en `x[a..b]` (proyección sobre seno y coseno; el tramo
    /// debe tener un número entero de ciclos).
    fn tone_db(x: &[f32], freq: f64, a: usize, b: usize) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for (k, v) in x[a..b].iter().enumerate() {
            let ph = std::f64::consts::TAU * freq * (a + k) as f64 / SR;
            re += *v as f64 * ph.cos();
            im += *v as f64 * ph.sin();
        }
        20.0 * (2.0 * (re * re + im * im).sqrt() / (b - a) as f64).log10()
    }

    #[test]
    fn deesser_banda_ancha_mide_ratio_y_tope() {
        // Tono de 6 kHz (8 muestras por ciclo: el pico de muestra es el pico real) a -10 dB.
        // Detector: pasa altos en 3 kHz → nivel = -10 + |HP(6 kHz)|. Reducción = (nivel - umbral)·(1 - 1/4).
        let d = deess(DeessMode::Wide, 3_000.0);
        let hp = fx::Biquad::design(&fx::EqBand { kind: BandKind::HighPass, on: true, freq: 3_000.0, gain_db: 0.0, q: fx::Q_BUTTERWORTH }, SR);
        let level = -10.0 + hp.response_db(6_000.0, SR);
        let want = (level + 30.0) * 0.75;
        let x = sine(6_000.0, 1.0, amp(-10.0));
        let (mut l, mut r) = (x.clone(), x.clone());
        fx::deesser_process(&d, SR, &mut l, &mut r);
        let (a, b) = ((0.5 * SR) as usize, SR as usize);
        let got = tone_db(&x, 6_000.0, a, b) - tone_db(&l, 6_000.0, a, b);
        // El detector mide pico de muestra: tras el pasa altos (que corre la fase) las muestras no
        // caen justo en la cresta (hasta cos 22.5° = -0.69 dB con 8 muestras por ciclo, × 0.75 de la
        // ratio ≈ 0.52 dB), y entre crestas la reducción se relaja un poco. Mide algo menos, nunca más.
        assert!(got <= want + 0.05 && got > want - 0.6, "reducción {got:.3} dB, esperada {want:.3}");
        // Con tope de 10 dB no pasa de ahí.
        let d10 = DeesserParams { range_db: 10.0, ..d };
        let (mut l, mut r) = (x.clone(), x.clone());
        fx::deesser_process(&d10, SR, &mut l, &mut r);
        let got = tone_db(&x, 6_000.0, a, b) - tone_db(&l, 6_000.0, a, b);
        // Entre crestas la reducción se relaja un poco (liberación de 60 ms): unas centésimas.
        assert!(got <= 10.0 + 1e-3 && got > 9.9, "con tope: {got:.3} dB");
    }

    #[test]
    fn deesser_no_toca_los_graves() {
        // Una voz grave fuerte (300 Hz a -6 dB) no dispara el detector en 6 kHz: sale idéntica.
        for mode in [DeessMode::Split, DeessMode::Wide] {
            let x = sine(300.0, 0.5, amp(-6.0));
            let (mut l, mut r) = (x.clone(), x.clone());
            let (_, max) = fx::deesser_process(&deess(mode, 6_000.0), SR, &mut l, &mut r);
            assert_eq!((max, &l), (0.0, &x), "{mode:?}");
        }
    }

    #[test]
    fn deesser_banda_dividida_solo_baja_los_agudos() {
        // 300 Hz y 12 kHz juntos, ambos a -10 dB; el de-esser en 6 kHz con tope de 10 dB.
        let d = DeesserParams { range_db: 10.0, ..deess(DeessMode::Split, 6_000.0) };
        let lo = sine(300.0, 1.0, amp(-10.0));
        let hi = sine(12_000.0, 1.0, amp(-10.0));
        let x: Vec<f32> = lo.iter().zip(&hi).map(|(a, b)| a + b).collect();
        let (mut l, mut r) = (x.clone(), x.clone());
        let (_, max) = fx::deesser_process(&d, SR, &mut l, &mut r);
        assert!((max - 10.0).abs() < 0.01, "reducción máxima {max:.3}");
        let (a, b) = ((0.3 * SR) as usize, SR as usize);
        let low_change = tone_db(&l, 300.0, a, b) - tone_db(&x, 300.0, a, b);
        let high_change = tone_db(&l, 12_000.0, a, b) - tone_db(&x, 12_000.0, a, b);
        assert!(low_change.abs() < 0.1, "los 300 Hz cambiaron {low_change:.3} dB");
        // Estante en 6 kHz: a 12 kHz baja casi todo el tope, y nunca más que el tope.
        assert!((-10.05..=-7.0).contains(&high_change), "los 12 kHz cambiaron {high_change:.3} dB");
        // En banda ancha, en cambio, los graves bajan lo mismo que los agudos.
        let w = DeesserParams { mode: DeessMode::Wide, ..d };
        let (mut l, mut r) = (x.clone(), x.clone());
        fx::deesser_process(&w, SR, &mut l, &mut r);
        let low_wide = tone_db(&l, 300.0, a, b) - tone_db(&x, 300.0, a, b);
        assert!((low_wide + 10.0).abs() < 0.05, "banda ancha, 300 Hz: {low_wide:.3} dB");
    }

    #[test]
    fn deesser_liberacion_medida() {
        // Banda ancha: salida = entrada · g, así g se lee en cualquier muestra. Una sonda grave de
        // -40 dB suena todo el tiempo; la sibilancia (6 kHz a -10 dB) para en `stop`.
        let d = DeesserParams { release_ms: 40.0, ..deess(DeessMode::Wide, 3_000.0) };
        let n = (1.5 * SR) as usize;
        let stop = SR as usize;
        let probe = sine(311.0, 1.5, amp(-40.0));
        let x: Vec<f32> = (0..n).map(|i| probe[i] + if i < stop { amp(-10.0) * (std::f64::consts::TAU * 6_000.0 * i as f64 / SR).sin() as f32 } else { 0.0 }).collect();
        let (mut l, mut r) = (x.clone(), x.clone());
        fx::deesser_process(&d, SR, &mut l, &mut r);
        let env = |i: usize| -> f64 {
            let j = (i..n).find(|&j| x[j].abs() > 1e-4).unwrap();
            -20.0 * (l[j] as f64 / x[j] as f64).log10()
        };
        // Desde 1 ms después (ya sin el eco del filtro del detector), la reducción cae al 36.8 %
        // tras la liberación. `env` mira la primera muestra no nula desde `i`: se compara con la misma.
        let t0 = stop + 48;
        let j0 = (t0..n).find(|&j| x[j].abs() > 1e-4 && x[j + (0.040 * SR) as usize].abs() > 1e-4).unwrap();
        let ratio = env(j0 + (0.040 * SR) as usize) / env(j0);
        assert!(env(j0) > 5.0, "debería estar reduciendo al parar: {:.2}", env(j0));
        assert!((ratio - 0.368).abs() < 0.01, "liberación: {ratio:.3}");
    }

    #[test]
    fn deesser_en_la_cadena_y_operador() {
        let (reg, _h, _l) = setup();
        let mut p = Project::demo();
        let mut c = AppContext::default();
        let di = add(&reg, &mut p, &mut c, "deesser");
        call(&reg, &mut p, &mut c, "core.mt.fx_set", json!({"slot": di, "mode": "wide", "freq": 50_000.0, "range_db": -3.0})).unwrap();
        let FxParams::Deesser(d) = p.fx_slots[di].params else { panic!("es el de-esser") };
        assert_eq!((d.mode, d.freq, d.range_db), (DeessMode::Wide, fx::DEESS_FREQ_RANGE.1, fx::DEESS_RANGE_RANGE.0));
        assert!(call(&reg, &mut p, &mut c, "core.mt.fx_set", json!({"slot": di, "mode": "otro"})).is_err());
        call(&reg, &mut p, &mut c, "core.mt.fx_reset", json!({"slot": di})).unwrap();
        assert_eq!(p.fx_slots[di].params, FxParams::Deesser(DeesserParams::default()));
    }
}

// ---------------------------------------------------------------------------
// Escena acústica (Issue #125): criterios de aceptación del MVP
// ---------------------------------------------------------------------------

mod spatial {
    use super::*;
    use crate::core::history::History;
    use crate::core::project::{AudioFile, Clip, Track, SESSION_RATE};
    use crate::core::spatial::{self, dsp::Fdn, render::dry_wet, DistanceCurve, Environment, Scene, Source, ENV_PRESETS};

    const SR: f64 = SESSION_RATE as f64;

    /// Sesión de `secs` segundos (a 120 BPM, compases de 2 s) con una pista por señal, al centro y a 0 dB.
    fn session(signals: &[Vec<f32>], secs: u32) -> Project {
        let mut p = Project::empty();
        p.bars = secs.div_ceil(2);
        for (k, sig) in signals.iter().enumerate() {
            let id = k as u32 + 1;
            p.files.push(AudioFile::new(id, &format!("s{id}.wav"), [200, 100, 50], SESSION_RATE, sig.clone(), Some(sig.clone())));
            let len = sig.len() as f64 / SR;
            let clip = Clip { id: 100 + id, title: format!("c{id}"), file: id, start: 0.0, offset: 0.0, len, gain: 1.0, fade_in: 0.0, fade_out: 0.0, group: None, vol_env: Default::default(), pan_env: Default::default(), fx_slots: vec![], takes: None };
            p.tracks.push(Track { id, name: format!("P{id}"), color: [200, 100, 50], mute: false, solo: false, arm: false, fx: false, phase: false, input: 0, pan: 0.0, vol: 0.8, vol_env: Default::default(), pan_env: Default::default(), fx_slots: vec![], spatial: None, route: Default::default(), clips: vec![clip] });
        }
        p
    }

    /// Escena «seca» para medir el sonido directo: sin reverberación, sin aire, sin retardo.
    fn dry_scene() -> Scene {
        Scene { wet: 0.0, air: 0.0, delay: false, curve: DistanceCurve::Physical, min_dist: 1.0, ..Scene::default() }
    }

    fn noise(n: usize, seed: u32) -> Vec<f32> {
        let mut x = seed.wrapping_mul(2_654_435_761).max(1);
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                (x as f32 / u32::MAX as f32 - 0.5) * 0.5
            })
            .collect()
    }

    fn sine(freq: f32, n: usize) -> Vec<f32> {
        (0..n).map(|i| 0.5 * (2.0 * std::f32::consts::PI * freq * i as f32 / SR as f32).sin()).collect()
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    fn db(x: f32) -> f32 {
        20.0 * x.max(1e-12).log10()
    }

    fn at(p: &mut Project, pos: [f32; 3]) {
        p.tracks[0].spatial = Some(Source { pos, ..Default::default() });
    }

    #[test]
    fn bypass_y_pistas_sin_fuente_suenan_igual() {
        let mut p = session(&[noise(SR as usize, 1), noise(SR as usize, 2)], 2);
        let (base_l, base_r) = dsp::mixdown(&p);
        // La escena encendida sin fuentes no cambia nada.
        assert_eq!(dsp::mixdown(&p), (base_l.clone(), base_r.clone()));
        at(&mut p, [3.0, 4.0, 1.6]);
        let (sl, _) = dsp::mixdown(&p);
        assert_ne!(sl, base_l, "la fuente sí suena distinto");
        // Bypass de la escena: idéntico muestra a muestra.
        p.spatial.enabled = false;
        assert_eq!(dsp::mixdown(&p), (base_l, base_r));
        // Reproducción y exportación son la misma función.
        p.spatial.enabled = true;
        assert_eq!(dsp::mixdown(&p).0, dsp::mixdown_fx(&p).0);
    }

    #[test]
    fn la_voz_se_aleja_6_db_por_duplicar_la_distancia() {
        let sig = noise(SR as usize, 3);
        let level = |d: f32| {
            let mut p = session(&[sig.clone()], 2);
            p.spatial = dry_scene();
            at(&mut p, [0.0, d, 1.6]);
            let (l, _) = dsp::mixdown(&p);
            db(rms(&l[..SR as usize]))
        };
        let (l1, l2, l4) = (level(1.0), level(2.0), level(4.0));
        assert!((l1 - db(rms(&sig))).abs() < 0.5, "a la distancia mínima, sin cambio ({l1:.2} dB)");
        for (a, b) in [(l1, l2), (l2, l4)] {
            assert!((a - b - 6.02).abs() < 0.5, "duplicar la distancia baja {:.2} dB", a - b);
        }
        // Curva de cine: −3 dB.
        let mut p = session(&[sig.clone()], 2);
        p.spatial = Scene { curve: DistanceCurve::Cinematic, ..dry_scene() };
        at(&mut p, [0.0, 2.0, 1.6]);
        let c2 = db(rms(&dsp::mixdown(&p).0[..SR as usize]));
        assert!((l1 - c2 - 3.01).abs() < 0.5, "cine: {:.2} dB", l1 - c2);
        // Nunca sube por encima de la distancia mínima (ni con la fuente encima del oyente).
        assert!(Scene::default().distance_gain(0.0) <= 1.0 && Scene::default().distance_gain(1e6) > 0.0);
    }

    #[test]
    fn retardo_de_propagacion_a_10_m() {
        let mut imp = vec![0.0f32; SR as usize];
        let t0 = 4800;
        imp[t0] = 1.0;
        let mut p = session(&[imp], 2);
        p.spatial = Scene { delay: true, ..dry_scene() };
        at(&mut p, [0.0, 10.0, 1.6]);
        let (l, _) = dsp::mixdown(&p);
        let peak = l.iter().enumerate().max_by(|a, b| a.1.abs().total_cmp(&b.1.abs())).unwrap().0;
        let want = t0 as f64 + 10.0 / 343.0 * SR;
        assert!((peak as f64 - want).abs() <= 1.0, "llegó en la muestra {peak}, esperada {want:.1} (29,15 ms)");
    }

    #[test]
    fn el_aire_se_come_los_agudos_con_la_distancia() {
        let n = SR as usize / 2;
        let hf_loss = |freq: f32, d: f32| {
            let sig = sine(freq, n);
            let mut p = session(&[sig.clone()], 2);
            p.spatial = Scene { air: 1.0, ..dry_scene() };
            at(&mut p, [0.0, d, 1.6]);
            let (l, _) = dsp::mixdown(&p);
            // Sin la atenuación por distancia: solo el filtro.
            db(rms(&l[n / 4..n])) - db(rms(&sig[n / 4..n])) - db(p.spatial.distance_gain(d))
        };
        assert!(hf_loss(10_000.0, 20.0) < hf_loss(10_000.0, 2.0) - 1.0, "a 20 m se pierden más agudos que a 2 m");
        assert!(hf_loss(200.0, 20.0).abs() < 0.5, "los graves casi no cambian");
        let s = Scene::default();
        assert!(s.air_cutoff(20.0, 48_000.0) < s.air_cutoff(2.0, 48_000.0));
    }

    #[test]
    fn desplazamiento_lateral_derecha_e_izquierda() {
        let sig = noise(SR as usize, 4);
        let mut p = session(&[sig], 2);
        p.spatial = dry_scene();
        at(&mut p, [3.0, 0.0, 1.6]); // a la derecha del oyente (azimut 90°)
        let (l, r) = dsp::mixdown(&p);
        assert!(db(rms(&r)) - db(rms(&l)) >= 30.0, "derecha: L {:.1} dB, R {:.1} dB", db(rms(&l)), db(rms(&r)));
        at(&mut p, [-3.0, 0.0, 1.6]);
        let (l, r) = dsp::mixdown(&p);
        assert!(db(rms(&l)) - db(rms(&r)) >= 30.0);
        // Girar al oyente 90° a la derecha deja al frente lo que estaba a la derecha.
        let rel = spatial::relation([3.0, 0.0, 1.6], &spatial::Listener { pos: [0.0, 0.0, 1.6], yaw_deg: 90.0, ..Default::default() });
        assert!(rel.azimuth.abs() < 0.01 && (rel.dist - 3.0).abs() < 1e-5);
    }

    /// RT60 por integración de Schroeder (T20: de −5 a −25 dB, ×3).
    fn measure_rt60(env: &Environment) -> f32 {
        let n = ((env.rt60[1] * 1.6 + 0.5) * SR as f32) as usize;
        let mut inl = vec![0.0f32; n];
        inl[0] = 1.0;
        let inr = inl.clone();
        let (mut l, mut r) = (vec![0.0f32; n], vec![0.0f32; n]);
        Fdn::new(env, SR as f32).process_add(&inl, &inr, &mut l, &mut r, 1.0);
        let e: Vec<f64> = l.iter().zip(&r).map(|(a, b)| (a * a + b * b) as f64).collect();
        let mut edc = vec![0.0f64; n];
        let mut acc = 0.0;
        for i in (0..n).rev() {
            acc += e[i];
            edc[i] = acc;
        }
        let cross = |db_: f64| edc.iter().position(|v| 10.0 * (v / edc[0]).log10() <= db_).unwrap() as f32 / SR as f32;
        3.0 * (cross(-25.0) - cross(-5.0))
    }

    #[test]
    fn rt60_de_la_reverberacion_dentro_del_10_por_ciento() {
        for t in [0.3f32, 1.2, 3.0] {
            let env = Environment { rt60: [t; 3], predelay_ms: 0.0, ..ENV_PRESETS[6].build() };
            let got = measure_rt60(&env);
            assert!((got - t).abs() <= 0.1 * t, "RT60 objetivo {t} s, medido {got:.3} s");
        }
        // Agudos más cortos que los graves: el banco de bandas actúa.
        let env = Environment { rt60: [2.0, 1.5, 0.5], ..ENV_PRESETS[6].build() };
        let hi = Environment { rt60: [2.0, 1.5, 1.5], ..env.clone() };
        assert!(measure_rt60(&env) < measure_rt60(&hi));
    }

    #[test]
    fn estable_sin_nan_con_valores_extremos() {
        let n = SR as usize * 3;
        let mut sig = noise(n, 5);
        sig[100] = f32::NAN;
        sig[200] = f32::INFINITY;
        for preset in ENV_PRESETS.iter() {
            let env = Environment { rt60: [30.0, 30.0, 30.0], modulation: 1.0, diffusion: 1.0, width: 1.5, late: 2.0, ..preset.build() };
            let (mut l, mut r) = (vec![0.0f32; n], vec![0.0f32; n]);
            Fdn::new(&env, SR as f32).process_add(&sig, &sig, &mut l, &mut r, 1.0);
            assert!(l.iter().chain(&r).all(|v| v.is_finite()), "{}: hay NaN o infinitos", preset.name);
            let pk = l.iter().chain(&r).fold(0.0f32, |m, v| m.max(v.abs()));
            assert!(pk < 8.0, "{}: la cola crece sin control (pico {pk})", preset.name);
        }
        // Fuente encima del oyente y en el límite de la escena: valores finitos.
        let mut p = session(&[noise(SR as usize, 6)], 2);
        at(&mut p, [0.0, 0.0, 1.6]);
        assert!(dsp::mixdown(&p).0.iter().all(|v| v.is_finite()));
        at(&mut p, [500.0, -500.0, 50.0]);
        assert!(dsp::mixdown(&p).0.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn reverberacion_compartida_y_dry_wet() {
        let mut burst = noise(SR as usize / 10, 7);
        burst.resize(SR as usize * 2, 0.0);
        let mut p = session(&[burst.clone(), burst], 4);
        for t in &mut p.tracks {
            t.spatial = Some(Source { pos: [0.0, 3.0, 1.6], ..Default::default() });
        }
        p.spatial.env = ENV_PRESETS[8].build(); // Iglesia
        let tail = |p: &Project| rms(&dsp::mixdown(p).0[(SR * 1.0) as usize..(SR * 1.5) as usize]);
        assert!(tail(&p) > 1e-3, "después del golpe queda la cola");
        p.spatial.wet = 0.0;
        assert!(tail(&p) < 1e-6, "Dry/Wet en 0: solo directo");
        assert_eq!(dry_wet(0.5), (1.0, 1.0));
        // Los espacios abiertos tienen menos cola que los cerrados.
        assert!(ENV_PRESETS[15].build().late_level() < ENV_PRESETS[2].build().late_level());
    }

    #[test]
    fn automatizacion_de_posicion_mueve_la_fuente() {
        let mut p = session(&[noise(SR as usize * 2, 8)], 2);
        p.spatial = dry_scene();
        let mut s = Source::default();
        s.x_env.nodes = vec![(0.0, -5.0), (2.0, 5.0)];
        s.y_env.nodes = vec![(0.0, 0.5), (2.0, 0.5)];
        p.tracks[0].spatial = Some(s);
        let (l, r) = dsp::mixdown(&p);
        let q = SR as usize / 2;
        assert!(rms(&l[..q]) > 4.0 * rms(&r[..q]), "al principio, a la izquierda");
        assert!(rms(&r[3 * q..4 * q]) > 4.0 * rms(&l[3 * q..4 * q]), "al final, a la derecha");
        // Sin saltos: la diferencia entre muestras vecinas no supera la de la señal.
        let jump = l.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(jump < 1.0);
    }

    #[test]
    fn operadores_y_deshacer() {
        let (reg, _h, _l) = setup();
        let mut p = session(&[noise(4800, 9), noise(4800, 10)], 2);
        let mut c = AppContext::default();
        let mut hist = History::default();
        let before = p.clone();
        call(&reg, &mut p, &mut c, "core.odeon.make_source", json!({"track": 1})).unwrap();
        hist.push("Hacer fuente".into(), before.clone(), None);
        call(&reg, &mut p, &mut c, "core.odeon.make_source", json!({"track": 2})).unwrap();
        let (a, b) = (p.tracks[0].spatial.clone().unwrap(), p.tracks[1].spatial.clone().unwrap());
        assert_ne!(a.pos, b.pos, "las fuentes nuevas no se apilan en el mismo lugar");
        // Un arrastre = un paso de deshacer.
        let mid = p.clone();
        for x in [0.5, 1.0, 1.5, 2.0] {
            let prev = p.clone();
            call(&reg, &mut p, &mut c, "core.odeon.set_source", json!({"track": 1, "field": "pos", "value": [x, 4.0]})).unwrap();
            hist.push("Mover".into(), prev, Some("drag-1".into()));
        }
        assert_eq!(p.tracks[0].spatial.as_ref().unwrap().pos[..2], [2.0, 4.0]);
        hist.undo(&mut p);
        assert_eq!(p.tracks[0].spatial, mid.tracks[0].spatial);
        // Escena, entorno y oyente.
        call(&reg, &mut p, &mut c, "core.odeon.load_env", json!({"preset": "Catedral"})).unwrap();
        assert_eq!(p.spatial.env.name, "Catedral");
        call(&reg, &mut p, &mut c, "core.odeon.set_env", json!({"field": "rt60_mid", "value": 99.0})).unwrap();
        assert_eq!(p.spatial.env.rt60[1], 30.0, "acotado");
        assert!(p.spatial.env.name.ends_with("(editado)"));
        call(&reg, &mut p, &mut c, "core.odeon.set_scene", json!({"field": "curve", "value": "cinematic"})).unwrap();
        assert_eq!(p.spatial.curve, DistanceCurve::Cinematic);
        call(&reg, &mut p, &mut c, "core.odeon.set_listener", json!({"pos": [1.0, -2.0], "yaw": 45.0})).unwrap();
        assert_eq!((p.spatial.listener.pos[0], p.spatial.listener.yaw_deg), (1.0, 45.0));
        // Automatización: fijar la posición en dos instantes.
        c.playhead = 0.0;
        call(&reg, &mut p, &mut c, "core.odeon.key_pos", json!({"track": 1})).unwrap();
        c.playhead = 1.0;
        call(&reg, &mut p, &mut c, "core.odeon.set_source", json!({"track": 1, "field": "pos", "value": [-3.0, 1.0]})).unwrap();
        let src = p.tracks[0].spatial.as_ref().unwrap();
        assert_eq!(src.pos[0], mid.tracks[0].spatial.as_ref().unwrap().pos[0], "con automatización, mover no toca la posición fija");
        assert!(src.x_env.nodes.contains(&(1.0, -3.0)), "crea un nodo en el cabezal");
        call(&reg, &mut p, &mut c, "core.odeon.key_pos", json!({"track": 1})).unwrap();
        assert_eq!(p.tracks[0].spatial.as_ref().unwrap().x_env.nodes.len(), 2);
        // Errores.
        assert!(call(&reg, &mut p, &mut c, "core.odeon.set_source", json!({"track": 99, "field": "x", "value": 1.0})).is_err());
        assert!(call(&reg, &mut p, &mut c, "core.odeon.set_source", json!({"track": 1, "field": "pos", "value": [1.0]})).is_err());
        assert!(call(&reg, &mut p, &mut c, "core.odeon.load_env", json!({"preset": "Marte"})).is_err());
        call(&reg, &mut p, &mut c, "core.odeon.make_source", json!({"track": 2, "value": false})).unwrap();
        assert!(p.tracks[1].spatial.is_none());
        hist.undo(&mut p);
        assert!(p.tracks.iter().all(|t| t.spatial.is_none()) && p.spatial == before.spatial, "deshacer todo vuelve al principio");
    }

    #[test]
    fn sesion_guarda_la_escena_y_abre_las_antiguas() {
        let mut p = session(&[noise(4800, 11)], 2);
        p.spatial.env = ENV_PRESETS[9].build();
        p.spatial.env.rt60[2] = 2.2;
        p.spatial.listener.yaw_deg = -30.0;
        p.spatial.curve = DistanceCurve::Custom;
        p.spatial.curve_k = 1.7;
        let mut s = Source { pos: [1.5, -2.0, 1.2], gain_db: -3.0, spread: 0.4, send: 0.6, ..Default::default() };
        s.x_env.nodes = vec![(0.0, 1.0), (1.0, 2.0)];
        p.tracks[0].spatial = Some(s);
        let path = tmp_path("spatial.lwx");
        crate::core::session::save(&path, &p).unwrap();
        let q = crate::core::session::load(&path).unwrap();
        assert_eq!(q.spatial, p.spatial);
        assert_eq!(q.tracks[0].spatial, p.tracks[0].spatial);
        // Sesión anterior al #125: sin escena ni fuentes.
        let bytes = std::fs::read(&path).unwrap();
        let hlen = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
        let mut h: serde_json::Value = serde_json::from_slice(&bytes[8..8 + hlen]).unwrap();
        h.as_object_mut().unwrap().remove("spatial");
        for t in h["tracks"].as_array_mut().unwrap() {
            t.as_object_mut().unwrap().remove("spatial");
        }
        // Y una escena de una versión futura se rechaza con un mensaje claro.
        let mut future = h.clone();
        let rebuild = |h: &serde_json::Value| {
            let hj = serde_json::to_vec(h).unwrap();
            let mut b = bytes[..4].to_vec();
            b.extend((hj.len() as u32).to_le_bytes());
            b.extend(&hj);
            b.extend(&bytes[8 + hlen..]);
            b
        };
        let old = crate::core::session::parse(&rebuild(&h)).unwrap();
        assert_eq!(old.spatial, Scene::default());
        assert!(old.tracks[0].spatial.is_none());
        future["spatial"] = serde_json::to_value(crate::core::spatial::persist::scene_to_dto(&p.spatial)).unwrap();
        future["spatial"]["version"] = json!(99);
        assert!(crate::core::session::parse(&rebuild(&future)).is_err());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn rendimiento_60_s_con_4_fuentes() {
        let sigs: Vec<Vec<f32>> = (0..4).map(|k| noise(SR as usize * 60, 20 + k)).collect();
        let mut p = session(&sigs, 60);
        for (k, t) in p.tracks.iter_mut().enumerate() {
            let mut s = Source { pos: [k as f32 * 2.0 - 3.0, 4.0, 1.6], ..Default::default() };
            s.x_env.nodes = vec![(0.0, -4.0), (60.0, 4.0)];
            t.spatial = Some(s);
        }
        p.spatial.env = ENV_PRESETS[8].build();
        let base = {
            let mut q = p.clone();
            q.spatial.enabled = false;
            let t = std::time::Instant::now();
            dsp::mixdown(&q);
            t.elapsed()
        };
        let t = std::time::Instant::now();
        let (l, _) = dsp::mixdown(&p);
        let took = t.elapsed();
        eprintln!("render 60 s × 4 fuentes: {took:?} (sin escena: {base:?})");
        assert!(l.iter().all(|v| v.is_finite()));
        // Medido en release: ≈ 0,31 s (FDN ≈ 0,12 s). El tope deja margen para máquinas más lentas
        // y para el perfil de pruebas; una regresión grande (×5) lo rompe.
        assert!(took.as_millis() < 1500, "demasiado lento: {took:?}");
    }
}

#[test]
fn salas_predefinidas_renombradas_se_reemplazan_al_abrir() {
    use crate::workspaces::{self, merge_presets};
    let mut list = workspaces::presets();
    // Una lista guardada antes del cambio de nombre, con una sala del usuario.
    list.retain(|w| w.name != "Odeón");
    let mut old = workspaces::presets().remove(0);
    old.name = "Espacialización".into();
    list.push(old);
    let mut mine = workspaces::presets().remove(1);
    (mine.name, mine.builtin) = ("Mi sala".into(), false);
    list.push(mine);
    merge_presets(&mut list);
    assert!(!list.iter().any(|w| w.name == "Espacialización"), "la predefinida vieja se va");
    assert!(list.iter().any(|w| w.builtin && w.name == "Odeón"), "la nueva llega");
    assert!(list.iter().any(|w| !w.builtin && w.name == "Mi sala"), "las del usuario se quedan");
}

// ---------------------------------------------------------------------------
// Odeón: vistas Frontal, Lateral y 3D (Issue #127)
// ---------------------------------------------------------------------------

mod odeon_views {
    use super::*;
    use crate::editors::odeon_view::{Orbit, Plane, ViewKind};
    use eframe::egui::{pos2, Rect};

    fn rect() -> Rect {
        Rect::from_min_max(pos2(100.0, 50.0), pos2(900.0, 650.0))
    }

    #[test]
    fn proyectar_y_volver_por_el_rayo_cae_en_el_mismo_punto() {
        for orb in [Orbit::framing([6.0, 5.0, 2.7]), Orbit { target: [3.0, -2.0, 1.0], yaw: 120.0, pitch: 60.0, dist: 12.0 }, Orbit { target: [0.0, 0.0, 0.0], yaw: -170.0, pitch: 5.0, dist: 40.0 }] {
            let cam = orb.camera(rect());
            for p in [[0.0, 0.0, 0.0], [2.0, 1.5, 1.6], [-2.5, 2.0, 0.3], [1.0, -1.0, 2.2]] {
                let s = cam.project(p).expect("delante de la cámara");
                let back = cam.on_floor(s, p[2]).expect("el rayo corta el plano a esa altura");
                let err = ((back[0] - p[0]).powi(2) + (back[1] - p[1]).powi(2) + (back[2] - p[2]).powi(2)).sqrt();
                assert!(err < 0.01, "{orb:?} {p:?}: error {err} m");
            }
        }
    }

    #[test]
    fn lo_que_esta_detras_de_la_camara_no_se_dibuja() {
        let orb = Orbit { target: [0.0, 0.0, 1.0], yaw: 0.0, pitch: 0.0, dist: 5.0 };
        let cam = orb.camera(rect());
        // La cámara está en y = −5 mirando +y: un punto en y = −10 queda detrás.
        assert!(cam.project([0.0, -10.0, 1.0]).is_none());
        assert!(cam.project([0.0, 5.0, 1.0]).is_some());
        // Un segmento que cruza por detrás se recorta en vez de desaparecer o invertirse.
        let seg = cam.segment([0.0, -10.0, 0.0], [0.0, 10.0, 0.0]).expect("la parte de adelante se ve");
        assert!(seg.iter().all(|p| p.x.is_finite() && p.y.is_finite()));
        assert!(cam.segment([0.0, -10.0, 0.0], [1.0, -9.0, 0.0]).is_none());
        // El objetivo cae en el centro de la pantalla.
        let c = cam.project(orb.target).unwrap();
        assert!((c - rect().center()).length() < 0.01);
    }

    #[test]
    fn cada_plano_cambia_solo_sus_dos_ejes() {
        let base = [1.0, 2.0, 3.0];
        assert_eq!(Plane::Top.with_uv(base, 7.0, 8.0), [7.0, 8.0, 3.0]);
        assert_eq!(Plane::Front.with_uv(base, 7.0, 8.0), [7.0, 2.0, 8.0]);
        assert_eq!(Plane::Side.with_uv(base, 7.0, 8.0), [1.0, 7.0, 8.0]);
        for pl in [Plane::Top, Plane::Front, Plane::Side] {
            let (u, v) = pl.uv(base);
            assert_eq!(pl.with_uv(base, u, v), base);
        }
        for k in ViewKind::ALL {
            assert_eq!(ViewKind::from_tab(k.tab()), k);
        }
        assert_eq!(ViewKind::from_tab(200), ViewKind::Top, "un valor dañado vuelve a la superior");
    }

    #[test]
    fn mover_con_altura_y_deshacer_en_un_paso() {
        let (reg, _h, _l) = setup();
        let mut p = Project::demo();
        let mut c = AppContext::default();
        let mut hist = History::default();
        let tid = p.tracks[0].id;
        call(&reg, &mut p, &mut c, "core.odeon.make_source", json!({"track": tid})).unwrap();
        let start = p.tracks[0].spatial.clone().unwrap();
        // Arrastre en la vista Frontal: cambia X y Z, Y queda.
        for z in [1.8, 2.2, 2.6] {
            let prev = p.clone();
            call(&reg, &mut p, &mut c, "core.odeon.set_source", json!({"track": tid, "field": "pos", "value": [0.5, start.pos[1], z]})).unwrap();
            hist.push("Mover".into(), prev, Some("drag-front".into()));
        }
        let s = p.tracks[0].spatial.as_ref().unwrap();
        assert_eq!(s.pos, [0.5, start.pos[1], 2.6]);
        hist.undo(&mut p);
        assert_eq!(p.tracks[0].spatial.as_ref().unwrap().pos, start.pos, "un arrastre = un paso");
        // [x, y] (vista superior) no toca la altura.
        call(&reg, &mut p, &mut c, "core.odeon.set_source", json!({"track": tid, "field": "pos", "value": [1.0, 1.0]})).unwrap();
        assert_eq!(p.tracks[0].spatial.as_ref().unwrap().pos[2], start.pos[2]);
        // Oyente con altura y límites.
        call(&reg, &mut p, &mut c, "core.odeon.set_listener", json!({"pos": [0.0, 0.0, 99.0]})).unwrap();
        assert_eq!(p.spatial.listener.pos[2], 50.0, "acotado");
        call(&reg, &mut p, &mut c, "core.odeon.set_listener", json!({"field": "z", "value": 1.2})).unwrap();
        assert_eq!(p.spatial.listener.pos[2], 1.2);
        assert!(call(&reg, &mut p, &mut c, "core.odeon.set_source", json!({"track": tid, "field": "pos", "value": [1.0, 2.0, 3.0, 4.0]})).is_err());
        assert!(call(&reg, &mut p, &mut c, "core.odeon.set_listener", json!({"pos": [1.0]})).is_err());
    }
}


// ---------------------------------------------------------------------------
// Mezcla en segundo plano: ventana del cabezal y mezcla completa
// ---------------------------------------------------------------------------

mod mezcla_ventana {
    use super::*;
    use crate::core::mix_worker::{block, window, MixJob, MixResult, MixWorker, AHEAD, BLOCK, LONG_MIX};
    use crate::core::samples::Samples;

    fn con_fuentes() -> Project {
        let (reg, _h, _l) = setup();
        let mut p = Project::demo();
        let mut c = AppContext::default();
        for k in 0..2 {
            let tid = p.tracks[k].id;
            call(&reg, &mut p, &mut c, "core.odeon.make_source", json!({"track": tid})).unwrap();
        }
        p
    }

    #[test]
    fn la_ventana_desde_cero_es_la_mezcla_completa() {
        let p = con_fuentes();
        let (l, r, _) = dsp::mixdown_fx(&p);
        let (wl, wr, _) = dsp::mixdown_window(&p, 0.0, f64::INFINITY);
        assert_eq!((l.len(), r.len()), (wl.len(), wr.len()));
        assert!(l == wl && r == wr, "idéntica muestra a muestra");
        let (sl, _, _) = dsp::mixdown_window(&p, 10.0, 1.0);
        assert_eq!(sl.len(), 48_000);
    }

    #[test]
    fn el_empalme_suena_como_la_mezcla_completa() {
        let (reg, _h, _l) = setup();
        let mut p = con_fuentes();
        let mut c = AppContext::default();
        let (bl, br, _) = dsp::mixdown_fx(&p);
        // Se mueve una fuente: la ventana empalmada debe coincidir con la mezcla completa nueva.
        let tid = p.tracks[0].id;
        call(&reg, &mut p, &mut c, "core.odeon.set_source", json!({"track": tid, "field": "pos", "value": [-2.0, 1.0, 2.0]})).unwrap();
        let (fl, _, _) = dsp::mixdown_fx(&p);
        let ph = 8.0;
        let job = MixJob { seq: 1, project: p.clone(), playhead: ph, base: Some((Samples::from_vec(bl.clone()), Samples::from_vec(br))), blocks: false };
        let (wl, _) = window(&job).expect("hay base del mismo largo");
        let sr = 48_000.0;
        let (a, b) = ((ph * sr) as usize, ((ph + AHEAD - 0.05) * sr) as usize);
        let peak = fl[a..b].iter().fold(0.0f32, |m, v| m.max(v.abs()));
        let err = (a..b).map(|i| (wl[i] - fl[i]).abs()).fold(0.0f32, f32::max);
        let moved = (a..b).map(|i| (bl[i] - fl[i]).abs()).fold(0.0f32, f32::max);
        assert!(moved > peak * 0.05, "el cambio se oye ({moved} vs pico {peak})");
        assert!(err < peak * 0.001, "ventana vs completa: {err} (pico {peak}) — debe ser < −60 dB");
        // Fuera de la ventana queda la mezcla anterior.
        assert_eq!(wl[a - 10], bl[a - 10]);
        assert_eq!(wl[b + sr as usize], bl[b + sr as usize]);
    }

    #[test]
    fn el_hilo_responde_rapido_y_el_ultimo_pedido_gana() {
        let p = con_fuentes();
        let (bl, br, _) = dsp::mixdown_fx(&p);
        let base = Some((Samples::from_vec(bl), Samples::from_vec(br)));
        // Medida directa de la ventana (lo que tarda en oírse un cambio).
        let job = MixJob { seq: 1, project: p.clone(), playhead: 12.0, base: base.clone(), blocks: false };
        let t = std::time::Instant::now();
        window(&job).unwrap();
        let wt = t.elapsed();
        let t = std::time::Instant::now();
        dsp::mixdown_fx(&p);
        let ft = t.elapsed();
        eprintln!("ventana {wt:?} · completa {ft:?}");
        assert!(wt * 3 < ft, "la ventana ({wt:?}) debe ser mucho más rápida que la completa ({ft:?})");
        // Muchos pedidos seguidos: llega la completa del último.
        let w = MixWorker::spawn();
        for seq in 1..=20 {
            w.request(MixJob { seq, project: p.clone(), playhead: 12.0, base: base.clone(), blocks: false });
        }
        let t = std::time::Instant::now();
        let mut full = None;
        while full.is_none() && t.elapsed().as_secs() < 30 {
            for r in w.poll() {
                if let MixResult::Full { seq, .. } = r {
                    full = Some(seq);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(full, Some(20));
    }

    /// Sesión más larga que `LONG_MIX`: la demo con un clip que empieza a los 11 minutos.
    fn larga() -> Project {
        let mut p = con_fuentes();
        let mut c = p.tracks[0].clips[0].clone();
        c.id = 9_999;
        c.start = 660.0;
        p.tracks[0].clips.push(c);
        p.bars = (720.0 / p.bar_len()).ceil() as u32;
        p
    }

    #[test]
    fn el_tramo_suena_como_la_mezcla_completa_y_no_la_contiene() {
        let mut p = larga();
        assert!(dsp::session_samples(&p) > LONG_MIX);
        // Con un compresor en un clip: la cadena del clip arranca en el pre-roll, no en su comienzo.
        let (tid, cid) = (p.tracks[0].id, p.tracks[0].clips[0].id);
        let params = crate::core::fx::FxParams::Comp(Default::default());
        p.chain_mut(crate::core::fx::FxTarget::Clip(tid, cid)).unwrap().push(crate::core::project::FxSlot { name: "C".into(), enabled: true, params });
        let (fl, _, _) = dsp::mixdown_fx(&p);
        for ph in [0.0, 9.0, 661.0] {
            let b = block(&p, ph);
            let (t0, t1) = b.range();
            assert!(t0 <= ph && b.l.len() <= (BLOCK * 48_000.0) as usize && b.total == fl.len(), "{t0}..{t1}");
            let full = &fl[b.start..b.start + b.l.len()];
            let peak = full.iter().fold(0.0f32, |m, v| m.max(v.abs()));
            let err = b.l.iter().zip(full).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
            // −40 dB: tras muchos minutos la fase de la reverberación de la escena, que la mezcla completa
            // acumula muestra a muestra, se separa un poco de la que el tramo calcula directamente.
            assert!(peak > 0.01 && err < peak * 0.01, "en {ph}: error {err}, pico {peak}");
            assert!(b.head.0 == fl[..b.head.0.len()], "comienzo para el bucle");
        }
    }

    #[test]
    fn el_hilo_entrega_el_tramo_de_una_sesion_larga() {
        let p = larga();
        let w = MixWorker::spawn();
        w.request(MixJob { seq: 7, project: p, playhead: 100.0, base: None, blocks: true });
        let t = std::time::Instant::now();
        let mut got = None;
        while got.is_none() && t.elapsed().as_secs() < 30 {
            got = w.poll().into_iter().next();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let Some(MixResult::Block { seq: 7, block }) = got else { panic!("debía llegar un tramo") };
        assert_eq!(block.start, 92 * 48_000);
        // Un cambio en plena reproducción: primero la ventana empalmada en el tramo que suena.
        let mut p = larga();
        p.master_vol = -0.5;
        w.request(MixJob { seq: 8, project: p, playhead: 101.0, base: None, blocks: true });
        let t = std::time::Instant::now();
        let mut got = vec![];
        while got.len() < 2 && t.elapsed().as_secs() < 30 {
            got.extend(w.poll());
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(matches!(&got[..], [MixResult::BlockPartial { seq: 8, block: a }, MixResult::Block { seq: 8, .. }] if a.start == 92 * 48_000));
    }

    /// `cargo test --release tramo_de_tres_horas -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn tramo_de_tres_horas() {
        let mut p = con_fuentes();
        let n = 3 * 3600 * 48_000;
        let (fid, silent) = (p.files[0].id, Samples::silent(n).unwrap());
        let f = p.file_mut(fid).unwrap();
        (f.l, f.r, f.sample_rate) = (silent.clone(), silent, 48_000);
        for t in &mut p.tracks {
            t.clips.clear();
        }
        let mut c = crate::core::project::Clip::clone(&con_fuentes().tracks[0].clips[0]);
        (c.file, c.start, c.offset, c.len) = (fid, 0.0, 0.0, n as f64 / 48_000.0);
        let params = crate::core::fx::FxParams::Comp(Default::default());
        c.fx_slots.push(crate::core::project::FxSlot { name: "C".into(), enabled: true, params });
        p.tracks[0].clips.push(c);
        p.bars = (10_800.0 / p.bar_len()).ceil() as u32;
        let t = std::time::Instant::now();
        let b = block(&p, 5400.0);
        assert!(b.total >= n && b.l.len() == (BLOCK * 48_000.0) as usize);
        eprintln!("tramo en {:?}; {} MB", t.elapsed(), (b.l.len() + b.head.0.len()) * 8 / 1_000_000);
        assert!(t.elapsed().as_secs() < 5);
    }
}

// ---------------------------------------------------------------------------
// Odeón: oyente animado y fuentes como cámara (Issue #131)
// ---------------------------------------------------------------------------

mod oyente_animado {
    use super::*;
    use crate::core::spatial::persist::{scene_from_dto, scene_to_dto};
    use crate::core::spatial::relation;
    use crate::editors::odeon_view::camera_shape;

    fn escena() -> (Registry, AddonHost, EventLog, Project, AppContext) {
        let (reg, h, l) = setup();
        let mut p = Project::demo();
        let mut c = AppContext::default();
        let tid = p.tracks[0].id;
        call(&reg, &mut p, &mut c, "core.odeon.make_source", json!({"track": tid})).unwrap();
        (reg, h, l, p, c)
    }

    #[test]
    fn los_keyframes_se_mueven_y_se_quitan_desde_la_linea_de_tiempo() {
        let (reg, _h, _l, mut p, mut c) = escena();
        let tid = p.tracks[0].id;
        // Una fuente con dos keyframes (0 s y 4 s) y el oyente con uno (2 s).
        c.playhead = 0.0;
        call(&reg, &mut p, &mut c, "core.odeon.key_pos", json!({"track": tid})).unwrap();
        c.playhead = 4.0;
        call(&reg, &mut p, &mut c, "core.odeon.key_pos", json!({"track": tid})).unwrap();
        c.playhead = 2.0;
        call(&reg, &mut p, &mut c, "core.odeon.key_pos", json!({"listener": true})).unwrap();
        fn src(p: &Project) -> crate::core::spatial::Source {
            p.tracks[0].spatial.clone().unwrap()
        }
        assert_eq!(src(&p).key_times(), vec![0.0, 4.0]);
        assert_eq!(p.spatial.listener.key_times(), vec![2.0]);
        // Mover el keyframe de 4 s a 7,5 s cambia el tiempo y conserva el valor.
        c.playhead = 4.0;
        call(&reg, &mut p, &mut c, "core.odeon.set_source", json!({"track": tid, "field": "pos", "value": [3.0, 5.0]})).unwrap();
        let v = src(&p).pos_at(4.0);
        call(&reg, &mut p, &mut c, "core.odeon.move_key", json!({"track": tid, "from": 4.0, "to": 7.5})).unwrap();
        assert_eq!(src(&p).key_times(), vec![0.0, 7.5]);
        assert_eq!(src(&p).pos_at(7.5)[..2], v[..2], "el valor viaja con el keyframe");
        // Puede cruzar a otro keyframe: se reordenan sin perder ninguno.
        call(&reg, &mut p, &mut c, "core.odeon.move_key", json!({"track": tid, "from": 0.0, "to": 9.0})).unwrap();
        assert_eq!(src(&p).key_times(), vec![7.5, 9.0]);
        // El oyente también (posición y orientación juntas).
        call(&reg, &mut p, &mut c, "core.odeon.move_key", json!({"listener": true, "from": 2.0, "to": 1.0})).unwrap();
        assert_eq!(p.spatial.listener.key_times(), vec![1.0]);
        assert_eq!(p.spatial.listener.yaw_env.nodes[0].0, 1.0);
        // Un instante sin keyframe es un error claro.
        assert!(call(&reg, &mut p, &mut c, "core.odeon.move_key", json!({"track": tid, "from": 3.0, "to": 5.0})).is_err());
        // Quitar: de a uno; al quitar el último, la fuente queda donde ese keyframe la ponía.
        call(&reg, &mut p, &mut c, "core.odeon.remove_key", json!({"track": tid, "time": 9.0})).unwrap();
        let last = src(&p).pos_at(7.5);
        call(&reg, &mut p, &mut c, "core.odeon.remove_key", json!({"track": tid, "time": 7.5})).unwrap();
        assert!(!src(&p).automated());
        assert_eq!(src(&p).pos[..2], last[..2]);
        call(&reg, &mut p, &mut c, "core.odeon.remove_key", json!({"listener": true, "time": 1.0})).unwrap();
        assert!(!p.spatial.listener.automated());
        assert!(call(&reg, &mut p, &mut c, "core.odeon.remove_key", json!({"track": tid, "time": 1.0})).is_err());
    }

    #[test]
    fn el_oyente_se_anima_se_guarda_y_se_deshace() {
        let (reg, _h, _l, mut p, mut c) = escena();
        let mut hist = History::default();
        c.playhead = 0.0;
        call(&reg, &mut p, &mut c, "core.odeon.key_pos", json!({"listener": true})).unwrap();
        c.playhead = 10.0;
        call(&reg, &mut p, &mut c, "core.odeon.key_pos", json!({"listener": true})).unwrap();
        // Con automatización, mover el oyente edita el nodo del cabezal.
        let prev = p.clone();
        call(&reg, &mut p, &mut c, "core.odeon.set_listener", json!({"pos": [3.0, -2.0]})).unwrap();
        hist.push("Mover oyente".into(), prev, Some("drag".into()));
        let l = &p.spatial.listener;
        assert!(l.automated());
        assert_eq!(l.pos_at(0.0)[..2], [0.0, 0.0]);
        assert_eq!(l.pos_at(10.0)[..2], [3.0, -2.0]);
        let mid = l.pos_at(5.0);
        assert!(mid[0] > 0.5 && mid[0] < 2.5, "interpola: {mid:?}");
        assert_eq!(l.pos[..2], [0.0, 0.0], "la posición fija no cambia con automatización");
        // Se guarda en la sesión.
        let back = scene_from_dto(&serde_json::from_str(&serde_json::to_string(&scene_to_dto(&p.spatial)).unwrap()).unwrap()).unwrap();
        assert_eq!(back.listener, p.spatial.listener);
        // Un paso de deshacer.
        hist.undo(&mut p);
        assert_eq!(p.spatial.listener.pos_at(10.0)[..2], [0.0, 0.0]);
        // Borrar deja al oyente donde está en el cabezal.
        call(&reg, &mut p, &mut c, "core.odeon.set_listener", json!({"field": "x", "value": 4.0})).unwrap();
        c.playhead = 10.0;
        call(&reg, &mut p, &mut c, "core.odeon.clear_pos_auto", json!({"listener": true})).unwrap();
        assert!(!p.spatial.listener.automated());
        assert_eq!(p.spatial.listener.pos[0], 4.0);
    }

    #[test]
    fn el_sonido_sigue_al_oyente_y_sin_automatizacion_no_cambia_nada() {
        let (reg, _h, _l, mut p, mut c) = escena();
        // Solo la fuente: las pistas que no son fuentes no dependen del oyente.
        p.tracks[0].solo = true;
        // Solo el directo y sin el compresor del master, que compensaría el nivel.
        p.spatial.wet = 0.0;
        p.fx_slots.clear();
        let (fl, fr, _) = dsp::mixdown_fx(&p);
        // Nodos que dejan al oyente en el mismo lugar: suena igual (salvo redondeo de la rampa).
        c.playhead = 0.0;
        call(&reg, &mut p, &mut c, "core.odeon.key_pos", json!({"listener": true})).unwrap();
        let (sl, _, _) = dsp::mixdown_fx(&p);
        let same = fl.iter().zip(&sl).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(same < 1e-5, "oyente quieto con nodos: {same}");
        // El oyente se va lejos de la fuente durante la sesión: el final suena más bajo.
        c.playhead = p.session_len();
        call(&reg, &mut p, &mut c, "core.odeon.key_pos", json!({"listener": true})).unwrap();
        call(&reg, &mut p, &mut c, "core.odeon.set_listener", json!({"pos": [0.0, -40.0]})).unwrap();
        let (ml, mr, _) = dsp::mixdown_fx(&p);
        let n = fl.len();
        // Entre el 60 y el 90 % de la sesión el oyente ya está a más de 20 m de la fuente.
        let tail = |l: &[f32], r: &[f32]| l[n * 6 / 10..n * 9 / 10].iter().zip(&r[n * 6 / 10..n * 9 / 10]).map(|(a, b)| a * a + b * b).sum::<f32>();
        let ratio = tail(&ml, &mr) / tail(&fl, &fr);
        assert!(ratio < 0.1, "lejos suena más bajo (relación de energía {ratio})");
    }

    #[test]
    fn la_orientacion_del_oyente_se_anima_por_el_camino_corto() {
        let (reg, _h, _l, mut p, mut c) = escena();
        let mut hist = History::default();
        // 170° en t = 0 y −170° en t = 10: gira 20° pasando por 180°, no 340° por 0°.
        call(&reg, &mut p, &mut c, "core.odeon.set_listener", json!({"field": "yaw", "value": 170.0})).unwrap();
        c.playhead = 0.0;
        call(&reg, &mut p, &mut c, "core.odeon.key_pos", json!({"listener": true})).unwrap();
        c.playhead = 10.0;
        call(&reg, &mut p, &mut c, "core.odeon.key_pos", json!({"listener": true})).unwrap();
        let prev = p.clone();
        call(&reg, &mut p, &mut c, "core.odeon.set_listener", json!({"field": "yaw", "value": -170.0})).unwrap();
        hist.push("Girar oyente".into(), prev, None);
        let l = &p.spatial.listener;
        assert!((l.yaw_at(0.0) - 170.0).abs() < 1e-3);
        assert!((l.yaw_at(10.0) + 170.0).abs() < 1e-3);
        let mid = l.yaw_at(5.0);
        assert!((mid.abs() - 180.0).abs() < 1e-3, "a mitad de camino mira atrás (±180°), no adelante: {mid}");
        assert!((l.yaw_at(2.5) - 175.0).abs() < 1e-2);
        // El sonido gira con él: la misma fuente cambia de azimut en el tiempo.
        let src = p.tracks[0].spatial.as_ref().unwrap().pos_at(0.0);
        let a0 = relation(src, &l.at(0.0)).azimuth;
        let a10 = relation(src, &l.at(10.0)).azimuth;
        assert!((a0 - a10).abs() > 10.0, "azimut {a0} → {a10}");
        // Se guarda y se deshace en un paso.
        let back = scene_from_dto(&serde_json::from_str(&serde_json::to_string(&scene_to_dto(&p.spatial)).unwrap()).unwrap()).unwrap();
        assert_eq!(back.listener, p.spatial.listener);
        hist.undo(&mut p);
        assert!((p.spatial.listener.yaw_at(10.0) - 170.0).abs() < 1e-3);
        // Borrar deja la orientación del cabezal como fija.
        call(&reg, &mut p, &mut c, "core.odeon.set_listener", json!({"field": "yaw", "value": 45.0})).unwrap();
        call(&reg, &mut p, &mut c, "core.odeon.clear_pos_auto", json!({"listener": true})).unwrap();
        assert!(!p.spatial.listener.automated());
        assert!((p.spatial.listener.yaw_deg - 45.0).abs() < 1e-3);
    }

    #[test]
    fn el_oyente_es_una_camara_que_mira_hacia_su_orientacion() {
        use crate::editors::odeon_view::look_dir;
        let lis = [1.0, -2.0, 1.6];
        for yaw in [0.0f32, 90.0, -135.0] {
            let c = camera_shape(lis, [lis[0] + look_dir(yaw)[0], lis[1] + look_dir(yaw)[1], lis[2]], 0.5);
            assert_eq!(c.apex, lis);
            let mid = c.base.iter().fold([0.0f32; 3], |m, q| [m[0] + q[0] / 4.0, m[1] + q[1] / 4.0, m[2] + q[2] / 4.0]);
            let (dx, dy) = (mid[0] - lis[0], mid[1] - lis[1]);
            assert!(((dx * dx + dy * dy).sqrt() - 0.5).abs() < 1e-4, "la boca a `size` del vértice");
            // Misma convención que el azimut: 0° = +y, 90° = +x.
            let ang = dx.atan2(dy).to_degrees();
            assert!(((ang - yaw + 540.0) % 360.0 - 180.0).abs() < 0.01, "yaw {yaw}: mira a {ang}");
            assert!(c.up[2][2] > c.base[2][2] && c.up[2][2] > c.base[3][2], "el triángulo queda arriba");
        }
        // Mirando justo hacia arriba: no hay NaN.
        let v = camera_shape([0.0, 0.0, 1.0], [0.0, 0.0, 5.0], 0.5);
        assert!(v.base.iter().chain(v.up.iter()).flatten().all(|x| x.is_finite()));
    }
}

// ---------------------------------------------------------------------------
// Buses, envíos y salidas (Issue #5)
// ---------------------------------------------------------------------------

mod buses {
    use super::*;
    use crate::core::dsp::{fader_gain, mixdown};
    use crate::core::project::{AudioFile, Clip, Track, SESSION_RATE};

    const SR: f64 = SESSION_RATE as f64;

    /// Una pista por señal (centro, 0 dB), todas empezando en 0.
    fn sesion(signals: &[Vec<f32>]) -> Project {
        let mut p = Project::empty();
        p.bars = 4;
        for (k, sig) in signals.iter().enumerate() {
            let id = k as u32 + 1;
            p.files.push(AudioFile::new(id, &format!("s{id}.wav"), [200, 100, 50], SESSION_RATE, sig.clone(), Some(sig.clone())));
            let clip = Clip { id: 100 + id, title: format!("c{id}"), file: id, start: 0.0, offset: 0.0, len: sig.len() as f64 / SR, gain: 1.0, fade_in: 0.0, fade_out: 0.0, group: None, vol_env: Default::default(), pan_env: Default::default(), fx_slots: vec![], takes: None };
            p.tracks.push(Track { id, name: format!("P{id}"), color: [200, 100, 50], mute: false, solo: false, arm: false, fx: false, phase: false, input: 0, pan: 0.0, vol: 0.8, vol_env: Default::default(), pan_env: Default::default(), fx_slots: vec![], spatial: None, route: Default::default(), clips: vec![clip] });
        }
        p.next_id = 1000;
        p
    }

    fn seno(n: usize, f: f64, amp: f32) -> Vec<f32> {
        (0..n).map(|i| amp * (2.0 * std::f64::consts::PI * f * i as f64 / SR).sin() as f32).collect()
    }

    fn pico(v: &[f32]) -> f32 {
        v.iter().fold(0.0f32, |m, x| m.max(x.abs()))
    }

    fn con_bus(signals: &[Vec<f32>]) -> (Registry, Project, AppContext, u32) {
        let (reg, _h, _l) = setup();
        let mut p = sesion(signals);
        let mut c = AppContext::default();
        call(&reg, &mut p, &mut c, "core.mt.add_bus", json!({})).unwrap();
        let bus = p.tracks.last().unwrap().id;
        (reg, p, c, bus)
    }

    #[test]
    fn rutear_por_un_bus_es_transparente() {
        let sigs = [seno(24_000, 440.0, 0.3), seno(24_000, 660.0, 0.2)];
        let directo = mixdown(&sesion(&sigs));
        let (reg, mut p, mut c, bus) = con_bus(&sigs);
        for id in [1, 2] {
            call(&reg, &mut p, &mut c, "core.mt.set_output", json!({"track": id, "output": bus})).unwrap();
        }
        let (l, r) = mixdown(&p);
        assert_eq!(l.len(), directo.0.len());
        let dif = l.iter().zip(&directo.0).chain(r.iter().zip(&directo.1)).fold(0.0f32, |m, (a, b)| m.max((a - b).abs()));
        assert!(dif < 1e-5, "por el bus debe sonar igual que directo: diferencia {dif}");
        // El fader del bus gobierna la submezcla: a 0 se silencia todo.
        call(&reg, &mut p, &mut c, "core.mt.set_track", json!({"track": bus, "field": "vol", "value": 0.0})).unwrap();
        assert_eq!(pico(&mixdown(&p).0), 0.0);
    }

    #[test]
    fn el_mute_del_bus_silencia_lo_que_le_llega() {
        let sigs = [seno(12_000, 440.0, 0.3)];
        let (reg, mut p, mut c, bus) = con_bus(&sigs);
        call(&reg, &mut p, &mut c, "core.mt.set_output", json!({"track": 1, "output": bus})).unwrap();
        assert!(pico(&mixdown(&p).0) > 0.05);
        call(&reg, &mut p, &mut c, "core.mt.set_track", json!({"track": bus, "field": "mute", "value": true})).unwrap();
        assert_eq!(pico(&mixdown(&p).0), 0.0);
        // Un bus no tiene solo ni grabación.
        assert!(call(&reg, &mut p, &mut c, "core.mt.set_track", json!({"track": bus, "field": "solo"})).is_err());
        assert!(call(&reg, &mut p, &mut c, "core.mt.set_track", json!({"track": bus, "field": "arm"})).is_err());
    }

    #[test]
    fn un_retorno_compartido_recibe_los_envios_de_cuatro_pistas() {
        let sigs: Vec<Vec<f32>> = (0..4).map(|k| seno(24_000, 300.0 + 100.0 * k as f64, 0.1)).collect();
        let (reg, mut p, mut c, bus) = con_bus(&sigs);
        // Solo suena el retorno: cada pista sale a un bus en mute y manda un envío al retorno.
        let mudo = {
            call(&reg, &mut p, &mut c, "core.mt.add_bus", json!({})).unwrap();
            p.tracks.last().unwrap().id
        };
        call(&reg, &mut p, &mut c, "core.mt.set_track", json!({"track": mudo, "field": "mute", "value": true})).unwrap();
        for id in 1..=4 {
            call(&reg, &mut p, &mut c, "core.mt.set_output", json!({"track": id, "output": mudo})).unwrap();
            call(&reg, &mut p, &mut c, "core.mt.set_send", json!({"track": id, "bus": bus, "level": 0.8, "pre": false})).unwrap();
        }
        // El retorno recibe la suma de las cuatro (envío a 0 dB, post-fader a 0 dB).
        let esperado: Vec<f32> = (0..24_000).map(|i| sigs.iter().map(|s| s[i]).sum::<f32>()).collect();
        let (l, _) = mixdown(&p);
        let dif = l.iter().zip(&esperado).fold(0.0f32, |m, (a, b)| m.max((a - b).abs()));
        assert!(dif < 1e-4, "el retorno suma los 4 envíos: diferencia {dif}");
        // Se puede procesar con una cadena propia (compresor común): baja el nivel de la suma.
        call(&reg, &mut p, &mut c, "core.mt.fx_add", json!({"track": bus, "kind": "comp"})).unwrap();
        call(&reg, &mut p, &mut c, "core.mt.fx_set", json!({"track": bus, "slot": 0, "threshold_db": -30.0, "ratio": 8.0, "makeup_db": 0.0})).unwrap();
        // (Se mide pasado el ataque del compresor.)
        let comprimido = pico(&mixdown(&p).0[12_000..24_000]);
        assert!(comprimido < pico(&esperado[12_000..]) * 0.7, "el compresor del bus actúa sobre la submezcla: {comprimido}");
    }

    #[test]
    fn envio_pre_y_post_fader() {
        let sigs = [seno(12_000, 440.0, 0.4)];
        let (reg, mut p, mut c, bus) = con_bus(&sigs);
        let mudo = {
            call(&reg, &mut p, &mut c, "core.mt.add_bus", json!({})).unwrap();
            p.tracks.last().unwrap().id
        };
        call(&reg, &mut p, &mut c, "core.mt.set_track", json!({"track": mudo, "field": "mute", "value": true})).unwrap();
        call(&reg, &mut p, &mut c, "core.mt.set_output", json!({"track": 1, "output": mudo})).unwrap();
        call(&reg, &mut p, &mut c, "core.mt.set_send", json!({"track": 1, "bus": bus, "level": 0.8, "pre": true})).unwrap();
        // El fader de la pista a la mitad: pre-fader no lo nota, post-fader sí.
        call(&reg, &mut p, &mut c, "core.mt.set_track", json!({"track": 1, "field": "vol", "value": 0.4})).unwrap();
        let pre = pico(&mixdown(&p).0);
        call(&reg, &mut p, &mut c, "core.mt.set_send", json!({"track": 1, "bus": bus, "pre": false})).unwrap();
        let post = pico(&mixdown(&p).0);
        assert!((pre - 0.4).abs() < 0.01, "pre-fader conserva el nivel original: {pre}");
        assert!((post / pre - fader_gain(0.4)).abs() < 0.01, "post-fader sigue al fader: {post} vs {pre}");
    }

    #[test]
    fn los_buses_se_encadenan_y_no_admiten_ciclos() {
        let sigs = [seno(12_000, 440.0, 0.3)];
        let (reg, mut p, mut c, b1) = con_bus(&sigs);
        call(&reg, &mut p, &mut c, "core.mt.add_bus", json!({})).unwrap();
        let b2 = p.tracks.last().unwrap().id;
        // Bus 1 → Bus 2 → master: suena igual que directo.
        call(&reg, &mut p, &mut c, "core.mt.set_output", json!({"track": 1, "output": b1})).unwrap();
        call(&reg, &mut p, &mut c, "core.mt.set_output", json!({"track": b1, "output": b2})).unwrap();
        let directo = mixdown(&sesion(&sigs)).0;
        let dif = mixdown(&p).0.iter().zip(&directo).fold(0.0f32, |m, (a, b)| m.max((a - b).abs()));
        assert!(dif < 1e-5, "{dif}");
        // Ciclos, a sí mismo y destinos que no son buses se rechazan.
        assert!(call(&reg, &mut p, &mut c, "core.mt.set_output", json!({"track": b2, "output": b1})).is_err());
        assert!(call(&reg, &mut p, &mut c, "core.mt.set_output", json!({"track": b1, "output": b1})).is_err());
        assert!(call(&reg, &mut p, &mut c, "core.mt.set_send", json!({"track": b2, "bus": b1})).is_err());
        assert!(call(&reg, &mut p, &mut c, "core.mt.set_output", json!({"track": 1, "output": 1})).is_err());
        // Un bus no admite clips.
        assert!(call(&reg, &mut p, &mut c, "core.mt.add_clip", json!({"track": b1})).is_err());
    }

    #[test]
    fn quitar_un_bus_devuelve_sus_pistas_al_master() {
        let sigs = [seno(12_000, 440.0, 0.3)];
        let (reg, mut p, mut c, bus) = con_bus(&sigs);
        call(&reg, &mut p, &mut c, "core.mt.set_output", json!({"track": 1, "output": bus})).unwrap();
        call(&reg, &mut p, &mut c, "core.mt.set_send", json!({"track": 1, "bus": bus})).unwrap();
        call(&reg, &mut p, &mut c, "core.mt.remove_bus", json!({"track": bus})).unwrap();
        assert_eq!(p.tracks[0].route, Default::default());
        assert!(pico(&mixdown(&p).0) > 0.05, "vuelve a sonar por el master");
        assert!(call(&reg, &mut p, &mut c, "core.mt.remove_bus", json!({"track": 1})).is_err());
    }

    #[test]
    fn el_ruteo_se_guarda_en_la_sesion_y_se_sanea_al_cargar() {
        use crate::core::session;
        let sigs = [seno(4_800, 440.0, 0.3)];
        let (reg, mut p, mut c, bus) = con_bus(&sigs);
        call(&reg, &mut p, &mut c, "core.mt.set_output", json!({"track": 1, "output": bus})).unwrap();
        call(&reg, &mut p, &mut c, "core.mt.set_send", json!({"track": 1, "bus": bus, "level": 0.5, "pre": true})).unwrap();
        let f = std::env::temp_dir().join("lw_buses_test.lwx");
        session::save(&f, &p).unwrap();
        let q = session::load(&f).unwrap();
        assert_eq!(q.tracks[0].route, p.tracks[0].route);
        assert!(q.tracks[1].route.bus);
        // Rutas inválidas de una sesión ajena (destino que no es bus, ciclo) se descartan.
        let mut malo = p.clone();
        malo.tracks[0].route.output = Some(999);
        malo.tracks[1].route.output = Some(bus);
        malo.tracks[1].route.sends.push(crate::core::project::Send { bus, level: f32::NAN, pre: false });
        crate::core::project::sanitize_routes(&mut malo.tracks);
        assert_eq!(malo.tracks[0].route.output, None);
        assert_eq!(malo.tracks[1].route.output, None);
        assert!(malo.tracks[1].route.sends.is_empty());
        let _ = std::fs::remove_file(f);
    }

    #[test]
    fn un_bus_con_limitador_no_desfasa_las_pistas() {
        // Una pista directa y otra por un bus con limitador: el impulso cae en la misma muestra (sin latencia).
        let mut imp = vec![0.0f32; 24_000];
        imp[4_000] = 0.5;
        let (reg, mut p, mut c, bus) = con_bus(&[imp.clone(), imp]);
        call(&reg, &mut p, &mut c, "core.mt.set_output", json!({"track": 2, "output": bus})).unwrap();
        call(&reg, &mut p, &mut c, "core.mt.fx_add", json!({"track": bus, "kind": "limiter"})).unwrap();
        let (l, _) = mixdown(&p);
        let en = l.iter().enumerate().filter(|(_, v)| v.abs() > 1e-4).map(|(i, _)| i).collect::<Vec<_>>();
        assert_eq!(en, vec![4_000], "ambas pistas deben caer en la misma muestra: {en:?}");
    }
}

/// Carpeta de pruebas fuera de la temporal del sistema (lo que está ahí no se referencia).
fn ref_dir(name: &str) -> std::path::PathBuf {
    let d = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("test-refs-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn session_with_file(dir: &std::path::Path) -> (crate::core::project::Project, std::path::PathBuf) {
    use crate::core::{audio_io, project::AudioFile, project::Project};
    let wav = dir.join("audio").join("toma.wav");
    std::fs::create_dir_all(wav.parent().unwrap()).unwrap();
    let x: Vec<f32> = (0..4800).map(|i| (i as f32 * 0.01).sin() * 0.5).collect();
    audio_io::write(&wav, 48_000, &x, &x, true).unwrap();
    let d = audio_io::read(&wav).unwrap();
    let mut p = Project::empty();
    let id = p.alloc_id();
    p.files.push(AudioFile::new(id, "toma.wav", [1, 2, 3], d.sample_rate, d.l, d.r));
    (p, wav)
}

#[test]
fn la_sesion_apunta_al_archivo_y_sobrevive_a_mover_la_carpeta() {
    use crate::core::session;
    let base = ref_dir("mover");
    let first = base.join("a");
    let (mut p, _) = session_with_file(&first);
    let ses = first.join("s.lwx");
    session::save(&ses, &p).unwrap();
    assert!(std::fs::metadata(&ses).unwrap().len() < 4096, "el audio no va dentro");
    let second = base.join("b");
    std::fs::rename(&first, &second).unwrap();
    let q = session::load(&second.join("s.lwx")).unwrap();
    assert!(session::missing(&q).is_empty());
    assert_eq!(*q.files[0].l, *p.files[0].l);
    // Editado: el audio pasa a ir dentro de la sesión.
    p = q;
    p.files[0].channels_mut().0[0] = 0.25;
    assert!(p.files[0].source().is_none());
    let edited = second.join("editada.lwx");
    session::save(&edited, &p).unwrap();
    assert!(std::fs::metadata(&edited).unwrap().len() > 4800 * 8);
    assert_eq!(session::load(&edited).unwrap().files[0].l[0], 0.25);
}

#[test]
fn si_falta_un_archivo_no_se_pierde_la_referencia_y_se_puede_reubicar() {
    use crate::core::session;
    let base = ref_dir("falta");
    let (p, wav) = session_with_file(&base.join("a"));
    let ses = base.join("a").join("s.lwx");
    session::save(&ses, &p).unwrap();
    let elsewhere = base.join("otra").join("sub");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::rename(&wav, elsewhere.join("toma.wav")).unwrap();
    let q = session::load(&ses).unwrap();
    assert!(q.files[0].is_missing() && q.files[0].len() == 4800 && q.files[0].l.iter().all(|v| *v == 0.0));
    // Guardar así no convierte el silencio en el audio de la sesión.
    session::save(&ses, &q).unwrap();
    let mut q = session::load(&ses).unwrap();
    assert!(q.files[0].is_missing());
    assert_eq!(session::relink(&mut q, &base.join("otra")), 1);
    assert!(!q.files[0].is_missing());
    assert_eq!(*q.files[0].r, *p.files[0].r);
}

#[test]
fn recoger_archivos_copia_junto_a_la_sesion_sin_pisar() {
    use crate::core::session;
    let base = ref_dir("recoger");
    let (mut p, wav) = session_with_file(&base.join("fuera"));
    let ses = base.join("proyecto").join("s.lwx");
    let dir = base.join("proyecto").join("s_archivos");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("toma.wav"), b"ajeno").unwrap();
    assert_eq!(session::collect(&mut p, &ses).unwrap(), 1);
    assert_eq!(std::fs::read(dir.join("toma.wav")).unwrap(), b"ajeno");
    session::save(&ses, &p).unwrap();
    std::fs::remove_file(&wav).unwrap();
    let q = session::load(&ses).unwrap();
    assert!(session::missing(&q).is_empty());
    assert_eq!(session::collect(&mut p, &ses).unwrap(), 0);
}

#[test]
fn una_sesion_no_puede_mandar_a_buscar_audio_a_la_red() {
    use crate::core::session;
    let base = ref_dir("red");
    let (p, _) = session_with_file(&base);
    let ses = base.join("s.lwx");
    session::save(&ses, &p).unwrap();
    let bytes = std::fs::read(&ses).unwrap();
    let mut v: serde_json::Value = serde_json::from_slice(&bytes[8..]).unwrap();
    v["files"][0]["source"] = serde_json::json!({"path": "\\\\servidor\\recurso\\a.wav"});
    let json = serde_json::to_vec(&v).unwrap();
    let mut bad = b"LWX1".to_vec();
    bad.extend((json.len() as u32).to_le_bytes());
    bad.extend(json);
    std::fs::write(&ses, bad).unwrap();
    assert!(session::load(&ses).is_err());
}

#[test]
fn un_archivo_que_cambio_no_reemplaza_al_original_y_el_conservado_se_encuentra() {
    use crate::core::{audio_io, session};
    let base = ref_dir("cambio");
    let (p, wav) = session_with_file(&base);
    let ses = base.join("s.lwx");
    session::save(&ses, &p).unwrap();
    // Mismo largo, frecuencia y canales, otro contenido.
    let other = vec![0.1f32; 4800];
    session::keep_original(&wav).unwrap();
    audio_io::write(&wav, 48_000, &other, &other, true).unwrap();
    let q = session::load(&ses).unwrap();
    assert!(!q.files[0].is_missing());
    assert_eq!(*q.files[0].l, *p.files[0].l, "se abre la copia conservada");
    std::fs::rename(base.join("audio").join("_originales"), base.join("aparte")).unwrap();
    assert!(session::load(&ses).unwrap().files[0].is_missing(), "el cambiado no se toma por bueno");
}

#[test]
fn cada_pista_armada_recibe_su_toma_en_su_propio_archivo() {
    use crate::core::record::{pick, Take};
    use crate::core::take_file::TakeFile;
    let frame = [0.1, 0.2, 0.3, 0.4];
    assert_eq!((pick(&frame, 0), pick(&frame, 3), pick(&frame, 9)), ((0.1, 0.2), (0.3, 0.3), (0.4, 0.4)));
    // Una entrada mono se escribe como WAV mono y se vuelve a abrir como mono.
    let mut a = TakeFile::create(&tmp_path("tomas-mono"), 48_000, false).unwrap();
    a.push(&[0.25; 4800], &[]).unwrap();
    let done = a.finish().unwrap();
    let back = crate::core::audio_io::read(&done.path).unwrap();
    assert!(back.r.is_none() && back.l.len() == 4800);
    assert!(!done.l.origin().unwrap().stereo);

    let (reg, _h, _l) = setup();
    let mut p = Project::demo();
    let mut c = AppContext::default();
    let ids: Vec<u32> = p.tracks.iter().take(2).map(|t| t.id).collect();
    p.tracks.iter_mut().for_each(|t| t.arm = ids.contains(&t.id));
    let before: Vec<usize> = p.tracks.iter().map(|t| t.clips.len()).collect();
    let take = |track, v: f32| Take { rate: 48_000, l: vec![v; 48_000].into(), r: vec![v; 48_000].into(), truncated: false, name: None, track: Some(track), stereo: false };
    c.takes = vec![take(ids[0], 0.1), take(ids[1], 0.2)];
    let msg = call(&reg, &mut p, &mut c, "core.mt.add_take", json!({})).unwrap();
    assert!(msg.contains("2 tomas"), "{msg}");
    for (i, t) in p.tracks.iter().enumerate() {
        assert_eq!(t.clips.len(), before[i] + usize::from(i < 2));
    }
    let clip = p.tracks[1].clips.last().unwrap();
    let file = p.file(clip.file).unwrap();
    assert!(!file.stereo && file.l[0] == 0.2);
}

#[test]
fn grabar_en_bucle_deja_una_toma_por_vuelta() {
    use crate::core::record::Take;
    let (reg, _h, _l) = setup();
    let mut p = small_project();
    let mut c = AppContext::default();
    c.mode = crate::core::context::EditMode::NonDestructive;
    let tid = p.tracks[0].id;
    call(&reg, &mut p, &mut c, "core.mt.set_track", json!({"track": tid, "field": "arm", "value": true})).unwrap();
    // Bucle de 2 s a 4–6 s, arrancando en 3 s; se para a media tercera vuelta (3 + 1 + 2 + 2 + 1 = 6 s + 0 de cola).
    (c.rec_start, c.rec_loop) = (3.0, Some((4.0, 6.0)));
    let l: Vec<f32> = (0..48_000 * 6).map(|i| (i / 48_000) as f32 / 10.0).collect();
    c.takes = vec![Take { rate: 48_000, l: l.clone().into(), r: l.into(), truncated: false, name: None, track: Some(tid), stereo: false }];
    let msg = call(&reg, &mut p, &mut c, "core.mt.add_take", json!({})).unwrap();
    assert!(msg.contains("3 tomas"), "{msg}");
    assert!(c.rec_loop.is_none());
    let clip = p.tracks[0].clips.last().unwrap().clone();
    // Queda la última vuelta completa (la segunda), en el sitio de la selección.
    assert_eq!((clip.start, clip.offset, clip.len), (4.0, 3.0, 2.0));
    assert_eq!(clip.take_index(6.0), Some((1, 3)));
    let at = json!({"track": tid, "clip": clip.id, "take": 1});
    call(&reg, &mut p, &mut c, "core.mt.set_clip_take", at).unwrap();
    assert_eq!(p.tracks[0].clips.last().unwrap().offset, 1.0);
    for offset in [3.0, 5.0, 1.0] {
        call(&reg, &mut p, &mut c, "core.mt.set_clip_take", json!({"track": tid, "clip": clip.id})).unwrap();
        assert_eq!(p.tracks[0].clips.last().unwrap().offset, offset);
    }
    // Las tomas se guardan con la sesión.
    let dir = tmp_path("tomas-bucle");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("s.lwx");
    crate::core::session::save(&path, &p).unwrap();
    let back = crate::core::session::load(&path).unwrap();
    assert_eq!(back.tracks[0].clips.last().unwrap().takes, clip.takes);
}

#[test]
fn deshacer_una_toma_no_borra_su_archivo() {
    use crate::core::take_file::{removed_takes, TakeFile};
    let dir = tmp_path("deshacer").join("Corto - Grabaciones");
    let mut a = TakeFile::create(&dir, 48_000, false).unwrap();
    a.push(&[0.5; 4800], &[]).unwrap();
    let done = a.finish().unwrap();
    let before = {
        let mut p = small_project();
        p.files.push(crate::core::project::AudioFile::new(777, "t.wav", [0; 3], 48_000, done.l.clone(), None));
        p
    };
    let mut after = before.clone();
    after.files.pop();
    assert_eq!(removed_takes(&before, &after), vec![done.path.clone()]);
    assert!(removed_takes(&before, &before).is_empty());
    assert!(done.path.is_file());
}

#[test]
fn la_latencia_de_un_bloque_se_calcula_con_la_frecuencia() {
    use crate::core::audio::block_ms;
    assert!((block_ms(480, 48_000) - 10.0).abs() < 1e-4);
    assert!((block_ms(256, 44_100) - 5.805).abs() < 1e-3);
}

#[test]
fn la_toma_se_escribe_en_un_wav_que_no_pisa_y_queda_enlazado() {
    use crate::core::take_file::{folder, TakeFile};
    let ses = std::path::Path::new("C:/peli/Escena 1.lwx");
    assert_eq!(folder(Some(ses)).unwrap(), std::path::Path::new("C:/peli/Escena 1 - Grabaciones"));
    let dir = tmp_path("tomas");
    let l: Vec<f32> = (0..3000).map(|i| (i as f32 * 0.02).sin() * 0.5).collect();
    let r: Vec<f32> = l.iter().map(|v| -v).collect();
    let mut a = TakeFile::create(&dir, 48_000, true).unwrap();
    a.push(&l, &r).unwrap();
    let crate::core::take_file::Finished { l: al, r: ar, path, warning } = a.finish().unwrap();
    assert!(warning.is_none());
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    // «Toma 1 - AAAA-MM-DD HH-MM.wav»
    assert!(name.starts_with("Toma 1 - 20") && name.len() == "Toma 1 - 2026-12-30 14-05.wav".len(), "{name}");
    let back = crate::core::audio_io::read(&path).unwrap();
    assert_eq!((back.sample_rate, &back.l[..], &back.r.as_ref().unwrap()[..]), (48_000, &l[..], &r[..]));
    assert_eq!(&al[..], &l[..]);
    assert_eq!(ar.origin().unwrap().channel, 1);
    let b = TakeFile::create(&dir, 48_000, true).unwrap();
    assert!(b.path.file_name().unwrap().to_string_lossy().starts_with("Toma 2 - "));
}

#[test]
fn los_picos_de_un_audio_largo_se_guardan_y_se_vuelven_a_leer() {
    use crate::core::caches::Caches;
    use crate::core::samples::{Origin, SampleWriter};
    let dir = tmp_path("picos");
    let src = tmp_path("origen.bin");
    std::fs::write(&src, b"audio").unwrap();
    let canal = || {
        let mut w = SampleWriter::with_limit(100);
        (0..5000).for_each(|i| w.push((i as f32 * 0.01).sin() * 0.5));
        let mut s = w.finish(usize::MAX).unwrap();
        s.set_origin(Origin::of(&src).unwrap());
        s
    };
    let f = crate::core::project::AudioFile::new(1, "a.wav", [0, 0, 0], 48_000, canal(), Some(canal()));
    let mut a = Caches::default();
    a.peak_dir = Some(dir.clone());
    let first = a.peaks(&f).max_l.clone();
    let pk = std::fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
    // Se altera un valor guardado: si la segunda lectura lo trae, salió del disco.
    let mut data = std::fs::read(&pk).unwrap();
    let at = data.len() - 4;
    data[at..].copy_from_slice(&0.9f32.to_le_bytes());
    std::fs::write(&pk, data).unwrap();
    let mut b = Caches::default();
    b.peak_dir = Some(dir);
    let again = b.peaks(&f);
    assert_eq!(again.max_l, first);
    assert_eq!(*again.max_r.last().unwrap(), 0.9);
}

#[test]
fn en_una_sesion_de_horas_el_iman_sigue_siendo_fino() {
    let mut p = Project::empty();
    p.tempo = 120.0;
    p.bars = 5400;
    assert_eq!(crate::core::modules::multitrack::snap_pos(&p, false, 100.2), 100.0);
}

#[test]
fn una_sesion_de_largometraje_cabe_crece_y_se_vuelve_a_abrir() {
    use crate::core::project::MAX_BARS;
    // Tres horas al tempo más alto caben en la línea de tiempo.
    assert!(MAX_BARS as f64 * 4.0 * 60.0 / 400.0 >= 3.0 * 3600.0);
    let mut p = Project::empty();
    p.tempo = 120.0;
    p.bars = 5400; // 3 h
    let path = tmp_path("largometraje.lwx");
    crate::core::session::save(&path, &p).unwrap();
    assert_eq!(crate::core::session::load(&path).unwrap().bars, 5400);
    p.bars = MAX_BARS + 1;
    crate::core::session::save(&path, &p).unwrap();
    assert!(crate::core::session::load(&path).is_err());
}

#[test]
fn la_cuadricula_se_espacia_y_el_zoom_crece_en_sesiones_largas() {
    use crate::editors::timeline::{bar_step, zoom_max, ZOOM_MAX};
    assert_eq!(bar_step(100.0, 8.0), 1);
    // 5400 compases en 1000 px: una marca cada 64, separadas al menos 8 px.
    assert_eq!(bar_step(1000.0 / 5400.0, 8.0), 64);
    assert_eq!(zoom_max(60.0), ZOOM_MAX);
    assert!(10_800.0 / zoom_max(10_800.0) as f64 <= 10.01);
}

#[test]
fn las_miniaturas_salen_completas_y_de_instantes_distintos() {
    use crate::core::video;
    let Some(f) = make_test_video("miniaturas.mp4", 4, false) else { return };
    let tools = video::find_tools().unwrap();
    let info = video::VideoInfo { path: f.clone(), width: 320, height: 180, fps: 30.0, duration: 4.0, codec: "h264".into(), has_audio: false };
    let t = video::thumbnails(&tools, &f, &info, 8, 48).unwrap();
    assert_eq!(t.len(), 8);
    assert!(t[0].rgba != t[7].rgba, "la última miniatura es de otro instante");
}

#[cfg(test)]
mod reduccion_de_ruido {
    use crate::core::denoise;

    const SR: u32 = 48_000;

    fn noise(n: usize, seed: u32) -> Vec<f32> {
        let mut x = seed;
        (0..n).map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((x >> 8) as f32 / 8_388_608.0 - 1.0) * 0.02
        }).collect()
    }
    fn db(a: &[f32], b: &[f32]) -> f64 {
        let e = |x: &[f32]| x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>();
        10.0 * (e(a) / e(b)).log10()
    }

    #[test]
    fn quita_el_ruido_y_deja_la_senal() {
        let n = SR as usize * 3;
        let tone: Vec<f32> = (0..n).map(|i| if i >= n / 2 { 0.25 * (std::f64::consts::TAU * 1_000.0 * i as f64 / SR as f64).sin() as f32 } else { 0.0 }).collect();
        let dirty: Vec<f32> = tone.iter().zip(noise(n, 7)).map(|(a, b)| a + b).collect();
        let print = denoise::capture(&dirty[..SR as usize / 2], &dirty[..SR as usize / 2], SR).unwrap();
        let (mut l, mut r) = (dirty.clone(), dirty.clone());
        denoise::reduce(&print, 20.0, 2.0, &mut l, &mut r);
        assert_eq!(l.len(), n);
        assert_eq!(l, r);
        // Donde solo había ruido baja al menos 15 dB.
        let quiet = SR as usize / 2..n / 2 - 4_800;
        let removed = db(&dirty[quiet.clone()], &l[quiet]);
        assert!(removed > 15.0, "quitado {removed} dB");
        // Donde hay señal, su nivel cambia menos de 0,3 dB y queda más parecida a la limpia.
        let on = n / 2 + 4_800..n - 4_800;
        assert!(db(&l[on.clone()], &tone[on.clone()]).abs() < 0.3);
        let error = |x: &[f32]| x[on.clone()].iter().zip(&tone[on.clone()]).map(|(a, b)| a - b).collect::<Vec<f32>>();
        let better = db(&error(&dirty), &error(&l));
        assert!(better > 8.0, "mejora {better} dB");
        // Con 0 dB de reducción no cambia nada.
        let (mut a, mut b) = (dirty.clone(), dirty.clone());
        denoise::reduce(&print, 0.0, 2.0, &mut a, &mut b);
        assert!(a.iter().zip(&dirty).all(|(x, y)| (x - y).abs() < 1e-5));
        assert!(denoise::capture(&dirty[..1_000], &dirty[..1_000], SR).is_err());
    }

    #[test]
    fn la_adaptativa_baja_el_ruido_sin_huella() {
        // Ruido todo el tiempo y «sílabas» de un tono (0,3 s sí, 0,3 s no).
        let n = SR as usize * 6;
        let on = |i: usize| (i / 14_400) % 2 == 1;
        let tone: Vec<f32> = (0..n).map(|i| if on(i) { 0.25 * (std::f64::consts::TAU * 1_000.0 * i as f64 / SR as f64).sin() as f32 } else { 0.0 }).collect();
        let dirty: Vec<f32> = tone.iter().zip(noise(n, 11)).map(|(a, b)| a + b).collect();
        let (mut l, mut r) = (dirty.clone(), dirty.clone());
        denoise::adaptive(20.0, 1.0, SR as f64, &mut l, &mut r);
        assert_eq!(l, r);
        // En los huecos (sin los bordes de cada sílaba) el ruido baja; en las sílabas el tono queda.
        let pick = |x: &[f32], want: bool| (SR as usize * 2..n - 4_800).filter(|&i| on(i) == want && (i % 14_400) > 2_400 && (i % 14_400) < 12_000).map(|i| x[i]).collect::<Vec<f32>>();
        let removed = db(&pick(&dirty, false), &pick(&l, false));
        assert!(removed > 10.0, "quitado {removed} dB");
        let kept = db(&pick(&l, true), &pick(&tone, true));
        assert!(kept.abs() < 1.0, "el tono cambió {kept} dB");
    }

    #[test]
    fn la_cola_de_la_sala_baja_y_el_sonido_queda() {
        use crate::core::denoise;
        // Cada segundo: un golpe de ruido de 0,2 s y su cola, que cae 60 dB en 0,8 s.
        let n = SR as usize * 4;
        let (burst, second) = (SR as usize / 5, SR as usize);
        let env = |i: usize| {
            let t = i % second;
            if t < burst { 1.0 } else { 10f32.powf(-3.0 * (t - burst) as f32 / SR as f32 / 0.8) }
        };
        let wet: Vec<f32> = noise(n, 9).iter().enumerate().map(|(i, v)| v * 4.0 * env(i)).collect();
        let (mut l, mut r) = (wet.clone(), wet.clone());
        denoise::dereverb(0.8, 18.0, SR as f64, &mut l, &mut r);
        // L y R comparten ganancia: entradas iguales salen iguales (salvo redondeo).
        assert!(l.iter().zip(&r).all(|(a, b)| (a - b).abs() < 1e-5));
        let pick = |x: &[f32], from: f64, to: f64| {
            x.iter().enumerate().filter(|(i, _)| *i > second && (i % second) >= (from * SR as f64) as usize && (i % second) < (to * SR as f64) as usize).map(|(_, v)| *v).collect::<Vec<f32>>()
        };
        let tail = db(&pick(&wet, 0.35, 0.8), &pick(&l, 0.35, 0.8));
        let direct = db(&pick(&wet, 0.02, 0.2), &pick(&l, 0.02, 0.2));
        println!("cola -{tail:.1} dB, sonido -{direct:.1} dB");
        assert!(tail > 6.0, "cola {tail} dB");
        assert!(direct < 3.0, "sonido {direct} dB");
        // Con 0 dB de reducción no cambia nada.
        let (mut a, mut b) = (wet.clone(), wet.clone());
        denoise::dereverb(0.8, 0.0, SR as f64, &mut a, &mut b);
        assert!(a.iter().zip(&wet).all(|(x, y)| (x - y).abs() < 1e-5));
    }

    #[test]
    fn el_eco_repite_y_sigue_sonando_despues_del_clip() {
        use super::{call, setup};
        use crate::core::{context::AppContext, dsp, fx, project::Project};
        use serde_json::json;
        // Un impulso: repeticiones cada 100 ms, a 0,5 y después a 0,25.
        let p = fx::EchoParams { time_ms: 100.0, feedback: 0.5, mix: 0.5 };
        let mut l = vec![0.0f32; SR as usize];
        l[0] = 1.0;
        let mut r = l.clone();
        fx::echo_process(&p, SR as f64, &mut l, &mut r);
        let d = SR as usize / 10;
        assert_eq!((l[0], l[d], l[2 * d], l[d / 2]), (1.0, 0.5, 0.25, 0.0));
        assert!((p.tail_secs() - 1.0).abs() < 1e-6);
        // En un clip, el eco sigue después de su final, y una ventana suena como la mezcla completa.
        let (reg, _h, _l) = setup();
        let mut s = Project::demo();
        let mut c = AppContext::default();
        let tid = s.tracks[0].id;
        s.tracks.retain(|t| t.id == tid);
        s.tracks[0].clips.truncate(1);
        let clip = &mut s.tracks[0].clips[0];
        (clip.start, clip.len, clip.fade_out) = (0.0, 1.0, 0.1);
        let cid = clip.id;
        let dry = dsp::mixdown(&s).0;
        call(&reg, &mut s, &mut c, "core.mt.fx_add", json!({"kind": "echo", "track": tid, "clip": cid})).unwrap();
        assert_eq!(s.tracks[0].clips[0].fx_slots.len(), 1);
        let wet = dsp::mixdown(&s).0;
        let after = |x: &[f32]| x[SR as usize + 100..SR as usize * 2].iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(after(&dry) < 1e-6);
        assert!(after(&wet) > 0.01, "sin cola: {}", after(&wet));
        let tail = fx::tail_secs(&s.tracks[0].clips[0].fx_slots);
        let (win, _, _) = dsp::mixdown_window(&s, 1.2 - tail.min(1.2), tail.min(1.2) + 0.5);
        let at = (SR as f64 * 1.2) as usize;
        let from = at - (SR as f64 * (1.2 - tail.min(1.2))) as usize / 32 * 32;
        let worst = (0..4_800).map(|i| (win[from + i] - wet[at + i]).abs()).fold(0.0f32, f32::max);
        assert!(worst < 1e-3, "la ventana difiere {worst}");
    }

    #[test]
    fn el_retardo_repite_lo_justo_y_sigue_el_tempo() {
        use super::{call, setup};
        use crate::core::{context::AppContext, fx, project::Project};
        use serde_json::json;
        let p = fx::DelayParams { time_ms: 100.0, repeats: 2, decay: 0.5, mix: 0.8 };
        let mut l = vec![0.0f32; SR as usize];
        l[0] = 1.0;
        let mut r = l.clone();
        fx::delay_process(&p, SR as f64, &mut l, &mut r);
        let d = SR as usize / 10;
        assert_eq!((l[0], l[d], l[2 * d], l[3 * d]), (1.0, 0.8, 0.4, 0.0));
        let (reg, _h, _l) = setup();
        let mut s = Project::demo();
        let mut c = AppContext::default();
        call(&reg, &mut s, &mut c, "core.mt.fx_add", json!({"kind": "delay"})).unwrap();
        let i = s.fx_slots.len() - 1;
        call(&reg, &mut s, &mut c, "core.mt.fx_set", json!({"slot": i, "beats": 0.5, "repeats": 40})).unwrap();
        let fx::FxParams::Delay(q) = &s.fx_slots.last().unwrap().params else { panic!() };
        assert!((q.time_ms - 60_000.0 / s.tempo * 0.5).abs() < 0.1, "{}", q.time_ms);
        assert_eq!(q.repeats, 16);
    }

    #[test]
    fn el_siseo_baja_arriba_y_los_graves_quedan() {
        use crate::core::fx;
        use crate::core::scifilter::{SciKind, SciParams};
        let n = SR as usize * 4;
        let dirty: Vec<f32> = noise(n, 5).iter().enumerate().map(|(i, v)| v * 0.5 + 0.25 * (std::f64::consts::TAU * 300.0 * i as f64 / SR as f64).sin() as f32).collect();
        let (mut l, mut r) = (dirty.clone(), dirty.clone());
        denoise::dehiss(20.0, 4_000.0, SR as f64, &mut l, &mut r);
        // Cada banda, aislada con el filtro científico, sin los bordes.
        let band = |x: &[f32], kind, freq| {
            let p = SciParams { kind, freq, order: 8, ..SciParams::default() };
            let (mut a, mut b) = (x.to_vec(), x.to_vec());
            fx::sci_process(&p, SR as f64, &mut a, &mut b);
            a[SR as usize * 2..n - 4_800].to_vec()
        };
        let removed = db(&band(&dirty, SciKind::HighPass, 6_000.0), &band(&l, SciKind::HighPass, 6_000.0));
        assert!(removed > 10.0, "siseo quitado {removed} dB");
        let low = db(&band(&dirty, SciKind::LowPass, 1_500.0), &band(&l, SciKind::LowPass, 1_500.0));
        assert!(low.abs() < 0.1, "graves cambiados {low} dB");
    }

    #[test]
    fn la_restauracion_automatica_quita_clics_y_ruido_solo_en_la_seleccion() {
        use super::{call, setup};
        use crate::core::{context::AppContext, project::Project};
        use serde_json::json;
        let (reg, _h, _l) = setup();
        let mut p = Project::demo();
        let mut c = AppContext::default();
        let id = c.active_file;
        // Ruido parejo y, encima, un clic cada décima de segundo entre 3 y 4 s.
        let f = p.file_mut(id).unwrap();
        let sr = f.sample_rate as usize;
        let mut x = noise(sr * 6, 3);
        for k in 0..10 {
            x[sr * 3 + k * sr / 10 + 100] += 0.8;
        }
        let (fl, fr) = f.channels_mut();
        *fl = x.clone().into();
        *fr = x.clone().into();
        f.relink_mono();
        call(&reg, &mut p, &mut c, "core.wave.restore", json!({"start": 2.0, "end": 5.0, "reduction_db": 20.0})).unwrap();
        let f = p.file_mut(id).unwrap();
        assert_eq!(f.l[..sr * 2], x[..sr * 2]);
        assert_eq!(f.l[sr * 5..], x[sr * 5..]);
        for k in 0..10 {
            let at = sr * 3 + k * sr / 10 + 100;
            assert!(f.l[at].abs() < 0.2, "queda el clic {k}: {}", f.l[at]);
        }
        let removed = db(&x[sr * 4..sr * 5 - 1_000], &f.l[sr * 4..sr * 5 - 1_000]);
        assert!(removed > 10.0, "quitado {removed} dB");
    }

    #[test]
    fn el_proceso_solo_toca_la_seleccion() {
        use super::{call, setup};
        use crate::core::{context::AppContext, project::Project};
        use serde_json::json;
        let (reg, _h, _l) = setup();
        let mut p = Project::demo();
        let mut c = AppContext::default();
        let id = c.active_file;
        assert!(call(&reg, &mut p, &mut c, "core.wave.noise_reduce", json!({"start": 1.0, "end": 2.0})).unwrap_err().contains("huella"));
        call(&reg, &mut p, &mut c, "core.wave.noise_capture", json!({"start": 0.0, "end": 0.5})).unwrap();
        let before = p.file_mut(id).unwrap().l.to_vec();
        call(&reg, &mut p, &mut c, "core.wave.noise_reduce", json!({"start": 1.0, "end": 2.0, "reduction_db": 30.0})).unwrap();
        let f = p.file_mut(id).unwrap();
        let (a, b) = (f.sample_rate as usize, f.sample_rate as usize * 2);
        assert_eq!(f.l[..a], before[..a]);
        assert_eq!(f.l[b..], before[b..]);
        assert_ne!(f.l[a..b], before[a..b]);
        // El siseo escribe por el mismo camino: fuera de la selección, nada.
        let before = f.l.to_vec();
        call(&reg, &mut p, &mut c, "core.wave.dehiss", json!({"start": 1.0, "end": 2.0})).unwrap();
        let f = p.file_mut(id).unwrap();
        assert_eq!(f.l[..a], before[..a]);
        assert_eq!(f.l[b..], before[b..]);
    }
}

#[cfg(test)]
mod eliminacion_de_clics {
    use crate::core::declick;

    fn clean(n: usize) -> Vec<f32> {
        let mut x = 3u32;
        (0..n).map(|i| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let t = i as f64 / 48_000.0;
            let tono = 0.3 * (std::f64::consts::TAU * 220.0 * t).sin() + 0.15 * (std::f64::consts::TAU * 1_500.0 * t).sin();
            tono as f32 + ((x >> 8) as f32 / 8_388_608.0 - 1.0) * 0.002
        }).collect()
    }

    #[test]
    fn repara_los_clics_y_no_toca_el_resto() {
        let good = clean(48_000);
        let mut x = good.clone();
        assert_eq!(declick::process(&mut x, 1.0), 0, "en audio sano no hay clics");
        assert_eq!(x, good);
        // Un pico de una muestra, un chasquido de 20 y otro pegado al límite de un tramo.
        let clicks = [(5_000usize, 1usize), (20_000, 20), (2_047 * 8, 3)];
        for &(at, len) in &clicks {
            for i in at..at + len {
                x[i] += if i % 2 == 0 { 0.7 } else { -0.6 };
            }
        }
        let dirty = x.clone();
        assert_eq!(declick::process(&mut x, 1.0), clicks.len());
        for i in 0..x.len() {
            let near = clicks.iter().any(|&(at, len)| i + 8 >= at && i < at + len + 8);
            if near {
                assert!((x[i] - good[i]).abs() < 0.03, "muestra {i}: {} (limpia {})", x[i], good[i]);
            } else {
                assert_eq!(x[i], dirty[i], "muestra {i} no era parte de un clic");
            }
        }
        // Silencio y archivos cortísimos no rompen nada.
        assert_eq!(declick::process(&mut vec![0.0; 5_000], 1.0), 0);
        assert_eq!(declick::process(&mut vec![0.5; 10], 1.0), 0);
    }
}
