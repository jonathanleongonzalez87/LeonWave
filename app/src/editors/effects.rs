//! Bastidor de Efectos: cadena de efectos, procesos rápidos (los mismos operadores que el
//! menú Efectos), ganancia de salida y paneles que aportan los addons (espacio "efectos").

use eframe::egui::{self, CornerRadius, RichText, Stroke};
use serde_json::json;

use super::multitrack::gesture_key;
use crate::api::{Editor, EditorCx, Owner};
use crate::core::context::EditMode;
use crate::core::context::FxScope;
use crate::core::scifilter::{self, SciDesign, SciKind, SciParams};
use crate::core::fftfilter::{self, FftParams};
use crate::core::fx::{self, BandKind, FxTarget, CompParams, DeessMode, DeesserParams, EqParams, FxParams, GateMode, GateParams, LimiterParams, NotchParams, GraphicParams};
use crate::theme;

pub struct EffectsEditor;

fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    card_rect(ui, add).0
}

/// Tarjeta del bastidor; devuelve también su rectángulo (para arrastrar y soltar).
fn card_rect<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> (R, egui::Rect) {
    let r = egui::Frame::new()
        .fill(theme::SURFACE)
        .stroke(Stroke::new(1.0, theme::cream_a(0.1)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        });
    (r.inner, r.response.rect)
}

/// Submenús por categoría de «Agregar Efecto» (solo efectos de pila, nunca procesos). Las
/// categorías que aún no tienen efectos se ven apagadas con su Issue. Devuelve la clave elegida.
pub fn effect_menu(ui: &mut egui::Ui) -> Option<&'static str> {
    use crate::core::catalog::{self, Category, Kind};
    ui.set_min_width(220.0);
    let mut pick = None;
    for c in Category::ALL.into_iter().filter(|c| c.has_effects()) {
        let items: Vec<_> = catalog::of(c, Kind::Effect).collect();
        if items.is_empty() {
            ui.add_enabled(false, egui::Button::new(c.label())).on_disabled_hover_text(format!("Próximamente · Issue #{}", c.issue()));
            continue;
        }
        ui.menu_button(c.label(), |ui| {
            ui.set_min_width(200.0);
            for e in items {
                if ui.button(e.name).on_hover_text(e.desc).clicked() {
                    pick = Some(e.key);
                    ui.close_menu();
                }
            }
        });
    }
    pick
}

/// Cabecera de Multipista: de quién es la cadena que se ve (Clip · Pista · Master) y, si es de una
/// pista con el botón FX apagado, el aviso para encenderlo.
fn chain_header(ui: &mut egui::Ui, cx: &mut EditorCx, tgt: FxTarget) {
    let p = cx.project;
    let clip = cx.ctx.selected_clip.filter(|&(t, c)| p.clip(t, c).is_some());
    let track = clip.map(|(t, _)| t).or(cx.ctx.selected_track).filter(|&t| p.track(t).is_some());
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        let tabs = [
            ("Clip", matches!(tgt, FxTarget::Clip(..)), clip.is_some(), FxScope::Auto, "Efectos del clip seleccionado: sobre su audio, antes de su ganancia y fundidos"),
            ("Pista", matches!(tgt, FxTarget::Track(_)), track.is_some(), FxScope::Track, "Efectos de la pista: antes de su volumen y paneo"),
            ("Master", tgt == FxTarget::Master, true, FxScope::Master, "Efectos del bus master: antes del fader master"),
        ];
        for (label, on, ok, scope, tip) in tabs {
            let r = ui.add_enabled(ok, egui::SelectableLabel::new(on, RichText::new(label).size(11.0)));
            let r = if ok { r.on_hover_text(tip) } else { r.on_disabled_hover_text(format!("Selecciona un {} para ver su cadena", label.to_lowercase())) };
            if r.clicked() {
                cx.ctx.fx_scope = scope;
            }
        }
    });
    ui.label(RichText::new(p.chain_label(tgt)).size(11.0).strong().color(theme::CREAM));
    if let FxTarget::Track(tid) = tgt {
        if let Some(t) = p.track(tid) {
            if !t.fx && !t.fx_slots.is_empty() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Las inserciones de la pista están en bypass (botón FX).").size(10.0).color(theme::ORANGE));
                    if ui.small_button("Encender FX").clicked() {
                        cx.invoke("core.mt.set_track", json!({"track": tid, "field": "fx", "value": true}));
                    }
                });
            }
        }
    }
}

/// Un efecto del bastidor: su lugar en la pila y de quién es la pila (master, pista o clip).
#[derive(Clone, Copy, Debug, Hash)]
struct Slot {
    i: usize,
    tgt: FxTarget,
}

impl Slot {
    /// Argumentos de un operador del bastidor para este efecto: {"slot", "track"?, "clip"?} + `extra`.
    fn a(&self, extra: serde_json::Value) -> serde_json::Value {
        let mut v = target_args(self.tgt);
        v["slot"] = json!(self.i);
        if let (Some(o), serde_json::Value::Object(e)) = (v.as_object_mut(), extra) {
            o.extend(e);
        }
        v
    }
    /// Clave de gesto (deshacer): distinta para cada efecto de cada cadena.
    fn key(&self) -> String {
        format!("fx{:?}-{}", self.tgt, self.i)
    }
}

/// Argumentos que eligen la cadena en los operadores: {} (master), {"track"} o {"track", "clip"}.
pub fn target_args(t: FxTarget) -> serde_json::Value {
    match t {
        FxTarget::Master => json!({}),
        FxTarget::Track(tid) => json!({"track": tid}),
        FxTarget::Clip(tid, cid) => json!({"track": tid, "clip": cid}),
    }
}

/// Lugar de inserción (0..=n) para el puntero en `y`: antes de la primera tarjeta cuyo centro queda debajo.
fn drop_slot(rects: &[egui::Rect], y: f32) -> usize {
    rects.iter().take_while(|r| r.center().y < y).count()
}

