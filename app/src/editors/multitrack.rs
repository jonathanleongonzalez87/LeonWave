//! Multipista (no destructivo): cabeceras de pista (M/S/R + volumen), carriles con clips
//! arrastrables entre pistas, cuchilla, regla por compases y cabezal.

use eframe::egui::{self, pos2, vec2, Align2, CornerRadius, FontId, Pos2, Rect, Sense, Shape, Stroke, StrokeKind};
use serde_json::json;

use super::timeline::{self, TimeMap};
use super::waveform::pill_at;
use crate::api::{Editor, EditorCx, Request};
use crate::core::context::Tool;
use crate::core::dsp::{self, fmt_db, fader_db};
use crate::core::project::{Clip, Track, VideoClip};
use crate::core::video::VideoInfo;
use eframe::egui::Color32;
use crate::theme;

pub struct MultitrackEditor;

pub const TRACK_H: f32 = 80.0;
pub const HEADER_W: f32 = 210.0;

pub const VIDEO_H: f32 = 64.0;
const THUMBS: u32 = 24;

/// Miniaturas de un video: se generan en un hilo (ffmpeg externo) y se suben a texturas en la interfaz.
#[derive(Default)]
struct ThumbState {
    started: bool,
    result: Option<Result<Vec<crate::core::video::Frame>, String>>,
    textures: Vec<egui::TextureHandle>,
    failed: bool,
}

type Thumbs = std::sync::Arc<std::sync::Mutex<ThumbState>>;

fn thumbs_for(ui: &egui::Ui, c: &VideoClip) -> Thumbs {
    let id = egui::Id::new(("video-thumbs", &c.path));
    let st: Thumbs = ui.ctx().data_mut(|d| d.get_temp_mut_or_insert_with::<Thumbs>(id, Default::default).clone());
    {
        let mut s = st.lock().unwrap();
        if !s.started {
            s.started = true;
            let (st2, path, info) = (st.clone(), c.path.clone(), VideoInfo { path: std::path::PathBuf::from(&c.path), width: c.width, height: c.height, fps: c.fps, duration: c.src_len, codec: c.codec.clone(), has_audio: false });
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                let r = crate::core::video::find_tools().and_then(|t| crate::core::video::thumbnails(&t, std::path::Path::new(&path), &info, THUMBS, 48));
                st2.lock().unwrap().result = Some(r);
                ctx.request_repaint();
            });
        }
        // Sube a textura lo que ya llegó (una sola vez).
        if let Some(r) = s.result.take() {
            match r {
                Ok(frames) => {
                    let texs: Vec<_> = frames.iter().enumerate().map(|(i, f)| ui.ctx().load_texture(format!("vthumb-{}-{i}", c.id), egui::ColorImage::from_rgba_unmultiplied([f.w, f.h], &f.rgba), egui::TextureOptions::LINEAR)).collect();
                    s.textures = texs;
                }
                Err(_) => s.failed = true,
            }
        }
    }
    st
}


/// Estado del arrastre de un nodo de envolvente: (índice, llave para agrupar el deshacer).
#[derive(Clone)]
struct EnvDrag {
    index: usize,
    key: String,
}

/// Rango de valores de una envolvente según su objetivo y tipo.
fn env_range(target: &str, kind: crate::core::context::EnvKind) -> (f32, f32) {
    use crate::core::context::EnvKind;
    match (target, kind) {
        ("clip", EnvKind::Vol) => (0.0, 2.0),
        (_, EnvKind::Vol) => (0.0, 1.0),
        (_, EnvKind::Pan) => (-100.0, 100.0),
    }
}

/// Dibuja una envolvente con nodos sobre `area` y la edita: clic añade, arrastrar mueve, doble clic o clic derecho quita.
/// `xt` pasa tiempo del objeto a x; `tx` x a tiempo del objeto; `rest` es el valor fijo cuando no hay nodos.
#[allow(clippy::too_many_arguments)]
fn env_layer(ui: &mut egui::Ui, cx: &mut EditorCx, pl: &egui::Painter, area: Rect, env: &crate::core::project::Env, target: &'static str, id: u32, kind: crate::core::context::EnvKind, tmax: f64, xt: &dyn Fn(f64) -> f32, tx: &dyn Fn(f32) -> f64, rest: f32) {
    use crate::core::context::EnvKind;
    let (lo, hi) = env_range(target, kind);
    let col = if kind == EnvKind::Vol { theme::ORANGE } else { theme::SKY };
    let y_of = |v: f32| area.max.y - ((v - lo) / (hi - lo)).clamp(0.0, 1.0) * area.height();
    let v_of = |y: f32| lo + ((area.max.y - y) / area.height().max(1.0)).clamp(0.0, 1.0) * (hi - lo);
    let pc = pl.with_clip_rect(area.intersect(pl.clip_rect()));
    // Línea de referencia en el valor neutro.
    let neutral = if kind == EnvKind::Vol { if target == "clip" { 1.0 } else { 0.8 } } else { 0.0 };
    pc.line_segment([pos2(area.min.x, y_of(neutral)), pos2(area.max.x, y_of(neutral))], Stroke::new(1.0, theme::cream_a(0.12)));
    let mut pts: Vec<Pos2> = vec![];
    if env.is_empty() {
        pts.push(pos2(area.min.x, y_of(rest)));
        pts.push(pos2(area.max.x, y_of(rest)));
    } else {
        pts.push(pos2(area.min.x, y_of(env.nodes[0].1)));
        pts.extend(env.nodes.iter().map(|n| pos2(xt(n.0), y_of(n.1))));
        pts.push(pos2(area.max.x, y_of(env.nodes[env.nodes.len() - 1].1)));
    }
    pc.add(egui::Shape::line(pts, Stroke::new(if env.is_empty() { 1.0 } else { 1.8 }, if env.is_empty() { theme::with_a(col, 0.45) } else { col })));
    let nodes: Vec<Pos2> = env.nodes.iter().map(|n| pos2(xt(n.0), y_of(n.1))).collect();
    let near = |pp: Pos2| nodes.iter().position(|n| n.distance(pp) < 8.0);
    let pointer = ui.input(|i| i.pointer.hover_pos());
    for (i, n) in nodes.iter().enumerate() {
        let hot = pointer.map(|pp| n.distance(pp) < 8.0).unwrap_or(false);
        pc.circle_filled(*n, if hot { 5.5 } else { 4.0 }, col);
        pc.circle_stroke(*n, if hot { 5.5 } else { 4.0 }, Stroke::new(1.0, theme::GRAPHITE900));
        let _ = i;
    }
    let rid = ui.id().with(("env", target, id));
    let resp = ui.interact(area, rid, Sense::click_and_drag());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    }
    let drag_id = rid.with("drag");
    let mut drag: Option<EnvDrag> = ui.ctx().data(|d| d.get_temp(drag_id));
    let kind_s = if kind == EnvKind::Vol { "vol" } else { "pan" };
    let args = |index: Option<usize>, pp: Pos2| {
        let mut a = json!({"target": target, "id": id, "kind": kind_s, "t": tx(pp.x).clamp(0.0, tmax), "value": v_of(pp.y)});
        if let Some(i) = index {
            a["index"] = json!(i);
        }
        a
    };
    if resp.drag_started() {
        if let Some(o) = ui.input(|i| i.pointer.press_origin()) {
            let key = format!("env-{target}-{id}-{kind_s}-{:.3}", ui.input(|i| i.time));
            let index = match near(o) {
                Some(i) => i,
                None => {
                    // Arrastrar sobre la línea crea el nodo y lo sigue moviendo.
                    let t = tx(o.x).clamp(0.0, tmax);
                    cx.invoke_coalesced("core.env.set_node", args(None, o), key.clone());
                    env.nodes.partition_point(|n| n.0 < t)
                }
            };
            drag = Some(EnvDrag { index, key });
        }
    }
    if let (Some(d), Some(pp)) = (&drag, ui.input(|i| i.pointer.interact_pos())) {
        if ui.input(|i| i.pointer.primary_down()) {
            if resp.dragged() {
                cx.invoke_coalesced("core.env.set_node", args(Some(d.index), pp), d.key.clone());
            }
        } else {
            drag = None;
        }
    }
    if resp.drag_stopped() {
        drag = None;
    }
    ui.ctx().data_mut(|d| match &drag {
        Some(v) => d.insert_temp(drag_id, v.clone()),
        None => d.remove::<EnvDrag>(drag_id),
    });
    if let Some(pp) = resp.interact_pointer_pos() {
        let remove = resp.double_clicked() || resp.secondary_clicked();
        if remove {
            if let Some(i) = near(pp) {
                cx.invoke("core.env.remove_node", json!({"target": target, "id": id, "kind": kind_s, "index": i}));
            }
        } else if resp.clicked() && near(pp).is_none() {
            cx.invoke("core.env.set_node", args(None, pp));
        }
    }
}

