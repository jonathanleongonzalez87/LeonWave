//! Kratos — panel de la biblioteca de sonidos (Olympus Archive), fase 1 (Issue #70).
//! Paleta y estructura del diseño `reference/kratos_sound_design_suite_ui.html`.

use eframe::egui::{self, pos2, vec2, Align2, Color32, CornerRadius, FontId, Rect, RichText, Sense, Stroke, UiBuilder};
use serde_json::json;

use crate::api::{Editor, EditorCx};
use crate::theme;

const BG: Color32 = Color32::from_rgb(0x12, 0x12, 0x12);
const PANEL: Color32 = Color32::from_rgb(0x1F, 0x1F, 0x23);
const LINE: Color32 = Color32::from_rgb(0x2E, 0x2E, 0x34);
const MUTED: Color32 = Color32::from_rgb(0x8A, 0x8A, 0x93);
const TEXT: Color32 = Color32::from_rgb(0xD9, 0xD9, 0xD9);
const FIRE: Color32 = theme::ORANGE;

pub struct KratosEditor;

fn fmt_dur(s: f64) -> String {
    if s >= 60.0 {
        format!("{}:{:02}", (s / 60.0) as u32, (s % 60.0) as u32)
    } else {
        format!("{s:.1} s")
    }
}

impl Editor for KratosEditor {
    fn ui(&self, ui: &mut egui::Ui, cx: &mut EditorCx) {
        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, Sense::hover());
        let p = ui.painter_at(full);
        p.rect_filled(full, CornerRadius::ZERO, BG);
        let kr = cx.ctx.kratos.clone();

        // ---- Cabecera: marca y módulos (solo Olympus está activo en esta fase) ----
        let head = Rect::from_min_size(full.min, vec2(full.width(), 34.0));
        p.rect_filled(head, CornerRadius::ZERO, PANEL);
        p.line_segment([pos2(head.min.x, head.max.y), pos2(head.max.x, head.max.y)], Stroke::new(1.0, LINE));
        p.text(pos2(head.min.x + 14.0, head.center().y), Align2::LEFT_CENTER, "KRATOS", FontId::proportional(15.0), FIRE);
        p.text(pos2(head.min.x + 84.0, head.center().y + 1.0), Align2::LEFT_CENTER, "SUITE v1.0 · diseño sonoro", FontId::proportional(10.0), MUTED);
        let mut x = head.max.x - 12.0;
        for (name, on) in [("HEPHAESTUS", false), ("PROTEUS", false), ("ARES", false), ("TARTARUS", false), ("OLYMPUS", true)] {
            let g = p.layout_no_wrap(name.to_string(), FontId::proportional(10.5), if on { FIRE } else { MUTED });
            x -= g.size().x;
            p.galley(pos2(x, head.center().y - g.size().y / 2.0), g, if on { FIRE } else { MUTED });
            if on {
                p.line_segment([pos2(x, head.max.y - 1.0), pos2(x + 60.0, head.max.y - 1.0)], Stroke::new(2.0, FIRE));
            }
            x -= 18.0;
        }

        let body = Rect::from_min_max(pos2(full.min.x, head.max.y), full.max);
        let side = Rect::from_min_size(body.min, vec2(200.0_f32.min(body.width() * 0.4), body.height()));
        let main = Rect::from_min_max(pos2(side.max.x, body.min.y), body.max);
        p.rect_filled(side, CornerRadius::ZERO, PANEL);
        p.line_segment([pos2(side.max.x, side.min.y), pos2(side.max.x, side.max.y)], Stroke::new(1.0, LINE));

