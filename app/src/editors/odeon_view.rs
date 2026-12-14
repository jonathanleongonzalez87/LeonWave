//! Visores de Odeón (Issue #127): vistas ortográficas Superior (X/Y), Frontal (X/Z) y Lateral
//! (Y/Z), una vista 3D en perspectiva con cámara orbital, y las cuatro a la vez.
//!
//! Solo dibujan y piden operadores `core.odeon.*`: cambiar de vista no cambia el sonido.
//! Coordenadas: x a la derecha, y hacia adelante, z arriba (metros); la sala está centrada en el
//! origen sobre el piso (z = 0).

use eframe::egui::{self, pos2, vec2, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Response, Sense, Stroke, Vec2};
use serde_json::json;

use super::multitrack::gesture_key;
use crate::api::EditorCx;
use crate::core::project::{Project, Track};
use crate::core::spatial::{relation, Source};
use crate::theme;

/// Píxeles por metro con zoom 1 en las vistas ortográficas.
const PX_PER_M: f32 = 36.0;

/// Vista elegida (se guarda por área en `AreaView::tab`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ViewKind {
    Top,
    Front,
    Side,
    Persp,
    Quad,
}

impl ViewKind {
    pub const ALL: [ViewKind; 5] = [ViewKind::Top, ViewKind::Front, ViewKind::Side, ViewKind::Persp, ViewKind::Quad];
    pub fn from_tab(t: u8) -> Self {
        Self::ALL.get(t as usize).copied().unwrap_or(ViewKind::Top)
    }
    pub fn tab(self) -> u8 {
        Self::ALL.iter().position(|k| *k == self).unwrap_or(0) as u8
    }
    pub fn label(self) -> &'static str {
        match self {
            ViewKind::Top => "Superior",
            ViewKind::Front => "Frontal",
            ViewKind::Side => "Lateral",
            ViewKind::Persp => "3D",
            ViewKind::Quad => "4 vistas",
        }
    }
    pub fn tip(self) -> &'static str {
        match self {
            ViewKind::Top => "Desde arriba (X/Y): posición en el piso",
            ViewKind::Front => "Desde atrás del oyente, mirando adelante (X/Z): izquierda-derecha y altura",
            ViewKind::Side => "Desde la derecha (Y/Z): adelante-atrás y altura",
            ViewKind::Persp => "Perspectiva de la sala. Botón derecho: girar · central: desplazar · rueda: acercar · Mayús + arrastrar: altura",
            ViewKind::Quad => "Superior, 3D, Frontal y Lateral a la vez",
        }
    }
}

pub fn sources(p: &Project) -> impl Iterator<Item = (&Track, &Source)> {
    p.tracks.iter().filter_map(|t| t.spatial.as_ref().map(|s| (t, s)))
}

/// Dibuja la vista elegida en `rect`.
pub fn scene_view(ui: &mut egui::Ui, cx: &mut EditorCx, rect: Rect, sel_src: Option<u32>) {
    match ViewKind::from_tab(cx.view.tab) {
        ViewKind::Top => ortho(ui, cx, rect, Plane::Top, sel_src, false),
        ViewKind::Front => ortho(ui, cx, rect, Plane::Front, sel_src, false),
        ViewKind::Side => ortho(ui, cx, rect, Plane::Side, sel_src, false),
        ViewKind::Persp => persp(ui, cx, rect, sel_src, false),
        ViewKind::Quad => {
            let c = rect.center();
            let tl = Rect::from_min_max(rect.min, c);
            let tr = Rect::from_min_max(pos2(c.x, rect.min.y), pos2(rect.max.x, c.y));
            let bl = Rect::from_min_max(pos2(rect.min.x, c.y), pos2(c.x, rect.max.y));
            let br = Rect::from_min_max(c, rect.max);
            // Cada vista del panel de 4 guarda su propio encuadre (es más chica que la individual).
            ortho(ui, cx, tl.shrink(0.5), Plane::Top, sel_src, true);
            persp(ui, cx, tr.shrink(0.5), sel_src, true);
            ortho(ui, cx, bl.shrink(0.5), Plane::Front, sel_src, true);
            ortho(ui, cx, br.shrink(0.5), Plane::Side, sel_src, true);
            let p = ui.painter();
            let s = Stroke::new(1.0_f32, theme::cream_a(0.18));
            p.line_segment([pos2(c.x, rect.min.y), pos2(c.x, rect.max.y)], s);
            p.line_segment([pos2(rect.min.x, c.y), pos2(rect.max.x, c.y)], s);
        }
    }
}

// ---------------------------------------------------------------------------
// Vistas ortográficas
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Plane {
    /// Desde arriba: u = x, v = y.
    Top,
    /// Desde atrás, mirando +y: u = x, v = z.
    Front,
    /// Desde la derecha, mirando −x: u = y, v = z.
    Side,
}

