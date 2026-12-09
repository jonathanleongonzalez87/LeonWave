//! Dibujo del árbol de áreas: divisores arrastrables, cabecera con selector de editor,
//! dividir/unir/intercambiar/maximizar, y aislamiento de fallos de cada editor.

use std::panic::{catch_unwind, AssertUnwindSafe};

use eframe::egui::{self, pos2, vec2, Align, CornerRadius, CursorIcon, Layout, Rect, RichText, Sense, Stroke, StrokeKind, UiBuilder};

use super::{Area, Dir, Node, Workspace};
use crate::addons::host::AddonHost;
use crate::api::{AddonAction, EditorCx, Owner, Request};
use crate::core::caches::Caches;
use crate::core::context::AppContext;
use crate::core::events::EventLog;
use crate::core::history::History;
use crate::core::meters::Meters;
use crate::core::project::Project;
use crate::core::registry::Registry;
use crate::theme::{self, Icon};

pub const HEADER_H: f32 = 26.0;
const GAP: f32 = 4.0;
const MIN_RATIO: f32 = 0.06;

#[derive(Clone, Debug)]
pub enum AreaAction {
    Split(u32, Dir),
    Join(u32),
    SwapStart(u32),
    SwapWith(u32),
    SetEditor(u32, String),
    Maximize(u32),
}

pub struct Env<'a> {
    pub project: &'a Project,
    pub ctx: &'a mut AppContext,
    pub registry: &'a Registry,
    pub host: &'a AddonHost,
    pub log: &'a EventLog,
    pub history: &'a History,
    pub caches: &'a mut Caches,
    pub meters: &'a Meters,
    pub requests: &'a mut Vec<Request>,
    pub actions: Vec<AreaAction>,
    pub faults: Vec<(Owner, String)>,
    pub swap_source: Option<u32>,
    pub hovered_area: Option<(u32, String)>,
    pub can_join: bool,
}

pub fn draw(ui: &mut egui::Ui, ws: &mut Workspace, env: &mut Env) {
    let rect = ui.available_rect_before_wrap();
    ui.allocate_rect(rect, Sense::hover());
    env.can_join = matches!(ws.root, Node::Split { .. });
    // Pantalla completa de video: solo el editor, sin cabecera ni marcos.
    if let Some(m) = env.ctx.video_fullscreen {
        if let Some(area) = ws.root.leaf_mut(m) {
            draw_area(ui, rect, area, env, true, true);
            return;
        }
        env.ctx.video_fullscreen = None;
    }
    if let Some(m) = ws.maximized {
        if let Some(area) = ws.root.leaf_mut(m) {
            draw_area(ui, rect, area, env, true, false);
            return;
        }
        ws.maximized = None;
    }
    draw_node(ui, rect, &mut ws.root, env);
}

fn draw_node(ui: &mut egui::Ui, rect: Rect, node: &mut Node, env: &mut Env) {
    match node {
        Node::Leaf(area) => draw_area(ui, rect, area, env, false, false),
        Node::Split { dir, ratio, a, b } => {
            let (ra, rs, rb) = match dir {
                Dir::Horizontal => {
                    let x = rect.min.x + (rect.width() - GAP) * *ratio;
                    (Rect::from_min_max(rect.min, pos2(x, rect.max.y)), Rect::from_min_max(pos2(x, rect.min.y), pos2(x + GAP, rect.max.y)), Rect::from_min_max(pos2(x + GAP, rect.min.y), rect.max))
                }
                Dir::Vertical => {
                    let y = rect.min.y + (rect.height() - GAP) * *ratio;
                    (Rect::from_min_max(rect.min, pos2(rect.max.x, y)), Rect::from_min_max(pos2(rect.min.x, y), pos2(rect.max.x, y + GAP)), Rect::from_min_max(pos2(rect.min.x, y + GAP), rect.max))
                }
            };
            draw_node(ui, ra, a, env);
            draw_node(ui, rb, b, env);
            let id = ui.id().with(("splitter", a.max_id(), b.max_id(), *dir == Dir::Horizontal));
            let resp = ui.interact(rs, id, Sense::drag());
            let cursor = if *dir == Dir::Horizontal { CursorIcon::ResizeHorizontal } else { CursorIcon::ResizeVertical };
            if resp.hovered() || resp.dragged() {
                ui.ctx().set_cursor_icon(cursor);
            }
            if resp.dragged() {
                if let Some(p) = resp.interact_pointer_pos() {
                    let r = match dir {
                        Dir::Horizontal => (p.x - rect.min.x) / rect.width().max(1.0),
                        Dir::Vertical => (p.y - rect.min.y) / rect.height().max(1.0),
                    };
                    *ratio = r.clamp(MIN_RATIO, 1.0 - MIN_RATIO);
                }
            }
            let col = if resp.hovered() || resp.dragged() { theme::orange_a(0.7) } else { theme::DEEP };
            ui.painter().rect_filled(rs, CornerRadius::ZERO, col);
        }
    }
}

fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        s.to_string()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "pánico sin mensaje".into()
    }
}

fn draw_area(ui: &mut egui::Ui, rect: Rect, area: &mut Area, env: &mut Env, maximized: bool, bare: bool) {
    let header = Rect::from_min_max(rect.min, pos2(rect.max.x, rect.min.y + if bare { 0.0 } else { HEADER_H }));
    let content = Rect::from_min_max(pos2(rect.min.x, header.max.y), rect.max);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::ZERO, theme::GRAPHITE900);
    if !bare {
        painter.rect_filled(header, CornerRadius::ZERO, theme::CARBON);
    }
    if !bare {
        painter.line_segment([pos2(header.min.x, header.max.y - 0.5), pos2(header.max.x, header.max.y - 0.5)], Stroke::new(1.0, theme::cream_a(0.10)));
    }

    let def = env.registry.editor(&area.editor).cloned();
    if ui.rect_contains_pointer(rect) {
        env.hovered_area = Some((area.id, def.as_ref().map(|d| d.id.clone()).unwrap_or_default()));
    }

    // ---- Cabecera: selector de editor + acciones del área ----
    if !bare {
        let mut hui = ui.new_child(UiBuilder::new().max_rect(header.shrink2(vec2(6.0, 3.0))).layout(Layout::left_to_right(Align::Center)).id_salt(("area-head", area.id)));
        hui.set_clip_rect(header);
        let current = def.as_ref().map(|d| d.label.clone()).unwrap_or_else(|| format!("! {}", area.editor));
        egui::ComboBox::from_id_salt(("editor-pick", area.id))
            .selected_text(RichText::new(current).size(11.5).color(theme::CREAM))
            .width((header.width() - 130.0).clamp(70.0, 180.0))
            .truncate()
            .show_ui(&mut hui, |ui| {
                let mut last_core = true;
                for e in env.registry.editors.iter() {
                    let is_core = matches!(e.owner, Owner::Core(_));
                    if !is_core && last_core {
                        ui.separator();
                        ui.label(RichText::new("ADDONS").size(9.5).color(theme::GRAY300));
                    }
                    last_core = is_core;
                    let txt = if is_core { e.label.clone() } else { format!("{}  · {}", e.label, e.owner.label()) };
                    if ui.selectable_label(def.as_ref().map(|d| d.id == e.id).unwrap_or(false), txt).clicked() {
                        env.actions.push(AreaAction::SetEditor(area.id, e.id.clone()));
                    }
                }
            });
        if let Some(d) = &def {
            if let Owner::Addon(a) = &d.owner {
                theme::pill(&mut hui, &format!("addon · {a}"), theme::SKY);
            }
        }
        hui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if env.can_join && !maximized && theme::mini_icon_button(ui, Icon::Close, "Unir con el área vecina (cerrar esta)", false).clicked() {
                env.actions.push(AreaAction::Join(area.id));
            }
            if theme::mini_icon_button(ui, Icon::Maximize, "Maximizar / restaurar (Ctrl+Espacio)", maximized).clicked() {
                env.actions.push(AreaAction::Maximize(area.id));
            }
            if !maximized {
                let swapping = env.swap_source == Some(area.id);
                if theme::mini_icon_button(ui, Icon::Swap, "Intercambiar con otra área: luego haz clic en la otra", swapping).clicked() {
                    env.actions.push(AreaAction::SwapStart(area.id));
                }
                if theme::mini_icon_button(ui, Icon::SplitV, "Dividir arriba / abajo", false).clicked() {
                    env.actions.push(AreaAction::Split(area.id, Dir::Vertical));
                }
                if theme::mini_icon_button(ui, Icon::SplitH, "Dividir lado a lado", false).clicked() {
                    env.actions.push(AreaAction::Split(area.id, Dir::Horizontal));
                }
            }
        });
    }

    // ---- Contenido del editor ----
    let mut cui = ui.new_child(UiBuilder::new().max_rect(content).layout(Layout::top_down(Align::Min)).id_salt(("area-body", area.id)));
    cui.set_clip_rect(content.intersect(ui.clip_rect()));
    match def {
        Some(d) => {
            let mut cx = EditorCx {
                project: env.project,
                ctx: &mut *env.ctx,
                view: &mut area.view,
                registry: env.registry,
                host: env.host,
                log: env.log,
                history: env.history,
                caches: &mut *env.caches,
                meters: env.meters,
                requests: &mut *env.requests,
                area_id: area.id,
            };
            let editor = d.editor.clone();
            let res = catch_unwind(AssertUnwindSafe(|| editor.ui(&mut cui, &mut cx)));
            if let Err(p) = res {
                env.faults.push((d.owner.clone(), format!("el editor {} falló: {}", d.id, panic_text(p.as_ref()))));
            }
        }
        None => missing_editor(&mut cui, area, env),
    }

    // ---- Modo intercambio: clic en otra área ----
    if let Some(src) = env.swap_source {
        if src != area.id {
            let resp = ui.interact(rect, ui.id().with(("swap-target", area.id)), Sense::click());
            let p = ui.painter_at(rect);
            p.rect_filled(rect, CornerRadius::ZERO, theme::orange_a(if resp.hovered() { 0.22 } else { 0.08 }));
            p.rect_stroke(rect.shrink(1.0), CornerRadius::ZERO, Stroke::new(2.0, theme::ORANGE), StrokeKind::Inside);
            p.text(rect.center(), egui::Align2::CENTER_CENTER, "Clic para intercambiar aquí", egui::FontId::proportional(14.0), theme::CREAM);
            if resp.clicked() {
                env.actions.push(AreaAction::SwapWith(area.id));
            }
        }
    }
}

/// Un área puede apuntar a un editor que ya no está (addon desactivado o con fallo).
/// En vez de romper la sala, se muestra esto y se ofrece reactivarlo o elegir otro.
fn missing_editor(ui: &mut egui::Ui, area: &Area, env: &mut Env) {
    ui.add_space(24.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new("Editor no disponible").size(15.0).color(theme::AMBER));
        ui.label(RichText::new(&area.editor).monospace().size(11.0).color(theme::GRAY300));
        let addon = area.editor.strip_prefix("addon.").and_then(|r| r.split('.').next()).map(|s| s.to_string());
        if let Some(a) = addon {
            if let Some(e) = env.host.entries.iter().find(|e| e.manifest.id == a) {
                ui.label(format!("Lo aporta el addon «{}» ({}).", e.manifest.name, e.status_label()));
                if theme::button(ui, "Activar el addon", true).clicked() {
                    env.requests.push(Request::Addon(AddonAction::Enable(a.clone())));
                }
            } else {
                ui.label("Ningún addon instalado lo aporta.");
            }
        }
        ui.add_space(6.0);
        ui.label(RichText::new("O elige otro editor en el selector de arriba.").color(theme::GRAY300));
    });
}
