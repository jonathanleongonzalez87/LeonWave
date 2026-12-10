//! Odeón — escena acústica (Issue #125): vista superior en metros con el oyente y las fuentes (pistas),
//! lista de fuentes, propiedades de lo seleccionado y controles del entorno.
//!
//! La interfaz solo LEE el proyecto y pide operadores `core.odeon.*`: nunca procesa audio. El
//! sonido sale de `dsp::mixdown_fx`, que se vuelve a calcular al cambiar la escena (también
//! durante la reproducción). Simple y Avanzado muestran más o menos controles del mismo estado.

use eframe::egui::{self, pos2, vec2, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, UiBuilder, Vec2};
use serde_json::{json, Value};

use super::multitrack::gesture_key;
use crate::api::{Editor, EditorCx};
use crate::core::project::{Project, Track};
use crate::core::spatial::{relation, DistanceCurve, Scene, Source, ENV_PRESETS};
use crate::theme;

pub struct OdeonEditor;

const LIST_W: f32 = 168.0;
const PROPS_W: f32 = 236.0;
const TOP_H: f32 = 30.0;
const BOTTOM_H: f32 = 34.0;
/// Píxeles por metro con zoom 1.
const PX_PER_M: f32 = 36.0;

/// Transformación metros ↔ pantalla del visor (y hacia arriba = adelante).
#[derive(Clone, Copy)]
struct View {
    center: Pos2,
    scale: f32,
    origin: Vec2,
}

impl View {
    fn to_screen(self, x: f32, y: f32) -> Pos2 {
        pos2(self.center.x + (x - self.origin.x) * self.scale, self.center.y - (y - self.origin.y) * self.scale)
    }
    fn to_world(self, p: Pos2) -> (f32, f32) {
        ((p.x - self.center.x) / self.scale + self.origin.x, -(p.y - self.center.y) / self.scale + self.origin.y)
    }
}

fn sources(p: &Project) -> impl Iterator<Item = (&Track, &Source)> {
    p.tracks.iter().filter_map(|t| t.spatial.as_ref().map(|s| (t, s)))
}

