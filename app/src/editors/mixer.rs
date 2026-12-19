//! Mezclador: una tira de canal por pista (paneo, vúmetro, fader vertical, M/S/FX/Ø/●)
//! y el canal MASTER fijo a la derecha.

use eframe::egui::{self, pos2, vec2, Align2, Color32, CornerRadius, FontId, Rect, Sense, Stroke, StrokeKind};
use serde_json::json;

use super::multitrack::gesture_key;
use crate::api::{Editor, EditorCx};
use crate::core::dsp::{fader_db, fmt_db};
use crate::core::meters::{Meters, METER_FLOOR_DB, METER_TOP_DB};
use crate::theme;

pub struct MixerEditor;

const STRIP_W: f32 = 96.0;
/// Pasos de paneo al hacer clic en la perilla (prototipo HTML, cycleTrackPan).
pub const PAN_STEPS: [f32; 5] = [0.0, -35.0, 35.0, -75.0, 75.0];

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

/// Rectángulo con degradado vertical (arriba `top`, abajo `bot`).
fn vgrad(p: &egui::Painter, r: Rect, top: Color32, bot: Color32) {
    let mut m = egui::Mesh::default();
    m.colored_vertex(r.left_top(), top);
    m.colored_vertex(r.right_top(), top);
    m.colored_vertex(r.right_bottom(), bot);
    m.colored_vertex(r.left_bottom(), bot);
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    p.add(egui::Shape::mesh(m));
}

/// Fader vertical estilo consola: ranura negra, escala con marca de 0 dB, tapa estriada del color de la pista
/// con una línea indicadora en el centro. Devuelve la nueva posición si se movió.
fn fader(ui: &egui::Ui, p: &egui::Painter, r: Rect, id: egui::Id, value: f32, col: Color32) -> (egui::Response, Option<f32>) {
    let resp = ui.interact(r, id, Sense::click_and_drag());
    if resp.hovered() || resp.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
    }
    let cx = r.center().x;
    let v = value.clamp(0.0, 1.0);
    // Escala: marcas cada 10 %, la de 0 dB (0,8) más larga y de color.
    for k in 0..=10 {
        let f = k as f32 / 10.0;
        let y = r.max.y - f * r.height();
        let unity = (f - 0.8).abs() < 1e-3;
        let (len, c) = if unity { (6.0, theme::BRONZE) } else if k % 5 == 0 { (4.0, theme::cream_a(0.30)) } else { (2.5, theme::cream_a(0.16)) };
        p.line_segment([pos2(cx - 9.0 - len, y), pos2(cx - 9.0, y)], Stroke::new(1.0, c));
        p.line_segment([pos2(cx + 9.0, y), pos2(cx + 9.0 + len, y)], Stroke::new(1.0, c));
    }
    // Ranura negra hundida con el tramo "encendido" del color de la pista.
    let slot = Rect::from_center_size(r.center(), vec2(6.0, r.height() + 6.0));
    p.rect_filled(slot, CornerRadius::same(255), Color32::from_rgb(0x04, 0x04, 0x05));
    p.rect_stroke(slot, CornerRadius::same(255), Stroke::new(1.0, theme::cream_a(0.14)), StrokeKind::Outside);
    let y = r.max.y - v * r.height();
    let lit = Rect::from_min_max(pos2(cx - 1.0, y), pos2(cx + 1.0, r.max.y));
    p.rect_filled(lit, CornerRadius::ZERO, theme::with_a(col, 0.55));
    // Marca de 0 dB sobre la ranura.
    let y0 = r.max.y - 0.8 * r.height();
    p.line_segment([pos2(cx - 5.0, y0), pos2(cx + 5.0, y0)], Stroke::new(1.0, theme::bronze_a(0.8)));
    // Tapa: sombra, cuerpo con degradado, estrías, bisel y línea indicadora.
    let cap = Rect::from_center_size(pos2(cx, y), vec2(26.0, 16.0));
    p.rect_filled(cap.translate(vec2(0.0, 2.5)).expand(1.0), CornerRadius::same(4), Color32::from_black_alpha(110));
    p.rect_filled(cap.translate(vec2(0.0, 1.0)), CornerRadius::same(3), Color32::from_black_alpha(90));
    let body = p.clone();
    body.rect_filled(cap, CornerRadius::same(3), mix(col, Color32::BLACK, 0.35));
    vgrad(&body, cap.shrink2(vec2(0.0, 1.0)), mix(col, Color32::WHITE, 0.30), mix(col, Color32::BLACK, 0.40));
    let mut yy = cap.min.y + 2.0;
    let mid_y = cap.center().y;
    while yy < cap.max.y - 1.5 {
        if (yy - mid_y).abs() > 1.6 {
            p.line_segment([pos2(cap.min.x + 1.5, yy), pos2(cap.max.x - 1.5, yy)], Stroke::new(1.0, Color32::from_black_alpha(70)));
            p.line_segment([pos2(cap.min.x + 1.5, yy + 1.0), pos2(cap.max.x - 1.5, yy + 1.0)], Stroke::new(1.0, Color32::from_white_alpha(38)));
        }
        yy += 2.0;
    }
    let lum = (col.r() as f32 * 0.3 + col.g() as f32 * 0.59 + col.b() as f32 * 0.11) / 255.0;
    let line = if lum > 0.55 { Color32::from_rgb(0x12, 0x12, 0x14) } else { Color32::WHITE };
    p.line_segment([pos2(cap.min.x + 1.0, mid_y), pos2(cap.max.x - 1.0, mid_y)], Stroke::new(1.5, line));
    p.line_segment([pos2(cap.min.x + 2.0, cap.min.y + 0.5), pos2(cap.max.x - 2.0, cap.min.y + 0.5)], Stroke::new(1.0, Color32::from_white_alpha(110)));
    p.rect_stroke(cap, CornerRadius::same(3), Stroke::new(1.0, Color32::from_black_alpha(190)), StrokeKind::Outside);
    if resp.hovered() || resp.dragged() {
        p.rect_stroke(cap.expand(1.5), CornerRadius::same(4), Stroke::new(1.0, theme::with_a(col, 0.7)), StrokeKind::Outside);
    }
    let mut out = None;
    if resp.double_clicked() {
        out = Some(0.8);
    } else if resp.dragged() || resp.clicked() {
        if let Some(pp) = resp.interact_pointer_pos() {
            out = Some((1.0 - (pp.y - r.min.y) / r.height().max(1.0)).clamp(0.0, 1.0));
        }
    }
    (resp, out)
}

