//! Edición de clips como en un editor de video profesional (Fase 1, Issue #55): selección múltiple, borrar,
//! copiar / cortar / pegar, renombrar y mute / solo rápidos de la pista seleccionada.

use super::{f, s, u};
use crate::api::{op, Addon, AddonManifest, OpCx, Registrar, Stage, API_VERSION};
use crate::core::context::{ClipItem, EditMode};
use crate::core::project::MAX_VIDEO_LANES;

pub struct EditModule;

/// Copia los clips seleccionados al portapapeles de la aplicación.
/// Selección real: la marcada más los demás clips de sus grupos.
fn selection(cx: &OpCx) -> std::collections::BTreeSet<u32> {
    cx.project.expand_groups(&cx.ctx.selected_ids())
}

fn copy_selection(cx: &mut OpCx) -> usize {
    let ids = selection(cx);
    let mut items = vec![];
    for t in &cx.project.tracks {
        for c in t.clips.iter().filter(|c| ids.contains(&c.id)) {
            items.push(ClipItem::Audio { track: t.id, clip: c.clone() });
        }
    }
    for v in cx.project.video_clips.iter().filter(|v| ids.contains(&v.id)) {
        items.push(ClipItem::Video { clip: v.clone() });
    }
    let n = items.len();
    if n > 0 {
        cx.ctx.clipboard = items;
    }
    n
}

fn delete_selection(cx: &mut OpCx) -> usize {
    let ids = selection(cx);
    let mut n = 0;
    for t in cx.project.tracks.iter_mut() {
        let before = t.clips.len();
        t.clips.retain(|c| !ids.contains(&c.id));
        n += before - t.clips.len();
    }
    let before = cx.project.video_clips.len();
    cx.project.video_clips.retain(|v| !ids.contains(&v.id));
    n += before - cx.project.video_clips.len();
    cx.ctx.multi.clear();
    cx.ctx.selected_clip = None;
    cx.ctx.selected_video_clip = None;
    n
}

/// Grupo nuevo para los clips pegados (uno por cada grupo copiado).
fn new_group(cx: &mut OpCx, map: &mut Vec<(u32, u32)>, old: u32) -> u32 {
    if let Some(m) = map.iter().find(|m| m.0 == old) {
        return m.1;
    }
    let n = cx.project.alloc_id();
    map.push((old, n));
    n
}