/// Campo numérico que pide un operador al cambiar (un solo paso de deshacer por gesto).
#[allow(clippy::too_many_arguments)]
fn num(ui: &mut egui::Ui, cx: &mut EditorCx, label: &str, tip: &str, value: f32, range: std::ops::RangeInclusive<f32>, speed: f64, suffix: &str, decimals: usize, op: &str, args: Value) {
    ui.horizontal(|ui| {
        ui.add_sized(vec2(96.0, 18.0), egui::Label::new(egui::RichText::new(label).size(11.0).color(theme::BRONZE)).selectable(false)).on_hover_text(tip);
        let mut v = value;
        let r = ui.add(egui::DragValue::new(&mut v).range(range).speed(speed).suffix(suffix).fixed_decimals(decimals)).on_hover_text(tip);
        if r.changed() {
            let key = gesture_key(ui, &r, &format!("sp-{op}-{label}"));
            let mut a = args;
            a["value"] = json!(v);
            cx.invoke_coalesced(op, a, key);
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn src_num(ui: &mut egui::Ui, cx: &mut EditorCx, tid: u32, field: &str, label: &str, tip: &str, value: f32, range: std::ops::RangeInclusive<f32>, speed: f64, suffix: &str) {
    num(ui, cx, label, tip, value, range, speed, suffix, 2, "core.odeon.set_source", json!({"track": tid, "field": field}));
}

#[allow(clippy::too_many_arguments)]
fn scene_num(ui: &mut egui::Ui, cx: &mut EditorCx, field: &str, label: &str, tip: &str, value: f32, range: std::ops::RangeInclusive<f32>, speed: f64, suffix: &str) {
    num(ui, cx, label, tip, value, range, speed, suffix, 2, "core.odeon.set_scene", json!({"field": field}));
}

#[allow(clippy::too_many_arguments)]
fn env_num(ui: &mut egui::Ui, cx: &mut EditorCx, field: &str, label: &str, tip: &str, value: f32, range: std::ops::RangeInclusive<f32>, speed: f64, suffix: &str) {
    num(ui, cx, label, tip, value, range, speed, suffix, 2, "core.odeon.set_env", json!({"field": field}));
}

fn readout(ui: &mut egui::Ui, label: &str, value: String, tip: &str) {
    ui.horizontal(|ui| {
        ui.add_sized(vec2(96.0, 18.0), egui::Label::new(egui::RichText::new(label).size(11.0).color(theme::BRONZE)).selectable(false)).on_hover_text(tip);
        ui.label(egui::RichText::new(value).size(11.0).color(theme::CREAM)).on_hover_text(tip);
    });
}

impl Editor for OdeonEditor {
    fn ui(&self, ui: &mut egui::Ui, cx: &mut EditorCx) {
        let full = ui.available_rect_before_wrap();
        ui.painter().rect_filled(full, CornerRadius::ZERO, theme::DEEP);
        let top = Rect::from_min_max(full.min, pos2(full.max.x, full.min.y + TOP_H));
        let bottom = Rect::from_min_max(pos2(full.min.x, full.max.y - BOTTOM_H), full.max);
        let body = Rect::from_min_max(pos2(full.min.x, top.max.y), pos2(full.max.x, bottom.min.y));
        let list = Rect::from_min_max(body.min, pos2(body.min.x + LIST_W, body.max.y));
        let props = Rect::from_min_max(pos2(body.max.x - PROPS_W, body.min.y), body.max);
        let canvas = Rect::from_min_max(pos2(list.max.x, body.min.y), pos2(props.min.x, body.max.y));

        // Si la pista seleccionada dejó de existir o no es fuente, se muestra el oyente.
        let sel_src = cx.ctx.selected_track.filter(|id| cx.project.track(*id).is_some_and(|t| t.spatial.is_some()));

        let mut tui = ui.new_child(UiBuilder::new().max_rect(top.shrink2(vec2(8.0, 4.0))).layout(egui::Layout::left_to_right(egui::Align::Center)).id_salt("sp-top"));
        top_bar(&mut tui, cx);
        let mut lui = ui.new_child(UiBuilder::new().max_rect(list.shrink2(vec2(8.0, 6.0))).layout(egui::Layout::top_down(egui::Align::Min)).id_salt("sp-list"));
        source_list(&mut lui, cx, sel_src);
        scene_view(ui, cx, canvas, sel_src);
        let mut pui = ui.new_child(UiBuilder::new().max_rect(props.shrink2(vec2(8.0, 6.0))).layout(egui::Layout::top_down(egui::Align::Min)).id_salt("sp-props"));
        egui::ScrollArea::vertical().id_salt("sp-props-scroll").auto_shrink([false, false]).show(&mut pui, |ui| properties(ui, cx, sel_src));
        let mut bui = ui.new_child(UiBuilder::new().max_rect(bottom.shrink2(vec2(8.0, 4.0))).layout(egui::Layout::left_to_right(egui::Align::Center)).id_salt("sp-bottom"));
        bottom_bar(&mut bui, cx);

        let p = ui.painter();
        for (a, b) in [(top.left_bottom(), top.right_bottom()), (bottom.left_top(), bottom.right_top()), (list.right_top(), list.right_bottom()), (props.left_top(), props.left_bottom())] {
            p.line_segment([a, b], Stroke::new(1.0_f32, theme::cream_a(0.08)));
        }
        ui.allocate_rect(full, Sense::hover());
    }
}

fn top_bar(ui: &mut egui::Ui, cx: &mut EditorCx) {
    let sc = &cx.project.spatial;
    let mut on = sc.enabled;
    if ui.checkbox(&mut on, egui::RichText::new("Escena").size(11.5)).on_hover_text("Bypass de la escena: apagada, las pistas suenan con su paneo, sin espacialización").changed() {
        cx.invoke("core.odeon.set_scene", json!({"field": "enabled", "value": on}));
    }
    ui.separator();
    ui.label(egui::RichText::new("Entorno").size(11.0).color(theme::BRONZE));
    let current = sc.env.name.clone();
    egui::ComboBox::from_id_salt("sp-env").selected_text(egui::RichText::new(&current).size(11.0)).width(150.0).show_ui(ui, |ui| {
        for pr in ENV_PRESETS.iter() {
            if ui.selectable_label(current == pr.name, pr.name).clicked() {
                cx.invoke("core.odeon.load_env", json!({"preset": pr.name}));
            }
        }
    });
    ui.separator();
    for (adv, label, tip) in [(false, "Simple", "Entorno, posición, Dry/Wet y salida"), (true, "Avanzado", "Además: propiedades físicas del entorno, curva de distancia, aire, retardo y dispersión")] {
        if ui.add(egui::SelectableLabel::new(cx.ctx.spatial_advanced == adv, egui::RichText::new(label).size(11.0))).on_hover_text(tip).clicked() {
            cx.ctx.spatial_advanced = adv;
        }
    }
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if theme::button(ui, "Restablecer", false).on_hover_text("Vuelve la escena (entorno, oyente, distancia y mezcla) a la de fábrica; las fuentes no se mueven").clicked() {
            cx.invoke("core.odeon.reset", json!({}));
        }
    });
}

fn source_list(ui: &mut egui::Ui, cx: &mut EditorCx, sel_src: Option<u32>) {
    theme::section(ui, "Oyente");
    if ui.add(egui::SelectableLabel::new(cx.ctx.spatial_listener || sel_src.is_none(), egui::RichText::new("🎧 Oyente").size(11.5))).clicked() {
        cx.ctx.spatial_listener = true;
    }
    ui.add_space(6.0);
    theme::section(ui, "Fuentes");
    let project = cx.project;
    let mut any = false;
    for (t, _) in sources(project) {
        any = true;
        ui.horizontal(|ui| {
            let (dot, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
            ui.painter().circle_filled(dot.center(), 4.5, t.color32());
            let selected = sel_src == Some(t.id) && !cx.ctx.spatial_listener;
            let name: String = t.name.chars().take(16).collect();
            if ui.add(egui::SelectableLabel::new(selected, egui::RichText::new(name).size(11.5))).clicked() {
                cx.ctx.selected_track = Some(t.id);
                cx.ctx.selected_clip = None;
                cx.ctx.spatial_listener = false;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                for (field, label, on, tip) in [("solo", "S", t.solo, "Solo de la pista"), ("mute", "M", t.mute, "Silenciar la pista")] {
                    if ui.add(egui::SelectableLabel::new(on, egui::RichText::new(label).size(10.0))).on_hover_text(tip).clicked() {
                        cx.invoke("core.mt.set_track", json!({"track": t.id, "field": field, "value": !on}));
                    }
                }
            });
        });
    }
    if !any {
        ui.label(egui::RichText::new("Ninguna pista es fuente todavía.").size(10.5).color(theme::cream_a(0.5)));
    }
    ui.add_space(4.0);
    let others: Vec<(u32, String)> = project.tracks.iter().filter(|t| t.spatial.is_none()).map(|t| (t.id, t.name.clone())).collect();
    ui.add_enabled_ui(!others.is_empty(), |ui| {
        ui.menu_button(egui::RichText::new("+ Agregar pista").size(11.0), |ui| {
            for (id, name) in &others {
                if ui.button(name).clicked() {
                    cx.invoke("core.odeon.make_source", json!({"track": id, "value": true}));
                    cx.ctx.selected_track = Some(*id);
                    cx.ctx.selected_clip = None;
                    cx.ctx.spatial_listener = false;
                    ui.close_menu();
                }
            }
        })
        .response
        .on_hover_text("Convierte una pista en fuente: su posición en la escena reemplaza a su paneo");
    });
}

fn grid_step(scale: f32) -> f32 {
    // Líneas a ≥ 18 px: 0,5 · 1 · 2 · 5 · 10 · 20 · 50 m.
    [0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0].into_iter().find(|s| s * scale >= 18.0).unwrap_or(200.0)
}

fn scene_view(ui: &mut egui::Ui, cx: &mut EditorCx, rect: Rect, sel_src: Option<u32>) {
    let id = ui.id().with(("sp-view", cx.area_id));
    let bg = ui.interact(rect, id, Sense::click_and_drag());
    // Zoom con la rueda (alrededor del puntero) y desplazamiento con el botón derecho o central.
    let mut origin: Vec2 = ui.ctx().data(|d| d.get_temp(id.with("origin"))).unwrap_or(Vec2::ZERO);
    if bg.hovered() {
        let dy = ui.input(|i| i.smooth_scroll_delta.y);
        if dy != 0.0 {
            cx.view.zoom = (cx.view.zoom * (dy * 0.003).exp()).clamp(0.05, 12.0);
        }
    }
    let scale = PX_PER_M * cx.view.zoom;
    if bg.dragged_by(egui::PointerButton::Secondary) || bg.dragged_by(egui::PointerButton::Middle) {
        let d = bg.drag_delta();
        origin += vec2(-d.x / scale, d.y / scale);
    }
    if bg.double_clicked() {
        origin = vec2(cx.project.spatial.listener.pos[0], cx.project.spatial.listener.pos[1]);
        cx.view.zoom = 1.0;
    }
    ui.ctx().data_mut(|d| d.insert_temp(id.with("origin"), origin));
    let v = View { center: rect.center(), scale, origin };
    let p = ui.painter_at(rect);

    // Cuadrícula en metros.
    let step = grid_step(scale);
    // Líneas mayores (con etiqueta) en un múltiplo «redondo» de al menos 4 líneas.
    let major_step = [1.0f32, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1000.0].into_iter().find(|m| *m >= step * 4.0).unwrap_or(1000.0);
    let is_major = |g: f32| ((g / major_step).round() * major_step - g).abs() < step * 0.01;
    let (x0, y1) = v.to_world(rect.left_top());
    let (x1, y0) = v.to_world(rect.right_bottom());
    let mut gx = (x0 / step).floor() * step;
    while gx <= x1 {
        let major = is_major(gx);
        let sx = v.to_screen(gx, 0.0).x;
        p.line_segment([pos2(sx, rect.min.y), pos2(sx, rect.max.y)], Stroke::new(1.0_f32, theme::cream_a(if gx.abs() < step * 0.01 { 0.16 } else if major { 0.08 } else { 0.035 })));
        if major {
            p.text(pos2(sx + 3.0, rect.max.y - 4.0), Align2::LEFT_BOTTOM, format!("{gx:.0} m"), FontId::proportional(9.0), theme::cream_a(0.3));
        }
        gx += step;
    }
    let mut gy = (y0 / step).floor() * step;
    while gy <= y1 {
        let major = is_major(gy);
        let sy = v.to_screen(0.0, gy).y;
        p.line_segment([pos2(rect.min.x, sy), pos2(rect.max.x, sy)], Stroke::new(1.0_f32, theme::cream_a(if gy.abs() < step * 0.01 { 0.16 } else if major { 0.08 } else { 0.035 })));
        if major && gy.abs() > step * 0.01 {
            p.text(pos2(rect.min.x + 4.0, sy - 2.0), Align2::LEFT_BOTTOM, format!("{gy:.0} m"), FontId::proportional(9.0), theme::cream_a(0.3));
        }
        gy += step;
    }

    let sc: &Scene = &cx.project.spatial;
    // Contorno del entorno (centrado en el origen); los ejes abiertos no se dibujan.
    let [w, l, _] = sc.env.size;
    if w > 0.0 && l > 0.0 {
        let r = Rect::from_two_pos(v.to_screen(-w / 2.0, -l / 2.0), v.to_screen(w / 2.0, l / 2.0));
        p.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.5_f32, theme::bronze_a(0.55)), egui::StrokeKind::Middle);
        p.text(r.left_top() + vec2(4.0, 3.0), Align2::LEFT_TOP, format!("{} · {w:.0} × {l:.0} m", sc.env.name), FontId::proportional(10.0), theme::bronze_a(0.8));
    } else {
        p.text(rect.left_top() + vec2(8.0, 6.0), Align2::LEFT_TOP, format!("{} · espacio abierto", sc.env.name), FontId::proportional(10.0), theme::bronze_a(0.8));
    }
    if !sc.enabled {
        p.text(rect.center_top() + vec2(0.0, 8.0), Align2::CENTER_TOP, "Escena en bypass", FontId::proportional(11.0), theme::AMBER);
    }

    // Oyente: círculo con la nariz hacia donde mira.
    let lis = sc.listener.clone();
    let lp = v.to_screen(lis.pos[0], lis.pos[1]);
    let yaw = lis.yaw_deg.to_radians();
    let nose = lp + vec2(yaw.sin(), -yaw.cos()) * 16.0;
    let lsel = cx.ctx.spatial_listener || sel_src.is_none();
    p.line_segment([lp, nose], Stroke::new(2.5_f32, theme::CREAM));
    p.circle_filled(lp, 9.0, theme::SURFACE);
    p.circle_stroke(lp, 9.0, Stroke::new(if lsel { 2.5_f32 } else { 1.5 }, if lsel { theme::ORANGE } else { theme::CREAM }));
    let lr = ui.interact(Rect::from_center_size(lp, vec2(22.0, 22.0)), id.with("listener"), Sense::click_and_drag()).on_hover_text(format!("Oyente · {:.2}, {:.2} m · mira a {:.0}°\nArrastra para moverlo", lis.pos[0], lis.pos[1], lis.yaw_deg));
    if lr.clicked() || lr.drag_started() {
        cx.ctx.spatial_listener = true;
    }
    if lr.dragged() {
        if let Some(pp) = lr.interact_pointer_pos() {
            let (x, y) = v.to_world(pp);
            let key = gesture_key(ui, &lr, "sp-listener");
            cx.invoke_coalesced("core.odeon.set_listener", json!({"pos": [x, y]}), key);
        }
    }

    // Fuentes, en su posición del cabezal (con automatización, la trayectoria).
    let now = cx.ctx.playhead;
    let len = cx.project.session_len();
    let items: Vec<(u32, String, Color32, Source, bool)> = sources(cx.project).map(|(t, s)| (t.id, t.name.clone(), t.color32(), s.clone(), t.mute || (cx.project.any_solo() && !t.solo))).collect();
    for (tid, name, col, src, silent) in items {
        if src.automated() {
            let pts: Vec<Pos2> = (0..=120).map(|k| src.pos_at(len * k as f64 / 120.0)).map(|q| v.to_screen(q[0], q[1])).collect();
            p.add(egui::Shape::line(pts, Stroke::new(1.0_f32, theme::with_a(col, 0.45))));
            for (t, _) in &src.x_env.nodes {
                let q = src.pos_at(*t);
                p.circle_filled(v.to_screen(q[0], q[1]), 2.5, theme::with_a(col, 0.7));
            }
        }
        let q = src.pos_at(now);
        let sp = v.to_screen(q[0], q[1]);
        let rel = relation(q, &lis);
        let selected = sel_src == Some(tid) && !cx.ctx.spatial_listener;
        // Línea y distancia al oyente.
        p.line_segment([lp, sp], Stroke::new(1.0_f32, theme::with_a(col, if selected { 0.6 } else { 0.25 })));
        if selected {
            let mid = lp + (sp - lp) * 0.5;
            p.text(mid + vec2(0.0, -8.0), Align2::CENTER_BOTTOM, format!("{:.2} m", rel.dist), FontId::proportional(10.0), theme::CREAM);
        }
        let a = if silent { 0.35 } else { 1.0 };
        p.circle_filled(sp, 8.0, theme::with_a(col, 0.85 * a));
        if selected {
            p.circle_stroke(sp, 11.0, Stroke::new(2.0_f32, theme::ORANGE));
        }
        p.text(sp + vec2(12.0, 0.0), Align2::LEFT_CENTER, &name, FontId::proportional(10.5), theme::cream_a(0.9 * a));
        let r = ui.interact(Rect::from_center_size(sp, vec2(22.0, 22.0)), id.with(("src", tid)), Sense::click_and_drag()).on_hover_text(format!("{name}\n{:.2} m · azimut {:.0}° · {:.2}, {:.2} m\nArrastra para moverla", rel.dist, rel.azimuth, q[0], q[1]));
        if r.clicked() || r.drag_started() {
            cx.ctx.selected_track = Some(tid);
            cx.ctx.selected_clip = None;
            cx.ctx.spatial_listener = false;
        }
        if r.dragged() {
            if let Some(pp) = r.interact_pointer_pos() {
                let (x, y) = v.to_world(pp);
                let key = gesture_key(ui, &r, &format!("sp-src-{tid}"));
                cx.invoke_coalesced("core.odeon.set_source", json!({"track": tid, "field": "pos", "value": [x, y]}), key);
            }
        }
    }
    if let Some(hp) = bg.hover_pos() {
        let (x, y) = v.to_world(hp);
        p.text(rect.right_top() + vec2(-6.0, 6.0), Align2::RIGHT_TOP, format!("{x:.2}, {y:.2} m · {step} m por línea", step = step), FontId::proportional(9.5), theme::cream_a(0.45));
    }
    if bg.clicked() {
        cx.ctx.spatial_listener = true;
    }
    bg.on_hover_text("Rueda: zoom · botón derecho o central: desplazar · doble clic: centrar en el oyente");
}