/// Perilla de paneo: cuerpo metálico con indicador del color de la pista y un anillo de 11 luces
/// (la del centro siempre encendida; se iluminan las que quedan entre el centro y el valor).
fn knob(ui: &egui::Ui, p: &egui::Painter, c: egui::Pos2, id: egui::Id, pan: f32, col: Color32) -> (egui::Response, Option<f32>) {
    let r = Rect::from_center_size(c, vec2(38.0, 38.0));
    let resp = ui.interact(r, id, Sense::click_and_drag()).on_hover_text("Paneo L/C/R: arrastra, clic para saltar, doble clic al centro");
    let pan_n = (pan / 100.0).clamp(-1.0, 1.0);
    let at = |v: f32, rad: f32| {
        let a = v * 135f32.to_radians() - std::f32::consts::FRAC_PI_2;
        c + vec2(a.cos(), a.sin()) * rad
    };
    for i in 0..11 {
        let v = -1.0 + 2.0 * i as f32 / 10.0;
        let on = v.abs() < 1e-3 || (pan_n >= 0.0 && v >= 0.0 && v <= pan_n + 1e-3) || (pan_n < 0.0 && v <= 0.0 && v >= pan_n - 1e-3);
        let pt = at(v, 16.5);
        if on {
            let k = if v.abs() < 1e-3 && pan_n.abs() > 0.05 { 0.55 } else { 1.0 };
            p.circle_filled(pt, 3.6, theme::with_a(col, 0.22 * k));
            p.circle_filled(pt, 2.0, theme::with_a(mix(col, Color32::WHITE, 0.25), k));
        } else {
            p.circle_filled(pt, 1.6, theme::cream_a(0.16));
        }
    }
    // Cuerpo.
    p.circle_filled(c + vec2(0.0, 1.5), 12.5, Color32::from_black_alpha(120));
    p.circle_filled(c, 12.0, Color32::from_rgb(0x0A, 0x0A, 0x0C));
    p.circle_filled(c, 10.8, theme::GRAPHITE700);
    p.circle_filled(c + vec2(-1.8, -2.2), 7.5, theme::with_a(Color32::WHITE, 0.06));
    p.circle_filled(c + vec2(-3.0, -3.4), 3.2, theme::with_a(Color32::WHITE, 0.07));
    for k in 0..28 {
        let a = k as f32 / 28.0 * std::f32::consts::TAU;
        let d = vec2(a.cos(), a.sin());
        p.line_segment([c + d * 9.4, c + d * 10.8], Stroke::new(1.0, Color32::from_black_alpha(90)));
    }
    p.circle_stroke(c, 10.8, Stroke::new(1.0, if resp.hovered() || resp.dragged() { theme::ORANGE } else { theme::cream_a(0.22) }));
    // Indicador.
    let a = pan_n * 135f32.to_radians() - std::f32::consts::FRAC_PI_2;
    let d = vec2(a.cos(), a.sin());
    p.line_segment([c + d * 3.0, c + d * 9.2], Stroke::new(2.4, col));
    p.circle_filled(c + d * 9.2, 1.4, mix(col, Color32::WHITE, 0.4));
    let mut out = None;
    if resp.double_clicked() {
        out = Some(0.0);
    } else if resp.dragged() {
        out = Some((pan - resp.drag_delta().y * 1.0 + resp.drag_delta().x * 1.0).clamp(-100.0, 100.0));
    } else if resp.clicked() {
        let i = PAN_STEPS.iter().position(|s| (*s - pan).abs() < 0.5).map(|i| (i + 1) % PAN_STEPS.len()).unwrap_or(0);
        out = Some(PAN_STEPS[i]);
    }
    (resp, out)
}