impl Plane {
    /// Ejes (u, v) del plano en el punto 3D.
    pub fn uv(self, p: [f32; 3]) -> (f32, f32) {
        match self {
            Plane::Top => (p[0], p[1]),
            Plane::Front => (p[0], p[2]),
            Plane::Side => (p[1], p[2]),
        }
    }
    /// El punto `base` con sus coordenadas del plano reemplazadas por (u, v): la otra no cambia.
    pub fn with_uv(self, base: [f32; 3], u: f32, v: f32) -> [f32; 3] {
        match self {
            Plane::Top => [u, v, base[2]],
            Plane::Front => [u, base[1], v],
            Plane::Side => [base[0], u, v],
        }
    }
    fn label(self) -> &'static str {
        match self {
            Plane::Top => "Superior · X/Y",
            Plane::Front => "Frontal · X/Z",
            Plane::Side => "Lateral · Y/Z",
        }
    }
    fn axes(self) -> (&'static str, &'static str) {
        match self {
            Plane::Top => ("X", "Y"),
            Plane::Front => ("X", "Z"),
            Plane::Side => ("Y", "Z"),
        }
    }
}

/// Transformación metros (u, v) ↔ pantalla (v hacia arriba).
#[derive(Clone, Copy)]
struct Ortho {
    center: Pos2,
    scale: f32,
    origin: Vec2,
}

impl Ortho {
    fn to_screen(self, u: f32, v: f32) -> Pos2 {
        pos2(self.center.x + (u - self.origin.x) * self.scale, self.center.y - (v - self.origin.y) * self.scale)
    }
    fn to_world(self, p: Pos2) -> (f32, f32) {
        ((p.x - self.center.x) / self.scale + self.origin.x, -(p.y - self.center.y) / self.scale + self.origin.y)
    }
}

fn grid_step(scale: f32) -> f32 {
    // Líneas a ≥ 18 px: 0,5 · 1 · 2 · 5 · 10 · 20 · 50 m.
    [0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0].into_iter().find(|s| s * scale >= 18.0).unwrap_or(200.0)
}

fn major_of(step: f32) -> f32 {
    [1.0f32, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1000.0].into_iter().find(|m| *m >= step * 4.0).unwrap_or(1000.0)
}

/// Desplazamiento entre el objeto y el puntero al empezar a arrastrar: así el objeto no salta.
fn grab_offset(ui: &egui::Ui, r: &Response, obj: Pos2) -> Vec2 {
    let id = r.id.with("grab");
    if r.drag_started() {
        // Desde donde se PRESIONÓ, no desde el puntero actual: en un arrastre rápido el primer
        // cuadro del arrastre ya llega lejos, y medir desde ahí se comería el movimiento.
        let origin = ui.input(|i| i.pointer.press_origin()).or(r.interact_pointer_pos());
        let off = origin.map(|p| obj - p).unwrap_or(Vec2::ZERO);
        ui.ctx().data_mut(|d| d.insert_temp(id, off));
        return off;
    }
    ui.ctx().data(|d| d.get_temp(id)).unwrap_or(Vec2::ZERO)
}

fn select_source(cx: &mut EditorCx, tid: u32) {
    cx.ctx.selected_track = Some(tid);
    cx.ctx.selected_clip = None;
    cx.ctx.spatial_listener = false;
}

struct Item {
    tid: u32,
    name: String,
    col: Color32,
    src: Source,
    silent: bool,
}

fn items(p: &Project) -> Vec<Item> {
    sources(p).map(|(t, s)| Item { tid: t.id, name: t.name.clone(), col: t.color32(), src: s.clone(), silent: t.mute || (p.any_solo() && !t.solo) }).collect()
}