/// Posición final (la de `fx_move`) de la tarjeta `from` soltada con el puntero en `y`.
pub(crate) fn drop_target(rects: &[egui::Rect], from: usize, y: f32) -> usize {
    let k = drop_slot(rects, y);
    if k > from {
        k - 1
    } else {
        k
    }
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
        // Al cambiar la selección, el Bastidor vuelve a seguirla (clip → pista → master).
        let sel = (cx.ctx.selected_track, cx.ctx.selected_clip);
        if sel != cx.ctx.fx_scope_sel {
            cx.ctx.fx_scope_sel = sel;
            cx.ctx.fx_scope = FxScope::Auto;
        }
        let tgt = cx.ctx.fx_target(project);
        let no_slots = Vec::new();
        let slots = project.chain(tgt).unwrap_or(&no_slots);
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
            if !destructive {
                chain_header(ui, cx, tgt);
            }
        });
        egui::ScrollArea::vertical().id_salt(("fx-scroll", cx.area_id)).auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 0)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                // Pila de efectos (como los modificadores de Blender): «Agregar Efecto» y una tarjeta por efecto.
                ui.menu_button(RichText::new("+  Agregar Efecto").size(11.5).strong().color(theme::CREAM), |ui| {
                    if let Some(key) = effect_menu(ui) {
                        let mut a = target_args(tgt);
                        a["kind"] = json!(key);
                        cx.invoke("core.mt.fx_add", a);
                    }
                })
                .response
                .on_hover_text("Agrega un efecto al final de la pila; se procesan de arriba hacia abajo");
                if slots.is_empty() {
                    ui.label(RichText::new("El bastidor está vacío. Agrega un efecto: se procesan en orden, de arriba hacia abajo.").size(10.0).color(theme::GRAY300));
                }
                let n = slots.len();
                // Arrastrar y soltar: clic sostenido sobre el nombre de una tarjeta y moverla.
                let mut rects = Vec::with_capacity(n);
                let (mut dragging, mut dropped) = (None, None);
                for (i, s) in slots.iter().enumerate() {
                    let sl = Slot { i, tgt };
                    let (_, rect) = card_rect(ui, |ui| {
                        ui.horizontal(|ui| {
                            let mut on = s.enabled;
                            if ui.checkbox(&mut on, "").on_hover_text("Activar o poner en bypass (preescucha)").changed() {
                                cx.invoke("core.mt.fx_toggle", sl.a(json!({})));
                            }
                            let head = ui
                                .vertical(|ui| {
                                    // No seleccionables: si no, el clic sostenido selecciona el texto en vez de arrastrar.
                                    ui.add(egui::Label::new(RichText::new(&s.name).size(11.5).color(if s.enabled { theme::CREAM } else { theme::GRAY300 })).selectable(false));
                                    ui.add(egui::Label::new(RichText::new(s.detail()).size(10.0).color(theme::GRAY300)).selectable(false));
                                })
                                .response;
                            let grip = ui.interact(head.rect, egui::Id::new(("fx-drag", cx.area_id, tgt, i)), egui::Sense::drag());
                            if grip.dragged() {
                                dragging = Some(i);
                                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                            } else if grip.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
                            }
                            if grip.drag_stopped() {
                                dropped = Some(i);
                            }
                            grip.on_hover_text("Arrastra para cambiar el orden de la pila");
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                                if theme::icon_button(ui, theme::Icon::Close, "Quitar del bastidor", false, theme::GRAY300).clicked() {
                                    cx.invoke("core.mt.fx_remove", sl.a(json!({})));
                                }
                                ui.menu_button(RichText::new("···").strong().color(theme::GRAY300), |ui| {
                                    ui.set_min_width(170.0);
                                    let apply = ui.add_enabled(destructive, egui::Button::new("Aplicar"));
                                    let apply = if destructive {
                                        apply.on_hover_text("Escribe el efecto en el archivo (selección o todo) y lo quita de la pila")
                                    } else {
                                        apply.on_disabled_hover_text("Solo en Edición de Onda: escribe en el archivo")
                                    };
                                    if apply.clicked() {
                                        cx.invoke("core.wave.fx_apply", sl.a(json!({})));
                                        ui.close_menu();
                                    }
                                    ui.separator();
                                    if ui.button("Duplicar").clicked() {
                                        cx.invoke("core.mt.fx_duplicate", sl.a(json!({})));
                                        ui.close_menu();
                                    }
                                    if ui.add_enabled(i > 0, egui::Button::new("Subir")).clicked() {
                                        cx.invoke("core.mt.fx_move", sl.a(json!({"delta": -1})));
                                        ui.close_menu();
                                    }
                                    if ui.add_enabled(i + 1 < n, egui::Button::new("Bajar")).clicked() {
                                        cx.invoke("core.mt.fx_move", sl.a(json!({"delta": 1})));
                                        ui.close_menu();
                                    }
                                    if ui.button("Restablecer valores").clicked() {
                                        cx.invoke("core.mt.fx_reset", sl.a(json!({})));
                                        ui.close_menu();
                                    }
                                    ui.separator();
                                    if ui.button("Quitar").clicked() {
                                        cx.invoke("core.mt.fx_remove", sl.a(json!({})));
                                        ui.close_menu();
                                    }
                                });
                            });
                        });
                        // Menos sangría: el bastidor suele ser una columna angosta.
                        ui.spacing_mut().indent = 6.0;
                        egui::CollapsingHeader::new(RichText::new("Parámetros").size(10.5).color(theme::GRAY300)).id_salt(("fx-params", cx.area_id, tgt, i, s.name.as_str())).show(ui, |ui| {
                            match &s.params {
                                FxParams::Eq(eq) => eq_ui(ui, cx, sl, eq, s.enabled),
                                FxParams::Dehum(p) => dehum_ui(ui, cx, sl, p, s.enabled),
                                FxParams::Adaptive(p) => {
                                    ui.label(RichText::new("Para diálogo: lo que suena parejo más de un segundo y medio se toma por ruido.").size(10.0).color(theme::GRAY300));
                                    param_rows(ui, cx, sl, &[("Reducir", "reduction_db", p.reduction_db, fx::ADAPT_REDUCTION_RANGE, " dB", false), ("Sensibilidad", "sensitivity", p.sensitivity, fx::ADAPT_SENSITIVITY_RANGE, "", false)]);
                                }
                                FxParams::Dereverb(p) => {
                                    ui.label(RichText::new("Ajusta «Cola» a lo que dura el eco de la sala.").size(10.0).color(theme::GRAY300));
                                    param_rows(ui, cx, sl, &[("Cola", "t60_s", p.t60_s, fx::DEREVERB_T60_RANGE, " s", false), ("Reducir", "reduction_db", p.reduction_db, fx::DEREVERB_REDUCTION_RANGE, " dB", false)]);
                                }
                                FxParams::Delay(p) => {
                                    let tempo = cx.project.tempo;
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(RichText::new(format!("A {tempo:.0} BPM:")).size(10.0).color(theme::GRAY300));
                                        for (name, beats) in [("Blanca", 2.0f32), ("Negra", 1.0), ("Corchea", 0.5), ("Corchea con puntillo", 0.75), ("Semicorchea", 0.25)] {
                                            if ui.small_button(name).on_hover_text(format!("{:.0} ms", 60_000.0 / tempo * beats)).clicked() {
                                                cx.invoke("core.mt.fx_set", sl.a(json!({"beats": beats})));
                                            }
                                        }
                                    });
                                    param_rows(ui, cx, sl, &[("Tiempo", "time_ms", p.time_ms, fx::ECHO_TIME_RANGE, " ms", true), ("Repeticiones", "repeats", p.repeats as f32, fx::DELAY_REPEATS_RANGE, "", false), ("Caída", "decay", p.decay, fx::ECHO_MIX_RANGE, "", false), ("Nivel", "mix", p.mix, fx::ECHO_MIX_RANGE, "", false)]);
                                }
                                FxParams::Echo(p) => param_rows(ui, cx, sl, &[("Tiempo", "time_ms", p.time_ms, fx::ECHO_TIME_RANGE, " ms", true), ("Repetición", "feedback", p.feedback, fx::ECHO_FEEDBACK_RANGE, "", false), ("Nivel", "mix", p.mix, fx::ECHO_MIX_RANGE, "", false)]),
                                FxParams::Fft(p) => fft_ui(ui, cx, sl, p, s.enabled),
                                FxParams::Scientific(p) => sci_ui(ui, cx, sl, p, s.enabled),
                                FxParams::Graphic(p) => graphic_ui(ui, cx, sl, p, s.enabled),
                                FxParams::Notch(p) => notch_ui(ui, cx, sl, p, s.enabled),
                                FxParams::Comp(c) => comp_ui(ui, cx, sl, c, s.enabled),
                                FxParams::Limiter(lp) => limiter_ui(ui, cx, sl, lp, s.enabled),
                                FxParams::Gate(g) => gate_ui(ui, cx, sl, g, s.enabled),
                                FxParams::Deesser(d) => deesser_ui(ui, cx, sl, d, s.enabled),
                            }
                        });
                        if destructive {
                            let w = ui.available_width();
                            if quick(ui, "Aplicar", "Escribir en el archivo y quitar de la pila", w).clicked() {
                                cx.invoke("core.wave.fx_apply", sl.a(json!({})));
                            }
                        }
                    });
                    rects.push(rect);
                }
                let pointer = ui.ctx().pointer_interact_pos();
                if let (Some(from), Some(pos)) = (dragging, pointer) {
                    // La tarjeta arrastrada se atenúa y una línea marca dónde caerá.
                    let p = ui.painter();
                    p.rect_filled(rects[from], CornerRadius::same(10), theme::cream_a(0.06));
                    let k = drop_slot(&rects, pos.y);
                    if k != from && k != from + 1 {
                        let y = if k == 0 { rects[0].top() - 3.0 } else if k == n { rects[n - 1].bottom() + 3.0 } else { (rects[k - 1].bottom() + rects[k].top()) / 2.0 };
                        let x = rects[from].x_range();
                        p.hline(x, y, Stroke::new(2.0, theme::ORANGE));
                    }
                    // Cerca de los bordes, la lista se desplaza sola.
                    let clip = ui.clip_rect();
                    let edge = 28.0;
                    let dy = if pos.y < clip.top() + edge { 8.0 } else if pos.y > clip.bottom() - edge { -8.0 } else { 0.0 };
                    if dy != 0.0 {
                        ui.scroll_with_delta(egui::vec2(0.0, dy));
                        ui.ctx().request_repaint();
                    }
                }
                if let (Some(from), Some(pos)) = (dropped, pointer) {
                    let to = drop_target(&rects, from, pos.y);
                    if to != from {
                        cx.invoke("core.mt.fx_move", Slot { i: from, tgt }.a(json!({"to": to})));
                    }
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
                if destructive {
                    ui.add_space(4.0);
                    theme::section(ui, "Restauración");
                    card(ui, |ui| {
                        let captured = cx.ctx.noise_print.is_some();
                        let txt = if captured { "Huella capturada. Selecciona qué limpiar (o nada: todo el archivo)." } else { "1. Selecciona un trozo que solo tenga ruido y captura su huella." };
                        ui.label(RichText::new(txt).size(10.0).color(theme::GRAY300));
                        ui.add(egui::Slider::new(&mut cx.ctx.noise_db, 3.0..=40.0).suffix(" dB").fixed_decimals(0).text("Reducir"));
                        ui.horizontal(|ui| {
                            let w = ((ui.available_width() - 6.0) / 2.0).max(60.0);
                            if quick(ui, "Capturar huella", "De la selección", w).clicked() {
                                cx.invoke("core.wave.noise_capture", json!({}));
                            }
                            ui.add_enabled_ui(captured, |ui| {
                                if quick(ui, "Reducir ruido", "Escribe en el archivo", w).clicked() {
                                    cx.invoke("core.wave.noise_reduce", json!({}));
                                }
                            });
                        });
                        ui.horizontal(|ui| {
                            let w = ((ui.available_width() - 6.0) / 2.0).max(60.0);
                            if quick(ui, "Reducir siseo", "Desde 4 kHz", w).clicked() {
                                cx.invoke("core.wave.dehiss", json!({}));
                            }
                            if quick(ui, "Quitar clics", "Selección o todo", w).clicked() {
                                cx.invoke("core.wave.declick", json!({}));
                            }
                        });
                        let w = ui.available_width();
                        if quick(ui, "Restauración automática", "Clics, crepitaciones y ruido", w).clicked() {
                            cx.invoke("core.wave.restore", json!({}));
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

/// Frecuencia → x en una escala logarítmica de 20 Hz a 20 kHz.
fn freq_x(rect: egui::Rect, f: f64) -> f32 {
    let t = ((f / 20.0).log10() / 3.0).clamp(0.0, 1.0);
    rect.left() + t as f32 * rect.width()
}

/// Curva de respuesta del EQ (±18 dB) con las frecuencias de cada banda marcadas.
fn eq_curve(ui: &mut egui::Ui, (lo, hi): (f32, f32), enabled: bool, response: impl Fn(f64, f64) -> f64, dots: impl Iterator<Item = (f64, f64)>) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 90.0), egui::Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, CornerRadius::same(6), theme::GRAPHITE900);
    let y_of = |db: f64| rect.bottom() - ((db as f32 - lo) / (hi - lo)).clamp(0.0, 1.0) * rect.height();
    for f in [100.0, 1_000.0, 10_000.0] {
        let x = freq_x(rect, f);
        p.line_segment([egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())], Stroke::new(1.0_f32, theme::cream_a(0.06)));
    }
    for db in [-12.0, 0.0, 12.0] {
        let y = y_of(db);
        p.line_segment([egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)], Stroke::new(1.0_f32, theme::cream_a(if db == 0.0 { 0.18 } else { 0.06 })));
    }
    let sr = crate::core::project::SESSION_RATE as f64;
    let n = (rect.width() as usize).clamp(32, 400);
    let pts: Vec<egui::Pos2> = (0..=n)
        .map(|k| {
            let t = k as f64 / n as f64;
            let f = 20.0 * 10f64.powf(3.0 * t);
            egui::pos2(rect.left() + t as f32 * rect.width(), y_of(response(f, sr).clamp(lo as f64 - 6.0, hi as f64 + 6.0)))
        })
        .collect();
    let col = if enabled { theme::ORANGE } else { theme::GRAY500 };
    p.add(egui::Shape::line(pts, Stroke::new(1.8_f32, col)));
    for (f, db) in dots {
        p.circle_filled(egui::pos2(freq_x(rect, f), y_of(db)), 3.0, col);
    }
}