fn small_btn(ui: &egui::Ui, p: &egui::Painter, r: Rect, id: egui::Id, label: &str, on: bool, on_bg: egui::Color32, on_fg: egui::Color32, tip: &str) -> bool {
    let resp = ui.interact(r, id, Sense::click()).on_hover_text(tip);
    p.rect_filled(r, CornerRadius::same(3), if on { on_bg } else { theme::GRAPHITE900 });
    if !on {
        p.rect_stroke(r, CornerRadius::same(3), Stroke::new(1.0, theme::cream_a(0.1)), StrokeKind::Inside);
    }
    p.text(r.center(), Align2::CENTER_CENTER, label, FontId::proportional(9.0), if on { on_fg } else if resp.hovered() { theme::CREAM } else { theme::GRAY300 });
    resp.clicked()
}

fn db_scale(p: &egui::Painter, r: Rect) {
    for (db, lab) in [(6.0, "+6"), (0.0, "0"), (-6.0, "-6"), (-12.0, "-12"), (-24.0, "-24"), (-48.0, "-∞")] {
        let f = (db - METER_FLOOR_DB) / (METER_TOP_DB - METER_FLOOR_DB);
        let y = r.max.y - f * r.height();
        p.text(pos2(r.max.x, y), Align2::RIGHT_CENTER, lab, FontId::proportional(8.0), theme::GRAY500);
    }
}

/// Nombre corto del destino de una pista.
fn dest_name(project: &crate::core::project::Project, out: Option<u32>) -> String {
    out.and_then(|id| project.track(id)).map(|b| b.name.clone()).unwrap_or_else(|| "Master".into())
}

