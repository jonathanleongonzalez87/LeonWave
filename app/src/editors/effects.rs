//! Bastidor de Efectos: cadena de efectos, procesos rápidos (los mismos operadores que el
//! menú Efectos), ganancia de salida y paneles que aportan los addons (espacio "efectos").

use eframe::egui::{self, CornerRadius, RichText, Stroke};
use serde_json::json;

use super::multitrack::gesture_key;
use crate::api::{Editor, EditorCx, Owner};
use crate::core::context::EditMode;
use crate::theme;

pub struct EffectsEditor;

fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(theme::SURFACE)
        .stroke(Stroke::new(1.0, theme::cream_a(0.1)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

fn quick(ui: &mut egui::Ui, title: &str, sub: &str, w: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 40.0), egui::Sense::click());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(8), if resp.hovered() { theme::GRAPHITE700 } else { theme::SURFACE });
    p.rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0, theme::cream_a(0.1)), egui::StrokeKind::Inside);
    p.text(rect.min + egui::vec2(8.0, 12.0), egui::Align2::LEFT_CENTER, title, egui::FontId::proportional(11.5), theme::CREAM);
    p.text(rect.min + egui::vec2(8.0, 28.0), egui::Align2::LEFT_CENTER, sub, egui::FontId::proportional(10.0), theme::GRAY300);
    resp
}

