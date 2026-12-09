//! Mezclador: una tira de canal por pista (paneo, vúmetro, fader vertical, M/S/FX/Ø/●)
//! y el canal MASTER fijo a la derecha.

use eframe::egui::{self, pos2, vec2, Align2, CornerRadius, FontId, Rect, Sense, Stroke, StrokeKind};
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

/// Fader vertical estilo consola. Devuelve la nueva posición si se movió.
fn fader(ui: &egui::Ui, p: &egui::Painter, r: Rect, id: egui::Id, value: f32) -> (egui::Response, Option<f32>) {
    let resp = ui.interact(r, id, Sense::click_and_drag());
    if resp.hovered() || resp.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
    }
    let slot = Rect::from_center_size(r.center(), vec2(4.0, r.height()));
    p.rect_filled(slot, CornerRadius::same(255), theme::DEEP);
    p.rect_stroke(slot, CornerRadius::same(255), Stroke::new(1.0, theme::cream_a(0.14)), StrokeKind::Outside);
    // Marca de 0 dB
    let y0 = r.max.y - 0.8 * r.height();
    p.line_segment([pos2(r.min.x + 2.0, y0), pos2(r.max.x - 2.0, y0)], Stroke::new(1.0, theme::bronze_a(0.5)));
    let y = r.max.y - value.clamp(0.0, 1.0) * r.height();
    let cap = Rect::from_center_size(pos2(r.center().x, y), vec2(20.0, 11.0));
    let third = cap.height() / 3.0;
    p.rect_filled(Rect::from_min_max(cap.min, pos2(cap.max.x, cap.min.y + third)), CornerRadius { nw: 3, ne: 3, sw: 0, se: 0 }, theme::CREAM);
    p.rect_filled(Rect::from_min_max(pos2(cap.min.x, cap.min.y + third), pos2(cap.max.x, cap.min.y + 2.0 * third)), CornerRadius::ZERO, theme::BRONZE);
    p.rect_filled(Rect::from_min_max(pos2(cap.min.x, cap.min.y + 2.0 * third), cap.max), CornerRadius { nw: 0, ne: 0, sw: 3, se: 3 }, theme::BRONZE_DEEP);
    p.rect_stroke(cap, CornerRadius::same(3), Stroke::new(1.0, theme::GRAPHITE900), StrokeKind::Outside);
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

fn knob(ui: &egui::Ui, p: &egui::Painter, c: egui::Pos2, id: egui::Id, pan: f32) -> (egui::Response, Option<f32>) {
    let r = Rect::from_center_size(c, vec2(24.0, 24.0));
    let resp = ui.interact(r, id, Sense::click_and_drag()).on_hover_text("Paneo L/C/R: arrastra, clic para saltar, doble clic al centro");
    p.circle_filled(c, 11.0, theme::GRAPHITE900);
    p.circle_stroke(c, 11.0, Stroke::new(1.0, if resp.hovered() { theme::ORANGE } else { theme::cream_a(0.2) }));
    let ang = (pan / 100.0) * 135f32.to_radians() - std::f32::consts::FRAC_PI_2;
    p.line_segment([c + vec2(ang.cos(), ang.sin()) * 3.0, c + vec2(ang.cos(), ang.sin()) * 9.0], Stroke::new(2.0, theme::ORANGE));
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
        if full.width() > 520.0 {
            p.text(pos2(title.max.x - 10.0, title.center().y), Align2::RIGHT_CENTER, "Faders VCA · Paneo L/R · Fase · FX", FontId::proportional(10.0), theme::BRONZE);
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
            let (kresp, kval) = knob(ui, &ps, pos2(inner.min.x + 12.0, inner.min.y + 12.0), ui.id().with(("pan", t.id)), t.pan_at(cx.ctx.playhead));
            if let Some(v) = kval {
                let key = gesture_key(ui, &kresp, &format!("pan-{}", t.id));
                cx.invoke_coalesced("core.mt.set_track", json!({"track": t.id, "field": "pan", "value": v}), key);
            }
            let pan_lab = if t.pan.abs() < 0.5 { "C".to_string() } else if t.pan < 0.0 { format!("{:.0}L", -t.pan) } else { format!("{:.0}R", t.pan) };
            ps.text(pos2(inner.max.x, inner.min.y + 6.0), Align2::RIGHT_CENTER, pan_lab, FontId::proportional(9.0), theme::BRONZE);
            ps.text(pos2(inner.max.x, inner.min.y + 18.0), Align2::RIGHT_CENTER, fmt_db(fader_db(t.vol_at(cx.ctx.playhead))), FontId::proportional(9.0), theme::CREAM);
            // Centro: vúmetro | fader | botones
            let mid = Rect::from_min_max(pos2(inner.min.x, inner.min.y + 30.0), pos2(inner.max.x, inner.max.y - 26.0));
            if mid.height() > 30.0 {
                let lv = cx.meters.track(t.id);
                let audible = !t.mute && (!project.any_solo() || t.solo);
                let mr = Rect::from_min_max(pos2(mid.min.x + 2.0, mid.min.y), pos2(mid.min.x + 8.0, mid.max.y));
                theme::meter(&ps, mr, Meters::frac(lv[0].max(lv[1])), true, !audible);
                let fr = Rect::from_min_max(pos2(mid.min.x + 16.0, mid.min.y + 6.0), pos2(mid.min.x + 40.0, mid.max.y - 6.0));
                let (fresp, fval) = fader(ui, &ps, fr, ui.id().with(("fader", t.id)), t.vol_at(cx.ctx.playhead));
                if let Some(v) = fval {
                    let key = gesture_key(ui, &fresp, &format!("fader-{}", t.id));
                    cx.invoke_coalesced("core.mt.set_track", json!({"track": t.id, "field": "vol", "value": v}), key);
                    cx.ctx.selected_track = Some(t.id);
                }
                let bx = mid.max.x - 22.0;
                let btns = [
                    ("M", "mute", t.mute, theme::ORANGE, theme::CARBON, "Silenciar pista (Mute)"),
                    ("S", "solo", t.solo, theme::BRONZE, theme::CARBON, "Solo pista"),
                    ("FX", "fx", t.fx, theme::with_a(theme::EMERALD, 0.3), theme::EMERALD, "Inserciones de efectos"),
                    ("Ø", "phase", t.phase, theme::with_a(theme::AMBER, 0.3), theme::AMBER, "Invertir fase"),
                    ("R", "arm", t.arm, theme::RED, egui::Color32::WHITE, "Armar grabación"),
                ];
                let bh = ((mid.height() - 4.0 * 4.0) / 5.0).clamp(12.0, 18.0);
                let total = 5.0 * bh + 4.0 * 4.0;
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
            ps.with_clip_rect(lab).text(pos2(lab.center().x, lab.min.y + 7.5), Align2::CENTER_CENTER, &t.name, FontId::proportional(10.0), theme::CREAM);
            let lresp = ui.interact(lab, ui.id().with(("strip-lab", t.id)), Sense::click());
            if lresp.clicked() {
                cx.ctx.selected_track = Some(t.id);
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
            let fr = Rect::from_min_max(pos2(mid.min.x + 46.0, mid.min.y + 6.0), pos2(mid.min.x + 70.0, mid.max.y - 6.0));
            let (fresp, fval) = fader(ui, &p, fr, ui.id().with("master-fader"), project.master_vol);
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