fn ortho(ui: &mut egui::Ui, cx: &mut EditorCx, rect: Rect, plane: Plane, sel_src: Option<u32>, quad: bool) {
    let id = ui.id().with(("odeon-ortho", cx.area_id, plane, quad));
    let bg = ui.interact(rect, id, Sense::click_and_drag());
    let sc = cx.project.spatial.clone();
    let now = cx.ctx.playhead;
    let len = cx.project.session_len();
    // El oyente en el cabezal (con automatización, se mueve al reproducir).
    let lis_auto = sc.listener.clone();
    let lis = lis_auto.at(now);
    let (lu, lv) = plane.uv(lis.pos);
    // Encuadre inicial (y con doble clic): la sala, el oyente y las fuentes, enteros.
    let home = {
        let mut pts: Vec<(f32, f32)> = vec![(lu, lv)];
        let [w, l, h] = sc.env.size;
        for c in [[-w / 2.0, -l / 2.0, 0.0], [w / 2.0, l / 2.0, h]] {
            pts.push(plane.uv(c));
        }
        pts.extend(sources(cx.project).map(|(_, s)| plane.uv(s.pos_at(cx.ctx.playhead))));
        let (mut a, mut b) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
        for (u, v) in pts {
            (a.0, a.1, b.0, b.1) = (a.0.min(u), a.1.min(v), b.0.max(u), b.1.max(v));
        }
        let (du, dv) = ((b.0 - a.0).max(4.0) * 1.25, (b.1 - a.1).max(4.0) * 1.25);
        let z = (rect.width() / du).min(rect.height() / dv) / PX_PER_M;
        (vec2((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5), z.clamp(0.05, 12.0))
    };
    let (mut origin, mut zoom): (Vec2, f32) = ui.ctx().data(|d| d.get_temp(id.with("state"))).unwrap_or(home);
    if bg.hovered() {
        let dy = ui.input(|i| i.smooth_scroll_delta.y);
        if dy != 0.0 {
            zoom = (zoom * (dy * 0.003).exp()).clamp(0.05, 12.0);
        }
    }
    let scale = PX_PER_M * zoom;
    if bg.dragged_by(egui::PointerButton::Secondary) || bg.dragged_by(egui::PointerButton::Middle) {
        let d = bg.drag_delta();
        origin += vec2(-d.x / scale, d.y / scale);
    }
    if bg.double_clicked() {
        (origin, zoom) = home;
    }
    ui.ctx().data_mut(|d| d.insert_temp(id.with("state"), (origin, zoom)));
    let v = Ortho { center: rect.center(), scale: PX_PER_M * zoom, origin };
    let p = ui.painter_at(rect);
    p.rect_filled(rect, CornerRadius::ZERO, theme::DEEP);

    // Cuadrícula en metros.
    let step = grid_step(v.scale);
    let major_step = major_of(step);
    let is_major = |g: f32| ((g / major_step).round() * major_step - g).abs() < step * 0.01;
    let (u0, v1) = v.to_world(rect.left_top());
    let (u1, v0) = v.to_world(rect.right_bottom());
    let (au, av) = plane.axes();
    let mut gu = (u0 / step).floor() * step;
    while gu <= u1 {
        let sx = v.to_screen(gu, 0.0).x;
        let zero = gu.abs() < step * 0.01;
        p.line_segment([pos2(sx, rect.min.y), pos2(sx, rect.max.y)], Stroke::new(1.0_f32, theme::cream_a(if zero { 0.16 } else if is_major(gu) { 0.08 } else { 0.035 })));
        if is_major(gu) {
            p.text(pos2(sx + 3.0, rect.max.y - 4.0), Align2::LEFT_BOTTOM, format!("{gu:.0} m"), FontId::proportional(9.0), theme::cream_a(0.3));
        }
        gu += step;
    }
    let mut gv = (v0 / step).floor() * step;
    while gv <= v1 {
        let sy = v.to_screen(0.0, gv).y;
        let zero = gv.abs() < step * 0.01;
        // En Frontal y Lateral, v = 0 es el piso: línea más marcada.
        let floor = zero && plane != Plane::Top;
        let stroke = if floor { Stroke::new(1.5_f32, theme::bronze_a(0.5)) } else { Stroke::new(1.0_f32, theme::cream_a(if zero { 0.16 } else if is_major(gv) { 0.08 } else { 0.035 })) };
        p.line_segment([pos2(rect.min.x, sy), pos2(rect.max.x, sy)], stroke);
        // Sin etiqueta bajo el título de la vista.
        if is_major(gv) && !zero && sy > rect.min.y + 34.0 {
            p.text(pos2(rect.min.x + 4.0, sy - 2.0), Align2::LEFT_BOTTOM, format!("{gv:.0} m"), FontId::proportional(9.0), theme::cream_a(0.3));
        }
        gv += step;
    }

    // Contorno del entorno; los ejes abiertos no se dibujan.
    let [w, l, h] = sc.env.size;
    let (eu, ev, lo_v) = match plane {
        Plane::Top => (w, l, -l / 2.0),
        Plane::Front => (w, h, 0.0),
        Plane::Side => (l, h, 0.0),
    };
    let mut title = format!("{} · {}", plane.label(), sc.env.name);
    if eu > 0.0 && ev > 0.0 {
        let r = Rect::from_two_pos(v.to_screen(-eu / 2.0, lo_v), v.to_screen(eu / 2.0, lo_v + ev));
        p.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.5_f32, theme::bronze_a(0.55)), egui::StrokeKind::Middle);
        title += &format!(" · {eu:.0} × {ev:.0} m");
    } else if eu > 0.0 && plane != Plane::Top {
        // Sin techo (patio, calle): paredes hasta donde se ve.
        for x in [-eu / 2.0, eu / 2.0] {
            let sx = v.to_screen(x, 0.0).x;
            p.line_segment([pos2(sx, v.to_screen(0.0, 0.0).y), pos2(sx, rect.min.y)], Stroke::new(1.5_f32, theme::bronze_a(0.4)));
        }
        title += " · sin techo";
    } else {
        title += " · abierto";
    }
    p.text(rect.left_top() + vec2(8.0, 6.0), Align2::LEFT_TOP, title, FontId::proportional(10.0), theme::bronze_a(0.85));
    if !sc.enabled {
        p.text(rect.center_top() + vec2(0.0, 8.0), Align2::CENTER_TOP, "Escena en bypass", FontId::proportional(11.0), theme::AMBER);
    }

    // Oyente: trayectoria si está automatizado, círculo y, si se ve en el plano, hacia dónde mira.
    if lis_auto.automated() {
        let pts: Vec<Pos2> = (0..=120)
            .map(|k| plane.uv(lis_auto.pos_at(len * k as f64 / 120.0)))
            .map(|(a, b)| v.to_screen(a, b))
            .collect();
        p.add(egui::Shape::dashed_line(&pts, Stroke::new(1.0_f32, theme::cream_a(0.45)), 5.0, 3.0));
    }
    let lp = v.to_screen(lu, lv);
    let lsel = cx.ctx.spatial_listener || sel_src.is_none();
    // Cámara de Blender mirando hacia donde mira el oyente, de tamaño fijo en pantalla.
    let shape = camera_shape(lis.pos, add(lis.pos, look_dir(lis.yaw_deg)), 26.0 / v.scale);
    let to = |w: V3| {
        let (a, b) = plane.uv(w);
        Some(v.to_screen(a, b))
    };
    let lmid = draw_camera(&p, &shape, to, theme::CREAM, lsel, 1.0).unwrap_or(lp);
    let lr = ui
        .interact(Rect::from_two_pos(lp, lmid).expand(11.0), id.with("listener"), Sense::click_and_drag())
        .on_hover_text(format!("Oyente · {:.2}, {:.2}, {:.2} m · mira a {:.0}°\nArrastra para moverlo", lis.pos[0], lis.pos[1], lis.pos[2], lis.yaw_deg));
    if lr.clicked() || lr.drag_started() {
        cx.ctx.spatial_listener = true;
    }
    if lr.dragged() {
        let off = grab_offset(ui, &lr, lp);
        if let Some(pp) = lr.interact_pointer_pos() {
            let (u, vv) = v.to_world(pp + off);
            let np = plane.with_uv(lis.pos, u, vv);
            let key = gesture_key(ui, &lr, "odeon-listener");
            cx.invoke_coalesced("core.odeon.set_listener", json!({"pos": np}), key);
        }
    }

    // Fuentes, en su posición del cabezal (con automatización, la trayectoria).
    for it in items(cx.project) {
        let col = it.col;
        if it.src.automated() {
            let pts: Vec<Pos2> = (0..=120)
                .map(|k| it.src.pos_at(len * k as f64 / 120.0))
                .map(|q| {
                    let (a, b) = plane.uv(q);
                    v.to_screen(a, b)
                })
                .collect();
            p.add(egui::Shape::line(pts, Stroke::new(1.0_f32, theme::with_a(col, 0.45))));
        }
        let q = it.src.pos_at(now);
        let (su, sv) = plane.uv(q);
        let sp = v.to_screen(su, sv);
        let rel = relation(q, &lis);
        let selected = sel_src == Some(it.tid) && !cx.ctx.spatial_listener;
        p.line_segment([lp, sp], Stroke::new(1.0_f32, theme::with_a(col, if selected { 0.6 } else { 0.25 })));
        if selected {
            let mid = lp + (sp - lp) * 0.5;
            p.text(mid + vec2(0.0, -8.0), Align2::CENTER_BOTTOM, format!("{:.2} m", rel.dist), FontId::proportional(10.0), theme::CREAM);
        }
        let a = if it.silent { 0.35 } else { 1.0 };
        p.circle_filled(sp, 8.0, theme::with_a(col, 0.85 * a));
        if selected {
            p.circle_stroke(sp, 11.0, Stroke::new(2.0_f32, theme::ORANGE));
        }
        p.text(sp + vec2(12.0, 0.0), Align2::LEFT_CENTER, &it.name, FontId::proportional(10.5), theme::cream_a(0.9 * a));
        let r = ui
            .interact(Rect::from_center_size(sp, vec2(22.0, 22.0)), id.with(("src", it.tid)), Sense::click_and_drag())
            .on_hover_text(format!("{}\n{:.2} m · azimut {:.0}° · {:.2}, {:.2}, {:.2} m\nArrastra para moverla", it.name, rel.dist, rel.azimuth, q[0], q[1], q[2]));
        if r.clicked() || r.drag_started() {
            select_source(cx, it.tid);
        }
        if r.dragged() {
            let off = grab_offset(ui, &r, sp);
            if let Some(pp) = r.interact_pointer_pos() {
                let (u, vv) = v.to_world(pp + off);
                let np = plane.with_uv(q, u, vv);
                let key = gesture_key(ui, &r, &format!("odeon-src-{}", it.tid));
                cx.invoke_coalesced("core.odeon.set_source", json!({"track": it.tid, "field": "pos", "value": np}), key);
            }
        }
    }
    if let Some(hp) = bg.hover_pos() {
        let (u, vv) = v.to_world(hp);
        p.text(rect.right_top() + vec2(-6.0, 6.0), Align2::RIGHT_TOP, format!("{au} {u:.2} · {av} {vv:.2} m · {step} m por línea"), FontId::proportional(9.5), theme::cream_a(0.45));
    }
    if bg.clicked() {
        cx.ctx.spatial_listener = true;
    }
    bg.on_hover_text("Rueda: zoom · botón derecho o central: desplazar · doble clic: encuadrar la sala, el oyente y las fuentes");
}