/// Salida y envíos de una tira (Issue #5): dos botones que abren un menú con el ruteo.
/// «Salida»: a dónde va la pista (master o un bus). «Envíos»: cuánto manda a cada bus, pre o post fader.
fn route_ui(ui: &mut egui::Ui, cx: &mut EditorCx, p: &egui::Painter, area: Rect, t: &crate::core::project::Track) {
    let project = cx.project;
    // Buses a los que esta pista puede mandar: no ella misma ni uno que acabe mandándole a ella.
    let buses: Vec<&crate::core::project::Track> = project.tracks.iter().filter(|b| b.route.bus && b.id != t.id && !project.route_would_cycle(t.id, b.id)).collect();
    let out_r = Rect::from_min_size(area.min, vec2(area.width(), 17.0));
    let snd_r = Rect::from_min_size(pos2(area.min.x, area.min.y + 21.0), vec2(area.width(), 17.0));
    // Salida
    let out_resp = ui.interact(out_r, ui.id().with(("out-btn", t.id)), Sense::click()).on_hover_text("A dónde sale esta pista: Master o un bus");
    let routed = t.route.output.is_some();
    p.rect_filled(out_r, CornerRadius::same(3), if routed { theme::with_a(theme::SKY, 0.22) } else { theme::GRAPHITE900 });
    p.rect_stroke(out_r, CornerRadius::same(3), Stroke::new(1.0, theme::cream_a(if out_resp.hovered() { 0.3 } else { 0.1 })), StrokeKind::Inside);
    p.with_clip_rect(out_r.shrink2(vec2(3.0, 0.0))).text(out_r.center(), Align2::CENTER_CENTER, format!("→ {}", dest_name(project, t.route.output)), FontId::proportional(9.0), if routed { theme::SKY } else { theme::GRAY300 });
    let out_pop = ui.id().with(("out-pop", t.id));
    if out_resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(out_pop));
    }
    egui::popup_below_widget(ui, out_pop, &out_resp, egui::PopupCloseBehavior::CloseOnClick, |ui| {
        ui.set_min_width(130.0);
        ui.label(egui::RichText::new("SALIDA").size(9.5).color(theme::GRAY300));
        if ui.selectable_label(t.route.output.is_none(), "Master").clicked() {
            cx.invoke("core.mt.set_output", json!({"track": t.id, "output": null}));
        }
        for b in &buses {
            if ui.selectable_label(t.route.output == Some(b.id), &b.name).clicked() {
                cx.invoke("core.mt.set_output", json!({"track": t.id, "output": b.id}));
            }
        }
        if buses.is_empty() {
            ui.label(egui::RichText::new("Sin buses: «+ BUS» arriba").size(10.0).color(theme::GRAY500));
        }
    });
    // Envíos
    let n = t.route.sends.len();
    let snd_resp = ui.interact(snd_r, ui.id().with(("snd-btn", t.id)), Sense::click()).on_hover_text("Envíos a buses (retornos de efectos, submezclas): nivel y pre/post fader");
    p.rect_filled(snd_r, CornerRadius::same(3), if n > 0 { theme::with_a(theme::AMBER, 0.2) } else { theme::GRAPHITE900 });
    p.rect_stroke(snd_r, CornerRadius::same(3), Stroke::new(1.0, theme::cream_a(if snd_resp.hovered() { 0.3 } else { 0.1 })), StrokeKind::Inside);
    p.text(snd_r.center(), Align2::CENTER_CENTER, if n > 0 { format!("ENVÍOS · {n}") } else { "ENVÍOS".to_string() }, FontId::proportional(9.0), if n > 0 { theme::AMBER } else { theme::GRAY300 });
    let snd_pop = ui.id().with(("snd-pop", t.id));
    if snd_resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(snd_pop));
    }
    egui::popup_below_widget(ui, snd_pop, &snd_resp, egui::PopupCloseBehavior::CloseOnClickOutside, |ui| {
        ui.set_min_width(210.0);
        ui.label(egui::RichText::new(format!("ENVÍOS DE {}", t.name.to_uppercase())).size(9.5).color(theme::GRAY300));
        if buses.is_empty() {
            ui.label(egui::RichText::new("Sin buses: «+ BUS» arriba").size(10.0).color(theme::GRAY500));
        }
        for b in &buses {
            let cur = t.route.sends.iter().find(|s| s.bus == b.id);
            ui.horizontal(|ui| {
                let mut on = cur.is_some();
                if ui.checkbox(&mut on, &b.name).changed() {
                    if on {
                        cx.invoke("core.mt.set_send", json!({"track": t.id, "bus": b.id}));
                    } else {
                        cx.invoke("core.mt.set_send", json!({"track": t.id, "bus": b.id, "remove": true}));
                    }
                }
                if let Some(s) = cur {
                    let mut lvl = s.level;
                    let r = ui.add(egui::Slider::new(&mut lvl, 0.0..=1.0).show_value(false));
                    if r.changed() {
                        let key = gesture_key(ui, &r, &format!("send-{}-{}", t.id, b.id));
                        cx.invoke_coalesced("core.mt.set_send", json!({"track": t.id, "bus": b.id, "level": lvl}), key);
                    }
                    ui.label(egui::RichText::new(fmt_db(fader_db(s.level))).size(9.5).color(theme::CREAM));
                    let mut pre = s.pre;
                    if ui.checkbox(&mut pre, "Pre").on_hover_text("Pre-fader: el envío no sigue al volumen de la pista").changed() {
                        cx.invoke("core.mt.set_send", json!({"track": t.id, "bus": b.id, "pre": pre}));
                    }
                }
            });
        }
    });
}