fn eq_ui(ui: &mut egui::Ui, cx: &mut EditorCx, slot: Slot, eq: &EqParams, enabled: bool) {
    let dots = eq.bands.iter().filter(|b| b.on).map(|b| (b.freq as f64, if b.kind.has_gain() { b.gain_db as f64 } else { 0.0 }));
    eq_curve(ui, fx::EQ_GAIN_RANGE, enabled, |f, sr| eq.response_db(f, sr), dots);
    ui.add_space(4.0);
    egui::Grid::new(("eq-bands", cx.area_id, slot)).num_columns(5).spacing([4.0, 3.0]).show(ui, |ui| {
        for h in ["", "", "Hz", "dB", "Q"] {
            ui.label(RichText::new(h).size(9.5).color(theme::GRAY500));
        }
        ui.end_row();
        for (bi, b) in eq.bands.iter().enumerate() {
            let base = format!("{}-b{bi}", slot.key());
            let mut on = b.on;
            if ui.checkbox(&mut on, "").changed() {
                cx.invoke("core.mt.fx_set", slot.a(json!({"band": bi, "on": on})));
            }
            // Nombre corto (el bastidor suele ser angosto); el largo va en la ayuda.
            let short = match b.kind {
                BandKind::HighPass => "HP".to_string(),
                BandKind::LowShelf => "Grave".to_string(),
                BandKind::HighShelf => "Agudo".to_string(),
                BandKind::LowPass => "LP".to_string(),
                BandKind::Peak => format!("C{}", eq.bands[..bi].iter().filter(|x| x.kind == BandKind::Peak).count() + 1),
            };
            ui.label(RichText::new(short).size(10.5).color(if b.on { theme::CREAM } else { theme::GRAY500 })).on_hover_text(b.kind.label());
            let mut f = b.freq;
            let speed = f.max(20.0) * 0.01;
            let r = ui.add(egui::DragValue::new(&mut f).range(fx::EQ_FREQ_RANGE.0..=fx::EQ_FREQ_RANGE.1).speed(speed).custom_formatter(|v, _| if v >= 1000.0 { format!("{:.2}k", v / 1000.0) } else { format!("{v:.0}") }).custom_parser(parse_hz)).on_hover_text("Frecuencia (Hz)");
            if r.changed() {
                let key = gesture_key(ui, &r, &format!("{base}-f"));
                cx.invoke_coalesced("core.mt.fx_set", slot.a(json!({"band": bi, "freq": f})), key);
            }
            if b.kind.has_gain() {
                let mut g = b.gain_db;
                let r = ui.add(egui::DragValue::new(&mut g).range(fx::EQ_GAIN_RANGE.0..=fx::EQ_GAIN_RANGE.1).speed(0.1).fixed_decimals(1)).on_hover_text("Ganancia (dB)");
                if r.changed() {
                    let key = gesture_key(ui, &r, &format!("{base}-g"));
                    cx.invoke_coalesced("core.mt.fx_set", slot.a(json!({"band": bi, "gain_db": g})), key);
                }
            } else {
                ui.label("");
            }
            let mut q = b.q;
            let r = ui.add(egui::DragValue::new(&mut q).range(fx::EQ_Q_RANGE.0..=fx::EQ_Q_RANGE.1).speed(0.02).fixed_decimals(2)).on_hover_text("Q (ancho de banda)");
            if r.changed() {
                let key = gesture_key(ui, &r, &format!("{base}-q"));
                cx.invoke_coalesced("core.mt.fx_set", slot.a(json!({"band": bi, "q": q})), key);
            }
            ui.end_row();
        }
    });
}