impl Addon for EditModule {
    fn manifest(&self) -> AddonManifest {
        AddonManifest { id: "edit".into(), name: "Edición de clips".into(), version: "1.0.0".into(), api_version: API_VERSION, author: "LeonWave".into(), description: "Selección múltiple, copiar/cortar/pegar, borrar y renombrar clips.".into(), permissions: vec![], stage: Stage::Core }
    }
    fn register(&self, r: &mut Registrar) -> Result<(), String> {
        r.operator(op("select_all", "Seleccionar todo", |cx, _| {
            if cx.ctx.mode == EditMode::Destructive {
                let d = cx.project.file(cx.ctx.active_file).map(|f| f.duration()).ok_or("no hay archivo activo")?;
                cx.ctx.selection = (0.0, d);
                return Ok("Todo el archivo seleccionado".into());
            }
            let mut ids: Vec<u32> = cx.project.tracks.iter().flat_map(|t| t.clips.iter().map(|c| c.id)).collect();
            ids.extend(cx.project.video_clips.iter().map(|v| v.id));
            cx.ctx.multi = ids.iter().copied().collect();
            Ok(format!("{} clip(s) seleccionado(s)", ids.len()))
        }).ui_only().category("Selección").shortcut("Ctrl+A"))?;

        r.operator(op("select_none", "Deseleccionar todo", |cx, _| {
            cx.ctx.multi.clear();
            cx.ctx.selected_clip = None;
            cx.ctx.selected_video_clip = None;
            let p = cx.ctx.playhead;
            cx.ctx.selection = (p, p);
            Ok(String::new())
        }).ui_only().category("Selección").shortcut("Ctrl+Shift+A"))?;

        r.operator(op("delete_selection", "Quitar clips seleccionados", |cx, _| {
            match delete_selection(cx) {
                0 => Err("Selecciona clips primero".into()),
                n => Ok(format!("{n} clip(s) quitado(s) de la sesión (los archivos siguen intactos)")),
            }
        }).category("Selección"))?;

        r.operator(op("copy", "Copiar clips", |cx, _| match copy_selection(cx) {
            0 => Err("Selecciona clips para copiar".into()),
            n => Ok(format!("{n} clip(s) copiado(s)")),
        }).ui_only().category("Selección"))?;

        r.operator(op("cut", "Cortar clips", |cx, _| {
            let n = copy_selection(cx);
            if n == 0 {
                return Err("Selecciona clips para cortar".into());
            }
            delete_selection(cx);
            Ok(format!("{n} clip(s) cortado(s)"))
        }).category("Selección"))?;

        r.operator(op("paste", "Pegar clips en el cabezal", |cx, _| {
            let items = cx.ctx.clipboard.clone();
            if items.is_empty() {
                return Err("No hay clips copiados".into());
            }
            let base = items.iter().map(|i| i.start()).fold(f64::MAX, f64::min);
            let at = cx.ctx.playhead.max(0.0);
            let fallback = cx.ctx.selected_track.filter(|t| cx.project.track(*t).is_some()).or(cx.project.tracks.first().map(|t| t.id)).ok_or("no hay pistas")?;
            let mut map: Vec<(u32, u32)> = vec![];
            let mut gmap: Vec<(u32, u32)> = vec![];
            let mut new_ids = vec![];
            let mut end: f64 = 0.0;
            // Audio primero, para poder enlazar el video pegado con su audio pegado.
            for it in &items {
                if let ClipItem::Audio { track, clip } = it {
                    let tid = if cx.project.track(*track).is_some() { *track } else { fallback };
                    let nid = cx.project.alloc_id();
                    let mut c = clip.clone();
                    c.id = nid;
                    c.start = at + (clip.start - base);
                    c.group = c.group.map(|g| new_group(cx, &mut gmap, g));
                    end = end.max(c.end());
                    cx.project.track_mut(tid).ok_or("pista inexistente")?.clips.push(c);
                    map.push((clip.id, nid));
                    new_ids.push(nid);
                }
            }
            for it in &items {
                if let ClipItem::Video { clip } = it {
                    if cx.project.video_clips.len() >= 4096 {
                        return Err("demasiados clips de video".into());
                    }
                    let nid = cx.project.alloc_id();
                    let mut v = clip.clone();
                    v.id = nid;
                    v.start = at + (clip.start - base);
                    v.lane = v.lane.min(MAX_VIDEO_LANES - 1);
                    v.group = v.group.map(|g| new_group(cx, &mut gmap, g));
                    v.audio_clip = clip.audio_clip.and_then(|a| map.iter().find(|m| m.0 == a).map(|m| m.1));
                    end = end.max(v.end());
                    cx.project.video_clips.push(v);
                    new_ids.push(nid);
                }
            }
            let need = (end / cx.project.bar_len()).ceil() as u32;
            cx.project.bars = cx.project.bars.max(need.min(crate::core::project::MAX_BARS));
            cx.ctx.selected_clip = None;
            cx.ctx.selected_video_clip = None;
            cx.ctx.multi = new_ids.iter().copied().collect();
            Ok(format!("{} clip(s) pegado(s) en el cabezal", new_ids.len()))
        }).category("Selección"))?;

        r.operator(op("group", "Agrupar clips", |cx, _| {
            let ids = selection(cx);
            if ids.len() < 2 {
                return Err("Selecciona al menos dos clips para agruparlos".into());
            }
            let g = cx.project.alloc_id();
            for t in cx.project.tracks.iter_mut() {
                for c in t.clips.iter_mut().filter(|c| ids.contains(&c.id)) {
                    c.group = Some(g);
                }
            }
            for v in cx.project.video_clips.iter_mut().filter(|v| ids.contains(&v.id)) {
                v.group = Some(g);
            }
            cx.ctx.multi = ids.clone();
            Ok(format!("{} clips agrupados", ids.len()))
        }).category("Selección").shortcut("G"))?;

        r.operator(op("ungroup", "Desagrupar clips", |cx, _| {
            let ids = selection(cx);
            let mut n = 0;
            for t in cx.project.tracks.iter_mut() {
                for c in t.clips.iter_mut().filter(|c| ids.contains(&c.id) && c.group.is_some()) {
                    c.group = None;
                    n += 1;
                }
            }
            for v in cx.project.video_clips.iter_mut().filter(|v| ids.contains(&v.id) && v.group.is_some()) {
                v.group = None;
                n += 1;
            }
            if n == 0 {
                return Err("La selección no tiene clips agrupados".into());
            }
            // Los clips quedan seleccionados pero ya independientes.
            cx.ctx.multi = ids;
            Ok(format!("{n} clips desagrupados"))
        }).category("Selección").shortcut("U"))?;

        // Mueve toda la selección (con sus grupos) llevando `clip` a `start`; los demás van con el mismo desplazamiento.
        r.operator(op("move_selection", "Mover clips seleccionados", |cx, a| {
            let anchor = u(a, "clip").ok_or("falta el clip")?;
            let mut want = f(a, "start").filter(|v| v.is_finite()).ok_or("falta el inicio")?;
            if cx.ctx.snap {
                want = super::multitrack::snap_time(cx.project.session_len(), want);
            }
            let mut ids = selection(cx);
            ids.insert(anchor);
            let ids = cx.project.expand_groups(&ids);
            let cur = cx.project.tracks.iter().flat_map(|t| t.clips.iter().map(|c| (c.id, c.start))).chain(cx.project.video_clips.iter().map(|v| (v.id, v.start)));
            let (mut anchor_start, mut min_start) = (None, f64::MAX);
            for (id, st) in cur {
                if ids.contains(&id) {
                    min_start = min_start.min(st);
                    if id == anchor {
                        anchor_start = Some(st);
                    }
                }
            }
            let anchor_start = anchor_start.ok_or("el clip ya no existe")?;
            // Ningún clip puede quedar antes de 0.
            let delta = (want - anchor_start).max(-min_start);
            if delta.abs() < 1e-12 {
                return Ok(String::new());
            }
            for t in cx.project.tracks.iter_mut() {
                for c in t.clips.iter_mut().filter(|c| ids.contains(&c.id)) {
                    c.start += delta;
                }
            }
            for v in cx.project.video_clips.iter_mut().filter(|v| ids.contains(&v.id)) {
                v.start += delta;
            }
            let end = cx.project.tracks.iter().flat_map(|t| t.clips.iter().filter(|c| ids.contains(&c.id)).map(|c| c.end())).chain(cx.project.video_clips.iter().filter(|v| ids.contains(&v.id)).map(|v| v.end())).fold(0.0, f64::max);
            let need = (end / cx.project.bar_len()).ceil() as u32;
            cx.project.bars = cx.project.bars.max(need.min(crate::core::project::MAX_BARS));
            Ok(format!("{} clip(s) movido(s)", ids.len()))
        }).category("Selección"))?;

        r.operator(op("rename_start", "Renombrar clip", |cx, _| {
            let id = cx.ctx.selected_clip.map(|(_, c)| c).or(cx.ctx.selected_video_clip).ok_or("Selecciona un clip primero")?;
            cx.ctx.renaming = Some(id);
            Ok(String::new())
        }).ui_only().category("Selección").shortcut("F2"))?;

        r.operator(op("rename", "Renombrar clip", |cx, a| {
            let id = u(a, "id").ok_or("falta el clip")?;
            let title: String = s(a, "title").ok_or("falta el nombre")?.trim().chars().filter(|c| !c.is_control()).take(120).collect();
            if title.is_empty() {
                return Err("el nombre no puede estar vacío".into());
            }
            for t in cx.project.tracks.iter_mut() {
                if let Some(c) = t.clips.iter_mut().find(|c| c.id == id) {
                    c.title = title.clone();
                    return Ok(format!("Clip renombrado a «{title}»"));
                }
            }
            if let Some(v) = cx.project.video_clips.iter_mut().find(|v| v.id == id) {
                v.title = title.clone();
                return Ok(format!("Clip renombrado a «{title}»"));
            }
            Err("el clip ya no existe".into())
        }).category("Selección"))?;

        // Mute / solo de la pista seleccionada (Z / X, como en un editor de video profesional).
        for (id, label, field, key) in [("track_mute", "Silenciar pista seleccionada", "mute", "Z"), ("track_solo", "Solo en pista seleccionada", "solo", "X")] {
            r.operator(op(id, label, move |cx, _| {
                let t = cx.ctx.selected_track.ok_or("Selecciona una pista primero")?;
                cx.call("core.mt.set_track", &serde_json::json!({"track": t, "field": field}))
            }).category("Multipista").shortcut(key))?;
        }
        Ok(())
    }
}
