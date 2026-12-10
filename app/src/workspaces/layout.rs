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

/// Grupos del selector de paneles (por función) con los editores del núcleo que contienen, en orden.
pub const PANEL_GROUPS: [(&str, &[&str]); 5] = [("Edición", &["waveform", "multitrack", "files"]), ("Mezcla", &["mixer", "effects"]), ("Video", &["video"]), ("Diseño sonoro", &["kratos", "odeon"]), ("Sistema", &["inspector", "console", "addons"])];

/// Parte final del id de un editor (`core.editors.waveform` → `waveform`).
pub fn short_id(id: &str) -> &str {
    id.rsplit('.').next().unwrap_or(id)
}

/// Ícono de un editor en el selector de paneles.
pub fn panel_icon(id: &str, core: bool) -> Icon {
    if !core {
        return if id.contains("spectrum") { Icon::Spectrum } else { Icon::Puzzle };
    }
    match short_id(id) {
        "waveform" => Icon::Wave,
        "multitrack" => Icon::Tracks,
        "files" => Icon::Folder,
        "mixer" => Icon::Mixer,
        "effects" => Icon::Rack,
        "video" => Icon::Film,
        "inspector" => Icon::Info,
        "console" => Icon::Terminal,
        "kratos" => Icon::Bolt,
        _ => Icon::Puzzle,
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
        // Selector de panel: menú en columnas agrupadas por función (como el selector de editores de Blender).
        let pick_id = ui.id().with(("editor-pick", area.id));
        let pick = hui.add_sized([(header.width() - 130.0).clamp(70.0, 180.0), 20.0], egui::Button::new(RichText::new(format!("{current}  ▾")).size(11.5).color(theme::CREAM)).truncate());
        if pick.clicked() {
            hui.memory_mut(|m| m.toggle_popup(pick_id));
        }
        egui::popup::popup_below_widget(&hui, pick_id, &pick, egui::PopupCloseBehavior::CloseOnClick, |ui| {
            ui.set_min_width(200.0);
            ui.horizontal_top(|ui| {
                let cur = def.as_ref().map(|d| d.id.as_str());
                let mut column = |ui: &mut egui::Ui, title: &str, items: Vec<(&crate::core::registry::EditorDef, Option<usize>)>| {
                    ui.vertical(|ui| {
                        ui.set_min_width(180.0);
                        ui.label(RichText::new(title.to_uppercase()).size(9.5).color(theme::GRAY300));
                        ui.add_space(4.0);
                        for (e, _) in items {
                            // Fila plana: ícono + nombre, sin recuadro; se resalta al pasar el ratón o si es el panel actual.
                            let (rect, resp) = ui.allocate_exact_size(vec2(180.0, 24.0), Sense::click());
                            let on = cur == Some(e.id.as_str());
                            if on {
                                ui.painter().rect_filled(rect, CornerRadius::same(4), theme::orange_a(0.85));
                            } else if resp.hovered() {
                                ui.painter().rect_filled(rect, CornerRadius::same(4), theme::GRAPHITE700);
                            }
                            let col = if on { theme::CARBON } else if resp.hovered() { theme::CREAM } else { theme::GRAY300 };
                            theme::paint_icon(ui.painter(), Rect::from_center_size(pos2(rect.min.x + 14.0, rect.center().y), vec2(16.0, 16.0)), panel_icon(&e.id, matches!(e.owner, Owner::Core(_))), col);
                            ui.painter().text(pos2(rect.min.x + 30.0, rect.center().y), egui::Align2::LEFT_CENTER, &e.label, egui::FontId::proportional(12.0), if on { theme::CARBON } else { theme::CREAM });
                            if resp.clicked() {
                                env.actions.push(AreaAction::SetEditor(area.id, e.id.clone()));
                            }
                        }
                    });
                };
                for (title, ids) in PANEL_GROUPS {
                    let items: Vec<_> = ids.iter().filter_map(|short| env.registry.editors.iter().find(|e| matches!(e.owner, Owner::Core(_)) && short_id(&e.id) == *short).map(|e| (e, None::<usize>))).collect();
                    if !items.is_empty() {
                        column(ui, title, items);
                        ui.separator();
                    }
                }
                // Addons: una columna por addon.
                let mut owners: Vec<String> = vec![];
                for e in env.registry.editors.iter() {
                    if !matches!(e.owner, Owner::Core(_)) && !owners.contains(&e.owner.label()) {
                        owners.push(e.owner.label());
                    }
                }
                for o in owners {
                    let items: Vec<_> = env.registry.editors.iter().filter(|e| !matches!(e.owner, Owner::Core(_)) && e.owner.label() == o).map(|e| (e, None)).collect();
                    column(ui, &format!("Addon · {o}"), items);
                    ui.separator();
                }
            });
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