fn graphic_ui(ui: &mut egui::Ui, cx: &mut EditorCx, slot: Slot, p: &GraphicParams, enabled: bool) {
    eq_curve(ui, fx::EQ_GAIN_RANGE, enabled, |f, sr| p.response_db(f, sr), std::iter::empty());
    ui.horizontal(|ui| {
        ui.label(RichText::new("Bandas").size(10.5).color(theme::GRAY300));
        for n in fx::GRAPHIC_SIZES {
            if ui.selectable_label(p.gains.len() == n, n.to_string()).on_hover_text("Cambiar la cantidad deja el ecualizador plano").clicked() && p.gains.len() != n {
                cx.invoke("core.mt.fx_set", slot.a(json!({"bands": n})));
            }
        }
    });
    egui::ScrollArea::horizontal().id_salt(("geq", cx.area_id, slot)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().slider_width = 90.0;
            ui.spacing_mut().item_spacing.x = 2.0;
            for (i, &gain) in p.gains.iter().enumerate() {
                ui.vertical(|ui| {
                    ui.set_width(24.0);
                    let mut g = gain;
                    let f = p.freq(i);
                    let name = if f >= 1000.0 { format!("{:.0}k", f / 1000.0) } else { format!("{f:.0}") };
                    let r = ui.add(egui::Slider::new(&mut g, fx::EQ_GAIN_RANGE.0..=fx::EQ_GAIN_RANGE.1).vertical().show_value(false)).on_hover_text(format!("{f:.0} Hz: {gain:+.1} dB (doble clic: 0 dB)"));
                    if r.double_clicked() {
                        cx.invoke("core.mt.fx_set", slot.a(json!({"band": i, "gain_db": 0.0})));
                    } else if r.changed() {
                        let key = gesture_key(ui, &r, &format!("{}-g{i}", slot.key()));
                        cx.invoke_coalesced("core.mt.fx_set", slot.a(json!({"band": i, "gain_db": g})), key);
                    }
                    ui.label(RichText::new(name).size(9.0).color(theme::GRAY300));
                });
            }
        });
    });
}