/// Ctrl+clic: añade o quita un clip de la selección múltiple (la selección principal pasa a ella).
/// Arrastre de un keyframe de Odeón: instante actual (cambia con el puntero) y llave para agrupar el deshacer.
#[derive(Clone)]
struct KeyDrag {
    time: f64,
    key: String,
}

/// Altura de la franja del oyente (keyframes de su recorrido) sobre las pistas.
const LISTENER_LANE_H: f32 = 26.0;

/// Keyframes de un objeto de Odeón sobre la línea de tiempo (Issue #143): un rombo por instante.
/// Arrastrar cambia su tiempo, clic lleva el cabezal ahí, doble clic o clic derecho lo quita.
/// `target` es {"listener": true} o {"track": id}.
fn key_strip(ui: &mut egui::Ui, cx: &mut EditorCx, pl: &egui::Painter, lanes: Rect, cy: f32, keys: &[f64], target: serde_json::Value, col: Color32, tm: &TimeMap, session: f64) {
    if keys.is_empty() {
        return;
    }
    let tkey = target.to_string();
    // Tramo animado: de la primera a la última.
    let (xa, xb) = (tm.x(keys[0]), tm.x(keys[keys.len() - 1]));
    if xb - xa > 1.0 {
        pl.line_segment([pos2(xa, cy), pos2(xb, cy)], Stroke::new(1.5, theme::with_a(col, 0.55)));
    }
    let drag_id = ui.id().with(("odeon-key-drag", &tkey));
    let mut drag: Option<KeyDrag> = ui.ctx().data(|d| d.get_temp(drag_id));
    for (i, &t) in keys.iter().enumerate() {
        let x = tm.x(t);
        if x < lanes.min.x - 8.0 || x > lanes.max.x + 8.0 {
            continue;
        }
        let hit = Rect::from_center_size(pos2(x, cy), vec2(14.0, 14.0)).intersect(lanes);
        if hit.width() <= 0.0 {
            continue;
        }
        let r = ui.interact(hit, ui.id().with(("odeon-key", &tkey, i)), Sense::click_and_drag());
        let here = (cx.ctx.playhead - t).abs() < crate::core::spatial::KEY_TOL;
        let active = r.hovered() || r.dragged();
        let rad = if active { 6.5 } else { 5.0 };
        let pts = vec![pos2(x, cy - rad), pos2(x + rad, cy), pos2(x, cy + rad), pos2(x - rad, cy)];
        pl.add(Shape::convex_polygon(pts, if here || active { col } else { theme::with_a(col, 0.85) }, Stroke::new(1.2, if here { theme::CREAM } else { theme::GRAPHITE900 })));
        r.clone().on_hover_text(format!("Keyframe · {t:.2} s\nArrastra: cambiar su tiempo · Clic: ir al cabezal · Doble clic o clic derecho: quitar"));
        if active {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if r.drag_started() {
            drag = Some(KeyDrag { time: t, key: format!("odeon-key-{tkey}-{:.3}", ui.input(|i| i.time)) });
        }
        if r.dragged() {
            if let (Some(d), Some(pp)) = (drag.as_mut(), r.interact_pointer_pos()) {
                let to = tm.t(pp.x).clamp(0.0, session);
                if (to - d.time).abs() > 1e-6 {
                    let mut args = target.clone();
                    args["from"] = json!(d.time);
                    args["to"] = json!(to);
                    cx.invoke_coalesced("core.odeon.move_key", args, d.key.clone());
                    d.time = to;
                }
            }
        }
        if r.drag_stopped() {
            drag = None;
        }
        if r.clicked() && !r.dragged() {
            cx.ctx.playhead = t.clamp(0.0, session);
            if let Some(id) = target.get("track").and_then(|v| v.as_u64()) {
                cx.ctx.selected_track = Some(id as u32);
            }
        }
        if r.double_clicked() || r.secondary_clicked() {
            let mut args = target.clone();
            args["time"] = json!(t);
            cx.invoke("core.odeon.remove_key", args);
        }
    }
    ui.ctx().data_mut(|d| match &drag {
        Some(k) => d.insert_temp(drag_id, k.clone()),
        None => d.remove::<KeyDrag>(drag_id),
    });
}

fn toggle_multi(cx: &mut EditorCx, project: &crate::core::project::Project, id: u32) {
    let mut set = project.expand_groups(&cx.ctx.selected_ids());
    let members = project.expand_groups(&std::iter::once(id).collect());
    if members.iter().all(|m| set.contains(m)) {
        for m in &members {
            set.remove(m);
        }
    } else {
        set.extend(members);
    }
    cx.ctx.selected_clip = None;
    cx.ctx.selected_video_clip = None;
    cx.ctx.multi = set;
}

fn draw_video_clip(p: &egui::Painter, ui: &egui::Ui, r: Rect, c: &VideoClip, selected: bool) {
    let col = theme::SKY;
    p.rect_filled(r, CornerRadius::same(6), theme::with_a(theme::SURFACE, 0.92));
    let head = Rect::from_min_max(r.min, pos2(r.max.x, (r.min.y + 15.0).min(r.max.y)));
    p.rect_filled(head, CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 }, col);
    let pt = p.with_clip_rect(head.shrink2(vec2(6.0, 0.0)).intersect(p.clip_rect()));
    pt.text(pos2(head.min.x + 7.0, head.center().y), Align2::LEFT_CENTER, &c.title, FontId::proportional(10.0), theme::GRAPHITE900);
    if r.width() > 110.0 {
        pt.text(pos2(head.max.x - 7.0, head.center().y), Align2::RIGHT_CENTER, format!("VIDEO {}×{}", c.width, c.height), FontId::proportional(9.0), theme::with_a(theme::GRAPHITE900, 0.75));
    }
    let body = Rect::from_min_max(pos2(r.min.x + 3.0, head.max.y + 2.0), pos2(r.max.x - 3.0, r.max.y - 3.0));
    let pb = p.with_clip_rect(body.intersect(p.clip_rect()));
    let th = thumbs_for(ui, c);
    let s = th.lock().unwrap();
    if s.textures.is_empty() {
        pb.text(body.center(), Align2::CENTER_CENTER, if s.failed { "sin miniaturas" } else { "miniaturas…" }, FontId::proportional(9.5), theme::GRAY300);
    } else {
        let aspect = c.width as f32 / c.height.max(1) as f32;
        let tw = (body.height() * aspect).max(8.0);
        let w = body.width().max(1.0);
        let n = s.textures.len();
        // Solo se dibuja lo visible: un clip enorme no puede colgar la interfaz.
        let vis = p.clip_rect();
        let x_end = w.min(vis.max.x - body.min.x + tw);
        let mut x = ((vis.min.x - body.min.x).max(0.0) / tw).floor() * tw;
        while x < x_end {
            // Instante del video que corresponde a este trozo del clip.
            let src_t = c.offset + (x / w) as f64 * c.len;
            let idx = ((src_t / c.src_len.max(1e-6)) * n as f64).floor().clamp(0.0, n as f64 - 1.0) as usize;
            let width = tw.min(w - x);
            let tile = Rect::from_min_size(pos2(body.min.x + x, body.min.y), vec2(width, body.height()));
            pb.image(s.textures[idx].id(), tile, Rect::from_min_max(pos2(0.0, 0.0), pos2(width / tw, 1.0)), Color32::WHITE);
            x += tw;
        }
    }
    p.rect_stroke(r, CornerRadius::same(6), Stroke::new(if selected { 2.0 } else { 1.0 }, if selected { theme::CREAM } else { col }), StrokeKind::Inside);
}

#[derive(Clone, Default)]
struct VideoDrag {
    clip: u32,
    grab: f64,
    key: String,
    /// Borde que se recorta ("start" / "end"); `None` = mover el clip.
    edge: Option<&'static str>,
}

#[derive(Clone, Default)]
struct ClipDrag {
    clip: u32,
    grab: f64,
    key: String,
}

