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
pub fn ruler_time(p: &egui::Painter, r: Rect, tm: &TimeMap) {
    p.rect_filled(r, CornerRadius::ZERO, theme::GRAPHITE900);
    p.line_segment([pos2(r.min.x, r.max.y - 0.5), pos2(r.max.x, r.max.y - 0.5)], Stroke::new(1.0, theme::cream_a(0.15)));
    let step = nice_step(tm.visible, r.width());
    let mut t = (tm.start / step).floor() * step;
    let end = tm.start + tm.visible;
    while t <= end + step {
        let x = tm.x(t);
        if x >= r.min.x - 1.0 && x <= r.max.x {
            p.line_segment([pos2(x, r.max.y - 8.0), pos2(x, r.max.y)], Stroke::new(1.0, theme::cream_a(0.25)));
            p.text(pos2(x + 4.0, r.max.y - 9.0), Align2::LEFT_BOTTOM, fmt_time(t), FontId::proportional(10.0), theme::GRAY300);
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

// ---------------------------------------------------------------------------------------------
// Navegación estilo Vegas Pro (Issue #61): barras con flechas, zoom y botones
// ---------------------------------------------------------------------------------------------

pub const VZOOM_MIN: f32 = 0.7;
pub const VZOOM_MAX: f32 = 2.5;

/// Botón pequeño con una etiqueta; devuelve true si se hizo clic.
fn mini_btn(ui: &mut egui::Ui, r: Rect, id: egui::Id, label: &str, tip: &str) -> bool {
    let resp = ui.interact(r, id, egui::Sense::click()).on_hover_text(tip);
    let p = ui.painter_at(r);
    p.rect_filled(r, CornerRadius::same(3), if resp.hovered() { theme::GRAPHITE700 } else { theme::SURFACE });
    p.text(r.center(), Align2::CENTER_CENTER, label, FontId::proportional(11.0), theme::CREAM);
    resp.clicked()
}

/// Triángulo de flecha dentro de `r` (dir: 0 izquierda, 1 derecha, 2 arriba, 3 abajo). Devuelve true si se hizo clic.
fn arrow_btn(ui: &mut egui::Ui, r: Rect, id: egui::Id, dir: u8, tip: &str) -> bool {
    let resp = ui.interact(r, id, egui::Sense::click()).on_hover_text(tip);
    let p = ui.painter_at(r);
    p.rect_filled(r, CornerRadius::same(2), if resp.hovered() { theme::GRAPHITE700 } else { theme::SURFACE });
    let c = r.center();
    let k = (r.width().min(r.height()) * 0.25).max(2.5);
    let pts = match dir {
        0 => vec![pos2(c.x + k, c.y - k), pos2(c.x + k, c.y + k), pos2(c.x - k, c.y)],
        1 => vec![pos2(c.x - k, c.y - k), pos2(c.x - k, c.y + k), pos2(c.x + k, c.y)],
        2 => vec![pos2(c.x - k, c.y + k), pos2(c.x + k, c.y + k), pos2(c.x, c.y - k)],
        _ => vec![pos2(c.x - k, c.y - k), pos2(c.x + k, c.y - k), pos2(c.x, c.y + k)],
    };
    p.add(egui::Shape::convex_polygon(pts, theme::CREAM, Stroke::NONE));
    resp.clicked()
}

/// Botones de zoom horizontal y de altura de pistas (esquina inferior izquierda).
pub fn zoom_buttons(ui: &mut egui::Ui, r: Rect, view: &mut AreaView, tm: &TimeMap, total: f64, anchor: f64, vzoom: &mut f32) {
    let p = ui.painter_at(r);
    p.rect_filled(r, CornerRadius::ZERO, theme::CARBON);
    let w = 22.0;
    let h = (r.height() - 2.0).min(18.0);
    let y = r.center().y - h / 2.0;
    let mut x = r.min.x + 6.0;
    p.text(pos2(x, r.center().y), Align2::LEFT_CENTER, "Tiempo", FontId::proportional(9.5), theme::GRAY300);
    x += 40.0;
    let id = ui.id().with("zb");
    if mini_btn(ui, Rect::from_min_size(pos2(x, y), egui::vec2(w, h)), id.with(0), "−", "Alejar (flecha abajo)") {
        zoom_at(view, 1.0 / ZOOM_STEP, anchor, tm, total);
    }
    x += w + 2.0;
    if mini_btn(ui, Rect::from_min_size(pos2(x, y), egui::vec2(w, h)), id.with(1), "+", "Acercar (flecha arriba)") {
        zoom_at(view, ZOOM_STEP, anchor, tm, total);
    }
    x += w + 2.0;
    if mini_btn(ui, Rect::from_min_size(pos2(x, y), egui::vec2(34.0, h)), id.with(2), "Todo", "Ver toda la sesión") {
        view.zoom = 1.0;
        view.scroll = 0.0;
    }
    x += 46.0;
    p.text(pos2(x, r.center().y), Align2::LEFT_CENTER, "Alto", FontId::proportional(9.5), theme::GRAY300);
    x += 28.0;
    if mini_btn(ui, Rect::from_min_size(pos2(x, y), egui::vec2(w, h)), id.with(3), "−", "Pistas más bajas (Ctrl+Mayús+flecha abajo)") {
        *vzoom = (*vzoom / 1.2).clamp(VZOOM_MIN, VZOOM_MAX);
    }
    x += w + 2.0;
    if mini_btn(ui, Rect::from_min_size(pos2(x, y), egui::vec2(w, h)), id.with(4), "+", "Pistas más altas (Ctrl+Mayús+flecha arriba)") {
        *vzoom = (*vzoom * 1.2).clamp(VZOOM_MIN, VZOOM_MAX);
    }
}

/// Barra horizontal: flecha, carril con la «ventana» (arrastrable; sus extremos cambian el zoom) y flecha.
pub fn hbar(ui: &mut egui::Ui, r: Rect, view: &mut AreaView, total: f64, id: egui::Id) {
    let p = ui.painter_at(r);
    p.rect_filled(r, CornerRadius::ZERO, theme::GRAPHITE900);
    let bw = 16.0;
    let step = total / view.zoom as f64 * 0.2;
    if arrow_btn(ui, Rect::from_min_size(r.min, egui::vec2(bw, r.height())), id.with("l"), 0, "Desplazar a la izquierda") {
        view.scroll -= step;
    }
    if arrow_btn(ui, Rect::from_min_max(pos2(r.max.x - bw, r.min.y), r.max), id.with("r"), 1, "Desplazar a la derecha") {
        view.scroll += step;
    }
    let track = Rect::from_min_max(pos2(r.min.x + bw + 2.0, r.min.y), pos2(r.max.x - bw - 2.0, r.max.y));
    if view.zoom <= 1.0001 || track.width() < 20.0 {
        return;
    }
    let vis = total / view.zoom as f64;
    let x0 = track.min.x + (view.scroll / total) as f32 * track.width();
    let w = ((vis / total) as f32 * track.width()).max(18.0);
    let thumb = Rect::from_min_max(pos2(x0, track.min.y + 2.0), pos2((x0 + w).min(track.max.x), track.max.y - 2.0));
    let edge = 6.0;
    let (lh, rh) = (Rect::from_min_max(thumb.min, pos2(thumb.min.x + edge, thumb.max.y)), Rect::from_min_max(pos2(thumb.max.x - edge, thumb.min.y), thumb.max));
    let body = ui.interact(thumb, id.with("body"), egui::Sense::drag());
    let lr = ui.interact(lh, id.with("lh"), egui::Sense::drag());
    let rr = ui.interact(rh, id.with("rh"), egui::Sense::drag());
    p.rect_filled(thumb, CornerRadius::same(255), if body.hovered() || body.dragged() { theme::BRONZE } else { theme::GRAPHITE700 });
    for h in [lh, rh] {
        p.rect_filled(h, CornerRadius::same(255), theme::cream_a(0.25));
    }
    if lr.hovered() || rr.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    let per_px = total / track.width().max(1.0) as f64;
    let end = view.scroll + vis;
    if lr.dragged() {
        // El borde izquierdo mueve el inicio y mantiene el final fijo.
        let new_start = (view.scroll + lr.drag_delta().x as f64 * per_px).clamp(0.0, end - total / ZOOM_MAX as f64);
        view.zoom = (total / (end - new_start)).clamp(ZOOM_MIN as f64, ZOOM_MAX as f64) as f32;
        view.scroll = new_start;
    } else if rr.dragged() {
        let new_end = (end + rr.drag_delta().x as f64 * per_px).clamp(view.scroll + total / ZOOM_MAX as f64, total);
        view.zoom = (total / (new_end - view.scroll)).clamp(ZOOM_MIN as f64, ZOOM_MAX as f64) as f32;
    } else if body.dragged() {
        view.scroll += body.drag_delta().x as f64 * per_px;
    }
}

/// Barra vertical: flechas arriba/abajo y la «ventana» arrastrable. `y` es el desplazamiento en píxeles.
pub fn vbar(ui: &mut egui::Ui, r: Rect, y: &mut f32, content_h: f32, view_h: f32, id: egui::Id) {
    let p = ui.painter_at(r);
    p.rect_filled(r, CornerRadius::ZERO, theme::GRAPHITE900);
    let bw = r.width().min(16.0);
    let max_y = (content_h - view_h).max(0.0);
    if arrow_btn(ui, Rect::from_min_size(r.min, egui::vec2(r.width(), bw)), id.with("u"), 2, "Subir") {
        *y -= 40.0;
    }
    if arrow_btn(ui, Rect::from_min_max(pos2(r.min.x, r.max.y - bw), r.max), id.with("d"), 3, "Bajar") {
        *y += 40.0;
    }
    let track = Rect::from_min_max(pos2(r.min.x, r.min.y + bw + 2.0), pos2(r.max.x, r.max.y - bw - 2.0));
    if max_y > 0.0 && track.height() > 20.0 {
        let frac = (view_h / content_h).clamp(0.05, 1.0);
        let h = (frac * track.height()).max(18.0);
        let ty = track.min.y + (*y / max_y) * (track.height() - h);
        let thumb = Rect::from_min_max(pos2(track.min.x + 2.0, ty), pos2(track.max.x - 2.0, ty + h));
        let resp = ui.interact(thumb, id.with("t"), egui::Sense::drag());
        p.rect_filled(thumb, CornerRadius::same(255), if resp.hovered() || resp.dragged() { theme::BRONZE } else { theme::GRAPHITE700 });
        if resp.dragged() {
            *y += resp.drag_delta().y * max_y / (track.height() - h).max(1.0);
        }
    }
    *y = y.clamp(0.0, max_y);
}