/// Editor de la curva: arrastrar mueve un punto (entre sus vecinos), doble clic agrega uno en el
/// vacío o lo quita si está encima.
fn fft_ui(ui: &mut egui::Ui, cx: &mut EditorCx, slot: Slot, p: &FftParams, enabled: bool) {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 140.0), egui::Sense::click_and_drag());
    let paint = ui.painter_at(rect);
    paint.rect_filled(rect, CornerRadius::same(6), theme::GRAPHITE900);
    let (lo, hi) = fftfilter::FFT_DB_RANGE;
    let y_of = |db: f64| rect.bottom() - ((db as f32 - lo) / (hi - lo)).clamp(0.0, 1.0) * rect.height();
    let freq_at = |x: f32| (20.0 * 10f32.powf(3.0 * ((x - rect.left()) / rect.width()).clamp(0.0, 1.0))).clamp(fx::EQ_FREQ_RANGE.0, fx::EQ_FREQ_RANGE.1);
    let db_at = |y: f32| (lo + (rect.bottom() - y) / rect.height() * (hi - lo)).clamp(lo, hi);
    for f in [100.0, 1_000.0, 10_000.0] {
        let x = freq_x(rect, f);
        paint.line_segment([egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())], Stroke::new(1.0_f32, theme::cream_a(0.06)));
    }
    for db in [0.0, -24.0, -48.0] {
        let y = y_of(db);
        paint.line_segment([egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)], Stroke::new(1.0_f32, theme::cream_a(if db == 0.0 { 0.18 } else { 0.06 })));
    }
    let col = if enabled { theme::ORANGE } else { theme::GRAY500 };
    let mut line: Vec<egui::Pos2> = vec![egui::pos2(rect.left(), y_of(p.gain_db(20.0)))];
    let dots: Vec<egui::Pos2> = p.points.iter().map(|q| egui::pos2(freq_x(rect, q.freq as f64), y_of(q.db as f64))).collect();
    line.extend(&dots);
    line.push(egui::pos2(rect.right(), y_of(p.gain_db(20_000.0))));
    paint.add(egui::Shape::line(line, Stroke::new(1.8_f32, col)));
    for d in &dots {
        paint.circle_filled(*d, 3.5, col);
    }

    let under = |pos: egui::Pos2| dots.iter().position(|d| d.distance(pos) <= 9.0);
    let send = |cx: &mut EditorCx, points: Vec<(f32, f32)>, key: Option<String>| {
        let args = slot.a(json!({"points": points}));
        match key {
            Some(k) => cx.invoke_coalesced("core.mt.fx_set", args, k),
            None => cx.invoke("core.mt.fx_set", args),
        }
    };
    let mut points: Vec<(f32, f32)> = p.points.iter().map(|q| (q.freq, q.db)).collect();
    let drag_id = ui.id().with(("fft-drag", slot));
    if resp.drag_started() {
        // Donde se apretó, no donde va ya el puntero.
        let hit = ui.input(|i| i.pointer.press_origin()).and_then(under);
        ui.data_mut(|d| d.insert_temp(drag_id, hit));
    }
    if resp.dragged() {
        let hit = ui.data(|d| d.get_temp::<Option<usize>>(drag_id)).flatten();
        if let (Some(i), Some(pos)) = (hit.filter(|&i| i < points.len()), resp.interact_pointer_pos()) {
            let min = if i > 0 { points[i - 1].0 } else { fx::EQ_FREQ_RANGE.0 };
            let max = points.get(i + 1).map_or(fx::EQ_FREQ_RANGE.1, |q| q.0);
            points[i] = (freq_at(pos.x).clamp(min, max), db_at(pos.y));
            let key = gesture_key(ui, &resp, &format!("{}-fft{i}", slot.key()));
            send(cx, points, Some(key));
        }
    } else if resp.double_clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            match under(pos) {
                Some(i) => {
                    points.remove(i);
                    send(cx, points, None);
                }
                None if points.len() < fftfilter::FFT_MAX_POINTS => {
                    points.push((freq_at(pos.x), db_at(pos.y)));
                    send(cx, points, None);
                }
                None => {}
            }
        }
    }
    if let Some(pos) = resp.hover_pos() {
        resp.on_hover_text_at_pointer(format!("{:.0} Hz · {:+.1} dB\nArrastra un punto · doble clic: agregar o quitar", freq_at(pos.x), db_at(pos.y)));
    }
    if ui.button("Curva plana").clicked() {
        cx.invoke("core.mt.fx_reset", slot.a(json!({})));
    }
}