/// Llave estable durante un gesto de arrastre (para agrupar el deshacer).
pub fn gesture_key(ui: &egui::Ui, resp: &egui::Response, base: &str) -> String {
    let id = resp.id.with("gesture");
    if resp.drag_started() || resp.double_clicked() || resp.clicked() {
        let k = format!("{base}-{:.3}", ui.input(|i| i.time));
        ui.ctx().data_mut(|d| d.insert_temp(id, k.clone()));
        return k;
    }
    ui.ctx().data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| base.to_string())
}

fn flag_button(p: &egui::Painter, ui: &egui::Ui, r: Rect, id: egui::Id, label: &str, on: bool, on_bg: egui::Color32, on_fg: egui::Color32, tip: &str) -> bool {
    let resp = ui.interact(r, id, Sense::click()).on_hover_text(tip);
    let bg = if on { on_bg } else if resp.hovered() { theme::GRAPHITE700 } else { theme::GRAPHITE900 };
    let fg = if on { on_fg } else if resp.hovered() { theme::CREAM } else { theme::GRAY300 };
    p.rect_filled(r, CornerRadius::same(3), bg);
    if !on {
        p.rect_stroke(r, CornerRadius::same(3), Stroke::new(1.0, theme::cream_a(0.1)), StrokeKind::Inside);
    }
    p.text(r.center(), Align2::CENTER_CENTER, label, FontId::proportional(10.0), fg);
    resp.clicked()
}

/// Deslizador horizontal con el estilo del diseño (pista fina, perilla naranja).
pub fn hslider(ui: &egui::Ui, p: &egui::Painter, r: Rect, id: egui::Id, value: f32) -> (egui::Response, Option<f32>) {
    let resp = ui.interact(r, id, Sense::click_and_drag());
    let cy = r.center().y;
    p.line_segment([pos2(r.min.x, cy), pos2(r.max.x, cy)], Stroke::new(4.0, theme::GRAPHITE700));
    let x = r.min.x + value.clamp(0.0, 1.0) * r.width();
    p.line_segment([pos2(r.min.x, cy), pos2(x, cy)], Stroke::new(4.0, theme::orange_a(0.45)));
    p.circle_filled(pos2(x, cy), if resp.hovered() || resp.dragged() { 7.0 } else { 6.0 }, theme::ORANGE);
    p.circle_stroke(pos2(x, cy), 6.0, Stroke::new(2.0, theme::GRAPHITE900));
    let mut out = None;
    if resp.double_clicked() {
        out = Some(0.8);
    } else if resp.dragged() || resp.clicked() {
        if let Some(pp) = resp.interact_pointer_pos() {
            out = Some(((pp.x - r.min.x) / r.width().max(1.0)).clamp(0.0, 1.0));
        }
    }
    (resp, out)
}

fn draw_clip(p: &egui::Painter, cx: &mut EditorCx, r: Rect, c: &Clip, t: &Track, selected: bool, audible: bool) {
    let col = if audible { t.color32() } else { theme::GRAY500 };
    p.rect_filled(r, CornerRadius::same(6), if audible { theme::with_a(theme::SURFACE, 0.92) } else { theme::with_a(theme::GRAPHITE700, 0.45) });
    let head = Rect::from_min_max(r.min, pos2(r.max.x, (r.min.y + 15.0).min(r.max.y)));
    p.rect_filled(head, CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 }, if audible { col } else { theme::GRAPHITE700 });
    let pt = p.with_clip_rect(head.shrink2(vec2(6.0, 0.0)).intersect(p.clip_rect()));
    pt.text(pos2(head.min.x + 7.0, head.center().y), Align2::LEFT_CENTER, &c.title, FontId::proportional(10.0), theme::GRAPHITE900);
    if r.width() > 90.0 {
        pt.text(pos2(head.max.x - 7.0, head.center().y), Align2::RIGHT_CENTER, "WAV", FontId::proportional(9.0), theme::with_a(theme::GRAPHITE900, 0.75));
    }
    let body = Rect::from_min_max(pos2(r.min.x + 3.0, head.max.y + 3.0), pos2(r.max.x - 3.0, r.max.y - 3.0));
    let project = cx.project;
    if let Some(f) = project.file(c.file) {
        let peaks = cx.caches.peaks(f);
        let cy = body.center().y;
        let amp = body.height() * 0.5;
        let w = body.width().max(1.0);
        let pb = p.with_clip_rect(body.intersect(p.clip_rect()));
        // Solo se recorre lo visible: acercado, un clip de horas mide cientos de miles de píxeles.
        let vis = p.clip_rect();
        let x_end = w.min(vis.max.x - body.min.x);
        let mut x = ((vis.min.x - body.min.x).max(0.0) / 2.0).floor() * 2.0;
        while x < x_end {
            let t0 = c.offset + (x / w) as f64 * c.len;
            let t1 = c.offset + ((x + 2.0) / w) as f64 * c.len;
            let a = f.to_index(t0);
            let b = f.to_index(t1).max(a + 1);
            let (mn, mx) = peaks.range(f, false, a, b);
            let env = dsp::clip_gain_at(c, (x / w) as f64 * c.len);
            let h = (mx.abs().max(mn.abs()) * env).min(1.0) * amp;
            pb.line_segment([pos2(body.min.x + x, cy - h), pos2(body.min.x + x, cy + h.max(0.5))], Stroke::new(1.2, theme::with_a(col, 0.85)));
            x += 2.0;
        }
        // Línea de ganancia del clip (envolvente de volumen no destructiva).
        let gy = body.min.y + (1.0 - (c.gain * 0.7).min(1.0)) * body.height();
        // El guion (4 + 3 px) mantiene la fase al desplazarse.
        let gx = body.min.x + ((vis.min.x - body.min.x).max(0.0) / 7.0).floor() * 7.0;
        pb.extend(Shape::dashed_line(&[pos2(gx, gy), pos2(body.max.x.min(vis.max.x), gy)], Stroke::new(1.0, theme::cream_a(0.6)), 4.0, 3.0));
        // Fundidos
        let fx = |sec: f64| (sec / c.len.max(1e-6)) as f32 * w;
        if c.fade_in > 0.0 {
            pb.add(Shape::convex_polygon(vec![pos2(body.min.x, body.min.y), pos2(body.min.x + fx(c.fade_in), body.min.y), pos2(body.min.x, body.max.y)], theme::with_a(theme::GRAPHITE900, 0.55), Stroke::new(1.0, theme::cream_a(0.5))));
        }
        if c.fade_out > 0.0 {
            pb.add(Shape::convex_polygon(vec![pos2(body.max.x - fx(c.fade_out), body.min.y), pos2(body.max.x, body.min.y), pos2(body.max.x, body.max.y)], theme::with_a(theme::GRAPHITE900, 0.55), Stroke::new(1.0, theme::cream_a(0.5))));
        }
    }
    p.rect_stroke(r, CornerRadius::same(6), Stroke::new(if selected { 2.0 } else { 1.0 }, if selected { theme::CREAM } else { col }), StrokeKind::Inside);
}

impl Editor for MultitrackEditor {
    fn ui(&self, ui: &mut egui::Ui, cx: &mut EditorCx) {
        let project = cx.project;
        let session = project.session_len();
        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, Sense::hover());
        let p = ui.painter_at(full);

