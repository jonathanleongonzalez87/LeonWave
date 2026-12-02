//! Utilidades compartidas por los editores con eje de tiempo: regla, zoom y desplazamiento.

use eframe::egui::{self, pos2, Align2, CornerRadius, FontId, Rect, Response, Stroke};

use crate::core::dsp::fmt_time;
use crate::theme;
use crate::workspaces::AreaView;

/// Zoom permitido: de 1× (todo visible) a 512× (estimado; el HTML iba de 1× a 4×).
pub const ZOOM_MIN: f32 = 1.0;
pub const ZOOM_MAX: f32 = 512.0;
/// Paso de zoom por clic o rueda (estimado).
pub const ZOOM_STEP: f32 = 1.25;

pub struct TimeMap {
    pub rect: Rect,
    pub start: f64,
    pub visible: f64,
}

impl TimeMap {
    pub fn new(rect: Rect, view: &mut AreaView, total: f64) -> TimeMap {
        view.zoom = view.zoom.clamp(ZOOM_MIN, ZOOM_MAX);
        let visible = (total / view.zoom as f64).max(1e-4);
        view.scroll = view.scroll.clamp(0.0, (total - visible).max(0.0));
        TimeMap { rect, start: view.scroll, visible }
    }
    pub fn x(&self, t: f64) -> f32 {
        self.rect.min.x + ((t - self.start) / self.visible) as f32 * self.rect.width()
    }
    pub fn t(&self, x: f32) -> f64 {
        self.start + ((x - self.rect.min.x) / self.rect.width().max(1.0)) as f64 * self.visible
    }
}

pub fn nice_step(visible: f64, width: f32) -> f64 {
    let target = visible * 90.0 / width.max(1.0) as f64;
    for s in [0.001, 0.002, 0.005, 0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0] {
        if s >= target {
            return s;
        }
    }
    600.0
}

/// Regla de tiempo (HMS) como la del diseño.
pub fn ruler_time(p: &egui::Painter, r: Rect, tm: &TimeMap, label: &dyn Fn(f64) -> String) {
    p.rect_filled(r, CornerRadius::ZERO, theme::GRAPHITE900);
    p.line_segment([pos2(r.min.x, r.max.y - 0.5), pos2(r.max.x, r.max.y - 0.5)], Stroke::new(1.0, theme::cream_a(0.15)));
    let step = nice_step(tm.visible, r.width());
    let mut t = (tm.start / step).floor() * step;
    let end = tm.start + tm.visible;
    while t <= end + step {
        let x = tm.x(t);
        if x >= r.min.x - 1.0 && x <= r.max.x {
            p.line_segment([pos2(x, r.max.y - 8.0), pos2(x, r.max.y)], Stroke::new(1.0, theme::cream_a(0.25)));
            p.text(pos2(x + 4.0, r.max.y - 9.0), Align2::LEFT_BOTTOM, label(t), FontId::proportional(10.0), theme::GRAY300);
            for k in 1..5 {
                let xm = tm.x(t + step * k as f64 / 5.0);
                if xm < r.max.x {
                    p.line_segment([pos2(xm, r.max.y - 4.0), pos2(xm, r.max.y)], Stroke::new(1.0, theme::cream_a(0.12)));
                }
            }
        }
        t += step;
    }
}

/// Cuadrícula vertical de tiempo: coincide con las marcas de la regla (mayor cada paso, fina cada quinto).
pub fn time_grid(p: &egui::Painter, r: Rect, tm: &TimeMap) {
    let step = nice_step(tm.visible, r.width());
    let fine = Stroke::new(1.0, theme::orange_a(0.05));
    let strong = Stroke::new(1.0, theme::orange_a(0.13));
    let mut t = (tm.start / step).floor() * step;
    let end = tm.start + tm.visible;
    while t <= end + step {
        for k in 0..5 {
            let x = tm.x(t + step * k as f64 / 5.0);
            if x >= r.min.x && x <= r.max.x {
                p.line_segment([pos2(x, r.min.y), pos2(x, r.max.y)], if k == 0 { strong } else { fine });
            }
        }
        t += step;
    }
}