impl Editor for MixerEditor {
    fn ui(&self, ui: &mut egui::Ui, cx: &mut EditorCx) {
        let project = cx.project;
        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, Sense::hover());
        let p = ui.painter_at(full);
        p.rect_filled(full, CornerRadius::ZERO, theme::CARBON);
        let title = Rect::from_min_size(full.min, vec2(full.width(), 22.0));
        p.rect_filled(title, CornerRadius::ZERO, theme::with_a(theme::GRAPHITE900, 0.95));
        p.circle_filled(pos2(title.min.x + 12.0, title.center().y), 4.0, theme::ORANGE);
        p.text(pos2(title.min.x + 22.0, title.center().y), Align2::LEFT_CENTER, "MEZCLADOR DE PISTAS (CONSOLA DE CANALES)", FontId::proportional(10.0), theme::CREAM);
        let addbus = Rect::from_min_size(pos2(title.max.x - 70.0, title.min.y + 3.0), vec2(62.0, 16.0));
        if small_btn(ui, &p, addbus, ui.id().with("mixer-add-bus"), "+ BUS", false, theme::ORANGE, theme::CARBON, "Añade un bus: submezcla o retorno de efectos. Rutea pistas a él con «Salida» o con «Envíos»") {
            cx.invoke("core.mt.add_bus", json!({}));
        }
        if full.width() > 640.0 {
            p.text(pos2(addbus.min.x - 10.0, title.center().y), Align2::RIGHT_CENTER, "Faders VCA · Paneo L/R · Fase · FX · Salida y envíos", FontId::proportional(10.0), theme::BRONZE);
        }
        let body = Rect::from_min_max(pos2(full.min.x, title.max.y), full.max);
        let master_r = Rect::from_min_max(pos2(body.max.x - STRIP_W, body.min.y), body.max);
        let strips_r = Rect::from_min_max(body.min, pos2(master_r.min.x, body.max.y));
        p.rect_filled(strips_r, CornerRadius::ZERO, theme::with_a(theme::GRAPHITE900, 0.6));

        // Desplazamiento horizontal de las tiras
        let sid = ui.id().with("mixer-scroll");
        let content_w = project.tracks.len() as f32 * STRIP_W;
        let max_s = (content_w - strips_r.width()).max(0.0);
        let mut sx: f32 = ui.ctx().data(|d| d.get_temp(sid)).unwrap_or(0.0f32).clamp(0.0, max_s);
        let hresp = ui.interact(strips_r, ui.id().with("mixer-wheel"), Sense::hover());
        if hresp.hovered() {
            let d = ui.input(|i| i.smooth_scroll_delta);
            sx = (sx - d.x - d.y).clamp(0.0, max_s);
        }
        ui.ctx().data_mut(|d| d.insert_temp(sid, sx));
        let ps = ui.painter_at(strips_r);