impl Editor for EffectsEditor {
    fn ui(&self, ui: &mut egui::Ui, cx: &mut EditorCx) {
        let project = cx.project;
        let destructive = cx.ctx.mode == EditMode::Destructive;
        egui::Frame::new().inner_margin(egui::Margin::same(10)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("BASTIDOR DE EFECTOS").size(11.0).strong().color(theme::CREAM));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if destructive {
                        theme::pill(ui, "Directo (Destructivo)", theme::ORANGE);
                    } else {
                        theme::pill(ui, "Inserción (Tiempo Real)", theme::BRONZE);
                    }
                });
            });
        });
        egui::ScrollArea::vertical().id_salt(("fx-scroll", cx.area_id)).auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 0)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                for (i, s) in project.fx_slots.iter().enumerate() {
                    card(ui, |ui| {
                        ui.horizontal(|ui| {
                            let mut on = s.enabled;
                            if ui.checkbox(&mut on, "").changed() {
                                cx.invoke("core.mt.fx_toggle", json!({"slot": i}));
                            }
                            ui.vertical(|ui| {
                                ui.label(RichText::new(&s.name).size(11.5).color(theme::CREAM));
                                ui.label(RichText::new(&s.detail).size(10.0).color(theme::GRAY300));
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(RichText::new(if s.enabled { "ON" } else { "OFF" }).color(if s.enabled { theme::BRONZE } else { theme::GRAY500 }));
                            });
                        });
                    });
                }
                ui.add_space(4.0);
                ui.separator();
                theme::section(ui, "Procesos rápidos");
                let w = ((ui.available_width() - 6.0) / 2.0).max(60.0);
                let sel_clip = cx.ctx.selected_clip.is_some();
                let items: [(&str, &str, &str, &str); 4] = [
                    ("Normalizar", "-1.0 dBFS", "core.wave.normalize", "core.mt.clip_normalize"),
                    ("Fade In", "Lineal de 0 a 100 %", "core.wave.fade_in", "core.mt.clip_fade_in"),
                    ("Fade Out", "Lineal de 100 a 0 %", "core.wave.fade_out", "core.mt.clip_fade_out"),
                    ("Silenciar", "-∞ dB", "core.wave.silence", "core.mt.clip_silence"),
                ];
                for row in items.chunks(2) {
                    ui.horizontal(|ui| {
                        for (t, sub, d, nd) in row {
                            if quick(ui, t, sub, w).clicked() {
                                if destructive {
                                    cx.invoke(d, json!({}));
                                } else if sel_clip {
                                    cx.invoke(nd, json!({}));
                                } else {
                                    cx.toast("Selecciona un clip: en Multipista los procesos son no destructivos");
                                }
                            }
                        }
                    });
                }
                if destructive {
                    ui.horizontal(|ui| {
                        if quick(ui, "Amplificar", "+3 dB (141.25 %)", w).clicked() {
                            cx.invoke("core.wave.amplify", json!({"gain_db": 3.0}));
                        }
                        if quick(ui, "Invertir", "Al revés en el tiempo", w).clicked() {
                            cx.invoke("core.wave.reverse", json!({}));
                        }
                    });
                }
                ui.add_space(4.0);
                theme::section(ui, "Loudness (LUFS)");
                card(ui, |ui| {
                    let presets = &crate::core::loudness::PRESETS;
                    let cur = cx.ctx.loudness_preset.min(presets.len() - 1);
                    egui::ComboBox::from_id_salt("loudness-preset").width(ui.available_width()).selected_text(format!("{} · {:.0} LUFS", presets[cur].name, presets[cur].lufs)).show_ui(ui, |ui| {
                        for (i, p) in presets.iter().enumerate() {
                            ui.selectable_value(&mut cx.ctx.loudness_preset, i, format!("{} · {:.0} LUFS", p.name, p.lufs));
                        }
                    });
                    let preset = presets[cx.ctx.loudness_preset.min(presets.len() - 1)];
                    ui.add_space(4.0);
                    if let Some((name, m)) = &cx.ctx.loudness {
                        let v = |x: Option<f64>, u: &str| x.map_or("—".to_string(), |x| format!("{x:.1} {u}"));
                        let tp = if m.true_peak_db.is_finite() { format!("{:.1} dBTP", m.true_peak_db) } else { "—".into() };
                        ui.label(RichText::new(name).size(10.0).color(theme::GRAY300));
                        for (k, val) in [("Integrado", v(m.integrated, "LUFS")), ("Momentáneo máx.", v(m.momentary_max, "LUFS")), ("Corto plazo máx.", v(m.short_term_max, "LUFS")), ("Rango (LRA)", v(m.lra, "LU")), ("True peak", tp)] {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(k).size(10.5).color(theme::GRAY300));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.label(RichText::new(val).size(11.0).strong().color(theme::CREAM));
                                });
                            });
                        }
                        if let Some(i) = m.integrated {
                            let ok = (i - preset.lufs).abs() <= 1.0 && m.true_peak_db <= preset.tp_max;
                            ui.label(RichText::new(if ok { "Cumple el objetivo" } else { "No cumple el objetivo" }).size(10.5).color(if ok { theme::BRONZE } else { theme::ORANGE }));
                        }
                    } else {
                        ui.label(RichText::new("Mide el archivo (o la mezcla en Multipista) contra la norma BS.1770-4.").size(10.0).color(theme::GRAY300));
                    }
                    ui.add_space(4.0);
                    let w = ((ui.available_width() - 6.0) / 2.0).max(60.0);
                    ui.horizontal(|ui| {
                        if quick(ui, "Medir", "Análisis offline", w).clicked() {
                            cx.invoke("core.wave.loudness_measure", json!({}));
                        }
                        if quick(ui, "Normalizar", "Al objetivo", w).clicked() {
                            cx.invoke("core.wave.loudness_normalize", json!({}));
                        }
                    });
                    if cx.ctx.loudness.is_some() && quick(ui, "Exportar informe", "Texto (.txt)", ui.available_width()).clicked() {
                        if let Some(path) = rfd::FileDialog::new().add_filter("Informe de texto", &["txt"]).set_file_name("informe_loudness.txt").save_file() {
                            cx.invoke("core.wave.loudness_report", json!({"path": path.to_string_lossy()}));
                        }
                    }
                });
                ui.add_space(4.0);
                egui::Frame::new().fill(theme::GRAPHITE900).stroke(Stroke::new(1.0, theme::cream_a(0.1))).corner_radius(CornerRadius::same(10)).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Ganancia de Salida").size(11.0).color(theme::GRAY300));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(format!("{:+.1} dB", project.out_gain_db)).strong().color(theme::ORANGE));
                        });
                    });
                    let mut g = project.out_gain_db;
                    ui.spacing_mut().slider_width = ui.available_width();
                    let resp = ui.add(egui::Slider::new(&mut g, -24.0..=12.0).step_by(0.5).show_value(false));
                    if resp.changed() {
                        let key = gesture_key(ui, &resp, "out-gain");
                        cx.invoke_coalesced("core.mt.set_master", json!({"out_gain_db": g}), key);
                    }
                });
                // Paneles de addons
                let panels = cx.registry.panels_for("efectos");
                for pd in panels {
                    ui.add_space(4.0);
                    card(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&pd.label).size(11.5).strong().color(theme::CREAM));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let c = if matches!(pd.owner, Owner::Core(_)) { theme::BRONZE } else { theme::SKY };
                                theme::pill(ui, &pd.owner.label(), c);
                            });
                        });
                        ui.push_id(&pd.id, |ui| {
                            let draw = pd.draw.clone();
                            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| draw(ui, cx)));
                            if res.is_err() {
                                if let Owner::Addon(a) = &pd.owner {
                                    cx.requests.push(crate::api::Request::Addon(crate::api::AddonAction::Disable(a.clone())));
                                }
                                cx.toast(format!("El panel {} falló y se desactivó su addon", pd.id));
                            }
                        });
                    });
                }
                ui.add_space(10.0);
            });
        });
    }
}