// ---------------------------------------------------------------------------
// Vista 3D
// ---------------------------------------------------------------------------

type V3 = [f32; 3];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn mul(a: V3, k: f32) -> V3 {
    [a[0] * k, a[1] * k, a[2] * k]
}
fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn norm(a: V3) -> V3 {
    let l = dot(a, a).sqrt().max(1e-9);
    mul(a, 1.0 / l)
}

/// Cámara orbital alrededor de `target`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Orbit {
    pub target: V3,
    /// Grados alrededor del eje vertical; 0 = detrás (mirando +y).
    pub yaw: f32,
    /// Grados sobre el horizonte.
    pub pitch: f32,
    /// Metros al objetivo.
    pub dist: f32,
}

/// Distancia mínima a la cámara para dibujar (los puntos más cerca o detrás se recortan).
const NEAR: f32 = 0.05;
/// Campo de visión vertical.
const FOV_DEG: f32 = 50.0;

impl Orbit {
    /// Encuadre inicial: desde atrás, a la izquierda y arriba, viendo toda la sala.
    pub fn framing(size: V3) -> Self {
        let [w, l, h] = size;
        let span = w.max(l).max(h).max(8.0);
        Orbit { target: [0.0, 0.0, (h * 0.35).clamp(0.5, 3.0)], yaw: -30.0, pitch: 32.0, dist: span * 1.4 }
    }
    pub fn camera(&self, rect: Rect) -> Camera {
        let (y, p) = (self.yaw.to_radians(), self.pitch.to_radians());
        let eye = add(self.target, mul([p.cos() * y.sin(), -p.cos() * y.cos(), p.sin()], self.dist));
        let f = norm(sub(self.target, eye));
        let r = norm(cross(f, [0.0, 0.0, 1.0]));
        let u = cross(r, f);
        let fl = 0.5 * rect.height().max(1.0) / (FOV_DEG.to_radians() * 0.5).tan();
        Camera { eye, f, r, u, center: rect.center(), fl }
    }
}