/// Cuadrícula de tempo (compás 4/4): compás, pulso y, al acercar, subdivisiones de 1/8 y 1/16.
/// Sigue el BPM de la sesión: si cambia, las líneas se mueven con él.
pub fn tempo_grid(p: &egui::Painter, r: Rect, tm: &TimeMap, tempo: f32, bars: u32) {
    let beat = 60.0 / tempo.max(1.0) as f64;
    let beat_px = (beat / tm.visible) as f32 * r.width();
    let sub: i64 = if beat_px >= 96.0 { 4 } else if beat_px >= 48.0 { 2 } else { 1 };
    let cell = beat / sub as f64;
    let total = bars as i64 * 4 * sub;
    let first = ((tm.start / cell).floor() as i64).max(0);
    let last = (((tm.start + tm.visible) / cell).ceil() as i64).min(total);
    for i in first..=last {
        let x = tm.x(i as f64 * cell);
        if x < r.min.x || x > r.max.x {
            continue;
        }
        let stroke = if i % (4 * sub) == 0 {
            Stroke::new(1.2, theme::orange_a(0.22))
        } else if i % sub == 0 {
            if beat_px < 9.0 {
                continue;
            }
            Stroke::new(1.0, theme::orange_a(0.10))
        } else {
            Stroke::new(1.0, theme::orange_a(0.045))
        };
        p.line_segment([pos2(x, r.min.y), pos2(x, r.max.y)], stroke);
    }
}

/// Rueda: desplaza; Ctrl+rueda: zoom centrado en el mouse.
pub fn wheel(ui: &egui::Ui, resp: &Response, view: &mut AreaView, tm: &TimeMap, total: f64) {
    if !resp.hovered() {
        return;
    }
    let (scroll, zoom_delta, ctrl) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.modifiers.ctrl));
    let anchor = ui.input(|i| i.pointer.hover_pos()).map(|p| tm.t(p.x)).unwrap_or(tm.start + tm.visible / 2.0);
    if zoom_delta != 1.0 || (ctrl && scroll.y != 0.0) {
        let factor = if zoom_delta != 1.0 { zoom_delta } else if scroll.y > 0.0 { ZOOM_STEP } else { 1.0 / ZOOM_STEP };
        zoom_at(view, factor, anchor, tm, total);
    } else if scroll.x != 0.0 || scroll.y != 0.0 {
        let d = if scroll.x != 0.0 { scroll.x } else { scroll.y };
        view.scroll -= (d / tm.rect.width().max(1.0)) as f64 * tm.visible;
    }
}

pub fn zoom_at(view: &mut AreaView, factor: f32, anchor: f64, tm: &TimeMap, total: f64) {
    let new_zoom = (view.zoom * factor).clamp(ZOOM_MIN, ZOOM_MAX);
    let new_vis = total / new_zoom as f64;
    let frac = (anchor - tm.start) / tm.visible.max(1e-9);
    view.zoom = new_zoom;
    view.scroll = (anchor - frac * new_vis).clamp(0.0, (total - new_vis).max(0.0));
}

/// Barra inferior de desplazamiento.
pub fn scrollbar(ui: &mut egui::Ui, r: Rect, view: &mut AreaView, total: f64, id: egui::Id) {
    let p = ui.painter_at(r);
    p.rect_filled(r, CornerRadius::ZERO, theme::GRAPHITE900);
    if view.zoom <= 1.0001 {
        return;
    }
    let vis = total / view.zoom as f64;
    let x0 = r.min.x + (view.scroll / total) as f32 * r.width();
    let w = ((vis / total) as f32 * r.width()).max(16.0);
    let thumb = Rect::from_min_max(pos2(x0, r.min.y + 2.0), pos2((x0 + w).min(r.max.x), r.max.y - 2.0));
    let resp = ui.interact(r, id, egui::Sense::drag());
    p.rect_filled(thumb, CornerRadius::same(255), if resp.hovered() || resp.dragged() { theme::BRONZE } else { theme::GRAPHITE700 });
    if resp.dragged() {
        view.scroll += (resp.drag_delta().x / r.width().max(1.0)) as f64 * total;
    }
}

/// Cabezal: línea crema y triángulo naranja arriba.
pub fn playhead(p: &egui::Painter, r: Rect, x: f32) {
    if x < r.min.x - 6.0 || x > r.max.x + 6.0 {
        return;
    }
    p.line_segment([pos2(x, r.min.y), pos2(x, r.max.y)], Stroke::new(1.5, theme::CREAM));
    p.add(egui::Shape::convex_polygon(vec![pos2(x - 6.0, r.min.y), pos2(x + 6.0, r.min.y), pos2(x, r.min.y + 8.0)], theme::ORANGE, Stroke::NONE));
}