fn dehum_ui(ui: &mut egui::Ui, cx: &mut EditorCx, slot: Slot, p: &fx::DehumParams, enabled: bool) {
    let response = p.response(crate::core::project::SESSION_RATE as f64);
    // Los armónicos se marcan con un punto: las muescas son demasiado angostas para verse en la línea.
    let dots = p.notches().map(|n| (n.freq as f64, -(n.depth_db as f64).min(60.0)));
    eq_curve(ui, (-66.0, 6.0), enabled, |f, _| response(f), dots);
    ui.horizontal(|ui| {
        ui.label(RichText::new("Red").size(10.5).color(theme::GRAY300));
        for hz in [60.0_f32, 50.0] {
            if ui.selectable_label((p.freq - hz).abs() < 0.05, format!("{hz:.0} Hz")).clicked() {
                cx.invoke("core.mt.fx_set", slot.a(json!({"freq": hz})));
            }
        }
    });
    param_rows(ui, cx, slot, &[
        ("Frecuencia", "freq", p.freq, fx::HUM_FREQ_RANGE, " Hz", false),
        ("Armónicos", "harmonics", p.harmonics as f32, fx::HUM_HARMONICS_RANGE, "", false),
        ("Reducir", "depth_db", p.depth_db, fx::NOTCH_DEPTH_RANGE, " dB", false),
        ("Ancho", "width_hz", p.width_hz, fx::HUM_WIDTH_RANGE, " Hz", false),
    ]);
}

fn sci_ui(ui: &mut egui::Ui, cx: &mut EditorCx, slot: Slot, p: &SciParams, enabled: bool) {
    let response = fx::sci_response(p, crate::core::project::SESSION_RATE as f64);
    eq_curve(ui, (-96.0, 6.0), enabled, |f, _| response(f), std::iter::empty());
    ui.horizontal_wrapped(|ui| {
        for k in SciKind::ALL {
            if ui.selectable_label(p.kind == k, k.label()).clicked() && p.kind != k {
                cx.invoke("core.mt.fx_set", slot.a(json!({"mode": k.key()})));
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        for d in SciDesign::ALL {
            if ui.selectable_label(p.design == d, d.label()).clicked() && p.design != d {
                cx.invoke("core.mt.fx_set", slot.a(json!({"design": d.key()})));
            }
        }
    });
    let mut rows: Vec<ParamRow> = vec![(if p.kind.is_band() { "Desde" } else { "Corte" }, "freq", p.freq, fx::EQ_FREQ_RANGE, " Hz", true)];
    if p.kind.is_band() {
        rows.push(("Hasta", "freq_hi", p.freq_hi, fx::EQ_FREQ_RANGE, " Hz", true));
    }
    rows.push(("Orden", "order", p.order as f32, scifilter::SCI_ORDER_RANGE, "", false));
    if matches!(p.design, SciDesign::Chebyshev | SciDesign::Elliptic) {
        rows.push(("Rizado", "ripple_db", p.ripple_db, scifilter::SCI_RIPPLE_RANGE, " dB", true));
    }
    if p.design == SciDesign::Elliptic {
        rows.push(("Atenuación", "atten_db", p.atten_db, scifilter::SCI_ATTEN_RANGE, " dB", false));
    }
    param_rows(ui, cx, slot, &rows);
}

/// Curva de las muescas (0 a −60 dB). Las frecuencias centrales se muestrean aparte: son tan
/// angostas que entre dos píxeles se perderían.
fn notch_curve(ui: &mut egui::Ui, p: &NotchParams, enabled: bool) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 70.0), egui::Sense::hover());
    let paint = ui.painter_at(rect);
    paint.rect_filled(rect, CornerRadius::same(6), theme::GRAPHITE900);
    let floor = fx::NOTCH_DEPTH_RANGE.1 as f64;
    let y_of = |db: f64| rect.top() + 4.0 + (-db / floor).clamp(0.0, 1.0) as f32 * (rect.height() - 8.0);
    for f in [100.0, 1_000.0, 10_000.0] {
        let x = freq_x(rect, f);
        paint.line_segment([egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())], Stroke::new(1.0_f32, theme::cream_a(0.06)));
    }
    let n = (rect.width() as usize).clamp(32, 400);
    let mut freqs: Vec<f64> = (0..=n).map(|k| 20.0 * 10f64.powf(3.0 * k as f64 / n as f64)).chain(p.active().map(|x| x.freq as f64)).collect();
    freqs.sort_by(f64::total_cmp);
    let sr = crate::core::project::SESSION_RATE as f64;
    let pts: Vec<egui::Pos2> = freqs.iter().map(|&f| egui::pos2(freq_x(rect, f), y_of(p.response_db(f, sr)))).collect();
    paint.add(egui::Shape::line(pts, Stroke::new(1.8_f32, if enabled { theme::ORANGE } else { theme::GRAY500 })));
}