/// Cámara en perspectiva ya resuelta para un rectángulo de pantalla.
#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub eye: V3,
    f: V3,
    r: V3,
    u: V3,
    center: Pos2,
    /// Distancia focal en píxeles.
    pub fl: f32,
}

impl Camera {
    /// Profundidad del punto (metros a lo largo de la mirada).
    pub fn depth(&self, p: V3) -> f32 {
        dot(sub(p, self.eye), self.f)
    }
    /// Punto en pantalla; `None` si está detrás de la cámara.
    pub fn project(&self, p: V3) -> Option<Pos2> {
        let d = sub(p, self.eye);
        let z = dot(d, self.f);
        if z < NEAR {
            return None;
        }
        Some(pos2(self.center.x + dot(d, self.r) / z * self.fl, self.center.y - dot(d, self.u) / z * self.fl))
    }
    /// Rayo (origen, dirección unitaria) que pasa por el punto de pantalla.
    pub fn ray(&self, s: Pos2) -> (V3, V3) {
        let x = (s.x - self.center.x) / self.fl;
        let y = -(s.y - self.center.y) / self.fl;
        (self.eye, norm(add(self.f, add(mul(self.r, x), mul(self.u, y)))))
    }
    /// Dónde corta el rayo de pantalla al plano horizontal z = `h` (por delante de la cámara).
    pub fn on_floor(&self, s: Pos2, h: f32) -> Option<V3> {
        let (o, d) = self.ray(s);
        if d[2].abs() < 1e-6 {
            return None;
        }
        let t = (h - o[2]) / d[2];
        (t > NEAR).then(|| add(o, mul(d, t)))
    }
    /// Segmento recortado contra el plano cercano.
    pub fn segment(&self, a: V3, b: V3) -> Option<[Pos2; 2]> {
        let (za, zb) = (self.depth(a), self.depth(b));
        if za < NEAR && zb < NEAR {
            return None;
        }
        let cut = |p: V3, q: V3, zp: f32, zq: f32| add(p, mul(sub(q, p), (NEAR - zp) / (zq - zp)));
        let (a, b) = if za < NEAR { (cut(a, b, za, zb), b) } else if zb < NEAR { (a, cut(b, a, zb, za)) } else { (a, b) };
        Some([self.project(a)?, self.project(b)?])
    }
}

/// Ícono de cámara de Blender para el oyente (Issue #131): pirámide con el vértice en `at`, la boca
/// hacia `target` y un triángulo «arriba» sobre la boca. `size` = profundidad en metros.
#[derive(Clone, Copy, Debug)]
pub struct CamShape {
    pub apex: V3,
    /// Esquinas de la boca: abajo-izq., abajo-der., arriba-der., arriba-izq.
    pub base: [V3; 4],
    pub up: [V3; 3],
}

pub fn camera_shape(at: V3, target: V3, size: f32) -> CamShape {
    let d = sub(target, at);
    let f = if dot(d, d) < 1e-8 { [0.0, 1.0, 0.0] } else { norm(d) };
    let side = cross(f, [0.0, 0.0, 1.0]);
    // Mirando derecho arriba o abajo, «derecha» es +x.
    let r = if dot(side, side) < 1e-6 { [1.0, 0.0, 0.0] } else { norm(side) };
    let u = cross(r, f);
    let c = add(at, mul(f, size));
    let (hw, hh) = (size * 0.55, size * 0.36);
    let pt = |x: f32, y: f32| add(c, add(mul(r, x), mul(u, y)));
    let gap = hh * 1.15;
    CamShape { apex: at, base: [pt(-hw, -hh), pt(hw, -hh), pt(hw, hh), pt(-hw, hh)], up: [pt(-hw * 0.6, gap), pt(hw * 0.6, gap), pt(0.0, gap + hw * 0.55)] }
}