        for (ti, t) in project.tracks.iter().enumerate() {
            let x0 = strips_r.min.x + ti as f32 * STRIP_W - sx;
            let r = Rect::from_min_size(pos2(x0, strips_r.min.y), vec2(STRIP_W, strips_r.height()));
            if r.max.x < strips_r.min.x || r.min.x > strips_r.max.x {
                continue;
            }
            let selected = cx.ctx.selected_track == Some(t.id);
            ps.rect_filled(r.shrink2(vec2(0.5, 0.0)), CornerRadius::ZERO, if selected { theme::with_a(theme::SURFACE, 0.8) } else { theme::with_a(theme::CARBON, 0.9) });
            ps.line_segment([pos2(r.max.x - 0.5, r.min.y), pos2(r.max.x - 0.5, r.max.y)], Stroke::new(1.0, theme::cream_a(0.1)));
            let inner = r.shrink(6.0);
            // Fila superior: perilla + lecturas
            let (kresp, kval) = knob(ui, &ps, pos2(inner.min.x + 20.0, inner.min.y + 20.0), ui.id().with(("pan", t.id)), t.pan_at(cx.ctx.playhead), t.color32());
            // Una fuente de la escena acústica (Issue #125) no usa su paneo: lo decide su posición.
            let in_scene = crate::core::spatial::is_source(project, t);
            if in_scene {
                kresp.on_hover_text("Fuente de la escena acústica: su posición en la escena reemplaza al paneo");
            } else if let Some(v) = kval {
                let key = gesture_key(ui, &kresp, &format!("pan-{}", t.id));
                cx.invoke_coalesced("core.mt.set_track", json!({"track": t.id, "field": "pan", "value": v}), key);
            }
            let pan_lab = if in_scene {
                "ESC".to_string()
            } else if t.pan.abs() < 0.5 { "C".to_string() } else if t.pan < 0.0 { format!("{:.0}L", -t.pan) } else { format!("{:.0}R", t.pan) };
            ps.text(pos2(inner.max.x, inner.min.y + 13.0), Align2::RIGHT_CENTER, pan_lab, FontId::proportional(9.0), theme::BRONZE);
            ps.text(pos2(inner.max.x, inner.min.y + 26.0), Align2::RIGHT_CENTER, fmt_db(fader_db(t.vol_at(cx.ctx.playhead))), FontId::proportional(9.0), theme::CREAM);
            // Centro: vúmetro | fader | botones
            // Ruteo (Issue #5): salida y envíos, sobre la etiqueta del nombre.
            let rt = Rect::from_min_max(pos2(inner.min.x, inner.max.y - 26.0 - 38.0), pos2(inner.max.x, inner.max.y - 26.0));
            if rt.height() > 30.0 && inner.height() > 150.0 {
                route_ui(ui, cx, &ps, rt, t);
            }
            let mid = Rect::from_min_max(pos2(inner.min.x, inner.min.y + 44.0), pos2(inner.max.x, inner.max.y - 26.0 - 40.0));
            if mid.height() > 30.0 {
                let lv = cx.meters.track(t.id);
                let audible = !t.mute && (!project.any_solo() || t.solo);
                let mr = Rect::from_min_max(pos2(mid.min.x + 2.0, mid.min.y), pos2(mid.min.x + 8.0, mid.max.y));
                theme::meter(&ps, mr, Meters::frac(lv[0].max(lv[1])), true, !audible);
                let fr = Rect::from_min_max(pos2(mid.min.x + 14.0, mid.min.y + 10.0), pos2(mid.min.x + 42.0, mid.max.y - 10.0));
                let (fresp, fval) = fader(ui, &ps, fr, ui.id().with(("fader", t.id)), t.vol_at(cx.ctx.playhead), t.color32());
                if let Some(v) = fval {
                    let key = gesture_key(ui, &fresp, &format!("fader-{}", t.id));
                    cx.invoke_coalesced("core.mt.set_track", json!({"track": t.id, "field": "vol", "value": v}), key);
                    cx.ctx.selected_track = Some(t.id);
                }
                let bx = mid.max.x - 22.0;
                let all = [
                    ("M", "mute", t.mute, theme::ORANGE, theme::CARBON, "Silenciar pista (Mute)"),
                    ("S", "solo", t.solo, theme::BRONZE, theme::CARBON, "Solo pista"),
                    ("FX", "fx", t.fx, theme::with_a(theme::EMERALD, 0.3), theme::EMERALD, "Inserciones de efectos"),
                    ("Ø", "phase", t.phase, theme::with_a(theme::AMBER, 0.3), theme::AMBER, "Invertir fase"),
                    ("R", "arm", t.arm, theme::RED, egui::Color32::WHITE, "Armar grabación"),
                ];
                // Un bus no tiene solo ni grabación.
                let btns: Vec<_> = all.into_iter().filter(|b| !(t.route.bus && matches!(b.1, "solo" | "arm"))).collect();
                let nb = btns.len() as f32;
                let bh = ((mid.height() - (nb - 1.0) * 4.0) / nb).clamp(12.0, 18.0);
                let total = nb * bh + (nb - 1.0) * 4.0;
                let by = mid.center().y - total / 2.0;
                for (k, (lab, field, on, bg, fg, tip)) in btns.iter().enumerate() {
                    let br = Rect::from_min_size(pos2(bx, by + k as f32 * (bh + 4.0)), vec2(22.0, bh));
                    if small_btn(ui, &ps, br, ui.id().with(("mxb", t.id, *field)), lab, *on, *bg, *fg, tip) {
                        cx.invoke("core.mt.set_track", json!({"track": t.id, "field": field}));
                    }
                }
            }
            // Etiqueta inferior con color
            let lab = Rect::from_min_max(pos2(inner.min.x, inner.max.y - 20.0), inner.max);
            ps.rect_filled(lab, CornerRadius::same(3), theme::GRAPHITE900);
            ps.rect_filled(Rect::from_min_max(pos2(lab.min.x, lab.max.y - 5.0), lab.max), CornerRadius { nw: 0, ne: 0, sw: 3, se: 3 }, t.color32());
            let shown = if t.route.bus { format!("◆ {}", t.name) } else { t.name.clone() };
            ps.with_clip_rect(lab).text(pos2(lab.center().x, lab.min.y + 7.5), Align2::CENTER_CENTER, shown, FontId::proportional(10.0), theme::CREAM);
            let lresp = ui.interact(lab, ui.id().with(("strip-lab", t.id)), Sense::click());
            if lresp.clicked() {
                cx.ctx.selected_track = Some(t.id);
                cx.ctx.selected_clip = None;
            }
        }
        if project.tracks.is_empty() {
            ps.text(strips_r.center(), Align2::CENTER_CENTER, "Sin pistas: usa «+ Añadir Pista»", FontId::proportional(12.0), theme::GRAY300);
        }

