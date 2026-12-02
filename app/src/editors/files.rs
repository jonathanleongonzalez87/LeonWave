//! Archivos y Marcadores: medios de la sesión, marcadores del archivo activo y la tarjeta
//! que explica el modo de edición actual.

use eframe::egui::{self, pos2, vec2, Align2, CornerRadius, FontId, RichText, Sense, Stroke, StrokeKind};
use serde_json::json;

use crate::api::{Editor, EditorCx, Request};
use crate::core::context::EditMode;
use crate::core::dsp::fmt_time;
use crate::theme;

pub struct FilesEditor;

fn tab(ui: &mut egui::Ui, label: &str, on: bool, w: f32) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(w, 30.0), Sense::click());
    let p = ui.painter();
    p.text(r.center(), Align2::CENTER_CENTER, label, FontId::proportional(12.0), if on || resp.hovered() { theme::CREAM } else { theme::GRAY300 });
    p.line_segment([pos2(r.min.x, r.max.y - 1.0), pos2(r.max.x, r.max.y - 1.0)], Stroke::new(2.0, if on { theme::ORANGE } else { egui::Color32::TRANSPARENT }));
    resp.clicked()
}

impl Editor for FilesEditor {
    fn ui(&self, ui: &mut egui::Ui, cx: &mut EditorCx) {
        let project = cx.project;
        let full = ui.available_rect_before_wrap();
        ui.painter().rect_filled(full, CornerRadius::ZERO, theme::CARBON);
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        let w = (full.width() / 2.0).floor();
        ui.horizontal(|ui| {
            if tab(ui, "Archivos", cx.view.tab == 0, w) {
                cx.view.tab = 0;
            }
            if tab(ui, "Marcadores", cx.view.tab == 1, w) {
                cx.view.tab = 1;
            }
        });
        ui.painter().line_segment([pos2(full.min.x, full.min.y + 30.0), pos2(full.max.x, full.min.y + 30.0)], Stroke::new(1.0, theme::cream_a(0.1)));
        ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
        let card_h = 92.0;
        let list_h = (ui.available_height() - card_h - 8.0).max(40.0);
        egui::ScrollArea::vertical().id_salt(("files", cx.area_id)).max_height(list_h).auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                if cx.view.tab == 0 {
                    ui.horizontal(|ui| {
                        theme::section(ui, "Medios de sesión");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add(egui::Label::new(RichText::new("+ Importar").size(11.0).color(theme::ORANGE)).sense(Sense::click())).on_hover_text("Importar audio: WAV, MP3, FLAC, OGG, M4A/AAC, AIFF").clicked() {
                                cx.requests.push(Request::Import);
                            }
                        });
                    });
                    for f in &project.files {
                        let active = f.id == cx.ctx.active_file;
                        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click_and_drag());
                        let p = ui.painter();
                        if active {
                            p.rect_filled(r, CornerRadius::same(8), theme::with_a(theme::SURFACE, 0.8));
                            p.rect_stroke(r, CornerRadius::same(8), Stroke::new(1.0, theme::orange_a(0.4)), StrokeKind::Inside);
                        } else if resp.hovered() {
                            p.rect_filled(r, CornerRadius::same(8), theme::SURFACE);
                        }
                        p.rect_filled(egui::Rect::from_min_size(pos2(r.min.x + 8.0, r.center().y - 12.0), vec2(8.0, 24.0)), CornerRadius::same(2), f.color32());
                        let pt = p.with_clip_rect(egui::Rect::from_min_max(r.min, pos2(r.max.x - 40.0, r.max.y)).intersect(p.clip_rect()));
                        pt.text(pos2(r.min.x + 24.0, r.min.y + 15.0), Align2::LEFT_CENTER, &f.name, FontId::proportional(12.0), theme::CREAM);
                        let info = format!("{:.0}kHz · {} · {}{}", f.sample_rate as f32 / 1000.0, if f.stereo { "Estéreo" } else { "Mono" }, fmt_time(f.duration()), if cx.ctx.file_dirty(f) { " · modificado" } else { "" });
                        pt.text(pos2(r.min.x + 24.0, r.min.y + 31.0), Align2::LEFT_CENTER, info, FontId::proportional(10.0), theme::GRAY300);
                        if resp.hovered() {
                            p.text(pos2(r.max.x - 8.0, r.center().y), Align2::RIGHT_CENTER, "Abrir", FontId::proportional(10.0), theme::ORANGE);
                        }
                        if resp.drag_started() {
                            egui::DragAndDrop::set_payload(ui.ctx(), crate::api::MediaDrag { file: f.id, name: f.name.clone() });
                        }
                        let resp = resp.on_hover_text("Clic: activar · Doble clic: abrir en Edición de Onda · Clic derecho: más");
                        if resp.clicked() {
                            if cx.ctx.active_file != f.id {
                                cx.ctx.active_file = f.id;
                                if cx.ctx.mode == EditMode::Destructive {
                                    cx.ctx.selection = (0.0, 0.0);
                                    cx.ctx.playhead = 0.0;
                                }
                            }
                        }
                        if resp.double_clicked() {
                            cx.requests.push(Request::OpenWorkspaceMode(EditMode::Destructive));
                        }
                        resp.context_menu(|ui| {
                            if ui.button("Abrir en Edición de Onda").clicked() {
                                cx.ctx.active_file = f.id;
                                cx.requests.push(Request::OpenWorkspaceMode(EditMode::Destructive));
                                ui.close_menu();
                            }
                            if ui.button("Insertar en la pista seleccionada (cabezal)").clicked() {
                                cx.invoke("core.mt.add_clip", json!({"file": f.id}));
                                ui.close_menu();
                            }
                        });
                        ui.add_space(2.0);
                    }
                } else {
                    ui.horizontal(|ui| {
                        theme::section(ui, "Marcadores de tiempo");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add(egui::Label::new(RichText::new("+ Marcador").size(11.0).color(theme::ORANGE)).sense(Sense::click())).clicked() {
                                cx.invoke("core.wave.add_marker", json!({}));
                            }
                        });
                    });
                    match project.file(cx.ctx.active_file) {
                        Some(f) if !f.markers.is_empty() => {
                            for m in &f.markers {
                                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
                                let p = ui.painter();
                                p.rect_filled(r, CornerRadius::same(4), if resp.hovered() { theme::SURFACE } else { theme::with_a(theme::SURFACE, 0.6) });
                                p.text(pos2(r.min.x + 8.0, r.center().y), Align2::LEFT_CENTER, &m.name, FontId::proportional(11.5), theme::BRONZE);
                                p.text(pos2(r.max.x - 8.0, r.center().y), Align2::RIGHT_CENTER, fmt_time(m.time), FontId::proportional(11.0), theme::GRAY300);
                                if resp.clicked() {
                                    cx.ctx.playhead = m.time;
                                }
                                ui.add_space(2.0);
                            }
                        }
                        _ => {
                            ui.label(RichText::new("Este archivo no tiene marcadores. Usa «+ Marcador» (M) en el cabezal.").size(11.0).color(theme::GRAY300));
                        }
                    }
                }
            });
        });
        // Tarjeta del modo actual
        egui::Frame::new().inner_margin(egui::Margin::same(8)).show(ui, |ui| {
            egui::Frame::new().fill(theme::GRAPHITE900).stroke(Stroke::new(1.0, theme::cream_a(0.1))).corner_radius(CornerRadius::same(12)).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let (badge, col, desc) = match cx.ctx.mode {
                    EditMode::Destructive => ("MODO DESTRUCTIVO", theme::ORANGE, "Altera directamente las muestras del archivo activo. Ideal para limpieza, cortes exactos y normalización."),
                    EditMode::NonDestructive => ("NO DESTRUCTIVO", theme::BRONZE, "Mezcla clips, ajusta volúmenes y aplica procesos sin modificar los archivos originales."),
                };
                ui.horizontal(|ui| {
                    ui.label(RichText::new(badge).size(11.0).strong().color(col));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.label(RichText::new("PCM 24b").size(10.5).color(theme::GRAY300)));
                });
                ui.label(RichText::new(desc).size(10.5).color(theme::GRAY300));
            });
        });
    }
}