fn notch_ui(ui: &mut egui::Ui, cx: &mut EditorCx, slot: Slot, p: &NotchParams, enabled: bool) {
    notch_curve(ui, p, enabled);
    ui.horizontal(|ui| {
        ui.label(RichText::new("Zumbido").size(10.5).color(theme::GRAY300));
        for hz in [60.0_f32, 50.0] {
            if ui.button(format!("{hz:.0} Hz")).on_hover_text("Pone las 8 muescas en esa frecuencia y sus armónicos").clicked() {
                cx.invoke("core.mt.fx_set", slot.a(json!({"hum": hz})));
            }
        }
    });
    egui::Grid::new(("notches", cx.area_id, slot)).num_columns(4).spacing([4.0, 3.0]).show(ui, |ui| {
        for h in ["", "Hz", "Baja dB", "Q"] {
            ui.label(RichText::new(h).size(9.5).color(theme::GRAY500));
        }
        ui.end_row();
        for (bi, n) in p.notches.iter().enumerate() {
            let base = format!("{}-n{bi}", slot.key());
            let mut on = n.on;
            if ui.checkbox(&mut on, "").changed() {
                cx.invoke("core.mt.fx_set", slot.a(json!({"band": bi, "on": on})));
            }
            let mut f = n.freq;
            let speed = f.max(20.0) * 0.005;
            let r = ui.add(egui::DragValue::new(&mut f).range(fx::EQ_FREQ_RANGE.0..=fx::EQ_FREQ_RANGE.1).speed(speed).fixed_decimals(0).custom_parser(parse_hz)).on_hover_text("Frecuencia (Hz)");
            if r.changed() {
                let key = gesture_key(ui, &r, &format!("{base}-f"));
                cx.invoke_coalesced("core.mt.fx_set", slot.a(json!({"band": bi, "freq": f})), key);
            }
            let mut d = n.depth_db;
            let r = ui.add(egui::DragValue::new(&mut d).range(fx::NOTCH_DEPTH_RANGE.0..=fx::NOTCH_DEPTH_RANGE.1).speed(0.2).fixed_decimals(0)).on_hover_text("Cuánto baja en esa frecuencia (dB)");
            if r.changed() {
                let key = gesture_key(ui, &r, &format!("{base}-d"));
                cx.invoke_coalesced("core.mt.fx_set", slot.a(json!({"band": bi, "depth_db": d})), key);
            }
            let mut q = n.q;
            let r = ui.add(egui::DragValue::new(&mut q).range(fx::NOTCH_Q_RANGE.0..=fx::NOTCH_Q_RANGE.1).speed(0.2).fixed_decimals(0)).on_hover_text("Q: más alto, más angosta");
            if r.changed() {
                let key = gesture_key(ui, &r, &format!("{base}-q"));
                cx.invoke_coalesced("core.mt.fx_set", slot.a(json!({"band": bi, "q": q})), key);
            }
            ui.end_row();
        }
    });
}

