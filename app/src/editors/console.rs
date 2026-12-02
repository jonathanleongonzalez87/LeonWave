//! Consola: registro de eventos, historial de deshacer (clic para volver a un punto),
//! lista de operadores (ejecutables) y una línea de comandos para probar operadores y addons:
//!   core.wave.normalize {"target_db": -3}

use eframe::egui::{self, RichText};
use serde_json::Value;

use crate::api::{Editor, EditorCx, Request};
use crate::core::events::LogKind;
use crate::theme;

pub struct ConsoleEditor;

impl Editor for ConsoleEditor {
    fn ui(&self, ui: &mut egui::Ui, cx: &mut EditorCx) {
        egui::Frame::new().inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
            ui.horizontal(|ui| {
                for (i, t) in ["Registro", "Historial", "Operadores"].iter().enumerate() {
                    if ui.selectable_label(cx.view.tab == i as u8, RichText::new(*t).size(11.5)).clicked() {
                        cx.view.tab = i as u8;
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if cx.view.tab == 0 && ui.small_button("Limpiar").clicked() {
                        cx.requests.push(Request::ClearLog);
                    }
                    ui.label(RichText::new(format!("{} operadores · {} atajos · {} pasos de deshacer", cx.registry.operators.len(), cx.registry.keymap.len(), cx.history.undo.len())).size(10.0).color(theme::GRAY300));
                });
            });
        });
        // Línea de comandos al pie
        let cmd_h = 30.0;
        let avail = ui.available_height() - cmd_h;
        egui::ScrollArea::vertical().id_salt(("console", cx.area_id, cx.view.tab)).max_height(avail.max(20.0)).auto_shrink([false, false]).stick_to_bottom(cx.view.tab == 0).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin::symmetric(8, 0)).show(ui, |ui| match cx.view.tab {
                0 => {
                    for e in cx.log.entries.iter() {
                        let col = match e.kind {
                            LogKind::Info => theme::GRAY300,
                            LogKind::Op => theme::CREAM,
                            LogKind::Warn => theme::AMBER,
                            LogKind::Error => theme::RED,
                            LogKind::Addon => theme::SKY,
                        };
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(format!("{:>7.2}s", e.t)).monospace().size(10.5).color(theme::GRAY500));
                            ui.label(RichText::new(&e.text).size(11.0).color(col));
                        });
                    }
                }
                1 => {
                    ui.label(RichText::new("Haz clic en un paso para volver a ese punto. Los pasos rehechos aparecen en gris.").size(10.5).color(theme::GRAY300));
                    ui.label(RichText::new("· Estado inicial").size(11.0).color(theme::GRAY300));
                    let n = cx.history.undo.len();
                    for (i, e) in cx.history.undo.iter().enumerate() {
                        let last = i + 1 == n;
                        let txt = RichText::new(format!("{}{}", if last { "> " } else { "  " }, e.label)).size(11.5).color(if last { theme::ORANGE } else { theme::CREAM });
                        if ui.add(egui::Label::new(txt).sense(egui::Sense::click())).on_hover_text("Deshacer hasta aquí").clicked() && !last {
                            cx.requests.push(Request::UndoSteps(n - 1 - i));
                        }
                    }
                    for e in cx.history.redo.iter().rev() {
                        ui.label(RichText::new(format!("  {}", e.label)).size(11.5).color(theme::GRAY500));
                    }
                }
                _ => {
                    egui::Grid::new(("ops", cx.area_id)).num_columns(4).striped(true).spacing([10.0, 3.0]).show(ui, |ui| {
                        let registry = cx.registry;
                    for o in registry.operators.values() {
                            let ok = o.poll.as_ref().map(|p| p(cx.project, cx.ctx).is_ok()).unwrap_or(true);
                            ui.label(RichText::new(&o.id).monospace().size(10.5).color(if o.owner.addon_id().is_some() { theme::SKY } else { theme::CREAM }));
                            ui.label(RichText::new(&o.label).size(11.0));
                            ui.label(RichText::new(o.shortcut.map(|s| s.label()).unwrap_or_default()).size(10.5).color(theme::BRONZE));
                            if ui.add_enabled(ok, egui::Button::new(RichText::new("Ejecutar").size(10.5))).clicked() {
                                cx.invoke(&o.id, Value::Object(Default::default()));
                            }
                            ui.end_row();
                        }
                    });
                    let aliases = &cx.registry.aliases;
                    if !aliases.is_empty() {
                        ui.add_space(6.0);
                        theme::section(ui, "Alias (ids viejos que siguen funcionando)");
                        for (k, v) in aliases {
                            ui.label(RichText::new(format!("{k}  ->  {v}")).monospace().size(10.5).color(theme::GRAY300));
                        }
                    }
                }
            });
        });
        let id = ui.id().with("cmdline");
        let mut text: String = ui.ctx().data(|d| d.get_temp(id)).unwrap_or_default();
        egui::Frame::new().fill(theme::DEEP).inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(">").color(theme::ORANGE).monospace());
                let r = ui.add(egui::TextEdit::singleline(&mut text).hint_text("operador {\"arg\": valor}   ej. core.wave.amplify {\"gain_db\": -3}").desired_width(f32::INFINITY).font(egui::TextStyle::Monospace));
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    let t = text.trim();
                    if !t.is_empty() {
                        let (op, rest) = t.split_once(char::is_whitespace).unwrap_or((t, ""));
                        let args = if rest.trim().is_empty() { Ok(Value::Object(Default::default())) } else { serde_json::from_str::<Value>(rest.trim()) };
                        match args {
                            Ok(a) => cx.invoke(op, a),
                            Err(e) => cx.toast(format!("Argumentos JSON inválidos: {e}")),
                        }
                        text.clear();
                        r.request_focus();
                    }
                }
            });
        });
        ui.ctx().data_mut(|d| d.insert_temp(id, text));
    }
}