/// Dibuja la cámara con la proyección dada; devuelve el centro de la boca en pantalla (o `None`
/// si alguna parte no se puede proyectar, p. ej. detrás de la cámara 3D).
fn draw_camera(p: &egui::Painter, s: &CamShape, proj: impl Fn(V3) -> Option<Pos2>, col: Color32, selected: bool, alpha: f32) -> Option<Pos2> {
    let apex = proj(s.apex)?;
    let base: Vec<Pos2> = s.base.iter().map(|w| proj(*w)).collect::<Option<_>>()?;
    let up: Vec<Pos2> = s.up.iter().map(|w| proj(*w)).collect::<Option<_>>()?;
    let line = if selected { Stroke::new(2.0_f32, theme::ORANGE) } else { Stroke::new(1.5_f32, theme::with_a(col, 0.95 * alpha)) };
    // Caras apenas teñidas: se lee como un volumen sin tapar lo de atrás. Una cara vista de canto
    // (área casi nula en pantalla) no se rellena: egui la dibujaría con picos.
    let fill = |pts: Vec<Pos2>, c: Color32| {
        if polygon_area(&pts) > 4.0 {
            p.add(egui::Shape::convex_polygon(pts, c, Stroke::NONE));
        }
    };
    for k in 0..4 {
        fill(vec![apex, base[k], base[(k + 1) % 4]], theme::with_a(col, 0.12 * alpha));
    }
    // Aristas sueltas, no un camino cerrado: vista de canto, la boca es una línea que va y vuelve, y
    // las uniones de un camino cerrado harían picos enormes.
    for k in 0..4 {
        p.line_segment([base[k], base[(k + 1) % 4]], line);
    }
    for c in &base {
        p.line_segment([apex, *c], line);
    }
    // Visto de canto, el triángulo «arriba» es una raya: se dibuja como línea.
    if polygon_area(&up) > 4.0 {
        fill(up, theme::with_a(if selected { theme::ORANGE } else { col }, 0.9 * alpha));
    } else {
        for k in 0..3 {
            p.line_segment([up[k], up[(k + 1) % 3]], line);
        }
    }
    p.circle_filled(apex, 2.5, theme::with_a(col, alpha));
    let c = base.iter().fold(Vec2::ZERO, |m, q| m + q.to_vec2()) / 4.0;
    Some(c.to_pos2())
}

/// Hacia dónde mira el oyente (unitario, horizontal): 0° = +y, 90° = +x.
pub fn look_dir(yaw_deg: f32) -> V3 {
    let y = yaw_deg.to_radians();
    [y.sin(), y.cos(), 0.0]
}

/// Área (px²) de un polígono en pantalla.
fn polygon_area(pts: &[Pos2]) -> f32 {
    let n = pts.len();
    (0..n).map(|i| pts[i].x * pts[(i + 1) % n].y - pts[(i + 1) % n].x * pts[i].y).sum::<f32>().abs() * 0.5
}

fn line3(p: &egui::Painter, cam: &Camera, a: V3, b: V3, s: Stroke) {
    if let Some(seg) = cam.segment(a, b) {
        p.line_segment(seg, s);
    }
}

