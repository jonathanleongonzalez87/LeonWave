//! Inspector / Propiedades: muestra y edita lo seleccionado según el contexto (archivo y
//! selección en modo destructivo; clip y pista en multipista) y los paneles de addons.

use eframe::egui::{self, RichText};
use serde_json::json;

use super::multitrack::gesture_key;
use crate::api::{Editor, EditorCx, Owner};
use crate::core::context::EditMode;
use crate::core::dsp::{fader_db, fmt_db, fmt_time, lin_to_db};
use crate::theme;

pub struct InspectorEditor;

fn row(ui: &mut egui::Ui, k: &str, v: impl Into<RichText>) {
    ui.label(RichText::new(k).size(11.0).color(theme::GRAY300));
    ui.label(v.into());
    ui.end_row();
}

impl Editor for InspectorEditor {
    fn ui(&self, ui: &mut egui::Ui, cx: &mut EditorCx) {
        let project = cx.project;
        egui::ScrollArea::vertical().id_salt(("insp", cx.area_id)).auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                match cx.ctx.mode {
                    EditMode::Destructive => {
                        theme::section(ui, "Archivo activo");
                        if let Some(f) = project.file(cx.ctx.active_file) {
                            let peaks = cx.caches.peaks(f);
                            let pk = peaks.max_l.iter().chain(peaks.max_r.iter()).chain(peaks.min_l.iter()).chain(peaks.min_r.iter()).fold(0.0f32, |a, v| a.max(v.abs()));
                            egui::Grid::new(("insp-file", cx.area_id)).num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
                                row(ui, "Nombre", RichText::new(&f.name).color(theme::CREAM));
                                row(ui, "Formato", format!("{} Hz · {} · 32-bit float en memoria", f.sample_rate, if f.stereo { "Estéreo" } else { "Mono" }));
                                row(ui, "Duración", fmt_time(f.duration()));
                                row(ui, "Muestras", format!("{}", f.len()));
                                row(ui, "Pico", format!("{:.2} dBFS", lin_to_db(pk as f64)));
                                row(ui, "Estado", if cx.ctx.file_dirty(f) { RichText::new("Modificado").color(theme::AMBER) } else { RichText::new("Sin cambios") });
                            });
                            ui.add_space(8.0);
                            theme::section(ui, "Selección");
                            let dur = f.duration();
                            let (mut a, mut b) = cx.ctx.sel_sorted();
                            egui::Grid::new(("insp-sel", cx.area_id)).num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
                                ui.label(RichText::new("Inicio").size(11.0).color(theme::GRAY300));
                                let r1 = ui.add(egui::DragValue::new(&mut a).range(0.0..=dur).speed(0.01).max_decimals(3).suffix(" s"));
                                ui.end_row();
                                ui.label(RichText::new("Fin").size(11.0).color(theme::GRAY300));
                                let r2 = ui.add(egui::DragValue::new(&mut b).range(0.0..=dur).speed(0.01).max_decimals(3).suffix(" s"));
                                ui.end_row();
                                if r1.changed() || r2.changed() {
                                    cx.ctx.selection = (a, b.max(a));
                                }
                                row(ui, "Duración", fmt_time((b - a).max(0.0)));
                                ui.label(RichText::new("Cabezal").size(11.0).color(theme::GRAY300));
                                let mut ph = cx.ctx.playhead;
                                if ui.add(egui::DragValue::new(&mut ph).range(0.0..=dur).speed(0.01).max_decimals(3).suffix(" s")).changed() {
                                    cx.ctx.playhead = ph;
                                }
                                ui.end_row();
                            });
                            ui.horizontal(|ui| {
                                if theme::button(ui, "Seleccionar todo", false).clicked() {
                                    cx.ctx.selection = (0.0, dur);
                                }
                                if theme::button(ui, "Quitar selección", false).clicked() {
                                    cx.ctx.selection = (cx.ctx.playhead, cx.ctx.playhead);
                                }
                            });
                        } else {
                            ui.label("Sin archivo activo");
                        }
                    }
                    EditMode::NonDestructive => {
                        theme::section(ui, "Clip seleccionado");
                        match cx.ctx.selected_clip.and_then(|(t, c)| project.clip(t, c).map(|cl| (t, cl.clone()))) {
                            Some((tid, c)) => {
                                egui::Grid::new(("insp-clip", cx.area_id)).num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
                                    row(ui, "Título", RichText::new(&c.title).color(theme::CREAM));
                                    row(ui, "Fuente", project.file(c.file).map(|f| f.name.clone()).unwrap_or_default());
                                    ui.label(RichText::new("Inicio").size(11.0).color(theme::GRAY300));
                                    let mut st = c.start;
                                    let r = ui.add(egui::DragValue::new(&mut st).range(0.0..=project.session_len()).speed(0.02).max_decimals(2).suffix(" s"));
                                    if r.changed() {
                                        let key = gesture_key(ui, &r, &format!("insp-start-{}", c.id));
                                        cx.invoke_coalesced("core.mt.move_clip", json!({"track": tid, "clip": c.id, "start": st, "free": true}), key);
                                    }
                                    ui.end_row();
                                    row(ui, "Duración", fmt_time(c.len));
                                    ui.label(RichText::new("Ganancia").size(11.0).color(theme::GRAY300));
                                    let mut g = if c.gain <= 0.0 { -96.0 } else { lin_to_db(c.gain as f64) };
                                    let r = ui.add(egui::DragValue::new(&mut g).range(-96.0..=24.0).speed(0.1).max_decimals(1).suffix(" dB"));
                                    if r.changed() {
                                        let key = gesture_key(ui, &r, &format!("insp-gain-{}", c.id));
                                        cx.invoke_coalesced("core.mt.set_clip", json!({"track": tid, "clip": c.id, "gain_db": g}), key);
                                    }
                                    ui.end_row();
                                    for (lab, field, val) in [("Fundido entrada", "fade_in", c.fade_in), ("Fundido salida", "fade_out", c.fade_out)] {
                                        ui.label(RichText::new(lab).size(11.0).color(theme::GRAY300));
                                        let mut v = val;
                                        let r = ui.add(egui::DragValue::new(&mut v).range(0.0..=c.len).speed(0.02).max_decimals(2).suffix(" s"));
                                        if r.changed() {
                                            let key = gesture_key(ui, &r, &format!("insp-{field}-{}", c.id));
                                            let mut args = json!({"track": tid, "clip": c.id});
                                            args[field] = json!(v);
                                            cx.invoke_coalesced("core.mt.set_clip", args, key);
                                        }
                                        ui.end_row();
                                    }
                                });
                                ui.horizontal(|ui| {
                                    if theme::button(ui, "Dividir en el cabezal", false).clicked() {
                                        cx.invoke("core.mt.split", json!({"track": tid, "clip": c.id}));
                                    }
                                    if theme::button(ui, "Quitar", false).clicked() {
                                        cx.invoke("core.mt.delete_clip", json!({"track": tid, "clip": c.id}));
                                    }
                                });
                            }
                            None => {
                                ui.label(RichText::new("Haz clic en un clip de la Multipista.").size(11.0).color(theme::GRAY300));
                            }
                        }
                        ui.add_space(8.0);
                        theme::section(ui, "Pista");
                        match cx.ctx.selected_track.and_then(|t| project.track(t)) {
                            Some(t) => {
                                egui::Grid::new(("insp-trk", cx.area_id)).num_columns(2).spacing([10.0, 4.0]).show(ui, |ui| {
                                    ui.label(RichText::new("Nombre").size(11.0).color(theme::GRAY300));
                                    let nid = ui.id().with(("trk-name", t.id));
                                    let mut name: String = ui.ctx().data(|d| d.get_temp(nid)).unwrap_or_else(|| t.name.clone());
                                    let r = ui.text_edit_singleline(&mut name);
                                    if r.changed() {
                                        ui.ctx().data_mut(|d| d.insert_temp(nid, name.clone()));
                                    }
                                    if r.lost_focus() && name != t.name && !name.trim().is_empty() {
                                        cx.invoke("core.mt.set_track", json!({"track": t.id, "field": "name", "value": name.trim()}));
                                        ui.ctx().data_mut(|d| d.remove::<String>(nid));
                                    }
                                    ui.end_row();
                                    row(ui, "Volumen", fmt_db(fader_db(t.vol)));
                                    row(ui, "Paneo", format!("{:.0}", t.pan));
                                    row(ui, "Clips", format!("{}", t.clips.len()));
                                });
                            }
                            None => {
                                ui.label(RichText::new("Haz clic en la cabecera de una pista.").size(11.0).color(theme::GRAY300));
                            }
                        }
                    }
                }
                // Timecode SMPTE: tasa, inicio de sesión y salto a un código
                ui.add_space(8.0);
                theme::section(ui, "Código de tiempo");
                {
                    use crate::core::timecode as tcm;
                    let rate = project.frame_rate;
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Cuadros").size(11.0).color(theme::GRAY300));
                        egui::ComboBox::from_id_salt(("insp-fps", cx.area_id)).selected_text(format!("{} fps", rate.label())).show_ui(ui, |ui| {
                            for r in tcm::ALL_RATES {
                                if ui.selectable_label(r == rate, format!("{} fps", r.label())).clicked() && r != rate {
                                    cx.invoke("core.transport.set_timecode", json!({"fps": r.label()}));
                                }
                            }
                        });
                    });
                    let area = cx.area_id;
                    let text_field = |ui: &mut egui::Ui, id: &str, label: &str, current: String, hint: &str| -> Option<String> {
                        let nid = ui.id().with((id, area));
                        let mut v: String = ui.ctx().data(|d| d.get_temp(nid)).unwrap_or_else(|| current.clone());
                        let mut out = None;
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(label).size(11.0).color(theme::GRAY300));
                            let r = ui.add(egui::TextEdit::singleline(&mut v).desired_width(100.0).font(egui::TextStyle::Monospace).hint_text(hint));
                            if r.changed() {
                                ui.ctx().data_mut(|d| d.insert_temp(nid, v.clone()));
                            }
                            if r.lost_focus() {
                                out = Some(v.clone());
                                ui.ctx().data_mut(|d| d.remove::<String>(nid));
                            }
                        });
                        out
                    };
                    if let Some(t) = text_field(ui, "tc-start", "Inicio de sesión", rate.format(project.tc_start), "01:00:00:00") {
                        if t != rate.format(project.tc_start) {
                            cx.invoke("core.transport.set_timecode", json!({"start": t}));
                        }
                    }
                    if let Some(t) = text_field(ui, "tc-goto", "Ir a", String::new(), "HH:MM:SS:FF") {
                        if !t.trim().is_empty() {
                            cx.invoke("core.transport.goto_timecode", json!({"tc": t}));
                        }
                    }
                    ui.horizontal(|ui| {
                        let mut tc = cx.ctx.show_timecode;
                        if ui.checkbox(&mut tc, "Contador y regla en timecode").changed() {
                            cx.invoke("core.transport.time_display", json!({}));
                        }
                    });
                    let mut sf = cx.ctx.snap_frames;
                    if ui.checkbox(&mut sf, "Ajuste magnético por cuadro").changed() {
                        cx.invoke("core.transport.snap_frames", json!({}));
                    }
                }
                // Paneles aportados por addons
                for pd in cx.registry.panels_for("inspector") {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        theme::section(ui, &pd.label);
                        let c = if matches!(pd.owner, Owner::Core(_)) { theme::BRONZE } else { theme::SKY };
                        theme::pill(ui, &pd.owner.label(), c);
                    });
                    let draw = pd.draw.clone();
                    ui.push_id(&pd.id, |ui| {
                        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| draw(ui, cx))).is_err() {
                            cx.toast(format!("El panel {} falló", pd.id));
                        }
                    });
                }
            });
        });
    }
}