        // ---- Cabecera de sesión ----
        let head = Rect::from_min_size(full.min, vec2(full.width(), 28.0));
        p.rect_filled(head, CornerRadius::ZERO, theme::with_a(theme::CARBON, 0.92));
        p.line_segment([pos2(head.min.x, head.max.y - 0.5), pos2(head.max.x, head.max.y - 0.5)], Stroke::new(1.0, theme::cream_a(0.1)));
        let mut x = head.min.x + 10.0;
        x += pill_at(&p, pos2(x, head.center().y), "SESIÓN .LWX", theme::BRONZE) + 8.0;
        p.text(pos2(x, head.center().y), Align2::LEFT_CENTER, &project.session_name, FontId::proportional(12.0), theme::CREAM);
        let mut hui = ui.new_child(egui::UiBuilder::new().max_rect(head.shrink2(vec2(8.0, 3.0))).layout(egui::Layout::right_to_left(egui::Align::Center)));
        if theme::button(&mut hui, "+ Nuevo Clip", true).on_hover_text("Inserta el archivo activo en la pista seleccionada, en el cabezal").clicked() {
            cx.invoke("core.mt.add_clip", json!({}));
        }
        if theme::button(&mut hui, "+ Video", false).on_hover_text("Importa un video a la línea de tiempo (con su audio)").clicked() {
            if let Some(pth) = rfd::FileDialog::new().add_filter("Video", &crate::core::video::VIDEO_EXTS).pick_file() {
                cx.invoke("core.video.open", json!({"path": pth.to_string_lossy(), "start": cx.ctx.playhead}));
            }
        }
        if theme::button(&mut hui, "+ Pista Video", false).on_hover_text("Añade otra pista de video (la más alta se ve encima)").clicked() {
            cx.invoke("core.video.add_lane", json!({}));
        }
        for (label, kind, tip) in [("Paneo clips", crate::core::context::EnvKind::Pan, "Muestra y edita la envolvente de paneo de los clips (nodos)"), ("Volumen clips", crate::core::context::EnvKind::Vol, "Muestra y edita la envolvente de volumen de los clips (nodos)")] {
            if theme::button(&mut hui, label, cx.ctx.clip_env_view.values().any(|k| *k == kind)).on_hover_text(tip).clicked() {
                let on = cx.ctx.clip_env_view.values().any(|k| *k == kind);
                cx.ctx.clip_env_view.clear();
                if !on {
                    for c in project.tracks.iter().flat_map(|t| t.clips.iter()) {
                        cx.ctx.clip_env_view.insert(c.id, kind);
                    }
                }
            }
        }
        if theme::button(&mut hui, "+ Añadir Pista", false).clicked() {
            cx.invoke("core.mt.add_track", json!({}));
        }
        if theme::button(&mut hui, "+ Bus", false).on_hover_text("Añade un bus: una pista sin clips que suma lo que le rutees o envíes (submezclas y retornos de efectos). Se ruta desde el Mezclador").clicked() {
            cx.invoke("core.mt.add_bus", json!({}));
        }
        hui.label(egui::RichText::new(format!("Tempo: {:.0} BPM · {} compases", project.tempo, project.bars)).size(11.0).color(theme::GRAY300));

        // ---- Geometría ----
        let ruler_y = head.max.y;
        let body_top = ruler_y + 22.0;
        let sb_h = 16.0;
        let vb_w = 14.0;
        let left = Rect::from_min_max(pos2(full.min.x, body_top), pos2((full.min.x + HEADER_W).min(full.max.x), full.max.y - sb_h));
        let lanes = Rect::from_min_max(pos2(left.max.x, body_top), pos2(full.max.x - vb_w, full.max.y - sb_h));
        let ruler = Rect::from_min_max(pos2(lanes.min.x, ruler_y), pos2(lanes.max.x, body_top));
        let sbar = Rect::from_min_max(pos2(lanes.min.x, full.max.y - sb_h), pos2(lanes.max.x, full.max.y));
        let vbar_r = Rect::from_min_max(pos2(full.max.x - vb_w, body_top), pos2(full.max.x, full.max.y - sb_h));
        let tm = TimeMap::new(lanes, cx.view, session);
        // Altura de pistas (zoom vertical), que se conserva mientras la ventana está abierta.
        let vz_id = ui.id().with("mt-vzoom");
        let mut vz: f32 = ui.ctx().data(|d| d.get_temp(vz_id)).unwrap_or(1.0f32).clamp(timeline::VZOOM_MIN, timeline::VZOOM_MAX);
        let th = TRACK_H * vz;
        let vlh = VIDEO_H * vz;

        // Regla por compases
        let corner = Rect::from_min_max(pos2(full.min.x, ruler_y), pos2(left.max.x, body_top));
        p.rect_filled(corner, CornerRadius::ZERO, theme::CARBON);
        p.text(pos2(corner.min.x + 10.0, corner.center().y), Align2::LEFT_CENTER, format!("PISTAS ({})", project.tracks.len()), FontId::proportional(10.0), theme::GRAY300);
        p.text(pos2(corner.max.x - 10.0, corner.center().y), Align2::RIGHT_CENTER, "M · S · R", FontId::proportional(10.0), theme::GRAY300);
        p.rect_filled(ruler, CornerRadius::ZERO, theme::GRAPHITE900);
        let bar = project.bar_len();
        let bar_px = (bar / tm.visible) as f32 * ruler.width();
        let every = timeline::bar_step(bar_px, 74.0);
        // Solo los compases visibles; alejada del todo, una marca cada 2ⁿ compases.
        let tick = timeline::bar_step(bar_px, 6.0);
        let first = (tm.start / bar).max(0.0) as u32 / tick * tick;
        let last = (((tm.start + tm.visible) / bar).ceil() as u32).min(project.bars);
        for b in (first..=last).step_by(tick as usize) {
            let bx = tm.x(b as f64 * bar);
            if bx < ruler.min.x - 1.0 || bx > ruler.max.x {
                continue;
            }
            p.line_segment([pos2(bx, ruler.max.y - 7.0), pos2(bx, ruler.max.y)], Stroke::new(1.0, theme::cream_a(0.2)));
            if b < project.bars && (bar / 4.0 / tm.visible) as f32 * ruler.width() >= 12.0 {
                for k in 1..4 {
                    let x = tm.x(b as f64 * bar + k as f64 * bar / 4.0);
                    if x >= ruler.min.x && x <= ruler.max.x {
                        p.line_segment([pos2(x, ruler.max.y - 4.0), pos2(x, ruler.max.y)], Stroke::new(1.0, theme::cream_a(0.12)));
                    }
                }
            }
            if b % every == 0 && b < project.bars {
                p.text(pos2(bx + 4.0, ruler.max.y - 9.0), Align2::LEFT_BOTTOM, format!("Compás {}", b + 1), FontId::proportional(10.0), theme::GRAY300);
            }
        }
        p.line_segment([pos2(full.min.x, body_top - 0.5), pos2(full.max.x, body_top - 0.5)], Stroke::new(1.0, theme::cream_a(0.15)));
        let rresp = ui.interact(ruler, ui.id().with("mt-ruler"), Sense::click_and_drag());
        if rresp.clicked() || rresp.dragged() {
            if let Some(pp) = rresp.interact_pointer_pos() {
                cx.ctx.playhead = tm.t(pp.x).clamp(0.0, session);
            }
        }

        // ---- Desplazamiento vertical ----
        let yid = ui.id().with("mt-yscroll");
        let vh = project.lane_count() as f32 * vlh;
        // Franja del oyente: solo si su recorrido tiene keyframes (Odeón).
        let lh = if project.spatial.listener.automated() { LISTENER_LANE_H } else { 0.0 };
        let content_h = vh + lh + project.tracks.len() as f32 * th;
        let max_y = (content_h - left.height()).max(0.0);
        let mut yscroll: f32 = ui.ctx().data(|d| d.get_temp(yid)).unwrap_or(0.0f32).clamp(0.0, max_y);

        p.rect_filled(lanes, CornerRadius::ZERO, theme::GRAPHITE900);
        timeline::tempo_grid(&ui.painter_at(lanes), lanes, &tm, project.tempo, project.bars);
        let pl = ui.painter_at(lanes);
        let ph = ui.painter_at(left);
        p.rect_filled(left, CornerRadius::ZERO, theme::CARBON);
        p.line_segment([pos2(left.max.x - 0.5, ruler_y), pos2(left.max.x - 0.5, full.max.y)], Stroke::new(1.0, theme::cream_a(0.15)));

        // Selección real (con los grupos): se resalta y se mueve toda junta.
        let sel_set = project.expand_groups(&cx.ctx.selected_ids());
        let drag_id = ui.id().with("mt-clip-drag");
        let mut drag: Option<ClipDrag> = ui.ctx().data(|d| d.get_temp(drag_id));
        let pointer = ui.input(|i| i.pointer.interact_pos());
        let any_solo = project.any_solo();
        let mut row_rects: Vec<(u32, Rect)> = vec![];
        let vdrag_id = ui.id().with("mt-video-drag");
        let mut vdrag: Option<VideoDrag> = ui.ctx().data(|d| d.get_temp(vdrag_id));

