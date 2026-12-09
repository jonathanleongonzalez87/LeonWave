//! Editor de Onda (destructivo): regla, canales L/R, selección con el mouse, marcadores,
//! cabezal, zoom con Ctrl+rueda y barra de desplazamiento.

use eframe::egui::{self, pos2, vec2, Align2, CornerRadius, FontId, Pos2, Rect, Sense, Shape, Stroke, StrokeKind};

use super::timeline::{self, TimeMap};
use crate::api::{Editor, EditorCx};
use crate::core::context::Tool;
use crate::core::dsp::{fmt_time, lin_to_db};
use crate::theme;

pub struct WaveformEditor;

pub fn pill_at(p: &egui::Painter, pos: Pos2, text: &str, color: egui::Color32) -> f32 {
    let g = p.layout_no_wrap(text.to_string(), FontId::proportional(10.0), color);
    let r = Rect::from_min_size(pos2(pos.x, pos.y - g.size().y / 2.0 - 2.0), g.size() + vec2(10.0, 4.0));
    p.rect_filled(r, CornerRadius::same(3), theme::with_a(color, 0.2));
    p.galley(r.min + vec2(5.0, 2.0), g, color);
    r.width()
}

impl Editor for WaveformEditor {
    fn ui(&self, ui: &mut egui::Ui, cx: &mut EditorCx) {
        let project = cx.project;
        // Grabando en Edición de Onda: se muestra la toma en vivo (los últimos 30 s, o toda si es más corta).
        if let (crate::core::context::EditMode::Destructive, Some((secs, pl, pr)), Some(wave)) = (cx.ctx.mode, cx.ctx.rec_info, cx.ctx.rec_wave.clone()) {
            let full = ui.available_rect_before_wrap();
            ui.allocate_rect(full, Sense::hover());
            let p = ui.painter_at(full);
            p.rect_filled(full, CornerRadius::ZERO, theme::GRAPHITE900);
            let head = Rect::from_min_size(full.min, vec2(full.width(), 28.0));
            p.rect_filled(head, CornerRadius::ZERO, theme::with_a(theme::CARBON, 0.92));
            let db = |v: f32| if v > 1e-5 { 20.0 * v.log10() } else { -99.0 };
            p.text(pos2(head.min.x + 10.0, head.center().y), Align2::LEFT_CENTER, format!("● Grabando una toma nueva · {} · {:.0}/{:.0} dB", fmt_time(secs), db(pl), db(pr)), FontId::proportional(12.0), theme::RED);
            let canvas = Rect::from_min_max(pos2(full.min.x, head.max.y), full.max);
            let (cy, amp) = (canvas.center().y, canvas.height() * 0.45);
            p.line_segment([pos2(canvas.min.x, cy), pos2(canvas.max.x, cy)], Stroke::new(1.0, theme::bronze_a(0.25)));
            let block = crate::core::record::WAVE_BLOCK as f64 / cx.ctx.rec_rate.max(1) as f64;
            let win = secs.max(1.0).min(30.0);
            let t0 = (secs - win).max(0.0);
            if let Ok(w) = wave.lock() {
                let n = canvas.width() as usize;
                for px in 0..n {
                    let a = ((t0 + px as f64 / n as f64 * win) / block) as usize;
                    let b = (((t0 + (px + 1) as f64 / n as f64 * win) / block).ceil() as usize).max(a + 1);
                    let (mut mn, mut mx) = (0.0f32, 0.0f32);
                    for v in w.iter().take(b.min(w.len())).skip(a) {
                        mn = mn.min(v.0);
                        mx = mx.max(v.1);
                    }
                    let x = canvas.min.x + px as f32 + 0.5;
                    p.line_segment([pos2(x, cy - mx.min(1.0) * amp), pos2(x, cy - mn.max(-1.0) * amp + 0.5)], Stroke::new(1.0, theme::RED));
                }
            }
            return;
        }
        let Some(file) = project.file(cx.ctx.active_file) else {
            ui.centered_and_justified(|ui| ui.label("Abre un archivo desde «Archivos» para editarlo"));
            return;
        };
        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, Sense::hover());
        let head = Rect::from_min_size(full.min, vec2(full.width(), 28.0));
        let ruler = Rect::from_min_size(pos2(full.min.x, head.max.y), vec2(full.width(), 22.0));
        let sbar = Rect::from_min_max(pos2(full.min.x, full.max.y - 10.0), full.max);
        let canvas = Rect::from_min_max(pos2(full.min.x, ruler.max.y), pos2(full.max.x, sbar.min.y));
        let p = ui.painter_at(full);
        let dur = file.duration().max(1e-6);
        let sr = file.sample_rate as f64;

