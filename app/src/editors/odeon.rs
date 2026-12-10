//! Odeón — escena acústica (Issue #125): visores en metros (Superior, Frontal, Lateral y 3D, en
//! `odeon_view`) con el oyente y las fuentes (pistas),
//! lista de fuentes, propiedades de lo seleccionado y controles del entorno.
//!
//! La interfaz solo LEE el proyecto y pide operadores `core.odeon.*`: nunca procesa audio. El
//! sonido sale de `dsp::mixdown_fx`, que se vuelve a calcular al cambiar la escena (también
//! durante la reproducción). Simple y Avanzado muestran más o menos controles del mismo estado.

use eframe::egui::{self, pos2, vec2, CornerRadius, Rect, Sense, Stroke, UiBuilder};
use serde_json::{json, Value};

use super::multitrack::gesture_key;
use crate::api::{Editor, EditorCx};
use super::odeon_view::{scene_view, sources, ViewKind};
use crate::core::spatial::{relation, DistanceCurve, ENV_PRESETS};
use crate::theme;

pub struct OdeonEditor;

const LIST_W: f32 = 168.0;
const PROPS_W: f32 = 236.0;
const TOP_H: f32 = 30.0;
const BOTTOM_H: f32 = 34.0;
/// Campo numérico que pide un operador al cambiar (un solo paso de deshacer por gesto).
#[allow(clippy::too_many_arguments)]
fn num(ui: &mut egui::Ui, cx: &mut EditorCx, label: &str, tip: &str, value: f32, range: std::ops::RangeInclusive<f32>, speed: f64, suffix: &str, decimals: usize, op: &str, args: Value) {
    ui.horizontal(|ui| {
        ui.add_sized(vec2(96.0, 18.0), egui::Label::new(egui::RichText::new(label).size(11.0).color(theme::BRONZE)).selectable(false)).on_hover_text(tip);
        let mut v = value;
        let r = ui.add(egui::DragValue::new(&mut v).range(range).speed(speed).suffix(suffix).fixed_decimals(decimals)).on_hover_text(tip);
        if r.changed() {
            let key = gesture_key(ui, &r, &format!("sp-{op}-{label}"));
            let mut a = args;
            a["value"] = json!(v);
            cx.invoke_coalesced(op, a, key);
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn src_num(ui: &mut egui::Ui, cx: &mut EditorCx, tid: u32, field: &str, label: &str, tip: &str, value: f32, range: std::ops::RangeInclusive<f32>, speed: f64, suffix: &str) {
    num(ui, cx, label, tip, value, range, speed, suffix, 2, "core.odeon.set_source", json!({"track": tid, "field": field}));
}

#[allow(clippy::too_many_arguments)]
fn scene_num(ui: &mut egui::Ui, cx: &mut EditorCx, field: &str, label: &str, tip: &str, value: f32, range: std::ops::RangeInclusive<f32>, speed: f64, suffix: &str) {
    num(ui, cx, label, tip, value, range, speed, suffix, 2, "core.odeon.set_scene", json!({"field": field}));
}

#[allow(clippy::too_many_arguments)]
fn env_num(ui: &mut egui::Ui, cx: &mut EditorCx, field: &str, label: &str, tip: &str, value: f32, range: std::ops::RangeInclusive<f32>, speed: f64, suffix: &str) {
    num(ui, cx, label, tip, value, range, speed, suffix, 2, "core.odeon.set_env", json!({"field": field}));
}

fn readout(ui: &mut egui::Ui, label: &str, value: String, tip: &str) {
    ui.horizontal(|ui| {
        ui.add_sized(vec2(96.0, 18.0), egui::Label::new(egui::RichText::new(label).size(11.0).color(theme::BRONZE)).selectable(false)).on_hover_text(tip);
        ui.label(egui::RichText::new(value).size(11.0).color(theme::CREAM)).on_hover_text(tip);
    });
}

impl Editor for OdeonEditor {
    fn ui(&self, ui: &mut egui::Ui, cx: &mut EditorCx) {
        let full = ui.available_rect_before_wrap();
        ui.painter().rect_filled(full, CornerRadius::ZERO, theme::DEEP);
        let top = Rect::from_min_max(full.min, pos2(full.max.x, full.min.y + TOP_H));
        let bottom = Rect::from_min_max(pos2(full.min.x, full.max.y - BOTTOM_H), full.max);
        let body = Rect::from_min_max(pos2(full.min.x, top.max.y), pos2(full.max.x, bottom.min.y));
        let list = Rect::from_min_max(body.min, pos2(body.min.x + LIST_W, body.max.y));
        let props = Rect::from_min_max(pos2(body.max.x - PROPS_W, body.min.y), body.max);
        let canvas = Rect::from_min_max(pos2(list.max.x, body.min.y), pos2(props.min.x, body.max.y));

        // Si la pista seleccionada dejó de existir o no es fuente, se muestra el oyente.
        let sel_src = cx.ctx.selected_track.filter(|id| cx.project.track(*id).is_some_and(|t| t.spatial.is_some()));

        let mut tui = ui.new_child(UiBuilder::new().max_rect(top.shrink2(vec2(8.0, 4.0))).layout(egui::Layout::left_to_right(egui::Align::Center)).id_salt("sp-top"));
        top_bar(&mut tui, cx);
        let mut lui = ui.new_child(UiBuilder::new().max_rect(list.shrink2(vec2(8.0, 6.0))).layout(egui::Layout::top_down(egui::Align::Min)).id_salt("sp-list"));
        source_list(&mut lui, cx, sel_src);
        scene_view(ui, cx, canvas, sel_src);
        let mut pui = ui.new_child(UiBuilder::new().max_rect(props.shrink2(vec2(8.0, 6.0))).layout(egui::Layout::top_down(egui::Align::Min)).id_salt("sp-props"));
        egui::ScrollArea::vertical().id_salt("sp-props-scroll").auto_shrink([false, false]).show(&mut pui, |ui| properties(ui, cx, sel_src));
        let mut bui = ui.new_child(UiBuilder::new().max_rect(bottom.shrink2(vec2(8.0, 4.0))).layout(egui::Layout::left_to_right(egui::Align::Center)).id_salt("sp-bottom"));
        bottom_bar(&mut bui, cx);

        let p = ui.painter();
        for (a, b) in [(top.left_bottom(), top.right_bottom()), (bottom.left_top(), bottom.right_top()), (list.right_top(), list.right_bottom()), (props.left_top(), props.left_bottom())] {
            p.line_segment([a, b], Stroke::new(1.0_f32, theme::cream_a(0.08)));
        }
        ui.allocate_rect(full, Sense::hover());
    }
}

fn top_bar(ui: &mut egui::Ui, cx: &mut EditorCx) {
    let sc = &cx.project.spatial;
    let mut on = sc.enabled;
    if ui.checkbox(&mut on, egui::RichText::new("Escena").size(11.5)).on_hover_text("Bypass de la escena: apagada, las pistas suenan con su paneo, sin espacialización").changed() {
        cx.invoke("core.odeon.set_scene", json!({"field": "enabled", "value": on}));
    }
    ui.separator();
    ui.label(egui::RichText::new("Entorno").size(11.0).color(theme::BRONZE));
    let current = sc.env.name.clone();
    egui::ComboBox::from_id_salt("sp-env").selected_text(egui::RichText::new(&current).size(11.0)).width(150.0).show_ui(ui, |ui| {
        for pr in ENV_PRESETS.iter() {
            if ui.selectable_label(current == pr.name, pr.name).clicked() {
                cx.invoke("core.odeon.load_env", json!({"preset": pr.name}));
            }
        }
    });
    ui.separator();
    for (adv, label, tip) in [(false, "Simple", "Entorno, posición, Dry/Wet y salida"), (true, "Avanzado", "Además: propiedades físicas del entorno, curva de distancia, aire, retardo y dispersión")] {
        if ui.add(egui::SelectableLabel::new(cx.ctx.spatial_advanced == adv, egui::RichText::new(label).size(11.0))).on_hover_text(tip).clicked() {
            cx.ctx.spatial_advanced = adv;
        }
    }
    ui.separator();
    ui.label(egui::RichText::new("Vista").size(11.0).color(theme::BRONZE));
    for k in ViewKind::ALL {
        if ui.add(egui::SelectableLabel::new(ViewKind::from_tab(cx.view.tab) == k, egui::RichText::new(k.label()).size(11.0))).on_hover_text(k.tip()).clicked() {
            cx.view.tab = k.tab();
        }
    }
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if theme::button(ui, "Restablecer", false).on_hover_text("Vuelve la escena (entorno, oyente, distancia y mezcla) a la de fábrica; las fuentes no se mueven").clicked() {
            cx.invoke("core.odeon.reset", json!({}));
        }
    });
}

fn source_list(ui: &mut egui::Ui, cx: &mut EditorCx, sel_src: Option<u32>) {
    theme::section(ui, "Oyente");
    if ui.add(egui::SelectableLabel::new(cx.ctx.spatial_listener || sel_src.is_none(), egui::RichText::new("🎧 Oyente").size(11.5))).clicked() {
        cx.ctx.spatial_listener = true;
    }
    ui.add_space(6.0);
    theme::section(ui, "Fuentes");
    let project = cx.project;
    let mut any = false;
    for (t, _) in sources(project) {
        any = true;
        ui.horizontal(|ui| {
            let (dot, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
            ui.painter().circle_filled(dot.center(), 4.5, t.color32());
            let selected = sel_src == Some(t.id) && !cx.ctx.spatial_listener;
            let name: String = t.name.chars().take(16).collect();
            if ui.add(egui::SelectableLabel::new(selected, egui::RichText::new(name).size(11.5))).clicked() {
                cx.ctx.selected_track = Some(t.id);
                cx.ctx.selected_clip = None;
                cx.ctx.spatial_listener = false;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                for (field, label, on, tip) in [("solo", "S", t.solo, "Solo de la pista"), ("mute", "M", t.mute, "Silenciar la pista")] {
                    if ui.add(egui::SelectableLabel::new(on, egui::RichText::new(label).size(10.0))).on_hover_text(tip).clicked() {
                        cx.invoke("core.mt.set_track", json!({"track": t.id, "field": field, "value": !on}));
                    }
                }
            });
        });
    }
    if !any {
        ui.label(egui::RichText::new("Ninguna pista es fuente todavía.").size(10.5).color(theme::cream_a(0.5)));
    }
    ui.add_space(4.0);
    let others: Vec<(u32, String)> = project.tracks.iter().filter(|t| t.spatial.is_none()).map(|t| (t.id, t.name.clone())).collect();
    ui.add_enabled_ui(!others.is_empty(), |ui| {
        ui.menu_button(egui::RichText::new("+ Agregar pista").size(11.0), |ui| {
            for (id, name) in &others {
                if ui.button(name).clicked() {
                    cx.invoke("core.odeon.make_source", json!({"track": id, "value": true}));
                    cx.ctx.selected_track = Some(*id);
                    cx.ctx.selected_clip = None;
                    cx.ctx.spatial_listener = false;
                    ui.close_menu();
                }
            }
        })
        .response
        .on_hover_text("Convierte una pista en fuente: su posición en la escena reemplaza a su paneo");
    });
}

fn properties(ui: &mut egui::Ui, cx: &mut EditorCx, sel_src: Option<u32>) {
    let adv = cx.ctx.spatial_advanced;
    let now = cx.ctx.playhead;
    let project = cx.project;
    let sc = project.spatial.clone();
    let show_src = sel_src.filter(|_| !cx.ctx.spatial_listener);
    if let Some((t, s)) = show_src.and_then(|id| project.track(id)).and_then(|t| t.spatial.as_ref().map(|s| (t, s.clone()))) {
        let tid = t.id;
        theme::section(ui, &format!("Fuente · {}", t.name.chars().take(18).collect::<String>()));
        let q = s.pos_at(now);
        let rel = relation(q, &sc.listener.at(now));
        let auto = if s.automated() { " (en el cabezal)" } else { "" };
        src_num(ui, cx, tid, "x", "X", &format!("Metros a la derecha (+) o izquierda (−){auto}"), q[0], -500.0..=500.0, 0.05, " m");
        src_num(ui, cx, tid, "y", "Y", &format!("Metros adelante (+) o atrás (−){auto}"), q[1], -500.0..=500.0, 0.05, " m");
        if adv {
            src_num(ui, cx, tid, "z", "Z (altura)", "Altura en metros (cuenta en la distancia)", q[2], -50.0..=50.0, 0.05, " m");
        }
        readout(ui, "Distancia", format!("{:.2} m", rel.dist), "Derivada de la posición de la fuente y del oyente");
        readout(ui, "Azimut", format!("{:.0}°", rel.azimuth), "0° al frente, 90° a la derecha, −90° a la izquierda, ±180° detrás. En estéreo, delante y detrás suenan igual");
        if adv {
            readout(ui, "Elevación", format!("{:.0}°", rel.elevation), "Ángulo sobre el plano del oyente");
            readout(ui, "Ganancia distancia", format!("{:.1} dB", 20.0 * sc.distance_gain(rel.dist).max(1e-6).log10()), "Atenuación que aplica la curva de distancia");
        }
        src_num(ui, cx, tid, "gain_db", "Ganancia", "Ganancia de la fuente antes de la escena", s.gain_db, -48.0..=12.0, 0.1, " dB");
        src_num(ui, cx, tid, "send", "Envío a reverb", "Cuánto de esta fuente va a la reverberación del entorno (1 = lo que pide el entorno)", s.send, 0.0..=2.0, 0.01, "");
        if adv {
            src_num(ui, cx, tid, "spread", "Dispersión", "0 = fuente puntual (paneo por azimut); 1 = conserva el estéreo original de la pista", s.spread, 0.0..=1.0, 0.01, "");
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            if ui.button(egui::RichText::new("Fijar posición en el cabezal").size(11.0)).on_hover_text("Guarda la posición actual como nodo de automatización en el cabezal. Con dos o más nodos, la fuente se mueve al reproducir").clicked() {
                cx.invoke("core.odeon.key_pos", json!({"track": tid}));
            }
            if s.automated() && ui.button(egui::RichText::new("Borrar automatización").size(11.0)).on_hover_text("Quita los nodos de posición; la fuente queda donde está en el cabezal").clicked() {
                cx.invoke("core.odeon.clear_pos_auto", json!({"track": tid}));
            }
            if ui.button(egui::RichText::new("Quitar de la escena").size(11.0)).on_hover_text("La pista deja de ser fuente y vuelve a su paneo").clicked() {
                cx.invoke("core.odeon.make_source", json!({"track": tid, "value": false}));
            }
        });
    } else {
        theme::section(ui, "Oyente");
        let l = &sc.listener;
        let q = l.pos_at(now);
        let auto = if l.automated() { " (en el cabezal)" } else { "" };
        num(ui, cx, "X", &format!("Metros a la derecha (+) o izquierda (−){auto}"), q[0], -500.0..=500.0, 0.05, " m", 2, "core.odeon.set_listener", json!({"field": "x"}));
        num(ui, cx, "Y", &format!("Metros adelante (+) o atrás (−){auto}"), q[1], -500.0..=500.0, 0.05, " m", 2, "core.odeon.set_listener", json!({"field": "y"}));
        if adv {
            num(ui, cx, "Z (altura)", "Altura de los oídos en metros (1,6 m de pie, 1,2 m sentado)", l.pos[2], -50.0..=50.0, 0.05, " m", 2, "core.odeon.set_listener", json!({"field": "z"}));
        }
        num(ui, cx, "Orientación", &format!("Hacia dónde mira el oyente: 0° = adelante (+Y), 90° = derecha{auto}"), l.yaw_at(now), -180.0..=180.0, 1.0, "°", 0, "core.odeon.set_listener", json!({"field": "yaw"}));
        ui.add_space(4.0);
        let automated = l.automated();
        ui.horizontal_wrapped(|ui| {
            if ui.button(egui::RichText::new("Fijar posición en el cabezal").size(11.0)).on_hover_text("Guarda la posición y la orientación actuales del oyente como nodo en el cabezal. Con dos o más nodos, el oyente se mueve y gira al reproducir").clicked() {
                cx.invoke("core.odeon.key_pos", json!({"listener": true}));
            }
            if automated && ui.button(egui::RichText::new("Borrar automatización").size(11.0)).on_hover_text("Quita los nodos de posición y orientación; el oyente queda como está en el cabezal").clicked() {
                cx.invoke("core.odeon.clear_pos_auto", json!({"listener": true}));
            }
        });
    }

    ui.add_space(8.0);
    theme::section(ui, "Distancia");
    if adv {
        ui.horizontal(|ui| {
            ui.add_sized(vec2(96.0, 18.0), egui::Label::new(egui::RichText::new("Curva").size(11.0).color(theme::BRONZE)).selectable(false));
            egui::ComboBox::from_id_salt("sp-curve").selected_text(sc.curve.label()).width(110.0).show_ui(ui, |ui| {
                for c in DistanceCurve::ALL {
                    if ui.selectable_label(sc.curve == c, c.label()).on_hover_text(match c {
                        DistanceCurve::Physical => "−6 dB cada vez que se duplica la distancia (ley física)",
                        DistanceCurve::Cinematic => "−3 dB por duplicar: lo lejano se sigue entendiendo",
                        DistanceCurve::Custom => "(mín / d)^k con el exponente que elijas",
                    }).clicked() {
                        cx.invoke("core.odeon.set_scene", json!({"field": "curve", "value": c.id()}));
                    }
                }
            });
        });
        if sc.curve == DistanceCurve::Custom {
            scene_num(ui, cx, "curve_k", "Exponente k", "0 = sin atenuación; 1 = física; 2 = cae el doble de rápido", sc.curve_k, 0.0..=4.0, 0.01, "");
        }
        scene_num(ui, cx, "min_dist", "Distancia mín.", "Más cerca no sube la ganancia (evita valores infinitos)", sc.min_dist, 0.05..=50.0, 0.01, " m");
        scene_num(ui, cx, "max_dist", "Distancia máx.", "Más lejos la ganancia ya no baja", sc.max_dist, sc.min_dist..=2000.0, 0.5, " m");
        scene_num(ui, cx, "air", "Aire", "Pérdida de agudos con la distancia: 0 = nada, 1 = natural, más = exagerada", sc.air, 0.0..=4.0, 0.01, "×");
        let mut d = sc.delay;
        if ui.checkbox(&mut d, egui::RichText::new("Retardo de propagación (343 m/s)").size(11.0)).on_hover_text("El sonido de una fuente a 10 m llega 29 ms tarde. Apágalo si necesitas sincronía exacta con la imagen").changed() {
            cx.invoke("core.odeon.set_scene", json!({"field": "delay", "value": d}));
        }
    } else {
        ui.label(egui::RichText::new(format!("Curva {} · aire ×{:.1} · retardo {}", sc.curve.label().to_lowercase(), sc.air, if sc.delay { "sí" } else { "no" })).size(10.5).color(theme::cream_a(0.55)));
    }

    ui.add_space(8.0);
    theme::section(ui, "Reverberación del entorno");
    let e = &sc.env;
    env_num(ui, cx, "rt60_mid", "RT60", "Tiempo que tarda la cola en caer 60 dB (frecuencias medias)", e.rt60[1], 0.05..=30.0, 0.01, " s");
    if adv {
        env_num(ui, cx, "rt60_lo", "RT60 graves", "Por debajo de 250 Hz", e.rt60[0], 0.05..=30.0, 0.01, " s");
        env_num(ui, cx, "rt60_hi", "RT60 agudos", "Por encima de 4 kHz: materiales blandos lo acortan", e.rt60[2], 0.05..=30.0, 0.01, " s");
        env_num(ui, cx, "predelay_ms", "Pre-delay", "Retardo antes de la cola", e.predelay_ms, 0.0..=500.0, 0.5, " ms");
        env_num(ui, cx, "size_x", "Ancho", "Metros; 0 = abierto. Define el tamaño acústico (largos del FDN)", e.size[0], 0.0..=1000.0, 0.1, " m");
        env_num(ui, cx, "size_y", "Largo", "Metros; 0 = abierto", e.size[1], 0.0..=1000.0, 0.1, " m");
        env_num(ui, cx, "size_z", "Alto", "Metros; 0 = sin techo", e.size[2], 0.0..=1000.0, 0.1, " m");
        env_num(ui, cx, "diffusion", "Difusión", "Dispersión de la cola", e.diffusion, 0.0..=1.0, 0.01, "");
        env_num(ui, cx, "width", "Amplitud", "Ancho estéreo de la reverberación", e.width, 0.0..=1.5, 0.01, "");
        env_num(ui, cx, "modulation", "Modulación", "Variación lenta que evita resonancias metálicas", e.modulation, 0.0..=1.0, 0.01, "");
        env_num(ui, cx, "openness", "Apertura", "0 = recinto cerrado; 1 = campo abierto (menos cola)", e.openness, 0.0..=1.0, 0.01, "");
        env_num(ui, cx, "late", "Nivel de cola", "Ajuste del nivel de la reverberación tardía", e.late, 0.0..=2.0, 0.01, "");
    }
    if let Some(v) = e.volume() {
        readout(ui, "Volumen", format!("{v:.0} m³"), "Ancho × largo × alto");
    }
}

fn bottom_bar(ui: &mut egui::Ui, cx: &mut EditorCx) {
    let sc = cx.project.spatial.clone();
    ui.label(egui::RichText::new("Dry/Wet").size(11.0).color(theme::BRONZE)).on_hover_text("0 % = solo sonido directo · 50 % = directo y reverberación completos · 100 % = solo reverberación");
    let mut w = sc.wet * 100.0;
    let r = ui.add(egui::Slider::new(&mut w, 0.0..=100.0).suffix(" %").fixed_decimals(0));
    if r.changed() {
        let key = gesture_key(ui, &r, "sp-wet");
        cx.invoke_coalesced("core.odeon.set_scene", json!({"field": "wet", "value": w / 100.0}), key);
    }
    ui.separator();
    ui.label(egui::RichText::new("Salida").size(11.0).color(theme::BRONZE));
    let mut g = sc.out_gain_db;
    let r = ui.add(egui::Slider::new(&mut g, -48.0..=12.0).suffix(" dB").fixed_decimals(1));
    if r.changed() {
        let key = gesture_key(ui, &r, "sp-out");
        cx.invoke_coalesced("core.odeon.set_scene", json!({"field": "out_gain_db", "value": g}), key);
    }
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let n = sources(cx.project).count();
        ui.label(egui::RichText::new(format!("{n} fuente{} · RT60 {:.2} s · {}", if n == 1 { "" } else { "s" }, sc.env.rt60[1], sc.env.name)).size(10.5).color(theme::cream_a(0.55)));
    });
}