fn properties(ui: &mut egui::Ui, cx: &mut EditorCx, sel_src: Option<u32>) {
    let adv = cx.ctx.spatial_advanced;
    let now = cx.ctx.playhead;
    let project = cx.project;
    let sc = project.spatial.clone();
    let show_src = sel_src.filter(|_| !cx.ctx.spatial_listener);
    if let Some((t, s)) = show_src.and_then(|id| project.track(id)).and_then(|t| t.spatial.as_ref().map(|s| (t, s.clone()))) {
        let tid = t.id;
        theme::section(ui, &format!("Fuente · {}", t.name.chars().take(18).collect::<String>()));
        let q = s.pos_at(now);
        let rel = relation(q, &sc.listener);
        let auto = if s.automated() { " (en el cabezal)" } else { "" };
        src_num(ui, cx, tid, "x", "X", &format!("Metros a la derecha (+) o izquierda (−){auto}"), q[0], -500.0..=500.0, 0.05, " m");
        src_num(ui, cx, tid, "y", "Y", &format!("Metros adelante (+) o atrás (−){auto}"), q[1], -500.0..=500.0, 0.05, " m");
        if adv {
            src_num(ui, cx, tid, "z", "Z (altura)", "Altura en metros (cuenta en la distancia)", q[2], -50.0..=50.0, 0.05, " m");
        }
        readout(ui, "Distancia", format!("{:.2} m", rel.dist), "Derivada de la posición de la fuente y del oyente");
        readout(ui, "Azimut", format!("{:.0}°", rel.azimuth), "0° al frente, 90° a la derecha, −90° a la izquierda, ±180° detrás. En estéreo, delante y detrás suenan igual");
        if adv {
            readout(ui, "Elevación", format!("{:.0}°", rel.elevation), "Ángulo sobre el plano del oyente");
            readout(ui, "Ganancia distancia", format!("{:.1} dB", 20.0 * sc.distance_gain(rel.dist).max(1e-6).log10()), "Atenuación que aplica la curva de distancia");
        }
        src_num(ui, cx, tid, "gain_db", "Ganancia", "Ganancia de la fuente antes de la escena", s.gain_db, -48.0..=12.0, 0.1, " dB");
        src_num(ui, cx, tid, "send", "Envío a reverb", "Cuánto de esta fuente va a la reverberación del entorno (1 = lo que pide el entorno)", s.send, 0.0..=2.0, 0.01, "");
        if adv {
            src_num(ui, cx, tid, "spread", "Dispersión", "0 = fuente puntual (paneo por azimut); 1 = conserva el estéreo original de la pista", s.spread, 0.0..=1.0, 0.01, "");
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            if ui.button(egui::RichText::new("Fijar posición en el cabezal").size(11.0)).on_hover_text("Guarda la posición actual como nodo de automatización en el cabezal. Con dos o más nodos, la fuente se mueve al reproducir").clicked() {
                cx.invoke("core.odeon.key_pos", json!({"track": tid}));
            }
            if s.automated() && ui.button(egui::RichText::new("Borrar automatización").size(11.0)).on_hover_text("Quita los nodos de posición; la fuente queda donde está en el cabezal").clicked() {
                cx.invoke("core.odeon.clear_pos_auto", json!({"track": tid}));
            }
            if ui.button(egui::RichText::new("Quitar de la escena").size(11.0)).on_hover_text("La pista deja de ser fuente y vuelve a su paneo").clicked() {
                cx.invoke("core.odeon.make_source", json!({"track": tid, "value": false}));
            }
        });
    } else {
        theme::section(ui, "Oyente");
        let l = &sc.listener;
        num(ui, cx, "X", "Metros a la derecha (+) o izquierda (−)", l.pos[0], -500.0..=500.0, 0.05, " m", 2, "core.odeon.set_listener", json!({"field": "x"}));
        num(ui, cx, "Y", "Metros adelante (+) o atrás (−)", l.pos[1], -500.0..=500.0, 0.05, " m", 2, "core.odeon.set_listener", json!({"field": "y"}));
        num(ui, cx, "Orientación", "Hacia dónde mira el oyente: 0° = adelante (+Y), 90° = derecha", l.yaw_deg, -180.0..=180.0, 1.0, "°", 0, "core.odeon.set_listener", json!({"field": "yaw"}));
    }

    ui.add_space(8.0);
    theme::section(ui, "Distancia");
    if adv {
        ui.horizontal(|ui| {
            ui.add_sized(vec2(96.0, 18.0), egui::Label::new(egui::RichText::new("Curva").size(11.0).color(theme::BRONZE)).selectable(false));
            egui::ComboBox::from_id_salt("sp-curve").selected_text(sc.curve.label()).width(110.0).show_ui(ui, |ui| {
                for c in DistanceCurve::ALL {
                    if ui.selectable_label(sc.curve == c, c.label()).on_hover_text(match c {
                        DistanceCurve::Physical => "−6 dB cada vez que se duplica la distancia (ley física)",
                        DistanceCurve::Cinematic => "−3 dB por duplicar: lo lejano se sigue entendiendo",
                        DistanceCurve::Custom => "(mín / d)^k con el exponente que elijas",
                    }).clicked() {
                        cx.invoke("core.odeon.set_scene", json!({"field": "curve", "value": c.id()}));
                    }
                }
            });
        });
        if sc.curve == DistanceCurve::Custom {
            scene_num(ui, cx, "curve_k", "Exponente k", "0 = sin atenuación; 1 = física; 2 = cae el doble de rápido", sc.curve_k, 0.0..=4.0, 0.01, "");
        }
        scene_num(ui, cx, "min_dist", "Distancia mín.", "Más cerca no sube la ganancia (evita valores infinitos)", sc.min_dist, 0.05..=50.0, 0.01, " m");
        scene_num(ui, cx, "max_dist", "Distancia máx.", "Más lejos la ganancia ya no baja", sc.max_dist, sc.min_dist..=2000.0, 0.5, " m");
        scene_num(ui, cx, "air", "Aire", "Pérdida de agudos con la distancia: 0 = nada, 1 = natural, más = exagerada", sc.air, 0.0..=4.0, 0.01, "×");
        let mut d = sc.delay;
        if ui.checkbox(&mut d, egui::RichText::new("Retardo de propagación (343 m/s)").size(11.0)).on_hover_text("El sonido de una fuente a 10 m llega 29 ms tarde. Apágalo si necesitas sincronía exacta con la imagen").changed() {
            cx.invoke("core.odeon.set_scene", json!({"field": "delay", "value": d}));
        }
    } else {
        ui.label(egui::RichText::new(format!("Curva {} · aire ×{:.1} · retardo {}", sc.curve.label().to_lowercase(), sc.air, if sc.delay { "sí" } else { "no" })).size(10.5).color(theme::cream_a(0.55)));
    }

    ui.add_space(8.0);
    theme::section(ui, "Reverberación del entorno");
    let e = &sc.env;
    env_num(ui, cx, "rt60_mid", "RT60", "Tiempo que tarda la cola en caer 60 dB (frecuencias medias)", e.rt60[1], 0.05..=30.0, 0.01, " s");
    if adv {
        env_num(ui, cx, "rt60_lo", "RT60 graves", "Por debajo de 250 Hz", e.rt60[0], 0.05..=30.0, 0.01, " s");
        env_num(ui, cx, "rt60_hi", "RT60 agudos", "Por encima de 4 kHz: materiales blandos lo acortan", e.rt60[2], 0.05..=30.0, 0.01, " s");
        env_num(ui, cx, "predelay_ms", "Pre-delay", "Retardo antes de la cola", e.predelay_ms, 0.0..=500.0, 0.5, " ms");
        env_num(ui, cx, "size_x", "Ancho", "Metros; 0 = abierto. Define el tamaño acústico (largos del FDN)", e.size[0], 0.0..=1000.0, 0.1, " m");
        env_num(ui, cx, "size_y", "Largo", "Metros; 0 = abierto", e.size[1], 0.0..=1000.0, 0.1, " m");
        env_num(ui, cx, "size_z", "Alto", "Metros; 0 = sin techo", e.size[2], 0.0..=1000.0, 0.1, " m");
        env_num(ui, cx, "diffusion", "Difusión", "Dispersión de la cola", e.diffusion, 0.0..=1.0, 0.01, "");
        env_num(ui, cx, "width", "Amplitud", "Ancho estéreo de la reverberación", e.width, 0.0..=1.5, 0.01, "");
        env_num(ui, cx, "modulation", "Modulación", "Variación lenta que evita resonancias metálicas", e.modulation, 0.0..=1.0, 0.01, "");
        env_num(ui, cx, "openness", "Apertura", "0 = recinto cerrado; 1 = campo abierto (menos cola)", e.openness, 0.0..=1.0, 0.01, "");
        env_num(ui, cx, "late", "Nivel de cola", "Ajuste del nivel de la reverberación tardía", e.late, 0.0..=2.0, 0.01, "");
    }
    if let Some(v) = e.volume() {
        readout(ui, "Volumen", format!("{v:.0} m³"), "Ancho × largo × alto");
    }
}