        // ---- Cabecera del archivo activo ----
        p.rect_filled(head, CornerRadius::ZERO, theme::with_a(theme::CARBON, 0.92));
        p.line_segment([pos2(head.min.x, head.max.y - 0.5), pos2(head.max.x, head.max.y - 0.5)], Stroke::new(1.0, theme::cream_a(0.1)));
        let mut x = head.min.x + 10.0;
        x += pill_at(&p, pos2(x, head.center().y), "WAV", theme::ORANGE) + 8.0;
        let name = p.layout_no_wrap(file.name.clone(), FontId::proportional(12.0), theme::CREAM);
        let nw = name.size().x;
        p.galley(pos2(x, head.center().y - name.size().y / 2.0), name, theme::CREAM);
        x += nw + 10.0;
        if cx.ctx.file_dirty(file) {
            p.text(pos2(x, head.center().y), Align2::LEFT_CENTER, "* Modificado", FontId::proportional(10.5), theme::AMBER);
        }
        let (s0, s1) = cx.ctx.sel_sorted();
        let sel_txt = if cx.ctx.has_selection() { format!("Selección: {} — {}  ({})", fmt_time(s0), fmt_time(s1), fmt_time(s1 - s0)) } else { "Sin selección (los procesos afectan todo el archivo)".into() };
        p.text(pos2(head.max.x - 10.0, head.center().y), Align2::RIGHT_CENTER, sel_txt, FontId::proportional(11.0), theme::GRAY300);

        // ---- Mapa de tiempo, regla y rueda ----
        let mut tm = TimeMap::new(canvas, cx.view, dur);
        if cx.ctx.playing && (cx.ctx.playhead > tm.start + tm.visible || cx.ctx.playhead < tm.start) && cx.view.zoom > 1.0 {
            cx.view.scroll = (cx.ctx.playhead - tm.visible * 0.1).max(0.0);
            tm = TimeMap::new(canvas, cx.view, dur);
        }
        timeline::ruler_time(&p, ruler, &tm);
        let rresp = ui.interact(ruler, ui.id().with("wave-ruler"), Sense::click_and_drag());
        if rresp.clicked() || rresp.dragged() {
            if let Some(pp) = rresp.interact_pointer_pos() {
                cx.ctx.playhead = tm.t(pp.x).clamp(0.0, dur);
            }
        }

        // ---- Lienzo ----
        p.rect_filled(canvas, CornerRadius::ZERO, theme::GRAPHITE900);
        timeline::time_grid(&ui.painter_at(canvas), canvas, &tm);
        let lanes: Vec<(Rect, bool, &str)> = if file.stereo {
            let mid = canvas.center().y;
            vec![
                (Rect::from_min_max(canvas.min, pos2(canvas.max.x, mid)), false, "L · Canal Izquierdo"),
                (Rect::from_min_max(pos2(canvas.min.x, mid), canvas.max), true, "R · Canal Derecho"),
            ]
        } else {
            vec![(canvas, false, "Mono")]
        };
        // Selección (resaltado crema con borde naranja)
        let has_sel = cx.ctx.has_selection();
        if has_sel {
            let xa = tm.x(s0).max(canvas.min.x);
            let xb = tm.x(s1).min(canvas.max.x);
            if xb > xa {
                let sr_rect = Rect::from_min_max(pos2(xa, canvas.min.y), pos2(xb, canvas.max.y));
                p.rect_filled(sr_rect, CornerRadius::ZERO, theme::cream_a(0.14));
                p.rect_stroke(sr_rect, CornerRadius::ZERO, Stroke::new(1.0, theme::orange_a(0.7)), StrokeKind::Inside);
            }
        }
        let peaks = cx.caches.peaks(file);
        let spp = tm.visible * sr / canvas.width().max(1.0) as f64;
        let mut shapes: Vec<Shape> = Vec::with_capacity(canvas.width() as usize * 2 + 8);
        for (lane, right, label) in &lanes {
            let cy = lane.center().y;
            let amp = lane.height() * 0.5 * 0.9;
            theme::db_lines(&p, *lane, cy, amp);
            p.line_segment([pos2(lane.min.x, lane.max.y), pos2(lane.max.x, lane.max.y)], Stroke::new(1.0, theme::cream_a(0.14)));
            shapes.extend(Shape::dashed_line(&[pos2(lane.min.x, cy), pos2(lane.max.x, cy)], Stroke::new(1.0, theme::bronze_a(0.25)), 4.0, 4.0));
            if spp >= 1.0 {
                let w = canvas.width() as usize;
                for px in 0..w {
                    let xx = canvas.min.x + px as f32;
                    let t0 = tm.t(xx);
                    let t1 = tm.t(xx + 1.0);
                    let a = (t0 * sr).max(0.0) as usize;
                    let b = ((t1 * sr) as usize).max(a + 1);
                    if a >= file.len() {
                        break;
                    }
                    let (mn, mx) = peaks.range(file, *right, a, b);
                    let in_sel = has_sel && t0 >= s0 && t0 <= s1;
                    let col = if in_sel { theme::CREAM } else { theme::ORANGE };
                    let y0 = cy - mx * amp;
                    let y1 = (cy - mn * amp).max(y0 + 1.0);
                    shapes.push(Shape::line_segment([pos2(xx + 0.5, y0), pos2(xx + 0.5, y1)], Stroke::new(1.0, col)));
                }
            } else {
                // Zoom a nivel de muestra: línea entre muestras y puntos.
                let data = if *right { &file.r } else { &file.l };
                let a = (tm.start * sr).floor().max(0.0) as usize;
                let b = (((tm.start + tm.visible) * sr).ceil() as usize + 1).min(file.len());
                let pts: Vec<Pos2> = (a..b).map(|i| pos2(tm.x(i as f64 / sr), cy - data[i] * amp)).collect();
                shapes.push(Shape::line(pts.clone(), Stroke::new(1.4, theme::ORANGE)));
                if spp < 0.25 {
                    for q in pts {
                        shapes.push(Shape::circle_filled(q, 2.2, theme::CREAM));
                    }
                }
            }
            // Etiqueta de canal
            let g = p.layout_no_wrap(label.to_string(), FontId::proportional(10.0), theme::GRAY300);
            let lr = Rect::from_min_size(lane.min + vec2(40.0, 6.0), g.size() + vec2(10.0, 4.0));
            shapes.push(Shape::rect_filled(lr, CornerRadius::same(3), theme::with_a(theme::GRAPHITE900, 0.85)));
            shapes.push(Shape::rect_stroke(lr, CornerRadius::same(3), Stroke::new(1.0, theme::cream_a(0.1)), StrokeKind::Inside));
            shapes.push(Shape::galley(lr.min + vec2(5.0, 2.0), g, theme::GRAY300));
        }
        let pc = ui.painter_at(canvas);
        pc.extend(shapes);
        for (lane, _, _) in &lanes {
            theme::db_labels(&pc, *lane, lane.center().y, lane.height() * 0.5 * 0.9);
        }