        // ---- Pistas de video (arriba de las de audio; V1 abajo, la más alta manda) ----
        let nlanes = project.lane_count();
        if vh > 0.0 {
            let vy = body_top - yscroll;
            let vlr = Rect::from_min_max(pos2(lanes.min.x, vy), pos2(lanes.max.x, vy + vh));
            let lane_rect = |l: u32| {
                let y = vy + (nlanes - 1 - l) as f32 * vlh;
                Rect::from_min_max(pos2(lanes.min.x, y), pos2(lanes.max.x, y + vlh))
            };
            for l in 0..nlanes {
                let lr = lane_rect(l);
                let hr = Rect::from_min_max(pos2(left.min.x, lr.min.y), pos2(left.max.x - 1.0, lr.max.y));
                ph.rect_filled(hr, CornerRadius::ZERO, theme::CARBON);
                ph.line_segment([pos2(hr.min.x, hr.max.y - 0.5), pos2(hr.max.x, hr.max.y - 0.5)], Stroke::new(1.0, theme::cream_a(0.1)));
                ph.circle_filled(pos2(hr.min.x + 14.0, hr.min.y + 16.0), 5.0, theme::SKY);
                let n = project.video_clips.iter().filter(|c| c.lane == l).count();
                ph.text(pos2(hr.min.x + 26.0, hr.min.y + 16.0), Align2::LEFT_CENTER, format!("Video V{} ({n})", l + 1), FontId::proportional(12.0), theme::CREAM);
                if l == nlanes - 1 {
                    ph.text(pos2(hr.min.x + 12.0, hr.max.y - 14.0), Align2::LEFT_CENTER, "Mover un clip mueve su audio", FontId::proportional(9.5), theme::GRAY300);
                }
                pl.rect_filled(lr, CornerRadius::ZERO, theme::with_a(theme::GRAPHITE900, 0.4));
                pl.line_segment([pos2(lr.min.x, lr.max.y - 0.5), pos2(lr.max.x, lr.max.y - 0.5)], Stroke::new(1.0, theme::cream_a(0.1)));
            }
            for c in &project.video_clips {
                let (x0, x1) = (tm.x(c.start), tm.x(c.end()));
                if x1 < lanes.min.x || x0 > lanes.max.x {
                    continue;
                }
                let lr = lane_rect(c.lane.min(nlanes - 1));
                let r = Rect::from_min_max(pos2(x0, lr.min.y + 4.0), pos2(x1.max(x0 + 4.0), lr.max.y - 4.0));
                draw_video_clip(&pl, ui, r, c, sel_set.contains(&c.id));
            }
            let lane_at = |y: f32| (nlanes as i32 - 1 - ((y - vy) / vlh).floor() as i32).clamp(0, nlanes as i32 - 1) as u32;
            let vresp = ui.interact(vlr.intersect(lanes), ui.id().with("video-lane"), Sense::click_and_drag());
            // Clip bajo el puntero y, si está a menos de 7 px de un borde, cuál.
            let vhit = |pp: Pos2| {
                let l = lane_at(pp.y);
                project.video_clips.iter().rev().find(|c| c.lane == l && pp.x >= tm.x(c.start) - 3.0 && pp.x <= tm.x(c.end()) + 3.0).cloned().map(|c| {
                    let edge = if (pp.x - tm.x(c.start)).abs() < 7.0 { Some("start") } else if (pp.x - tm.x(c.end())).abs() < 7.0 { Some("end") } else { None };
                    (c, edge)
                })
            };
            let razor = cx.ctx.tool == Tool::Razor;
            if vresp.hovered() {
                if let Some(pp) = pointer {
                    match vhit(pp) {
                        Some((_, Some(_))) if !razor => ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal),
                        Some(_) => ui.ctx().set_cursor_icon(if razor { egui::CursorIcon::Crosshair } else { egui::CursorIcon::Grab }),
                        None => {}
                    }
                }
                if ui.input(|i| i.key_pressed(egui::Key::Delete)) && cx.ctx.selected_video_clip.is_some() {
                    cx.invoke("core.video.remove_clip", json!({}));
                }
            }
            if vresp.drag_started() && !razor {
                if let Some(o) = ui.input(|i| i.pointer.press_origin()) {
                    if let Some((c, edge)) = vhit(o) {
                        if !sel_set.contains(&c.id) || edge.is_some() {
                            cx.ctx.multi.clear();
                            cx.ctx.selected_clip = None;
                            cx.ctx.selected_video_clip = Some(c.id);
                        }
                        vdrag = Some(VideoDrag { clip: c.id, grab: tm.t(o.x) - c.start, key: format!("vmove-{}-{:.3}", c.id, ui.input(|i| i.time)), edge });
                    }
                }
            }
            if vresp.clicked() {
                if let Some(pp) = vresp.interact_pointer_pos() {
                    match vhit(pp) {
                        Some((c, _)) if razor => {
                            cx.ctx.selected_video_clip = Some(c.id);
                            cx.invoke("core.video.split", json!({"clip": c.id, "time": tm.t(pp.x)}));
                        }
                        Some((c, _)) if ui.input(|i| i.modifiers.command) => toggle_multi(cx, project, c.id),
                        Some((c, _)) => {
                            cx.ctx.multi.clear();
                            cx.ctx.selected_video_clip = Some(c.id);
                        }
                        None => {
                            cx.ctx.multi.clear();
                            cx.ctx.selected_video_clip = None;
                            cx.ctx.playhead = tm.t(pp.x).clamp(0.0, session);
                        }
                    }
                }
            }
            if vresp.drag_stopped() {
                vdrag = None;
            }
            if let (Some(d), Some(pp)) = (&vdrag, pointer) {
                if ui.input(|i| i.pointer.primary_down()) {
                    match d.edge {
                        Some(e) => cx.invoke_coalesced("core.video.trim", json!({"clip": d.clip, "edge": e, "time": tm.t(pp.x)}), d.key.clone()),
                        None if sel_set.len() > 1 && sel_set.contains(&d.clip) => cx.invoke_coalesced("core.edit.move_selection", json!({"clip": d.clip, "start": tm.t(pp.x) - d.grab}), d.key.clone()),
                        None => cx.invoke_coalesced("core.video.move_clip", json!({"clip": d.clip, "start": tm.t(pp.x) - d.grab, "lane": lane_at(pp.y)}), d.key.clone()),
                    }
                } else {
                    vdrag = None;
                }
            }
        }
        ui.ctx().data_mut(|dd| match &vdrag {
            Some(d) => dd.insert_temp(vdrag_id, d.clone()),
            None => dd.remove::<VideoDrag>(vdrag_id),
        });

        // ---- Franja del oyente (keyframes de su posición y orientación) ----
        if lh > 0.0 {
            let ly = body_top + vh - yscroll;
            let lr = Rect::from_min_max(pos2(lanes.min.x, ly), pos2(lanes.max.x, ly + lh));
            let hr = Rect::from_min_max(pos2(left.min.x, ly), pos2(left.max.x - 1.0, ly + lh));
            ph.rect_filled(hr, CornerRadius::ZERO, theme::CARBON);
            ph.line_segment([pos2(hr.min.x, hr.max.y - 0.5), pos2(hr.max.x, hr.max.y - 0.5)], Stroke::new(1.0, theme::cream_a(0.1)));
            ph.circle_filled(pos2(hr.min.x + 14.0, hr.center().y), 4.0, theme::SKY);
            ph.text(pos2(hr.min.x + 26.0, hr.center().y), Align2::LEFT_CENTER, "Oyente · keyframes", FontId::proportional(11.0), theme::CREAM);
            pl.rect_filled(lr, CornerRadius::ZERO, theme::with_a(theme::GRAPHITE900, 0.4));
            pl.line_segment([pos2(lr.min.x, lr.max.y - 0.5), pos2(lr.max.x, lr.max.y - 0.5)], Stroke::new(1.0, theme::cream_a(0.1)));
            if lr.max.y > lanes.min.y && lr.min.y < lanes.max.y {
                let keys = project.spatial.listener.key_times();
                key_strip(ui, cx, &pl, lanes, lr.center().y, &keys, json!({"listener": true}), theme::SKY, &tm, session);
            }
        }

        for (ti, t) in project.tracks.iter().enumerate() {
            let y = body_top + vh + lh + ti as f32 * th - yscroll;
            let hr = Rect::from_min_size(pos2(left.min.x, y), vec2(left.width() - 1.0, th));
            let lr = Rect::from_min_max(pos2(lanes.min.x, y), pos2(lanes.max.x, y + th));
            row_rects.push((t.id, lr));
            if hr.max.y < left.min.y || hr.min.y > left.max.y {
                continue;
            }
            let selected_track = cx.ctx.selected_track == Some(t.id);
            let audible = !t.mute && (!any_solo || t.solo);
            // Cabecera de pista
            ph.rect_filled(hr, CornerRadius::ZERO, if selected_track { theme::with_a(theme::SURFACE, 0.9) } else { theme::CARBON });
            ph.line_segment([pos2(hr.min.x, hr.max.y - 0.5), pos2(hr.max.x, hr.max.y - 0.5)], Stroke::new(1.0, theme::cream_a(0.1)));
            if selected_track {
                ph.rect_filled(Rect::from_min_size(hr.min, vec2(3.0, th)), CornerRadius::ZERO, theme::ORANGE);
            }
            let hresp = ui.interact(hr, ui.id().with(("trk-head", t.id)), Sense::click());
            if hresp.clicked() {
                // La cabecera selecciona la pista sola: el Bastidor pasa a su cadena (Issue #110).
                cx.ctx.selected_track = Some(t.id);
                cx.ctx.selected_clip = None;
            }
            // Círculo de color: clic abre la paleta para elegir otro color de pista.
            let dot = Rect::from_center_size(pos2(hr.min.x + 14.0, hr.min.y + 16.0), vec2(16.0, 16.0));
            let dresp = ui.interact(dot, ui.id().with(("trk-color", t.id)), Sense::click()).on_hover_text("Cambiar el color de la pista");
            ph.circle_filled(dot.center(), if dresp.hovered() { 6.5 } else { 5.0 }, t.color32());
            if dresp.hovered() {
                ph.circle_stroke(dot.center(), 8.0, Stroke::new(1.0, theme::cream_a(0.4)));
            }
            let pop_id = egui::Id::new("trk-color-pop");
            if dresp.clicked() {
                let open: Option<u32> = ui.ctx().data(|d| d.get_temp(pop_id));
                ui.ctx().data_mut(|d| if open == Some(t.id) { d.remove::<u32>(pop_id) } else { d.insert_temp(pop_id, t.id) });
            }
            if ui.ctx().data(|d| d.get_temp::<u32>(pop_id)) == Some(t.id) {
                let mut chosen: Option<[u8; 3]> = None;
                let area = egui::Area::new(egui::Id::new(("trk-color-area", t.id))).order(egui::Order::Foreground).fixed_pos(pos2(dot.min.x - 4.0, dot.max.y + 4.0)).show(ui.ctx(), |ui| {
                    egui::Frame::new().fill(theme::GRAPHITE900).stroke(Stroke::new(1.0, theme::cream_a(0.18))).corner_radius(CornerRadius::same(8)).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                        ui.label(egui::RichText::new("COLOR DE LA PISTA").size(9.5).color(theme::GRAY300));
                        ui.add_space(4.0);
                        let (sz, gap) = (20.0, 5.0);
                        let (rect, _) = ui.allocate_exact_size(vec2(8.0 * sz + 7.0 * gap, 4.0 * sz + 3.0 * gap), Sense::hover());
                        for (k, c) in crate::core::project::TRACK_COLORS.iter().enumerate() {
                            let (col, row) = ((k % 8) as f32, (k / 8) as f32);
                            let r = Rect::from_min_size(rect.min + vec2(col * (sz + gap), row * (sz + gap)), vec2(sz, sz));
                            let resp = ui.interact(r, ui.id().with(("swatch", k)), Sense::click());
                            let cc = egui::Color32::from_rgb(c[0], c[1], c[2]);
                            ui.painter().rect_filled(r, CornerRadius::same(5), cc);
                            if *c == t.color {
                                ui.painter().rect_stroke(r.expand(2.0), CornerRadius::same(6), Stroke::new(2.0, theme::CREAM), egui::StrokeKind::Outside);
                            } else if resp.hovered() {
                                ui.painter().rect_stroke(r.expand(1.5), CornerRadius::same(6), Stroke::new(1.5, theme::cream_a(0.7)), egui::StrokeKind::Outside);
                            }
                            if resp.clicked() {
                                chosen = Some(*c);
                            }
                        }
                    });
                });
                if let Some(c) = chosen {
                    cx.invoke("core.mt.set_track", json!({"track": t.id, "field": "color", "value": c}));
                    ui.ctx().data_mut(|d| d.remove::<u32>(pop_id));
                } else if ui.input(|i| i.pointer.any_pressed()) && !dresp.hovered() && ui.input(|i| i.pointer.interact_pos()).map(|p| !area.response.rect.contains(p)).unwrap_or(true) || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    ui.ctx().data_mut(|d| d.remove::<u32>(pop_id));
                }
            }
            let pt = ph.with_clip_rect(Rect::from_min_max(hr.min, pos2(hr.max.x - 80.0, hr.max.y)).intersect(left));
            let title = if t.route.bus { format!("BUS · {}", t.name) } else { format!("P{} · {}", ti + 1, t.name) };
            pt.text(pos2(hr.min.x + 26.0, hr.min.y + 16.0), Align2::LEFT_CENTER, title, FontId::proportional(12.0), theme::CREAM);
            let bx = hr.max.x - 8.0 - 3.0 * 22.0;
            let flags = [("M", "mute", t.mute, theme::ORANGE, theme::CARBON, "Silenciar pista"), ("S", "solo", t.solo, theme::BRONZE, theme::CARBON, "Solo"), ("R", "arm", t.arm, theme::RED, egui::Color32::WHITE, "Armar grabación")];
            for (k, (lab, field, on, bg, fg, tip)) in flags.iter().enumerate() {
                // Un bus solo tiene mute: ni solo ni grabación.
                if t.route.bus && *field != "mute" {
                    continue;
                }
                let r = Rect::from_min_size(pos2(bx + k as f32 * 22.0, hr.min.y + 6.0), vec2(20.0, 20.0));
                if flag_button(&ph, ui, r, ui.id().with(("flag", t.id, *field)), lab, *on, *bg, *fg, tip) {
                    cx.invoke("core.mt.set_track", json!({"track": t.id, "field": field}));
                }
                if *field == "arm" {
                    // Clic derecho: canal del dispositivo de entrada que graba esta pista.
                    let tid = t.id;
                    let cur = t.input;
                    let nch = cx.ctx.input_channels.max(2);
                    ui.interact(r, ui.id().with(("flag-in", t.id)), Sense::click()).context_menu(|ui| {
                        ui.label(egui::RichText::new("Entrada de esta pista").size(10.5));
                        let mut pick: Option<u8> = None;
                        if ui.selectable_label(cur == 0, "Automático (canales 1 + 2)").clicked() {
                            pick = Some(0);
                        }
                        for c in 1..=nch.min(32) as u8 {
                            if ui.selectable_label(cur == c, format!("Canal {c} (mono)")).clicked() {
                                pick = Some(c);
                            }
                        }
                        if let Some(c) = pick {
                            cx.invoke("core.mt.set_track", json!({"track": tid, "field": "input", "value": c}));
                            ui.close_menu();
                        }
                    });
                }
            }
            ph.text(pos2(hr.min.x + 12.0, hr.max.y - 22.0), Align2::LEFT_CENTER, fmt_db(fader_db(t.vol_at(cx.ctx.playhead))), FontId::proportional(10.0), theme::GRAY300);
            let sr = Rect::from_min_max(pos2(hr.min.x + 62.0, hr.max.y - 30.0), pos2(hr.max.x - 12.0, hr.max.y - 14.0));
            let (sresp, val) = hslider(ui, &ph, sr, ui.id().with(("trk-vol", t.id)), t.vol_at(cx.ctx.playhead));
            if let Some(v) = val {
                let key = gesture_key(ui, &sresp, &format!("vol-{}", t.id));
                cx.invoke_coalesced("core.mt.set_track", json!({"track": t.id, "field": "vol", "value": v}), key);
            }

            // Carril
            pl.rect_filled(lr, CornerRadius::ZERO, theme::with_a(theme::GRAPHITE900, if selected_track { 0.2 } else { 0.4 }));
            pl.line_segment([pos2(lr.min.x, lr.max.y - 0.5), pos2(lr.max.x, lr.max.y - 0.5)], Stroke::new(1.0, theme::cream_a(0.1)));
            for c in &t.clips {
                let x0 = tm.x(c.start);
                let x1 = tm.x(c.end());
                if x1 < lanes.min.x || x0 > lanes.max.x {
                    continue;
                }
                let r = Rect::from_min_max(pos2(x0, lr.min.y + 6.0), pos2(x1.max(x0 + 4.0), lr.max.y - 6.0));
                let sel = sel_set.contains(&c.id);
                draw_clip(&pl, cx, r, c, t, sel, audible);
            }
            // Interacción del carril
            let lresp = ui.interact(lr.intersect(lanes), ui.id().with(("lane", t.id)), Sense::click_and_drag());
            let hit = |pp: Pos2| t.clips.iter().rev().find(|c| pp.x >= tm.x(c.start) && pp.x <= tm.x(c.end()) && pp.y >= lr.min.y + 6.0 && pp.y <= lr.max.y - 6.0).cloned();
            if lresp.hovered() {
                if let Some(pp) = pointer {
                    if hit(pp).is_some() {
                        ui.ctx().set_cursor_icon(if cx.ctx.tool == Tool::Razor { egui::CursorIcon::Crosshair } else { egui::CursorIcon::Grab });
                    }
                }
            }
            if lresp.drag_started() && cx.ctx.tool != Tool::Razor {
                if let Some(o) = ui.input(|i| i.pointer.press_origin()) {
                    if let Some(c) = hit(o) {
                        if !sel_set.contains(&c.id) {
                            cx.ctx.multi.clear();
                            cx.ctx.selected_video_clip = None;
                            cx.ctx.selected_clip = Some((t.id, c.id));
                        }
                        cx.ctx.selected_track = Some(t.id);
                        drag = Some(ClipDrag { clip: c.id, grab: tm.t(o.x) - c.start, key: format!("move-{}-{:.3}", c.id, ui.input(|i| i.time)) });
                    }
                }
            }
            if lresp.clicked() {
                if let Some(pp) = lresp.interact_pointer_pos() {
                    match hit(pp) {
                        Some(c) if cx.ctx.tool == Tool::Razor => {
                            cx.invoke("core.mt.split", json!({"track": t.id, "clip": c.id, "time": tm.t(pp.x)}));
                        }
                        Some(c) if ui.input(|i| i.modifiers.command) => toggle_multi(cx, project, c.id),
                        Some(c) => {
                            cx.ctx.multi.clear();
                            cx.ctx.selected_clip = Some((t.id, c.id));
                            cx.ctx.selected_track = Some(t.id);
                        }
                        None => {
                            cx.ctx.multi.clear();
                            cx.ctx.selected_track = Some(t.id);
                            cx.ctx.selected_clip = None;
                            cx.ctx.playhead = tm.t(pp.x).clamp(0.0, session);
                        }
                    }
                }
            }
            if lresp.drag_stopped() {
                drag = None;
            }
            // Clips grabados en bucle: clic pasa a la toma siguiente, clic derecho las lista.
            for c in t.clips.iter().filter(|c| c.takes.is_some()) {
                let Some((cur, n)) = project.file(c.file).and_then(|f| c.take_index(f.duration())) else { continue };
                let x1 = tm.x(c.end()).min(lanes.max.x);
                if x1 - tm.x(c.start).max(lanes.min.x) < 70.0 {
                    continue;
                }
                let r = Rect::from_min_max(pos2(x1 - 62.0, lr.max.y - 24.0), pos2(x1 - 4.0, lr.max.y - 9.0));
                let b = ui.interact(r, ui.id().with(("take", c.id)), Sense::click()).on_hover_text("Clic: toma siguiente · clic derecho: elegir");
                pl.rect_filled(r, CornerRadius::same(4), theme::with_a(theme::GRAPHITE900, if b.hovered() { 0.95 } else { 0.8 }));
                pl.text(r.center(), Align2::CENTER_CENTER, format!("Toma {}/{n}", cur + 1), FontId::proportional(9.5), theme::CREAM);
                if b.clicked() {
                    cx.invoke("core.mt.set_clip_take", json!({"track": t.id, "clip": c.id}));
                }
                b.context_menu(|ui| {
                    for k in 0..n.min(64) {
                        if ui.selectable_label(k == cur, format!("Toma {}", k + 1)).clicked() {
                            cx.invoke("core.mt.set_clip_take", json!({"track": t.id, "clip": c.id, "take": k + 1}));
                            ui.close_menu();
                        }
                    }
                });
            }
            // Toma en curso: el clip crece y su onda se dibuja en vivo sobre la pista armada.
            if let Some((secs, ..)) = cx.ctx.rec_info {
                if let Some(wave) = cx.ctx.rec_waves.iter().find(|w| w.0 == t.id).map(|w| w.1.clone()) {
                    // `origin` = tiempo de sesión en el que cae la primera muestra de la vuelta que se ve.
                    let (mut from, mut to, mut origin, mut label) = (cx.ctx.rec_start, cx.ctx.rec_start + secs, cx.ctx.rec_start, "● Grabando".to_string());
                    if let Some((ls, le)) = cx.ctx.rec_loop.filter(|(a, b)| to >= *b && b > a) {
                        let lap = ((to - ls) / (le - ls)).floor();
                        (from, to, origin, label) = (ls, to - lap * (le - ls), cx.ctx.rec_start - lap * (le - ls), format!("● Toma {}", lap as u32 + 1));
                    }
                    let (x0, x1) = (tm.x(from), tm.x(to));
                    let r = Rect::from_min_max(pos2(x0, lr.min.y + 6.0), pos2(x1.max(x0 + 4.0), lr.max.y - 6.0));
                    let pr = pl.with_clip_rect(r.intersect(lanes));
                    pr.rect_filled(r, CornerRadius::same(6), theme::with_a(theme::RED, 0.18));
                    pr.rect_filled(Rect::from_min_max(r.min, pos2(r.max.x, (r.min.y + 15.0).min(r.max.y))), CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 }, theme::RED);
                    pr.text(pos2(r.min.x + 7.0, r.min.y + 7.5), Align2::LEFT_CENTER, label, FontId::proportional(10.0), egui::Color32::WHITE);
                    let body = Rect::from_min_max(pos2(r.min.x + 3.0, r.min.y + 18.0), pos2(r.max.x - 3.0, r.max.y - 3.0));
                    let (cy, amp) = (body.center().y, body.height() * 0.5);
                    let block = crate::core::record::WAVE_BLOCK as f64 / cx.ctx.rec_rate.max(1) as f64;
                    if let Ok(w) = wave.lock() {
                        let mut x = body.min.x.max(lanes.min.x);
                        let xe = body.max.x.min(lanes.max.x);
                        while x < xe {
                            let (a, b) = (((tm.t(x) - origin) / block).floor().max(0.0) as usize, ((tm.t(x + 2.0) - origin) / block).ceil().max(1.0) as usize);
                            let (mut mn, mut mx) = (0.0f32, 0.0f32);
                            for v in w.iter().take(b.min(w.len())).skip(a) {
                                mn = mn.min(v.0);
                                mx = mx.max(v.1);
                            }
                            pr.line_segment([pos2(x, cy - mx.min(1.0) * amp), pos2(x, cy - mn.max(-1.0) * amp + 0.5)], Stroke::new(1.2, theme::with_a(theme::RED, 0.9)));
                            x += 2.0;
                        }
                    }
                    pr.rect_stroke(r, CornerRadius::same(6), Stroke::new(1.0, theme::RED), StrokeKind::Inside);
                }
            }
            // Envolventes: de la pista (V / P) o de los clips (botones de la cabecera).
            let area_y = Rect::from_min_max(pos2(lr.min.x, lr.min.y + 6.0), pos2(lr.max.x, lr.max.y - 6.0));
            if let Some(kind) = cx.ctx.track_env_view.get(&t.id).copied() {
                let (env, rest) = if kind == crate::core::context::EnvKind::Vol { (&t.vol_env, t.vol) } else { (&t.pan_env, t.pan) };
                env_layer(ui, cx, &pl, area_y.intersect(lanes), env, "track", t.id, kind, session, &|tt| tm.x(tt), &|x| tm.t(x), rest);
            } else if !cx.ctx.clip_env_view.is_empty() {
                for c in &t.clips {
                    let Some(kind) = cx.ctx.clip_env_view.get(&c.id).copied() else { continue };
                    let (x0, x1) = (tm.x(c.start), tm.x(c.end()));
                    if x1 < lanes.min.x || x0 > lanes.max.x {
                        continue;
                    }
                    let body = Rect::from_min_max(pos2(x0, lr.min.y + 22.0), pos2(x1.max(x0 + 4.0), lr.max.y - 8.0));
                    let (env, rest) = if kind == crate::core::context::EnvKind::Vol { (&c.vol_env, 1.0) } else { (&c.pan_env, 0.0) };
                    let start = c.start;
                    env_layer(ui, cx, &pl, body.intersect(lanes), env, "clip", c.id, kind, c.len, &|tt| tm.x(start + tt), &|x| tm.t(x) - start, rest);
                }
            }
            // Keyframes de Odeón de esta pista, sobre el borde inferior del carril.
            if let Some(src) = t.spatial.as_ref().filter(|s| s.automated()) {
                let keys = src.key_times();
                let lanes_y = lanes.intersect(Rect::from_min_max(pos2(lanes.min.x, lr.min.y), pos2(lanes.max.x, lr.max.y)));
                key_strip(ui, cx, &pl, lanes_y, lr.max.y - 11.0, &keys, json!({"track": t.id}), t.color32(), &tm, session);
            }
        }

        // Arrastre de clip en curso (puede cambiar de pista)
        if let (Some(d), Some(pp)) = (&drag, pointer) {
            if ui.input(|i| i.pointer.primary_down()) {
                let track_now = project.tracks.iter().find(|t| t.clips.iter().any(|c| c.id == d.clip)).map(|t| t.id);
                if sel_set.len() > 1 && sel_set.contains(&d.clip) {
                    cx.invoke_coalesced("core.edit.move_selection", json!({"clip": d.clip, "start": tm.t(pp.x) - d.grab}), d.key.clone());
                } else if let Some(tid) = track_now {
                    let to = row_rects.iter().find(|(_, r)| pp.y >= r.min.y && pp.y < r.max.y).map(|(id, _)| *id).unwrap_or(tid);
                    let start = tm.t(pp.x) - d.grab;
                    cx.invoke_coalesced("core.mt.move_clip", json!({"track": tid, "clip": d.clip, "start": start, "to_track": to}), d.key.clone());
                }
            } else {
                drag = None;
            }
        }
        ui.ctx().data_mut(|dd| match &drag {
            Some(d) => dd.insert_temp(drag_id, d.clone()),
            None => dd.remove::<ClipDrag>(drag_id),
        });

        // Arrastrar audio desde el explorador: sobre una pista la usa; debajo de las pistas crea una nueva.
        {
            let dctx = ui.ctx().clone();
            let media = egui::DragAndDrop::payload::<crate::api::MediaDrag>(&dctx).map(|m| (m.file, m.name.clone()));
            let media_release = media.is_some() && dctx.input(|i| i.pointer.any_released());
            let hovering = dctx.input(|i| !i.raw.hovered_files.is_empty()) || media.is_some();
            let has_drop = dctx.input(|i| !i.raw.dropped_files.is_empty()) || media_release;
            if hovering || has_drop {
                if hovering {
                    dctx.request_repaint_after(std::time::Duration::from_millis(30));
                }
                let cursor = if media.is_some() { dctx.input(|i| i.pointer.latest_pos()) } else { crate::platform::cursor_in_window(&dctx) };
                if let Some(pos) = cursor {
                    if lanes.contains(pos) {
                        let target = row_rects.iter().find(|(_, r)| pos.y >= r.min.y && pos.y < r.max.y).map(|(id, _)| *id);
                        let time = tm.t(pos.x).max(0.0);
                        let shown = if cx.ctx.snap { crate::core::modules::multitrack::snap_pos(cx.project, cx.ctx.snap_frames, time) } else { time };
                        let pl = ui.painter_at(lanes);
                        let zone = match target {
                            Some(id) => row_rects.iter().find(|(t, _)| *t == id).map(|(_, r)| r.intersect(lanes)).unwrap_or(lanes),
                            None => {
                                let y0 = row_rects.last().map(|(_, r)| r.max.y).unwrap_or(lanes.min.y).max(lanes.min.y);
                                Rect::from_min_size(pos2(lanes.min.x, y0), vec2(lanes.width(), th)).intersect(lanes)
                            }
                        };
                        pl.rect_filled(zone, CornerRadius::ZERO, theme::orange_a(if target.is_some() { 0.14 } else { 0.08 }));
                        pl.rect_stroke(zone, CornerRadius::ZERO, Stroke::new(1.5, theme::ORANGE), StrokeKind::Inside);
                        if target.is_none() && zone.height() > 14.0 {
                            pl.text(zone.center(), Align2::CENTER_CENTER, "Nueva pista", FontId::proportional(12.0), theme::ORANGE);
                        }
                        let x = tm.x(shown);
                        pl.line_segment([pos2(x, zone.min.y), pos2(x, zone.max.y)], Stroke::new(2.0, theme::CREAM));
                        if media_release {
                            if let Some((file, _)) = &media {
                                cx.requests.push(Request::DropMedia { file: *file, track: target, time });
                            }
                            egui::DragAndDrop::clear_payload(&dctx);
                        } else if has_drop {
                            let files = dctx.input_mut(|i| std::mem::take(&mut i.raw.dropped_files));
                            let paths: Vec<std::path::PathBuf> = files.into_iter().filter_map(|f| f.path).collect();
                            if !paths.is_empty() {
                                let (vids, auds): (Vec<_>, Vec<_>) = paths.into_iter().partition(|p| crate::core::video::is_video(p));
                                for v in vids {
                                    cx.invoke("core.video.open", json!({"path": v.to_string_lossy(), "start": time}));
                                }
                                if !auds.is_empty() {
                                    cx.requests.push(Request::DropAudio { paths: auds, track: target, time });
                                }
                            }
                        }
                    }
                }
            }
        }

        // Cabezal
        let px = tm.x(cx.ctx.playhead);
        if px >= lanes.min.x && px <= lanes.max.x {
            p.line_segment([pos2(px, ruler.min.y), pos2(px, lanes.max.y)], Stroke::new(2.0, theme::ORANGE));
            p.add(Shape::convex_polygon(vec![pos2(px, ruler.min.y + 2.0), pos2(px + 6.0, ruler.min.y + 8.0), pos2(px, ruler.min.y + 14.0), pos2(px - 6.0, ruler.min.y + 8.0)], theme::ORANGE, Stroke::NONE));
        }

        // Navegación simple: rueda = vertical, Mayús+rueda = horizontal, Ctrl+rueda = zoom de tiempo,
        // botón central arrastrando = desplazar. Cada barra hace lo mismo sobre su eje.
        let area_resp = ui.interact(Rect::from_min_max(left.min, lanes.max), ui.id().with("mt-wheel"), Sense::hover());
        let anchor_play = if cx.ctx.playhead >= tm.start && cx.ctx.playhead <= tm.start + tm.visible { cx.ctx.playhead } else { tm.start + tm.visible / 2.0 };
        if area_resp.hovered() {
            let (sd, shift, zd) = ui.input(|i| (i.smooth_scroll_delta, i.modifiers.shift, i.zoom_delta()));
            let mouse_t = ui.input(|i| i.pointer.hover_pos()).filter(|pp| lanes.contains(*pp)).map(|pp| tm.t(pp.x)).unwrap_or(anchor_play);
            if zd != 1.0 {
                timeline::zoom_at(cx.view, zd, mouse_t, &tm, session);
            } else if shift || sd.x != 0.0 {
                let d = if sd.x != 0.0 { sd.x } else { sd.y };
                cx.view.scroll -= (d / lanes.width().max(1.0)) as f64 * tm.visible;
            } else if sd.y != 0.0 {
                yscroll = (yscroll - sd.y).clamp(0.0, max_y);
            }
            if ui.input(|i| i.pointer.middle_down()) {
                let d = ui.input(|i| i.pointer.delta());
                cx.view.scroll -= (d.x / lanes.width().max(1.0)) as f64 * tm.visible;
                yscroll = (yscroll - d.y).clamp(0.0, max_y);
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            }
        }
        if cx.ctx.playing && cx.view.zoom > 1.0 && (cx.ctx.playhead > tm.start + tm.visible || cx.ctx.playhead < tm.start) {
            cx.view.scroll = (cx.ctx.playhead - tm.visible * 0.1).max(0.0);
        }
        // Dos barras iguales, una por eje: zoom, flechas y ventana arrastrable.
        timeline::vbar(ui, vbar_r, &mut yscroll, content_h, left.height(), &mut vz, ui.id().with("mt-vbar"));
        ui.ctx().data_mut(|d| {
            d.insert_temp(yid, yscroll);
            d.insert_temp(vz_id, vz);
        });
        let corner2 = Rect::from_min_max(pos2(full.min.x, sbar.min.y), pos2(left.max.x, full.max.y));
        p.rect_filled(corner2, CornerRadius::ZERO, theme::CARBON);
        if theme::button(&mut ui.new_child(egui::UiBuilder::new().max_rect(corner2.shrink2(vec2(6.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center))), "Ver todo", false).on_hover_text("Ajusta el zoom para ver toda la sesión").clicked() {
            cx.view.zoom = 1.0;
            cx.view.scroll = 0.0;
            ui.ctx().data_mut(|d| d.insert_temp(vz_id, 1.0f32));
        }
        p.rect_filled(Rect::from_min_max(pos2(vbar_r.min.x, sbar.min.y), full.max), CornerRadius::ZERO, theme::CARBON);
        timeline::hbar(ui, sbar, cx.view, session, ui.id().with("mt-sbar"), &tm, anchor_play);
    }
}