fn persp(ui: &mut egui::Ui, cx: &mut EditorCx, rect: Rect, sel_src: Option<u32>, quad: bool) {
    let id = ui.id().with(("odeon-3d", cx.area_id, quad));
    let bg = ui.interact(rect, id, Sense::click_and_drag());
    let sc = cx.project.spatial.clone();
    let home = Orbit::framing(sc.env.size);
    let mut orb: Orbit = ui.ctx().data(|d| d.get_temp(id.with("orbit"))).unwrap_or(home);
    if bg.hovered() {
        let dy = ui.input(|i| i.smooth_scroll_delta.y);
        if dy != 0.0 {
            orb.dist = (orb.dist * (-dy * 0.003).exp()).clamp(1.0, 2000.0);
        }
    }
    if bg.dragged_by(egui::PointerButton::Secondary) {
        let d = bg.drag_delta();
        // Como Blender: arrastrar a la derecha gira la escena a la derecha (la cámara va a la izquierda).
        orb.yaw = (orb.yaw - d.x * 0.4 + 540.0).rem_euclid(360.0) - 180.0;
        orb.pitch = (orb.pitch + d.y * 0.4).clamp(-5.0, 89.0);
    }
    if bg.dragged_by(egui::PointerButton::Middle) {
        let cam = orb.camera(rect);
        let d = bg.drag_delta();
        let k = orb.dist / cam.fl;
        orb.target = add(orb.target, add(mul(cam.r, -d.x * k), mul(cam.u, d.y * k)));
    }
    if bg.double_clicked() {
        orb = home;
    }
    ui.ctx().data_mut(|d| d.insert_temp(id.with("orbit"), orb));
    let cam = orb.camera(rect);
    let p = ui.painter_at(rect);
    p.rect_filled(rect, CornerRadius::ZERO, theme::DEEP);

    // Piso con cuadrícula: el de la sala o, si es abierta, alrededor del objetivo.
    let [w, l, h] = sc.env.size;
    let closed_floor = w > 0.0 && l > 0.0;
    let (hx, hy) = if closed_floor { (w / 2.0, l / 2.0) } else { (20.0, 20.0) };
    let (cx0, cy0) = if closed_floor { (0.0, 0.0) } else { ((orb.target[0] / 5.0).round() * 5.0, (orb.target[1] / 5.0).round() * 5.0) };
    let span = (2.0 * hx).max(2.0 * hy);
    let step = [0.5f32, 1.0, 2.0, 5.0, 10.0, 20.0, 50.0].into_iter().find(|s| span / s <= 40.0).unwrap_or(100.0);
    let grid = Stroke::new(1.0_f32, theme::cream_a(0.06));
    let mut g = -hx;
    while g <= hx + 1e-3 {
        line3(&p, &cam, [cx0 + g, cy0 - hy, 0.0], [cx0 + g, cy0 + hy, 0.0], grid);
        g += step;
    }
    let mut g = -hy;
    while g <= hy + 1e-3 {
        line3(&p, &cam, [cx0 - hx, cy0 + g, 0.0], [cx0 + hx, cy0 + g, 0.0], grid);
        g += step;
    }
    // Ejes en el origen: X rojo, Y verde, Z celeste (1 m).
    for (dir, col, name) in [([1.0, 0.0, 0.0], theme::RED, "X"), ([0.0, 1.0, 0.0], theme::EMERALD, "Y"), ([0.0, 0.0, 1.0], theme::SKY, "Z")] {
        line3(&p, &cam, [0.0; 3], dir, Stroke::new(1.5_f32, theme::with_a(col, 0.8)));
        if let Some(s) = cam.project(mul(dir, 1.15)) {
            p.text(s, Align2::CENTER_CENTER, name, FontId::proportional(9.0), theme::with_a(col, 0.9));
        }
    }
    // Sala en alambre: piso, y paredes y techo si es cerrada.
    let mut title = format!("3D · {}", sc.env.name);
    if closed_floor {
        let floor = [[-hx, -hy], [hx, -hy], [hx, hy], [-hx, hy]];
        let room = Stroke::new(1.5_f32, theme::bronze_a(0.6));
        let wall = Stroke::new(1.0_f32, theme::bronze_a(0.35));
        for i in 0..4 {
            let (a, b) = (floor[i], floor[(i + 1) % 4]);
            line3(&p, &cam, [a[0], a[1], 0.0], [b[0], b[1], 0.0], room);
            if h > 0.0 {
                line3(&p, &cam, [a[0], a[1], h], [b[0], b[1], h], wall);
                line3(&p, &cam, [a[0], a[1], 0.0], [a[0], a[1], h], wall);
            }
        }
        // Piso apenas teñido, si se ve entero.
        let pts: Option<Vec<Pos2>> = floor.iter().map(|c| cam.project([c[0], c[1], 0.0])).collect();
        if let Some(pts) = pts {
            p.add(egui::Shape::convex_polygon(pts, theme::bronze_a(0.04), Stroke::NONE));
        }
        title += &if h > 0.0 { format!(" · {w:.0} × {l:.0} × {h:.0} m") } else { format!(" · {w:.0} × {l:.0} m · sin techo") };
    } else {
        title += " · abierto";
    }
    p.text(rect.left_top() + vec2(8.0, 6.0), Align2::LEFT_TOP, title, FontId::proportional(10.0), theme::bronze_a(0.85));
    if !sc.enabled {
        p.text(rect.center_top() + vec2(0.0, 8.0), Align2::CENTER_TOP, "Escena en bypass", FontId::proportional(11.0), theme::AMBER);
    }

    // Objetos (oyente y fuentes), de lejos a cerca.
    let now = cx.ctx.playhead;
    let len = cx.project.session_len();
    let lis_auto = sc.listener.clone();
    let lis = lis_auto.at(now);
    if lis_auto.automated() {
        let pts: Vec<V3> = (0..=120).map(|i| lis_auto.pos_at(len * i as f64 / 120.0)).collect();
        for wnd in pts.windows(2) {
            line3(&p, &cam, wnd[0], wnd[1], Stroke::new(1.0_f32, theme::cream_a(0.45)));
        }
    }
    let its = items(cx.project);
    enum Obj {
        Listener,
        Src(usize),
    }
    let mut objs: Vec<(f32, Obj)> = vec![(cam.depth(lis.pos), Obj::Listener)];
    for (k, it) in its.iter().enumerate() {
        objs.push((cam.depth(it.src.pos_at(now)), Obj::Src(k)));
        if it.src.automated() {
            let pts: Vec<V3> = (0..=120).map(|i| it.src.pos_at(len * i as f64 / 120.0)).collect();
            for wnd in pts.windows(2) {
                line3(&p, &cam, wnd[0], wnd[1], Stroke::new(1.0_f32, theme::with_a(it.col, 0.45)));
            }
        }
    }
    objs.sort_by(|a, b| b.0.total_cmp(&a.0));
    let radius = |pt: V3| (0.22 * cam.fl / cam.depth(pt).max(NEAR)).clamp(4.0, 28.0);
    let shift = ui.input(|i| i.modifiers.shift);
    let lsel = cx.ctx.spatial_listener || sel_src.is_none();
    // Posición del oyente en pantalla (para las líneas a las fuentes).
    let lp = cam.project(lis.pos);
    for (_, o) in objs {
        let (pt, col, name, selected, silent, oid) = match &o {
            Obj::Listener => (lis.pos, theme::CREAM, "Oyente".to_string(), lsel, false, id.with("listener")),
            Obj::Src(k) => {
                let it = &its[*k];
                (it.src.pos_at(now), it.col, it.name.clone(), sel_src == Some(it.tid) && !cx.ctx.spatial_listener, it.silent, id.with(("src", it.tid)))
            }
        };
        let Some(sp) = cam.project(pt) else { continue };
        let a = if silent { 0.35 } else { 1.0 };
        // Sombra y línea al piso: dejan leer la altura.
        line3(&p, &cam, [pt[0], pt[1], 0.0], pt, Stroke::new(1.0_f32, theme::with_a(col, 0.35 * a)));
        if let Some(fp) = cam.project([pt[0], pt[1], 0.0]) {
            p.circle_filled(fp, (radius([pt[0], pt[1], 0.0]) * 0.45).max(2.0), Color32::from_black_alpha(120));
        }
        let rad = radius(pt);
        // Centro visible del objeto (en una fuente, el medio de la cámara): zona de clic.
        let mut body = sp;
        match &o {
            Obj::Listener => {
                // Cámara de Blender mirando hacia donde mira el oyente; su tamaño acompaña al de
                // las fuentes.
                let size = rad * 2.4 * cam.depth(pt).max(NEAR) / cam.fl;
                let shape = camera_shape(pt, add(pt, look_dir(lis.yaw_deg)), size);
                match draw_camera(&p, &shape, |w| cam.project(w), theme::CREAM, selected, 1.0) {
                    Some(m) => body = m,
                    None => {
                        p.circle_stroke(sp, rad, Stroke::new(1.5_f32, theme::CREAM));
                    }
                }
            }
            Obj::Src(_) => {
                if let (true, Some(lp)) = (selected, lp) {
                    p.line_segment([lp, sp], Stroke::new(1.0_f32, theme::with_a(col, 0.6)));
                    let rel = relation(pt, &lis);
                    // Debajo de la línea: arriba queda el nombre de la fuente.
                    p.text(lp + (sp - lp) * 0.5 + vec2(0.0, 8.0), Align2::CENTER_TOP, format!("{:.2} m", rel.dist), FontId::proportional(10.0), theme::CREAM);
                }
                p.circle_filled(sp, rad, theme::with_a(col, 0.85 * a));
                // Brillo: sugiere volumen (una esfera, no un disco).
                p.circle_filled(sp + vec2(-rad * 0.3, -rad * 0.3), rad * 0.3, Color32::from_white_alpha((50.0 * a) as u8));
                if selected {
                    p.circle_stroke(sp, rad + 3.0, Stroke::new(2.0_f32, theme::ORANGE));
                }
            }
        }
        p.text(sp + vec2(rad + 4.0, 0.0), Align2::LEFT_CENTER, &name, FontId::proportional(10.5), theme::cream_a(0.9 * a));
        let hit = rad.max(10.0);
        let r = ui.interact(Rect::from_two_pos(sp, body).expand(hit), oid, Sense::click_and_drag()).on_hover_text(format!("{name} · {:.2}, {:.2}, {:.2} m\nArrastra: mover sobre el piso · Mayús + arrastrar: altura", pt[0], pt[1], pt[2]));
        if r.clicked() || r.drag_started() {
            match &o {
                Obj::Listener => cx.ctx.spatial_listener = true,
                Obj::Src(k) => select_source(cx, its[*k].tid),
            }
        }
        if r.dragged() {
            let off = grab_offset(ui, &r, sp);
            let np = if shift {
                // Altura: lo que sube el puntero en pantalla, a la profundidad del objeto.
                let dz = -r.drag_delta().y * cam.depth(pt) / cam.fl;
                Some([pt[0], pt[1], (pt[2] + dz).clamp(-50.0, 50.0)])
            } else {
                r.interact_pointer_pos().and_then(|pp| cam.on_floor(pp + off, pt[2])).map(|q| [q[0], q[1], pt[2]])
            };
            if let Some(np) = np {
                match &o {
                    Obj::Listener => {
                        let key = gesture_key(ui, &r, "odeon-listener-3d");
                        cx.invoke_coalesced("core.odeon.set_listener", json!({"pos": np}), key);
                    }
                    Obj::Src(k) => {
                        let tid = its[*k].tid;
                        let key = gesture_key(ui, &r, &format!("odeon-src3d-{tid}"));
                        cx.invoke_coalesced("core.odeon.set_source", json!({"track": tid, "field": "pos", "value": np}), key);
                    }
                }
            }
        }
    }
    if bg.clicked() {
        cx.ctx.spatial_listener = true;
    }
    bg.on_hover_text("Botón derecho: girar · central: desplazar · rueda: acercar · doble clic: encuadre inicial\nArrastrar un objeto: moverlo sobre el piso · Mayús + arrastrar: altura");
}
