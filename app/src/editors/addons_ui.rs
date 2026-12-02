//! Gestor de Addons: ciclo de vida completo dentro de un área más.
//! Experimental -> En pruebas -> Aprobado -> Núcleo (con alias y migración de datos).

use eframe::egui::{self, CornerRadius, RichText, Stroke};

use crate::addons::host::{Source, Status};
use crate::api::{AddonAction, Editor, EditorCx, Owner, Request, Stage};
use crate::theme;

pub struct AddonsEditor;

fn act(cx: &mut EditorCx, a: AddonAction) {
    cx.requests.push(Request::Addon(a));
}

impl Editor for AddonsEditor {
    fn ui(&self, ui: &mut egui::Ui, cx: &mut EditorCx) {
        let host = cx.host;
        let registry = cx.registry;
        egui::ScrollArea::vertical().id_salt(("addons", cx.area_id)).auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("ADDONS").size(12.0).strong().color(theme::CREAM));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::button(ui, "Recargar carpeta", false).on_hover_text("Lee de nuevo addons/*/manifest.json y recarga en caliente los que cambiaron").clicked() {
                            act(cx, AddonAction::Reload);
                        }
                    });
                });
                ui.horizontal_wrapped(|ui| {
                    for (i, s) in [Stage::Experimental, Stage::Testing, Stage::Approved, Stage::Core].iter().enumerate() {
                        if i > 0 {
                            ui.label(RichText::new("->").color(theme::GRAY500));
                        }
                        theme::pill(ui, s.label(), stage_color(*s));
                    }
                });
                let dirs: Vec<String> = host.disk_dirs.iter().map(|d| d.display().to_string()).collect();
                ui.label(RichText::new(if dirs.is_empty() { "Carpeta de addons: ninguna encontrada (crea «addons/» junto al programa)".to_string() } else { format!("Carpeta(s) de addons: {}", dirs.join(" · ")) }).size(10.0).color(theme::GRAY500));
                ui.add_space(6.0);

                for e in host.entries.iter() {
                    let id = e.manifest.id.clone();
                    let owner = e.owner();
                    egui::Frame::new().fill(theme::SURFACE).stroke(Stroke::new(1.0, if e.is_active() { theme::orange_a(0.35) } else { theme::cream_a(0.1) })).corner_radius(CornerRadius::same(10)).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(&e.manifest.name).size(13.0).strong().color(theme::CREAM));
                            ui.label(RichText::new(format!("v{}", e.manifest.version)).size(10.5).color(theme::GRAY300));
                            theme::pill(ui, e.stage.label(), stage_color(e.stage));
                            let (st, col) = match &e.status {
                                Status::Active => ("Activo", theme::EMERALD),
                                Status::Inactive => ("Inactivo", theme::GRAY300),
                                Status::Failed(_) => ("No se pudo activar", theme::AMBER),
                                Status::Faulted(_) => ("Aislado por fallo", theme::RED),
                            };
                            theme::pill(ui, st, col);
                            theme::pill(ui, match e.source { Source::Builtin => "integrado", Source::Disk(_) => "desde disco" }, theme::GRAY300);
                        });
                        ui.label(RichText::new(format!("{} · {} · {}", e.namespace(), e.manifest.author, if e.promoted { "dueño: núcleo" } else { "dueño: addon" })).monospace().size(10.0).color(theme::GRAY500));
                        if !e.manifest.description.is_empty() {
                            ui.label(RichText::new(&e.manifest.description).size(11.0).color(theme::GRAY300));
                        }
                        if let Status::Failed(m) | Status::Faulted(m) = &e.status {
                            ui.label(RichText::new(m).size(11.0).color(theme::RED));
                        }
                        // Permisos
                        if !e.manifest.permissions.is_empty() {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("Permisos:").size(10.5).color(theme::GRAY300));
                                for p in &e.manifest.permissions {
                                    let mut on = e.granted.contains(p);
                                    if ui.checkbox(&mut on, RichText::new(p.label()).size(10.5)).on_hover_text("Conceder o retirar (se aplica al reactivar)").changed() {
                                        act(cx, AddonAction::Grant(id.clone(), *p, on));
                                    }
                                }
                            });
                        }
                        for w in &e.warnings {
                            ui.label(RichText::new(format!("! {w}")).size(10.5).color(theme::AMBER));
                        }
                        // Acciones
                        ui.horizontal_wrapped(|ui| {
                            if e.is_active() {
                                if theme::button(ui, "Desactivar", false).clicked() {
                                    act(cx, AddonAction::Disable(id.clone()));
                                }
                            } else {
                                let missing = e.missing_permissions();
                                let label = if missing.is_empty() { "Activar".to_string() } else { format!("Conceder {} permiso(s) y activar", missing.len()) };
                                if theme::button(ui, &label, true).clicked() {
                                    for p in missing {
                                        act(cx, AddonAction::Grant(id.clone(), p, true));
                                    }
                                    act(cx, AddonAction::Enable(id.clone()));
                                }
                            }
                            match e.stage {
                                Stage::Experimental => {
                                    if theme::button(ui, "Pasar a pruebas", false).clicked() {
                                        act(cx, AddonAction::SetStage(id.clone(), Stage::Testing));
                                    }
                                }
                                Stage::Testing => {
                                    if theme::button(ui, "Aprobar", false).on_hover_text("Requiere: activo, sin fallos y sin conflictos").clicked() {
                                        act(cx, AddonAction::SetStage(id.clone(), Stage::Approved));
                                    }
                                }
                                Stage::Approved => {
                                    if theme::button(ui, "Promover a núcleo", true).on_hover_text("Se registra como core.<id>; los ids addon.<id>.* quedan como alias y sus datos se migran").clicked() {
                                        act(cx, AddonAction::Promote(id.clone()));
                                    }
                                }
                                Stage::Core => {
                                    if e.promoted && theme::button(ui, "Revertir a addon", false).clicked() {
                                        act(cx, AddonAction::Demote(id.clone()));
                                    }
                                }
                            }
                        });
                        let items = registry.items_of(&owner);
                        let conflicts: Vec<_> = registry.conflicts.iter().filter(|c| c.owner == owner).collect();
                        if !items.is_empty() || !conflicts.is_empty() {
                            egui::CollapsingHeader::new(RichText::new(format!("Lo que registra ({})", items.len())).size(11.0)).id_salt(("addon-items", &id, cx.area_id)).show(ui, |ui| {
                                for it in items {
                                    ui.label(RichText::new(it).monospace().size(10.5).color(theme::GRAY300));
                                }
                                for c in conflicts {
                                    ui.label(RichText::new(format!("conflicto de {}: {}", c.kind, c.detail)).size(10.5).color(theme::AMBER));
                                }
                            });
                        }
                    });
                    ui.add_space(6.0);
                }

                ui.add_space(6.0);
                theme::section(ui, "Módulos del núcleo (misma API)");
                for (name, m) in host.core.iter() {
                    let man = m.manifest();
                    let n = registry.items_of(&Owner::Core(name.clone())).len();
                    ui.label(RichText::new(format!("core.{name}  ·  {}  ·  {n} elementos", man.name)).size(11.0).color(theme::GRAY300));
                }
            });
        });
    }
}

fn stage_color(s: Stage) -> egui::Color32 {
    match s {
        Stage::Experimental => theme::AMBER,
        Stage::Testing => theme::SKY,
        Stage::Approved => theme::EMERALD,
        Stage::Core => theme::BRONZE,
    }
}