fn bottom_bar(ui: &mut egui::Ui, cx: &mut EditorCx) {
    let sc = cx.project.spatial.clone();
    ui.label(egui::RichText::new("Dry/Wet").size(11.0).color(theme::BRONZE)).on_hover_text("0 % = solo sonido directo · 50 % = directo y reverberación completos · 100 % = solo reverberación");
    let mut w = sc.wet * 100.0;
    let r = ui.add(egui::Slider::new(&mut w, 0.0..=100.0).suffix(" %").fixed_decimals(0));
    if r.changed() {
        let key = gesture_key(ui, &r, "sp-wet");
        cx.invoke_coalesced("core.odeon.set_scene", json!({"field": "wet", "value": w / 100.0}), key);
    }
    ui.separator();
    ui.label(egui::RichText::new("Salida").size(11.0).color(theme::BRONZE));
    let mut g = sc.out_gain_db;
    let r = ui.add(egui::Slider::new(&mut g, -48.0..=12.0).suffix(" dB").fixed_decimals(1));
    if r.changed() {
        let key = gesture_key(ui, &r, "sp-out");
        cx.invoke_coalesced("core.odeon.set_scene", json!({"field": "out_gain_db", "value": g}), key);
    }
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let n = sources(cx.project).count();
        ui.label(egui::RichText::new(format!("{n} fuente{} · RT60 {:.2} s · {}", if n == 1 { "" } else { "s" }, sc.env.rt60[1], sc.env.name)).size(10.5).color(theme::cream_a(0.55)));
    });
}