        // ---- Barra lateral: archivo, búsqueda y categorías ----
        let (total, scanning, root, cats, cur_cat, mut query, err) = kr.view(|v| (v.assets().len(), v.scanning(), v.root().map(|r| r.to_string_lossy().to_string()), v.categories(), v.category().map(|s| s.to_string()), v.query().to_string(), v.error().map(|s| s.to_string())));
        let mut sui = ui.new_child(UiBuilder::new().max_rect(side.shrink(10.0)).layout(egui::Layout::top_down(egui::Align::Min)).id_salt("kratos-side"));
        sui.set_clip_rect(side);
        sui.label(RichText::new(format!("OLYMPUS ARCHIVE · {total} sonidos")).size(10.0).color(MUTED));
        sui.add_space(4.0);
        let r = sui.add(egui::TextEdit::singleline(&mut query).hint_text("Buscar…").desired_width(side.width() - 20.0));
        if r.changed() {
            kr.set_query(query.clone());
        }
        sui.add_space(6.0);
        sui.label(RichText::new("CATEGORÍAS").size(9.5).color(MUTED));
        egui::ScrollArea::vertical().id_salt("kratos-cats").max_height((side.height() - 150.0).max(60.0)).show(&mut sui, |ui| {
            let mut row = |ui: &mut egui::Ui, label: &str, n: usize, on: bool| -> bool {
                let (rect, resp) = ui.allocate_exact_size(vec2(side.width() - 24.0, 24.0), Sense::click());
                if on {
                    ui.painter().rect_filled(rect, CornerRadius::same(4), theme::orange_a(0.16));
                    ui.painter().rect_filled(Rect::from_min_size(rect.min, vec2(2.0, rect.height())), CornerRadius::ZERO, FIRE);
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, CornerRadius::same(4), LINE);
                }
                ui.painter().text(pos2(rect.min.x + 10.0, rect.center().y), Align2::LEFT_CENTER, label, FontId::proportional(12.0), if on { FIRE } else { TEXT });
                ui.painter().text(pos2(rect.max.x - 6.0, rect.center().y), Align2::RIGHT_CENTER, n.to_string(), FontId::proportional(10.5), MUTED);
                resp.clicked()
            };
            if row(ui, "Todos", total, cur_cat.is_none()) {
                kr.set_category(None);
            }
            for (c, n) in &cats {
                if row(ui, c, *n, cur_cat.as_deref() == Some(c.as_str())) {
                    kr.set_category(Some(c.clone()));
                }
            }
        });
        // Pie de la barra: carpeta y licencia.
        let foot = Rect::from_min_max(pos2(side.min.x + 10.0, side.max.y - 78.0), pos2(side.max.x - 10.0, side.max.y - 8.0));
        let mut fui = ui.new_child(UiBuilder::new().max_rect(foot).layout(egui::Layout::top_down(egui::Align::Min)).id_salt("kratos-foot"));
        let shown = root.as_deref().map(|r| r.rsplit(['\\', '/']).next().unwrap_or(r).to_string()).unwrap_or_else(|| "sin carpeta".into());
        fui.label(RichText::new(format!("Carpeta: {shown}")).size(10.0).color(MUTED)).on_hover_text(root.clone().unwrap_or_default());
        fui.label(RichText::new(format!("Licencia: {}", crate::core::kratos::DEFAULT_LICENSE)).size(10.0).color(MUTED));
        fui.horizontal(|ui| {
            if theme::button(ui, "Carpeta…", false).on_hover_text("Elegir la carpeta con tus sonidos").clicked() {
                if let Some(d) = rfd::FileDialog::new().pick_folder() {
                    cx.invoke("core.kratos.set_root", json!({"path": d.to_string_lossy()}));
                }
            }
            if theme::button(ui, "Reescanear", false).clicked() {
                cx.invoke("core.kratos.rescan", json!({}));
            }
        });

        // ---- Zona principal: lista y detalle ----
        let detail_h = 290.0_f32.min(main.height() * 0.62);
        let list = Rect::from_min_max(main.min, pos2(main.max.x, main.max.y - detail_h));
        let detail = Rect::from_min_max(pos2(main.min.x, list.max.y), main.max);
        p.line_segment([pos2(detail.min.x, detail.min.y), pos2(detail.max.x, detail.min.y)], Stroke::new(1.0, LINE));

        let filtered = kr.view(|v| v.filtered());
        let sel = kr.view(|v| v.selected());
        let mut lui = ui.new_child(UiBuilder::new().max_rect(list.shrink2(vec2(12.0, 8.0))).layout(egui::Layout::top_down(egui::Align::Min)).id_salt("kratos-list"));
        lui.set_clip_rect(list);
        if scanning {
            lui.label(RichText::new("Indexando la biblioteca…").size(11.0).color(FIRE));
        } else if let Some(e) = &err {
            lui.label(RichText::new(e.as_str()).size(11.0).color(theme::RED));
        } else if total == 0 {
            lui.label(RichText::new("La biblioteca está vacía. Elige la carpeta con tus sonidos (WAV, MP3, FLAC, OGG…).").size(11.5).color(MUTED));
        } else if filtered.is_empty() {
            lui.label(RichText::new("Nada coincide con la búsqueda.").size(11.5).color(MUTED));
        }
        let row_h = 26.0;
        egui::ScrollArea::vertical().id_salt("kratos-rows").auto_shrink([false, false]).show_rows(&mut lui, row_h, filtered.len(), |ui, range| {
            for k in range {
                let idx = filtered[k];
                let Some(a) = kr.view(|v| v.assets().get(idx).cloned()) else { continue };
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), row_h - 2.0), Sense::click());
                let on = sel == Some(idx);
                if on {
                    ui.painter().rect_filled(rect, CornerRadius::same(4), theme::orange_a(0.16));
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, CornerRadius::same(4), PANEL);
                }
                let pt = ui.painter().with_clip_rect(rect);
                pt.text(pos2(rect.min.x + 10.0, rect.center().y), Align2::LEFT_CENTER, &a.name, FontId::proportional(12.0), if on { FIRE } else { TEXT });
                pt.text(pos2(rect.max.x - 200.0, rect.center().y), Align2::LEFT_CENTER, &a.category, FontId::proportional(10.5), MUTED);
                pt.text(pos2(rect.max.x - 110.0, rect.center().y), Align2::LEFT_CENTER, fmt_dur(a.duration), FontId::proportional(10.5), MUTED);
                let (rate_txt, col) = (format!("{:.1} kHz", a.rate as f32 / 1000.0), if a.low_quality() { theme::AMBER } else { MUTED });
                pt.text(pos2(rect.max.x - 10.0, rect.center().y), Align2::RIGHT_CENTER, rate_txt, FontId::proportional(10.5), col);
                if resp.clicked() {
                    cx.invoke("core.kratos.select", json!({"index": idx}));
                }
                if a.low_quality() {
                    resp.on_hover_text("Frecuencia baja: sin agudos; al subirle el pitch suena opaco");
                }
            }
        });

        // ---- Detalle: onda del sonido elegido, golpes detectados y acciones ----
        let mut dui = ui.new_child(UiBuilder::new().max_rect(detail.shrink2(vec2(12.0, 8.0))).layout(egui::Layout::top_down(egui::Align::Min)).id_salt("kratos-detail"));
        dui.set_clip_rect(detail);
        let Some(asset) = kr.selected_asset() else {
            dui.label(RichText::new("Elige un sonido para verlo y preescucharlo.").size(11.5).color(MUTED));
            return;
        };
        let loaded = kr.loaded();
        let hit_id = ui.id().with("kratos-hit");
        let mut sel_hit: Option<usize> = ui.ctx().data(|d| d.get_temp(hit_id));
        let preview = kr.view(|v| v.preview());
        dui.horizontal(|ui| {
            ui.label(RichText::new(&asset.name).size(13.0).color(TEXT));
            ui.label(RichText::new(format!("{} · {} · {:.1} kHz{}", asset.category, fmt_dur(asset.duration), asset.rate as f32 / 1000.0, if asset.channels == 1 { " · mono" } else { "" })).size(10.5).color(MUTED));
            if let Some(l) = &loaded {
                if l.truncated {
                    ui.label(RichText::new("(se cargan los primeros 2 min)").size(10.5).color(theme::AMBER));
                }
            }
        });
        // El pad de rendimiento ocupa la derecha del detalle; la onda, el resto.
        let pad_w = 250.0_f32.min(detail.width() * 0.4);
        let wave = Rect::from_min_size(dui.cursor().min, vec2((detail.width() - 24.0 - pad_w).max(120.0), (detail.height() - 70.0).max(40.0)));
        let wresp = dui.allocate_rect(wave, Sense::click());
        let wp = dui.painter_at(wave);
        wp.rect_filled(wave, CornerRadius::same(6), PANEL);
        match &loaded {
            None => {
                wp.text(wave.center(), Align2::CENTER_CENTER, if kr.view(|v| v.loading()) { "Cargando…" } else { "No se pudo cargar" }, FontId::proportional(11.0), MUTED);
            }
            Some(l) => {
                let dur = l.l.len() as f64 / l.rate as f64;
                let xs = |t: f64| wave.min.x + (t / dur) as f32 * wave.width();
                // Golpes detectados.
                if l.hits.len() > 1 {
                    for (i, (s, e)) in l.hits.iter().enumerate() {
                        let r = Rect::from_min_max(pos2(xs(*s), wave.min.y), pos2(xs(*e), wave.max.y));
                        let active = sel_hit == Some(i);
                        let playing = preview.map(|(a, b)| (a - s).abs() < 1e-6 && (b - e).abs() < 1e-6).unwrap_or(false);
                        wp.rect_filled(r, CornerRadius::ZERO, theme::orange_a(if playing { 0.40 } else if active { 0.28 } else { 0.10 }));
                        wp.text(pos2(r.min.x + 3.0, wave.min.y + 8.0), Align2::LEFT_CENTER, format!("{}", i + 1), FontId::proportional(9.0), if active { FIRE } else { MUTED });
                    }
                }
                let cy = wave.center().y;
                let amp = wave.height() * 0.45;
                for (c, (mn, mx)) in l.peaks.iter().enumerate() {
                    let x = wave.min.x + (c as f32 + 0.5) / l.peaks.len() as f32 * wave.width();
                    wp.line_segment([pos2(x, cy - mx.min(1.0) * amp), pos2(x, cy - mn.max(-1.0) * amp + 0.5)], Stroke::new(1.0, FIRE));
                }
                if wresp.clicked() {
                    if let Some(pp) = wresp.interact_pointer_pos() {
                        let t = ((pp.x - wave.min.x) / wave.width()) as f64 * dur;
                        if l.hits.len() > 1 {
                            if let Some(i) = l.hits.iter().position(|(s, e)| t >= *s && t <= *e) {
                                sel_hit = Some(i);
                                cx.invoke("core.kratos.preview", json!({"start": l.hits[i].0, "end": l.hits[i].1}));
                            }
                        } else {
                            cx.invoke("core.kratos.preview", json!({"start": t, "end": dur}));
                        }
                    }
                }
            }
        }
        dui.add_space(4.0);
        dui.horizontal(|ui| {
            let ready = loaded.is_some();
            let (hits_n, range) = loaded.as_ref().map(|l| (l.hits.len(), sel_hit.and_then(|i| l.hits.get(i).copied()))).unwrap_or((0, None));
            if ui.add_enabled(ready, egui::Button::new("▶ Todo")).clicked() {
                cx.invoke("core.kratos.preview", json!({}));
            }
            if ui.add_enabled(ready && range.is_some(), egui::Button::new("▶ Golpe")).clicked() {
                if let Some((s, e)) = range {
                    cx.invoke("core.kratos.preview", json!({"start": s, "end": e}));
                }
            }
            if ui.button("■").on_hover_text("Detener preescucha").clicked() {
                cx.invoke("core.kratos.stop", json!({}));
            }
            ui.separator();
            let label = if hits_n > 1 && range.is_some() { "+ Añadir golpe a la sesión" } else { "+ Añadir a la sesión" };
            if ui.add_enabled(ready, egui::Button::new(RichText::new(label).color(FIRE))).on_hover_text("Crea un clip en el cabezal (un paso de deshacer; el archivo original no se toca)").clicked() {
                match range {
                    Some((s, e)) if hits_n > 1 => cx.invoke("core.kratos.add_to_session", json!({"start": s, "end": e, "hit": sel_hit})),
                    _ => cx.invoke("core.kratos.add_to_session", json!({})),
                }
            }
            if hits_n > 1 {
                ui.label(RichText::new(format!("{hits_n} golpes detectados: clic en uno para elegirlo")).size(10.5).color(MUTED));
            }
        });
        // ---- Olympus Performance Core: pad X (pitch) / Y (nivel) ----
        let pad_rect = Rect::from_min_max(pos2(detail.max.x - pad_w - 6.0, detail.min.y + 34.0), pos2(detail.max.x - 12.0, detail.min.y + 34.0 + (detail.height() - 100.0).clamp(80.0, 170.0)));
        let mut pad = kr.pad();
        p.text(pos2(pad_rect.min.x, pad_rect.min.y - 12.0), Align2::LEFT_CENTER, "PERFORMANCE CORE", FontId::proportional(10.0), MUTED);
        p.rect_filled(pad_rect, CornerRadius::same(8), PANEL);
        p.rect_stroke(pad_rect, CornerRadius::same(8), Stroke::new(1.0, LINE), egui::StrokeKind::Inside);
        for k in 1..4 {
            let f = k as f32 / 4.0;
            p.line_segment([pos2(pad_rect.min.x + f * pad_rect.width(), pad_rect.min.y), pos2(pad_rect.min.x + f * pad_rect.width(), pad_rect.max.y)], Stroke::new(1.0, theme::with_a(LINE, 0.6)));
            p.line_segment([pos2(pad_rect.min.x, pad_rect.min.y + f * pad_rect.height()), pos2(pad_rect.max.x, pad_rect.min.y + f * pad_rect.height())], Stroke::new(1.0, theme::with_a(LINE, 0.6)));
        }
        let presp = ui.interact(pad_rect, ui.id().with("kratos-pad"), Sense::click_and_drag());
        let pressed = presp.is_pointer_button_down_on();
        let ready = loaded.is_some();
        if pressed && ready {
            if let Some(pp) = ui.input(|i| i.pointer.interact_pos()) {
                pad.x = ((pp.x - pad_rect.min.x) / pad_rect.width()).clamp(0.0, 1.0);
                pad.y = (1.0 - (pp.y - pad_rect.min.y) / pad_rect.height()).clamp(0.0, 1.0);
            }
            // Cada pulsación suena sobre el golpe elegido (o el archivo entero).
            let range = loaded.as_ref().and_then(|l| sel_hit.and_then(|i| l.hits.get(i).copied()).or_else(|| Some((0.0, l.l.len() as f64 / l.rate as f64))));
            if let Some((s, e)) = range {
                kr.pad_source(s, e);
            }
        } else if pad.auto && ready {
            // Auto Perform: el cursor recorre el pad solo, en una trayectoria suave.
            let t = ui.input(|i| i.time) as f32;
            pad.x = 0.5 + 0.38 * (t * 0.7).sin();
            pad.y = 0.55 + 0.30 * (t * 0.43 + 1.0).sin();
            if let Some(l) = &loaded {
                let (s, e) = sel_hit.and_then(|i| l.hits.get(i).copied()).unwrap_or((0.0, l.l.len() as f64 / l.rate as f64));
                kr.pad_source(s, e);
            }
        }
        pad.gate = ready && (pressed || pad.auto);
        kr.set_pad(|p| *p = pad);
        let cur = pos2(pad_rect.min.x + pad.x * pad_rect.width(), pad_rect.max.y - pad.y * pad_rect.height());
        let pp = ui.painter_at(pad_rect);
        pp.line_segment([pos2(cur.x, pad_rect.min.y), pos2(cur.x, pad_rect.max.y)], Stroke::new(1.0, theme::orange_a(0.35)));
        pp.line_segment([pos2(pad_rect.min.x, cur.y), pos2(pad_rect.max.x, cur.y)], Stroke::new(1.0, theme::orange_a(0.35)));
        pp.circle_filled(cur, if pad.gate { 11.0 } else { 7.0 }, theme::orange_a(if pad.gate { 0.35 } else { 0.15 }));
        pp.circle_filled(cur, 4.5, FIRE);
        pp.text(pos2(pad_rect.center().x, pad_rect.max.y - 9.0), Align2::CENTER_CENTER, if ready { "Mantén el clic y arrastra para tocar" } else { "Elige un sonido" }, FontId::proportional(9.5), theme::with_a(MUTED, 0.8));
        let semis = pad.pitch_st();
        p.text(pos2(pad_rect.min.x, pad_rect.max.y + 10.0), Align2::LEFT_CENTER, format!("PITCH {semis:+.1} st   NIVEL {:.0}%", pad.y * 100.0), FontId::proportional(10.0), MUTED);
        // Estilos, Auto Perform y captura.
        let mut brow = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(pos2(pad_rect.min.x, pad_rect.max.y + 20.0), vec2(pad_w - 6.0, 24.0))).layout(egui::Layout::left_to_right(egui::Align::Center)).id_salt("kratos-pad-btns"));
        for (label, style) in [("Regular", 0u8), ("Noisy", 1), ("Windy", 2)] {
            if theme::button(&mut brow, label, pad.style == style).on_hover_text(match style { 1 => "Realza agudos y satura: más rasgado", 2 => "Pasa-bajos suave: aire y viento", _ => "La muestra sin procesar" }).clicked() {
                kr.set_pad(|p| p.style = style);
            }
        }
        if theme::button(&mut brow, "Auto", pad.auto).on_hover_text("Auto Perform: el pad se mueve solo").clicked() {
            kr.set_pad(|p| p.auto = !p.auto);
        }
        let mut crow = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(pos2(pad_rect.min.x, pad_rect.max.y + 46.0), vec2(pad_w - 6.0, 24.0))).layout(egui::Layout::left_to_right(egui::Align::Center)).id_salt("kratos-pad-cap"));
        let capturing = kr.capturing();
        if theme::button(&mut crow, if capturing { "■ Terminar captura" } else { "● Capturar" }, capturing).on_hover_text("Graba lo que toques en el pad para añadirlo a la sesión").clicked() {
            kr.request_capture(!capturing);
        }
        if let Some(secs) = kr.captured_secs() {
            if !capturing && theme::button(&mut crow, &format!("+ Captura ({secs:.1} s)"), false).on_hover_text("Añade la interpretación capturada a la sesión").clicked() {
                cx.invoke("core.kratos.add_capture", json!({}));
            }
        }
        ui.ctx().data_mut(|d| match sel_hit {
            Some(v) => d.insert_temp(hit_id, v),
            None => d.remove::<usize>(hit_id),
        });
    }
}