        // ---- MASTER ----
        p.rect_filled(master_r, CornerRadius::ZERO, theme::CARBON);
        p.line_segment([pos2(master_r.min.x + 1.0, master_r.min.y), pos2(master_r.min.x + 1.0, master_r.max.y)], Stroke::new(2.0, theme::bronze_a(0.4)));
        let mi = master_r.shrink(6.0);
        p.text(pos2(mi.min.x + 2.0, mi.min.y + 6.0), Align2::LEFT_CENTER, "CENTER", FontId::proportional(9.0), theme::GRAY300);
        p.text(pos2(mi.max.x, mi.min.y + 6.0), Align2::RIGHT_CENTER, fmt_db(fader_db(project.master_vol)), FontId::proportional(9.5), theme::ORANGE);
        let mid = Rect::from_min_max(pos2(mi.min.x, mi.min.y + 18.0), pos2(mi.max.x, mi.max.y - 26.0));
        if mid.height() > 30.0 {
            let scale = Rect::from_min_max(pos2(mid.min.x, mid.min.y), pos2(mid.min.x + 20.0, mid.max.y));
            db_scale(&p, scale);
            let ml = Rect::from_min_max(pos2(mid.min.x + 24.0, mid.min.y), pos2(mid.min.x + 29.0, mid.max.y));
            let mr = Rect::from_min_max(pos2(mid.min.x + 31.0, mid.min.y), pos2(mid.min.x + 36.0, mid.max.y));
            theme::meter(&p, ml, Meters::frac(cx.meters.master[0]), true, false);
            theme::meter(&p, mr, Meters::frac(cx.meters.master[1]), true, false);
            let fr = Rect::from_min_max(pos2(mid.min.x + 44.0, mid.min.y + 10.0), pos2(mid.min.x + 72.0, mid.max.y - 10.0));
            let (fresp, fval) = fader(ui, &p, fr, ui.id().with("master-fader"), project.master_vol, theme::GRAY300);
            if let Some(v) = fval {
                let key = gesture_key(ui, &fresp, "master");
                cx.invoke_coalesced("core.mt.set_master", json!({"vol": v}), key);
            }
        }
        let lab = Rect::from_min_max(pos2(mi.min.x, mi.max.y - 20.0), mi.max);
        p.rect_filled(lab, CornerRadius::same(3), theme::GRAPHITE900);
        p.rect_stroke(lab, CornerRadius::same(3), Stroke::new(1.0, theme::cream_a(0.1)), StrokeKind::Inside);
        p.text(lab.center(), Align2::CENTER_CENTER, "MASTER", FontId::proportional(10.0), theme::CREAM);
    }
}