/// (etiqueta, clave del operador, valor, rango, sufijo, escala logarítmica)
type ParamRow = (&'static str, &'static str, f32, (f32, f32), &'static str, bool);

/// Medidor de reducción de ganancia de un efecto: sigue al cabezal sobre el audio procesado.
fn gr_meter(ui: &mut egui::Ui, cx: &EditorCx, slot: Slot, enabled: bool, scale_db: f32) {
    let meter = cx.ctx.fx_report.as_ref().and_then(|(rep, sr)| rep.meter_of(slot.tgt, slot.i).map(|m| (m, *sr)));
    let gr = match (meter, enabled && cx.ctx.playing) {
        (Some((m, sr)), true) => m.gr_at(cx.ctx.playhead, sr),
        _ => 0.0,
    };
    ui.horizontal(|ui| {
        ui.label(RichText::new("Reducción").size(10.5).color(theme::GRAY300));
        let (rect, _) = ui.allocate_exact_size(egui::vec2((ui.available_width() - 70.0).max(40.0), 10.0), egui::Sense::hover());
        let p = ui.painter();
        p.rect_filled(rect, CornerRadius::same(3), theme::GRAPHITE900);
        // De derecha a izquierda, como en una consola.
        let w = (gr / scale_db).clamp(0.0, 1.0) * rect.width();
        p.rect_filled(egui::Rect::from_min_max(egui::pos2(rect.right() - w, rect.top()), rect.max), CornerRadius::same(3), theme::ORANGE);
        ui.label(RichText::new(if gr < 0.05 { "0.0 dB".to_string() } else { format!("{:.1} dB", -gr) }).size(10.5).strong().color(theme::CREAM));
    });
    let max_txt = match meter {
        Some((m, _)) if enabled => format!("Máxima en lo reproducido: {:.1} dB", -m.max_db),
        _ => "Reproduce para medir la reducción".to_string(),
    };
    ui.label(RichText::new(max_txt).size(10.0).color(theme::GRAY300));
}

/// Deslizadores de parámetros; cada arrastre es un solo paso de deshacer.
fn param_rows(ui: &mut egui::Ui, cx: &mut EditorCx, slot: Slot, rows: &[ParamRow]) {
    // Etiqueta (78) + deslizador + valor (≈70).
    ui.spacing_mut().slider_width = (ui.available_width() - 160.0).max(50.0);
    for &(label, key, val, (lo, hi), suffix, log) in rows {
        ui.horizontal(|ui| {
            ui.add_sized([78.0, 16.0], egui::Label::new(RichText::new(label).size(10.5).color(theme::GRAY300)));
            let mut v = val;
            let r = ui.add(egui::Slider::new(&mut v, lo..=hi).logarithmic(log).suffix(suffix).max_decimals(1));
            if r.changed() {
                let k = gesture_key(ui, &r, &format!("{}-{key}", slot.key()));
                cx.invoke_coalesced("core.mt.fx_set", slot.a(json!({key: v})), k);
            }
        });
    }
}

fn comp_ui(ui: &mut egui::Ui, cx: &mut EditorCx, slot: Slot, c: &CompParams, enabled: bool) {
    gr_meter(ui, cx, slot, enabled, 24.0);
    param_rows(
        ui,
        cx,
        slot,
        &[
            ("Umbral", "threshold_db", c.threshold_db, fx::COMP_THRESHOLD_RANGE, " dB", false),
            ("Ratio", "ratio", c.ratio, fx::COMP_RATIO_RANGE, ":1", true),
            ("Ataque", "attack_ms", c.attack_ms, fx::COMP_ATTACK_RANGE, " ms", true),
            ("Liberación", "release_ms", c.release_ms, fx::COMP_RELEASE_RANGE, " ms", true),
            ("Rodilla", "knee_db", c.knee_db, fx::COMP_KNEE_RANGE, " dB", false),
            ("Compensación", "makeup_db", c.makeup_db, fx::COMP_MAKEUP_RANGE, " dB", false),
        ],
    );
}

fn limiter_ui(ui: &mut egui::Ui, cx: &mut EditorCx, slot: Slot, lp: &LimiterParams, enabled: bool) {
    ui.label(RichText::new("Actúa en su lugar de la pila: nada de lo que sale de él pasa del techo (el fader master va después).").size(10.0).color(theme::GRAY300));
    gr_meter(ui, cx, slot, enabled, 12.0);
    param_rows(
        ui,
        cx,
        slot,
        &[
            ("Techo", "ceiling_db", lp.ceiling_db, fx::LIM_CEILING_RANGE, " dBFS", false),
            ("Lookahead", "lookahead_ms", lp.lookahead_ms, fx::LIM_LOOKAHEAD_RANGE, " ms", true),
            ("Liberación", "release_ms", lp.release_ms, fx::LIM_RELEASE_RANGE, " ms", true),
        ],
    );
}

fn gate_ui(ui: &mut egui::Ui, cx: &mut EditorCx, slot: Slot, g: &GateParams, enabled: bool) {
    ui.horizontal(|ui| {
        for (mode, label, key, tip) in [
            (GateMode::Gate, "Puerta", "gate", "Abre sobre el umbral y cierra bajo umbral − histéresis"),
            (GateMode::Expander, "Expansor", "expander", "Atenúa en proporción a lo que el nivel baja del umbral"),
        ] {
            if ui.selectable_label(g.mode == mode, label).on_hover_text(tip).clicked() && g.mode != mode {
                cx.invoke("core.mt.fx_set", slot.a(json!({"mode": key})));
            }
        }
    });
    gr_meter(ui, cx, slot, enabled, g.range_db.max(1.0));
    let mut rows: Vec<ParamRow> = vec![("Umbral", "threshold_db", g.threshold_db, fx::GATE_THRESHOLD_RANGE, " dB", false)];
    match g.mode {
        GateMode::Gate => rows.push(("Histéresis", "hysteresis_db", g.hysteresis_db, fx::GATE_HYSTERESIS_RANGE, " dB", false)),
        GateMode::Expander => rows.push(("Ratio 1:", "ratio", g.ratio, fx::GATE_RATIO_RANGE, "", false)),
    }
    rows.extend([
        ("Rango", "range_db", g.range_db, fx::GATE_RANGE_RANGE, " dB", false),
        ("Ataque", "attack_ms", g.attack_ms, fx::GATE_ATTACK_RANGE, " ms", true),
        ("Mantener", "hold_ms", g.hold_ms, fx::GATE_HOLD_RANGE, " ms", false),
        ("Liberación", "release_ms", g.release_ms, fx::GATE_RELEASE_RANGE, " ms", true),
    ]);
    param_rows(ui, cx, slot, &rows);
}

fn deesser_ui(ui: &mut egui::Ui, cx: &mut EditorCx, slot: Slot, d: &DeesserParams, enabled: bool) {
    ui.horizontal(|ui| {
        for (mode, label, key, tip) in [
            (DeessMode::Split, "Banda dividida", "split", "Solo baja lo que está sobre la frecuencia (recomendado para voz)"),
            (DeessMode::Wide, "Banda ancha", "wide", "Baja toda la señal mientras hay sibilancia"),
        ] {
            if ui.selectable_label(d.mode == mode, label).on_hover_text(tip).clicked() && d.mode != mode {
                cx.invoke("core.mt.fx_set", slot.a(json!({"mode": key})));
            }
        }
    });
    gr_meter(ui, cx, slot, enabled, d.range_db.max(1.0));
    param_rows(
        ui,
        cx,
        slot,
        &[
            ("Frecuencia", "freq", d.freq, fx::DEESS_FREQ_RANGE, " Hz", true),
            ("Umbral", "threshold_db", d.threshold_db, fx::DEESS_THRESHOLD_RANGE, " dB", false),
            ("Ratio", "ratio", d.ratio, fx::DEESS_RATIO_RANGE, ":1", true),
            ("Reducción máx.", "range_db", d.range_db, fx::DEESS_RANGE_RANGE, " dB", false),
            ("Ataque", "attack_ms", d.attack_ms, fx::DEESS_ATTACK_RANGE, " ms", true),
            ("Liberación", "release_ms", d.release_ms, fx::DEESS_RELEASE_RANGE, " ms", true),
        ],
    );
}

/// Lee «3200», «3.2k» o «3,2 kHz» como hercios.
fn parse_hz(t: &str) -> Option<f64> {
    let t = t.trim().to_lowercase().replace(',', ".").replace("hz", "");
    let t = t.trim();
    match t.strip_suffix('k') {
        Some(k) => k.trim().parse::<f64>().ok().map(|v| v * 1000.0),
        None => t.parse().ok(),
    }
}