        // Marcadores
        for m in &file.markers {
            let mx = tm.x(m.time);
            if mx >= canvas.min.x && mx <= canvas.max.x {
                pc.extend(Shape::dashed_line(&[pos2(mx, canvas.min.y), pos2(mx, canvas.max.y)], Stroke::new(1.0, theme::BRONZE), 3.0, 3.0));
                pc.text(pos2(mx + 3.0, canvas.max.y - 4.0), Align2::LEFT_BOTTOM, &m.name, FontId::proportional(9.5), theme::BRONZE);
            }
        }
        // Pico del archivo (lectura útil antes de normalizar)
        let pk = peaks.max_l.iter().chain(peaks.max_r.iter()).chain(peaks.min_l.iter()).chain(peaks.min_r.iter()).fold(0.0f32, |a, v| a.max(v.abs()));
        pc.text(pos2(canvas.max.x - 8.0, canvas.min.y + 8.0), Align2::RIGHT_TOP, format!("Pico {:.1} dBFS · {} Hz · {}", lin_to_db(pk as f64), file.sample_rate, if file.stereo { "Estéreo" } else { "Mono" }), FontId::proportional(10.0), theme::GRAY300);

        timeline::playhead(&pc, canvas, tm.x(cx.ctx.playhead));

        // ---- Interacción ----
        let resp = ui.interact(canvas, ui.id().with("wave-canvas"), Sense::click_and_drag());
        let ptr_t = |pp: Pos2| tm.t(pp.x).clamp(0.0, dur);
        match cx.ctx.tool {
            Tool::Move => {
                if resp.dragged() {
                    cx.view.scroll -= (resp.drag_delta().x / canvas.width().max(1.0)) as f64 * tm.visible;
                }
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
                }
            }
            _ => {
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
                }
                if resp.double_clicked() {
                    cx.ctx.selection = (0.0, dur);
                } else if resp.drag_started() {
                    if let Some(o) = ui.input(|i| i.pointer.press_origin()) {
                        let t = ptr_t(o);
                        cx.ctx.selection = (t, t);
                        cx.ctx.playhead = t;
                    }
                } else if resp.dragged() {
                    if let Some(pp) = resp.interact_pointer_pos() {
                        cx.ctx.selection.1 = ptr_t(pp);
                    }
                } else if resp.clicked() {
                    if let Some(pp) = resp.interact_pointer_pos() {
                        let t = ptr_t(pp);
                        if ui.input(|i| i.modifiers.shift) {
                            cx.ctx.selection.1 = t;
                        } else {
                            cx.ctx.selection = (t, t);
                            cx.ctx.playhead = t;
                        }
                    }
                }
            }
        }
        timeline::wheel(ui, &resp, cx.view, &tm, dur);
        timeline::scrollbar(ui, sbar, cx.view, dur, ui.id().with("wave-sbar"));
    }
}
