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
        let module = kr.module();
        for (name, idx) in [("HEPHAESTUS", Some(2u8)), ("PROTEUS", Some(3u8)), ("ARES", Some(1u8)), ("TARTARUS", Some(4u8)), ("OLYMPUS", Some(0u8))] {
            let on = idx == Some(module);
            let g = p.layout_no_wrap(name.to_string(), FontId::proportional(10.5), if on { FIRE } else { MUTED });
            x -= g.size().x;
            let r = Rect::from_min_size(pos2(x, head.min.y), vec2(g.size().x, head.height()));
            if let Some(i) = idx {
                let resp = ui.interact(r, ui.id().with(("kratos-tab", i)), Sense::click());
                if resp.clicked() {
                    kr.set_module(i);
                }
            }
            let col = if on { FIRE } else if idx.is_some() { TEXT } else { theme::with_a(MUTED, 0.6) };
            p.galley(pos2(x, head.center().y - g.size().y / 2.0), g.clone(), col);
            if on {
                p.line_segment([pos2(x, head.max.y - 1.0), pos2(x + r.width(), head.max.y - 1.0)], Stroke::new(2.0, FIRE));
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
        sui.label(RichText::new(format!("{} · {total} sonidos", if module == 1 { "ARES ARMORY" } else if module == 2 { "HEPHAESTUS ARMORY" } else if module == 3 { "PROTEUS ARMORY" } else if module == 4 { "TARTARUS ARMORY" } else { "OLYMPUS ARCHIVE" })).size(10.0).color(MUTED));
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
        let detail_h = (main.height() * 0.72).clamp(250.0, 400.0).min(main.height() - 70.0);
        let list = Rect::from_min_max(main.min, pos2(main.max.x, main.max.y - detail_h));
        let detail = Rect::from_min_max(pos2(main.min.x, list.max.y), main.max);
        p.line_segment([pos2(detail.min.x, detail.min.y), pos2(detail.max.x, detail.min.y)], Stroke::new(1.0, LINE));

        let filtered = kr.view(|v| v.filtered());
        let sel = kr.view(|v| v.selected());
        let layer_assets = if module == 4 { [None; 4] } else if module == 3 { kr.mor_assets() } else if module == 2 { kr.eng_assets() } else { kr.layer_assets() };
        let active_layer = if module == 4 { 0 } else if module == 3 { kr.morph().active } else if module == 2 { kr.engine().active } else { kr.layer_active() };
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
                let on = if module >= 1 { layer_assets[active_layer] == Some(idx) } else { sel == Some(idx) };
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
                    if module == 4 {
                        if kr.tar_active() == 3 {
                            kr.assign_tar_trigger(idx);
                        } else {
                            kr.assign_tar_source(idx);
                        }
                    } else if module == 3 {
                        kr.assign_mor(active_layer, idx);
                    } else if module == 2 {
                        kr.assign_eng(active_layer, idx);
                    } else if module == 1 {
                        kr.assign_layer(active_layer, idx);
                    } else {
                        cx.invoke("core.kratos.select", json!({"index": idx}));
                    }
                }
                if a.low_quality() {
                    resp.on_hover_text("Frecuencia baja: sin agudos; al subirle el pitch suena opaco");
                }
            }
        });

        let mut detail = detail;
        if (1..=4).contains(&module) {
            let bar = Rect::from_min_size(detail.min + vec2(12.0, 6.0), vec2(detail.width() - 24.0, 24.0));
            presets_bar(ui, cx, &kr, module, bar);
            detail.min.y += 30.0;
        }
        if module == 4 {
            tartarus_ui(ui, cx, &kr, detail.shrink2(vec2(12.0, 8.0)));
            return;
        }
        if module == 3 {
            proteus_ui(ui, cx, &kr, detail.shrink2(vec2(12.0, 8.0)));
            return;
        }
        if module == 2 {
            hephaestus_ui(ui, cx, &kr, detail.shrink2(vec2(12.0, 8.0)));
            return;
        }
        if module == 1 {
            ares_ui(ui, cx, &kr, detail.shrink2(vec2(12.0, 8.0)));
            return;
        }
        // ---- Detalle: Olympus Performance Core (cabecera, onda, acciones y dos pads) ----
        let mut dui = ui.new_child(UiBuilder::new().max_rect(detail.shrink2(vec2(12.0, 8.0))).layout(egui::Layout::top_down(egui::Align::Min)).id_salt("kratos-detail"));
        dui.set_clip_rect(detail);
        let Some(asset) = kr.selected_asset() else {
            dui.label(RichText::new("Elige un sonido para verlo y tocarlo en los pads.").size(11.5).color(MUTED));
            return;
        };
        let loaded = kr.loaded();
        let ready = loaded.is_some();
        let hit_id = ui.id().with("kratos-hit");
        let mut sel_hit: Option<usize> = ui.ctx().data(|d| d.get_temp(hit_id));
        let preview = kr.view(|v| v.preview());
        let inner = detail.shrink2(vec2(12.0, 8.0));
        // Cabecera: título del módulo, sonido activo y AUTO PERFORM.
        p.text(pos2(inner.min.x, inner.min.y + 5.0), Align2::LEFT_CENTER, "OLYMPUS PERFORMANCE CORE", FontId::proportional(9.5), MUTED);
        let meta = format!("{} · {} · {:.1} kHz{}{}", asset.category, fmt_dur(asset.duration), asset.rate as f32 / 1000.0, if asset.channels == 1 { " · mono" } else { "" }, if loaded.as_ref().map(|l| l.truncated).unwrap_or(false) { " · primeros 2 min" } else { "" });
        p.text(pos2(inner.min.x, inner.min.y + 21.0), Align2::LEFT_CENTER, &asset.name, FontId::proportional(13.5), Color32::WHITE);
        p.text(pos2(inner.min.x, inner.min.y + 36.0), Align2::LEFT_CENTER, meta, FontId::proportional(10.0), MUTED);
        let mut pad = kr.pad();
        let auto_rect = Rect::from_min_size(pos2(inner.max.x - 128.0, inner.min.y + 6.0), vec2(128.0, 26.0));
        let aresp = ui.interact(auto_rect, ui.id().with("kratos-auto"), Sense::click());
        p.rect_filled(auto_rect, CornerRadius::same(6), if pad.auto { theme::ORANGE } else if aresp.hovered() { Color32::from_rgb(0xFF, 0x7E, 0x45) } else { theme::ORANGE });
        p.text(auto_rect.center(), Align2::CENTER_CENTER, if pad.auto { "■ AUTO PERFORM" } else { "▶ AUTO PERFORM" }, FontId::proportional(11.0), Color32::from_rgb(0x0A, 0x0A, 0x0B));
        if aresp.clicked() {
            kr.set_pad(|p| p.auto = !p.auto);
            pad.auto = !pad.auto;
        }
        p.line_segment([pos2(inner.min.x, inner.min.y + 44.0), pos2(inner.max.x, inner.min.y + 44.0)], Stroke::new(1.0, LINE));

        // Onda con los golpes (franja baja).
        let wave = Rect::from_min_size(pos2(inner.min.x, inner.min.y + 50.0), vec2(inner.width(), 42.0));
        let wresp = ui.interact(wave, ui.id().with("kratos-wave"), Sense::click());
        let wp = ui.painter_at(wave);
        wp.rect_filled(wave, CornerRadius::same(6), PANEL);
        match &loaded {
            None => {
                wp.text(wave.center(), Align2::CENTER_CENTER, if kr.view(|v| v.loading()) { "Cargando…" } else { "No se pudo cargar" }, FontId::proportional(11.0), MUTED);
            }
            Some(l) => {
                let dur = l.l.len() as f64 / l.rate as f64;
                let xs = |t: f64| wave.min.x + (t / dur) as f32 * wave.width();
                if l.hits.len() > 1 {
                    for (i, (s, e)) in l.hits.iter().enumerate() {
                        let r = Rect::from_min_max(pos2(xs(*s), wave.min.y), pos2(xs(*e), wave.max.y));
                        let active = sel_hit == Some(i);
                        let playing = preview.map(|(a, b)| (a - s).abs() < 1e-6 && (b - e).abs() < 1e-6).unwrap_or(false);
                        wp.rect_filled(r, CornerRadius::ZERO, theme::orange_a(if playing { 0.40 } else if active { 0.28 } else { 0.10 }));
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
        // Acciones.
        let mut brow = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(pos2(inner.min.x, wave.max.y + 5.0), vec2(inner.width(), 24.0))).layout(egui::Layout::left_to_right(egui::Align::Center)).id_salt("kratos-actions"));
        let (hits_n, range) = loaded.as_ref().map(|l| (l.hits.len(), sel_hit.and_then(|i| l.hits.get(i).copied()))).unwrap_or((0, None));
        if brow.add_enabled(ready, egui::Button::new("▶ Todo")).clicked() {
            cx.invoke("core.kratos.preview", json!({}));
        }
        if brow.add_enabled(ready && range.is_some(), egui::Button::new("▶ Golpe")).clicked() {
            if let Some((s, e)) = range {
                cx.invoke("core.kratos.preview", json!({"start": s, "end": e}));
            }
        }
        if brow.button("■").on_hover_text("Detener preescucha").clicked() {
            cx.invoke("core.kratos.stop", json!({}));
        }
        brow.separator();
        let label = if hits_n > 1 && range.is_some() { "+ Golpe a la sesión" } else { "+ Añadir a la sesión" };
        if brow.add_enabled(ready, egui::Button::new(RichText::new(label).color(FIRE))).on_hover_text("Crea un clip en el cabezal (un paso de deshacer; el original no se toca)").clicked() {
            match range {
                Some((s, e)) if hits_n > 1 => cx.invoke("core.kratos.add_to_session", json!({"start": s, "end": e, "hit": sel_hit})),
                _ => cx.invoke("core.kratos.add_to_session", json!({})),
            }
        }
        brow.separator();
        let capturing = kr.capturing();
        if theme::button(&mut brow, if capturing { "■ Terminar captura" } else { "● Capturar" }, capturing).on_hover_text("Graba lo que toques en los pads para añadirlo a la sesión").clicked() {
            kr.request_capture(!capturing);
        }
        if let Some(secs) = kr.captured_secs() {
            if !capturing && theme::button(&mut brow, &format!("+ Captura ({secs:.1} s)"), false).on_hover_text("Añade la interpretación capturada a la sesión").clicked() {
                cx.invoke("core.kratos.add_capture", json!({}));
            }
        }
        if hits_n > 1 {
            brow.label(RichText::new(format!("{hits_n} golpes: clic en la onda para elegir")).size(10.0).color(MUTED));
        }

        // ---- Los dos pads, como en el diseño ----
        let top = brow_bottom(wave.max.y + 5.0 + 24.0 + 6.0);
        let gap = 14.0;
        let col_w = (inner.width() - gap) / 2.0;
        let pad_h = (inner.max.y - top - 34.0).max(70.0);
        let r1 = Rect::from_min_size(pos2(inner.min.x, top + 16.0), vec2(col_w, pad_h));
        let r2 = Rect::from_min_size(pos2(inner.min.x + col_w + gap, top + 16.0), vec2(col_w, pad_h));
        let mono = FontId::monospace(10.0);
        // Rótulos.
        p.text(pos2(r1.min.x, top + 7.0), Align2::LEFT_CENTER, "LEVEL (Y)", mono.clone(), MUTED);
        p.text(pos2(r1.max.x, top + 7.0), Align2::RIGHT_CENTER, format!("X: {:.0}% | Y: {:.0}%", pad.x * 100.0, pad.y * 100.0), mono.clone(), FIRE);
        p.text(pos2(r1.max.x, r1.max.y + 10.0), Align2::RIGHT_CENTER, format!("PITCH (X) {:+.1} st", pad.pitch_st()), mono.clone(), MUTED);
        p.text(pos2(r2.min.x, top + 7.0), Align2::LEFT_CENTER, "REGULAR", mono.clone(), MUTED);
        p.text(pos2(r2.max.x, top + 7.0), Align2::RIGHT_CENTER, "NOISY", mono.clone(), MUTED);
        p.text(pos2(r2.min.x, r2.max.y + 10.0), Align2::LEFT_CENTER, "WINDY", mono.clone(), MUTED);
        p.text(pos2(r2.center().x, r2.max.y + 10.0), Align2::CENTER_CENTER, format!("{:.0}% / {:.0}%", pad.tx * 100.0, (1.0 - pad.ty) * 100.0), mono.clone(), theme::CREAM);
        p.text(pos2(r2.max.x, r2.max.y + 10.0), Align2::RIGHT_CENTER, "SOFT", mono.clone(), MUTED);
        // Fondo, retícula y adornos de cada pad.
        let pp = ui.painter();
        for (r, which) in [(r1, 1), (r2, 2)] {
            let pc = pp.with_clip_rect(r);
            pc.rect_filled(r, CornerRadius::same(10), Color32::from_rgb(0x0A, 0x0A, 0x0B));
            let g = Stroke::new(1.0, Color32::from_white_alpha(10));
            let mut x = r.min.x + 24.0;
            while x < r.max.x {
                pc.line_segment([pos2(x, r.min.y), pos2(x, r.max.y)], g);
                x += 24.0;
            }
            let mut y = r.min.y + 24.0;
            while y < r.max.y {
                pc.line_segment([pos2(r.min.x, y), pos2(r.max.x, y)], g);
                y += 24.0;
            }
            if which == 1 {
                pc.rect_stroke(r.shrink(24.0), CornerRadius::same(255), Stroke::new(1.0, theme::with_a(LINE, 0.8)), egui::StrokeKind::Inside);
                pc.rect_stroke(r.shrink(64.0_f32.min(r.height() * 0.3)), CornerRadius::same(255), Stroke::new(1.0, theme::orange_a(0.22)), egui::StrokeKind::Inside);
            } else {
                let s = r.width().min(r.height()) / 200.0;
                let c = r.center();
                pc.circle_stroke(pos2(c.x - 30.0 * s, c.y), 65.0 * s, Stroke::new(1.0, Color32::from_rgba_unmultiplied(0xD9, 0xD9, 0xD9, 70)));
                pc.circle_stroke(pos2(c.x + 30.0 * s, c.y), 65.0 * s, Stroke::new(1.0, theme::orange_a(0.30)));
            }
            pc.rect_stroke(r, CornerRadius::same(10), Stroke::new(1.0, LINE), egui::StrokeKind::Inside);
        }
        p.text(pos2(r1.center().x, r1.max.y - 10.0), Align2::CENTER_CENTER, if ready { "Click o arrastra para disparar sonido" } else { "Elige un sonido" }, mono.clone(), theme::with_a(MUTED, 0.85));
        // Interacción.
        let (h1, h2) = (ui.interact(r1, ui.id().with("kratos-pad1"), Sense::click_and_drag()), ui.interact(r2, ui.id().with("kratos-pad2"), Sense::click_and_drag()));
        let (d1, d2) = (h1.is_pointer_button_down_on(), h2.is_pointer_button_down_on());
        let pos = ui.input(|i| i.pointer.interact_pos());
        if ready {
            if let Some(pt) = pos {
                if d1 {
                    pad.x = ((pt.x - r1.min.x) / r1.width()).clamp(0.0, 1.0);
                    pad.y = (1.0 - (pt.y - r1.min.y) / r1.height()).clamp(0.0, 1.0);
                }
                if d2 {
                    pad.tx = ((pt.x - r2.min.x) / r2.width()).clamp(0.0, 1.0);
                    pad.ty = ((pt.y - r2.min.y) / r2.height()).clamp(0.0, 1.0);
                }
            }
            if pad.auto && !d1 && !d2 {
                // Auto Perform: los cursores recorren los pads solos con trayectorias suaves.
                let t = ui.input(|i| i.time) as f32;
                pad.x = 0.5 + 0.38 * (t * 0.7).sin();
                pad.y = 0.55 + 0.30 * (t * 0.43 + 1.0).sin();
                pad.tx = 0.5 + 0.40 * (t * 0.31 + 0.5).sin();
                pad.ty = 0.5 + 0.40 * (t * 0.53).cos();
            }
            if d1 || d2 || pad.auto {
                let (s, e) = loaded.as_ref().map(|l| sel_hit.and_then(|i| l.hits.get(i).copied()).unwrap_or((0.0, l.l.len() as f64 / l.rate as f64))).unwrap_or((0.0, 0.0));
                kr.pad_source(s, e);
            }
        }
        pad.gate = ready && (d1 || d2 || pad.auto);
        kr.set_pad(|p| *p = pad);
        let pp = ui.painter();
        let c1 = pos2(r1.min.x + pad.x * r1.width(), r1.max.y - pad.y * r1.height());
        let c2 = pos2(r2.min.x + pad.tx * r2.width(), r2.min.y + pad.ty * r2.height());
        pp.circle_filled(c1, if pad.gate { 15.0 } else { 11.0 }, theme::orange_a(if pad.gate { 0.30 } else { 0.12 }));
        pp.circle_filled(c1, 8.0, theme::orange_a(0.30));
        pp.circle_stroke(c1, 8.0, Stroke::new(2.0, FIRE));
        pp.circle_filled(c2, if pad.gate { 14.0 } else { 10.0 }, Color32::from_white_alpha(if pad.gate { 40 } else { 18 }));
        pp.circle_filled(c2, 8.0, Color32::from_white_alpha(40));
        pp.circle_stroke(c2, 8.0, Stroke::new(2.0, Color32::WHITE));
        ui.ctx().data_mut(|d| match sel_hit {
            Some(v) => d.insert_temp(hit_id, v),
            None => d.remove::<usize>(hit_id),
        });
    }
}

fn brow_bottom(y: f32) -> f32 {
    y
}

const LAYER_COLORS: [Color32; 4] = [Color32::from_rgb(0xFB, 0xBF, 0x24), theme::ORANGE, Color32::from_rgb(0xFB, 0x71, 0x85), Color32::from_rgb(0x22, 0xD3, 0xEE)];

/// Ares: cuatro capas con línea de tiempo de desfases y mezcla (diseño del HTML, pestaña 3).
fn ares_ui(ui: &mut egui::Ui, cx: &mut EditorCx, kr: &crate::core::kratos::Kratos, area: Rect) {
    use crate::core::kratos::{LAYER_NAMES, LAYER_ROLES, OFFSET_MAX_MS};
    let p = ui.painter_at(area);
    let layers = kr.layers();
    let active = kr.layer_active();
    let any_audio = layers.iter().any(|l| l.secs > 0.0);
    // Fila superior: capas y disparadores.
    let mut x = area.min.x;
    for i in 0..4 {
        let label = LAYER_NAMES[i].to_string();
        let g = p.layout_no_wrap(label, FontId::proportional(11.0), LAYER_COLORS[i]);
        let r = Rect::from_min_size(pos2(x, area.min.y), vec2(g.size().x + 16.0, 24.0));
        let resp = ui.interact(r, ui.id().with(("ares-chip", i)), Sense::click());
        p.rect_filled(r, CornerRadius::same(5), theme::with_a(LAYER_COLORS[i], if active == i { 0.30 } else { 0.12 }));
        p.rect_stroke(r, CornerRadius::same(5), Stroke::new(1.0, theme::with_a(LAYER_COLORS[i], if active == i { 0.9 } else { 0.4 })), egui::StrokeKind::Inside);
        p.galley(pos2(r.min.x + 10.0, r.center().y - g.size().y / 2.0), g, LAYER_COLORS[i]);
        if resp.on_hover_text("Elige la capa y luego un sonido de la lista").clicked() {
            kr.set_layer_active(i);
        }
        x = r.max.x + 6.0;
    }
    let playing = kr.ares_playing();
    let fire = Rect::from_min_size(pos2(area.max.x - 112.0, area.min.y), vec2(112.0, 24.0));
    let fresp = ui.interact(fire, ui.id().with("ares-fire"), Sense::click());
    p.rect_filled(fire, CornerRadius::same(6), if any_audio { if fresp.hovered() { Color32::from_rgb(0xFF, 0x7E, 0x45) } else { FIRE } } else { theme::with_a(FIRE, 0.35) });
    p.text(fire.center(), Align2::CENTER_CENTER, if playing.is_some() { "■ STOP" } else { "STRIKE WEAPON" }, FontId::proportional(11.0), Color32::from_rgb(0x0A, 0x0A, 0x0B));
    if fresp.clicked() {
        if playing.is_some() {
            kr.stop();
        } else if let Err(e) = kr.fire_arsenal() {
            cx.toast(&e);
        }
    }
    let looping = kr.ares_loop();
    let lp = Rect::from_min_size(pos2(fire.min.x - 54.0, area.min.y), vec2(48.0, 24.0));
    let lresp = ui.interact(lp, ui.id().with("ares-loop"), Sense::click());
    p.rect_filled(lp, CornerRadius::same(6), if looping { theme::orange_a(0.25) } else { Color32::from_rgb(0x0A, 0x0A, 0x0B) });
    p.rect_stroke(lp, CornerRadius::same(6), Stroke::new(1.0, if looping { FIRE } else if lresp.hovered() { TEXT } else { LINE }), egui::StrokeKind::Inside);
    p.text(lp.center(), Align2::CENTER_CENTER, "LOOP", FontId::monospace(10.0), if looping { FIRE } else { TEXT });
    if lresp.on_hover_text("Repite la mezcla sin pulsar STRIKE; los cambios se oyen en vivo").clicked() {
        kr.set_ares_loop(!looping);
    }
    let rand = Rect::from_min_size(pos2(lp.min.x - 78.0, area.min.y), vec2(72.0, 24.0));
    let rresp = ui.interact(rand, ui.id().with("ares-rand"), Sense::click());
    p.rect_filled(rand, CornerRadius::same(6), Color32::from_rgb(0x0A, 0x0A, 0x0B));
    p.rect_stroke(rand, CornerRadius::same(6), Stroke::new(1.0, if rresp.hovered() { FIRE } else { LINE }), egui::StrokeKind::Inside);
    p.text(rand.center(), Align2::CENTER_CENTER, "RANDOM", FontId::monospace(10.0), TEXT);
    if rresp.on_hover_text("Elige un sonido al azar para cada capa, con desfases y niveles nuevos").clicked() {
        kr.randomize_arsenal();
    }

    // Línea de tiempo multicapa: arrastra una barra para cambiar su desfase.
    let tl = Rect::from_min_max(pos2(area.min.x, area.min.y + 32.0), pos2(area.max.x, area.min.y + 32.0 + 98.0));
    p.rect_filled(tl, CornerRadius::same(8), Color32::from_rgb(0x0A, 0x0A, 0x0B));
    p.rect_stroke(tl, CornerRadius::same(8), Stroke::new(1.0, LINE), egui::StrokeKind::Inside);
    p.text(pos2(tl.min.x + 8.0, tl.min.y + 9.0), Align2::LEFT_CENTER, "MULTI-LAYER TIMELINE OFFSET", FontId::monospace(9.0), MUTED);
    let span_ms = layers.iter().map(|l| l.offset_ms as f64 + l.secs * 1000.0).fold(500.0, f64::max).min(OFFSET_MAX_MS as f64 + 6000.0);
    p.text(pos2(tl.max.x - 8.0, tl.min.y + 9.0), Align2::RIGHT_CENTER, format!("0 ms ——— {:.0} ms", span_ms), FontId::monospace(9.0), MUTED);
    let lane_x0 = tl.min.x + 8.0;
    let lane_w = tl.width() - 16.0;
    for i in 0..4 {
        let lane = Rect::from_min_size(pos2(lane_x0, tl.min.y + 20.0 + i as f32 * 19.0), vec2(lane_w, 17.0));
        p.rect_filled(lane, CornerRadius::same(4), PANEL);
        let lv = &layers[i];
        if lv.loading {
            p.text(lane.min + vec2(6.0, 8.5), Align2::LEFT_CENTER, "cargando…", FontId::proportional(9.0), MUTED);
            continue;
        }
        if lv.secs <= 0.0 {
            continue;
        }
        let bx = lane.min.x + (lv.offset_ms as f64 / span_ms) as f32 * lane_w;
        let bw = ((lv.secs * 1000.0 / span_ms) as f32 * lane_w).max(8.0);
        let bar = Rect::from_min_size(pos2(bx, lane.min.y + 2.5), vec2(bw.min(lane.max.x - bx), 12.0));
        let resp = ui.interact(Rect::from_min_max(bar.min, pos2(bar.max.x - 6.0, bar.max.y)), ui.id().with(("ares-bar", i)), Sense::click_and_drag());
        if resp.dragged() {
            let dms = resp.drag_delta().x / lane_w * span_ms as f32;
            kr.set_layer(i, |l| l.offset_ms += dms);
        }
        if resp.clicked() || resp.drag_started() {
            kr.set_layer_active(i);
        }
        // Borde derecho: arrastrarlo recorta la duración; doble clic la devuelve completa.
        let edge = Rect::from_min_max(pos2(bar.max.x - 7.0, bar.min.y), bar.max);
        let eresp = ui.interact(edge, ui.id().with(("ares-trim", i)), Sense::click_and_drag());
        if eresp.hovered() || eresp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        if eresp.dragged() {
            let new_s = lv.secs + (eresp.drag_delta().x / lane_w) as f64 * span_ms / 1000.0;
            kr.set_layer(i, |l| l.trim_s = Some(new_s.max(0.03)));
        }
        if eresp.double_clicked() {
            kr.set_layer(i, |l| l.trim_s = None);
        }
        let col = if lv.mute { theme::with_a(LAYER_COLORS[i], 0.25) } else { theme::with_a(LAYER_COLORS[i], if i == 1 { 1.0 } else { 0.8 }) };
        p.rect_filled(bar, CornerRadius::same(3), col);
        p.rect_filled(Rect::from_min_max(pos2(bar.max.x - 3.0, bar.min.y + 2.0), pos2(bar.max.x - 1.5, bar.max.y - 2.0)), CornerRadius::ZERO, Color32::from_black_alpha(110));
        p.text(pos2(bar.min.x + 4.0, bar.center().y), Align2::LEFT_CENTER, format!("+{:.0} · {:.0} ms", lv.offset_ms, lv.secs * 1000.0), FontId::monospace(8.5), Color32::from_rgb(0x0A, 0x0A, 0x0B));
        resp.on_hover_text(format!("{} · arrastra para el desfase; el borde derecho recorta (doble clic: completo)", lv.name));
    }
    // Cabezal de la reproducción.
    if let Some((len, pos)) = playing {
        let t_ms = pos * 1000.0;
        if len > 0.0 && t_ms <= span_ms + 1.0 {
            let x = lane_x0 + (t_ms / span_ms).min(1.0) as f32 * lane_w;
            p.line_segment([pos2(x, tl.min.y + 16.0), pos2(x, tl.max.y - 3.0)], Stroke::new(1.5, Color32::WHITE));
            p.add(egui::Shape::convex_polygon(vec![pos2(x - 4.0, tl.min.y + 16.0), pos2(x + 4.0, tl.min.y + 16.0), pos2(x, tl.min.y + 21.0)], Color32::WHITE, Stroke::NONE));
        }
    }

    // Cuatro canales de mezcla.
    let top = tl.max.y + 8.0;
    let gap = 8.0;
    let cw = (area.width() - 3.0 * gap) / 4.0;
    let ch = (area.max.y - top - 22.0).clamp(60.0, 112.0);
    for i in 0..4 {
        let r = Rect::from_min_size(pos2(area.min.x + i as f32 * (cw + gap), top), vec2(cw, ch));
        p.rect_filled(r, CornerRadius::same(8), Color32::from_rgb(0x0A, 0x0A, 0x0B));
        p.rect_stroke(r, CornerRadius::same(8), Stroke::new(1.0, if active == i { theme::with_a(LAYER_COLORS[i], 0.6) } else { LINE }), egui::StrokeKind::Inside);
        let lv = &layers[i];
        p.text(pos2(r.center().x, r.min.y + 11.0), Align2::CENTER_CENTER, LAYER_NAMES[i], FontId::proportional(11.5), LAYER_COLORS[i]);
        p.text(pos2(r.center().x, r.min.y + 24.0), Align2::CENTER_CENTER, LAYER_ROLES[i], FontId::monospace(9.0), MUTED);
        let nm = if let Some(e) = &lv.error { e.clone() } else if lv.name.is_empty() { "— sin sonido —".to_string() } else { lv.name.clone() };
        let pt = p.with_clip_rect(r.shrink2(vec2(4.0, 0.0)));
        pt.text(pos2(r.center().x, r.min.y + 38.0), Align2::CENTER_CENTER, nm, FontId::proportional(9.5), if lv.error.is_some() { theme::RED } else { TEXT });
        // Quitar el sonido de la capa.
        if !lv.name.is_empty() || lv.loading {
            let xb = Rect::from_min_size(pos2(r.max.x - 18.0, r.min.y + 3.0), vec2(15.0, 15.0));
            let xr = ui.interact(xb, ui.id().with(("ares-clear", i)), Sense::click());
            let (xc, xcol) = (xb.center(), if xr.hovered() { theme::RED } else { MUTED });
            p.line_segment([xc + vec2(-3.5, -3.5), xc + vec2(3.5, 3.5)], Stroke::new(1.5, xcol));
            p.line_segment([xc + vec2(-3.5, 3.5), xc + vec2(3.5, -3.5)], Stroke::new(1.5, xcol));
            if xr.on_hover_text("Quitar el sonido de esta capa").clicked() {
                kr.clear_layer(i);
            }
        }
        // Fader horizontal de ganancia.
        let sl = Rect::from_min_size(pos2(r.min.x + 10.0, r.min.y + 50.0), vec2(r.width() - 20.0, 14.0));
        let sresp = ui.interact(sl, ui.id().with(("ares-gain", i)), Sense::click_and_drag());
        if sresp.dragged() || sresp.clicked() {
            if let Some(pp) = ui.input(|i| i.pointer.interact_pos()) {
                let g = ((pp.x - sl.min.x) / sl.width()).clamp(0.0, 1.0);
                kr.set_layer(i, |l| l.gain = g);
            }
        }
        let cy = sl.center().y;
        p.line_segment([pos2(sl.min.x, cy), pos2(sl.max.x, cy)], Stroke::new(3.0, LINE));
        p.line_segment([pos2(sl.min.x, cy), pos2(sl.min.x + lv.gain * sl.width(), cy)], Stroke::new(3.0, LAYER_COLORS[i]));
        p.circle_filled(pos2(sl.min.x + lv.gain * sl.width(), cy), 5.5, Color32::WHITE);
        p.text(pos2(r.center().x, r.min.y + 76.0), Align2::CENTER_CENTER, format!("{:.0}%", lv.gain * 100.0), FontId::monospace(9.0), MUTED);
        // M y S.
        for (k, (txt, on)) in [("M", lv.mute), ("S", lv.solo)].into_iter().enumerate() {
            let b = Rect::from_min_size(pos2(r.center().x - 24.0 + k as f32 * 26.0, r.min.y + 88.0), vec2(22.0, 17.0));
            let resp = ui.interact(b, ui.id().with(("ares-ms", i, k)), Sense::click());
            p.rect_filled(b, CornerRadius::same(4), if on { theme::with_a(LAYER_COLORS[i], 0.45) } else { LINE });
            p.text(b.center(), Align2::CENTER_CENTER, txt, FontId::monospace(9.5), if on { Color32::WHITE } else { MUTED });
            if resp.clicked() {
                kr.set_layer(i, |l| if k == 0 { l.mute = !l.mute } else { l.solo = !l.solo });
            }
        }
        if ui.interact(Rect::from_min_size(r.min, vec2(r.width() - 20.0, 46.0)), ui.id().with(("ares-sel", i)), Sense::click()).clicked() {
            kr.set_layer_active(i);
        }
    }
    // Añadir a la sesión.
    if any_audio {
        let b = Rect::from_min_size(pos2(area.max.x - 170.0, top + ch + 4.0), vec2(170.0, 18.0));
        let resp = ui.interact(b, ui.id().with("ares-add"), Sense::click());
        p.text(b.right_center(), Align2::RIGHT_CENTER, "+ Añadir mezcla a la sesión", FontId::proportional(10.5), if resp.hovered() { Color32::WHITE } else { FIRE });
        if resp.clicked() {
            cx.invoke("core.kratos.add_arsenal", json!({}));
        }
    }
}

fn arc_points(c: egui::Pos2, r: f32, a0: f32, a1: f32) -> Vec<egui::Pos2> {
    let n = (((a1 - a0).abs() / 0.06) as usize).max(2);
    (0..=n).map(|i| {
        let a = a0 + (a1 - a0) * i as f32 / n as f32;
        c + vec2(a.cos(), a.sin()) * r
    }).collect()
}

/// Hephaestus: acelerador con RPM, curva de respuesta y cuatro canales de motor con muestras reales.
fn hephaestus_ui(ui: &mut egui::Ui, cx: &mut EditorCx, kr: &crate::core::kratos::Kratos, area: Rect) {
    use crate::core::kratos::{eng_pitch_st, gear_of, rpm_norm, ENG_CURVE, ENG_NAMES, IDLE_RPM, REDLINE_RPM};
    let p = ui.painter_at(area);
    let mono = FontId::monospace(9.5);
    let eng = kr.engine();
    let chs = kr.eng_layers();
    let ink = Color32::from_rgb(0x0A, 0x0A, 0x0B);
    // Fila superior: modos y nombre del motor.
    let mut x = area.min.x;
    for (label, one) in [("LOOP", false), ("ONE SHOT", true)] {
        let g = p.layout_no_wrap(label.to_string(), FontId::proportional(11.0), if eng.oneshot == one { ink } else { TEXT });
        let r = Rect::from_min_size(pos2(x, area.min.y), vec2(g.size().x + 20.0, 22.0));
        let resp = ui.interact(r, ui.id().with(("eng-mode", one)), Sense::click());
        p.rect_filled(r, CornerRadius::same(5), if eng.oneshot == one { FIRE } else { Color32::from_rgb(0x0A, 0x0A, 0x0B) });
        if eng.oneshot != one {
            p.rect_stroke(r, CornerRadius::same(5), Stroke::new(1.0, LINE), egui::StrokeKind::Inside);
        }
        p.galley(pos2(r.min.x + 10.0, r.center().y - g.size().y / 2.0), g, TEXT);
        if resp.on_hover_text(if one { "Cada encendido suena la muestra una vez" } else { "La muestra se repite mientras el motor está encendido" }).clicked() {
            kr.set_engine(|e| e.oneshot = one);
        }
        x = r.max.x + 6.0;
    }
    let rr = Rect::from_min_size(pos2(x + 6.0, area.min.y), vec2(72.0, 22.0));
    let rresp = ui.interact(rr, ui.id().with("eng-random"), Sense::click());
    p.rect_filled(rr, CornerRadius::same(5), Color32::from_rgb(0x0A, 0x0A, 0x0B));
    p.rect_stroke(rr, CornerRadius::same(5), Stroke::new(1.0, if rresp.hovered() { FIRE } else { LINE }), egui::StrokeKind::Inside);
    p.text(rr.center(), Align2::CENTER_CENTER, "RANDOM", FontId::monospace(10.0), TEXT);
    if rresp.on_hover_text("Elige un sonido al azar para cada canal del motor").clicked() {
        kr.randomize_engine();
    }
    // La captura lista se manda a la Multipista desde aquí, siempre a la vista.
    if let Some(secs) = kr.captured_secs() {
        if !kr.capturing() {
            let g = p.layout_no_wrap(format!("+ SESIÓN ({secs:.1} s)"), FontId::proportional(10.5), ink);
            let cr = Rect::from_min_size(pos2(rr.max.x + 6.0, area.min.y), vec2(g.size().x + 18.0, 22.0));
            let cresp = ui.interact(cr, ui.id().with("eng-send"), Sense::click());
            p.rect_filled(cr, CornerRadius::same(5), if cresp.hovered() { Color32::from_rgb(0xFF, 0x7E, 0x45) } else { FIRE });
            p.galley(pos2(cr.min.x + 9.0, cr.center().y - g.size().y / 2.0), g, ink);
            if cresp.on_hover_text("Añade lo capturado a la Multipista como un clip en el cabezal").clicked() {
                cx.invoke("core.kratos.add_capture", json!({}));
            }
        }
    }
    p.text(pos2(area.max.x, area.min.y + 11.0), Align2::RIGHT_CENTER, "HEPHAESTUS FORGE: MOTOR + TURBINA", mono.clone(), MUTED);

    let top = area.min.y + 30.0;
    let lw = (area.width() * 0.37).clamp(170.0, 240.0);
    let left = Rect::from_min_max(pos2(area.min.x, top), pos2(area.min.x + lw, area.max.y));
    let right = Rect::from_min_max(pos2(left.max.x + 12.0, top), area.max);

    // ---- Izquierda: acelerador y tacómetro ----
    p.text(pos2(left.min.x, left.min.y + 5.0), Align2::LEFT_CENTER, "THROTTLE & RPM", FontId::proportional(10.5), Color32::WHITE);
    p.text(pos2(left.max.x, left.min.y + 5.0), Align2::RIGHT_CENTER, format!("{:.0} RPM", eng.rpm), FontId::monospace(10.5), FIRE);
    let dial_d = (left.height() - 84.0).clamp(80.0, 150.0).min(left.width());
    let c = pos2(left.center().x, left.min.y + 16.0 + dial_d / 2.0);
    let rad = dial_d / 2.0;
    p.circle_filled(c, rad, Color32::from_rgb(0x0A, 0x0A, 0x0B));
    p.circle_stroke(c, rad, Stroke::new(3.0, theme::CARBON));
    let (a0, a1) = (135f32.to_radians(), 405f32.to_radians());
    p.add(egui::Shape::line(arc_points(c, rad - 7.0, a0, a1), Stroke::new(3.0, LINE)));
    let n = rpm_norm(eng.rpm);
    p.add(egui::Shape::line(arc_points(c, rad - 7.0, a0, a0 + (a1 - a0) * n.max(0.005)), Stroke::new(3.0, FIRE)));
    for k in 0..=9 {
        let a = a0 + (a1 - a0) * k as f32 / 9.0;
        let d = vec2(a.cos(), a.sin());
        p.line_segment([c + d * (rad - 13.0), c + d * (rad - 10.0)], Stroke::new(1.0, if k >= 8 { theme::RED } else { MUTED }));
    }
    let an = a0 + (a1 - a0) * n;
    let dn = vec2(an.cos(), an.sin());
    p.line_segment([c + dn * (rad * 0.28), c + dn * (rad - 16.0)], Stroke::new(2.0, Color32::WHITE));
    p.circle_filled(c, 3.5, FIRE);
    p.text(c + vec2(0.0, rad * 0.30), Align2::CENTER_CENTER, "ENGINE SPEED", FontId::monospace(7.5), MUTED);
    p.text(c + vec2(0.0, rad * 0.56), Align2::CENTER_CENTER, format!("{:.0}", eng.rpm), FontId::monospace(16.0), Color32::WHITE);
    p.text(c + vec2(0.0, rad * 0.82), Align2::CENTER_CENTER, format!("GEAR {}", gear_of(eng.rpm)), FontId::monospace(9.0), FIRE);
    // Deslizador de RPM.
    let sy = c.y + rad + 14.0;
    let sl = Rect::from_min_size(pos2(left.min.x + 4.0, sy), vec2(left.width() - 8.0, 14.0));
    let sresp = ui.interact(sl, ui.id().with("eng-rpm"), Sense::click_and_drag());
    if sresp.dragged() || sresp.clicked() {
        if let Some(pp) = ui.input(|i| i.pointer.interact_pos()) {
            let t = ((pp.x - sl.min.x) / sl.width()).clamp(0.0, 1.0);
            kr.set_engine(|e| {
                e.rpm = IDLE_RPM + t * (REDLINE_RPM - IDLE_RPM);
                e.auto = false;
            });
        }
    }
    let cy = sl.center().y;
    p.line_segment([pos2(sl.min.x, cy), pos2(sl.max.x, cy)], Stroke::new(3.0, LINE));
    p.line_segment([pos2(sl.min.x, cy), pos2(sl.min.x + n * sl.width(), cy)], Stroke::new(3.0, FIRE));
    p.circle_filled(pos2(sl.min.x + n * sl.width(), cy), 5.5, Color32::WHITE);
    p.text(pos2(sl.min.x, sl.max.y + 6.0), Align2::LEFT_CENTER, "IDLE (800)", FontId::monospace(8.0), MUTED);
    p.text(pos2(sl.max.x, sl.max.y + 6.0), Align2::RIGHT_CENTER, "REDLINE (9500)", FontId::monospace(8.0), MUTED);
    // Botones: encendido, barrido automático y captura.
    let by = sl.max.y + 18.0;
    let ready = chs.iter().any(|c| c.secs > 0.0);
    let bw = (left.width() - 12.0) / 3.0;
    let capturing = kr.capturing();
    for (k, (label, on, tip)) in [(if eng.on { "■ APAGAR" } else { "▶ ENCENDER" }, eng.on, "Enciende el motor con las muestras de los canales"), ("REV", eng.auto, "Barrido automático entre ralentí y línea roja"), (if capturing { "■ FIN" } else { "● CAPTURAR" }, capturing, "Graba lo que suena para añadirlo a la sesión")].into_iter().enumerate() {
        let r = Rect::from_min_size(pos2(left.min.x + k as f32 * (bw + 6.0), by), vec2(bw, 22.0));
        let resp = ui.interact(r, ui.id().with(("eng-btn", k)), Sense::click());
        let primary = k == 0;
        p.rect_filled(r, CornerRadius::same(5), if primary && ready { if resp.hovered() { Color32::from_rgb(0xFF, 0x7E, 0x45) } else { FIRE } } else if on { theme::orange_a(0.25) } else { Color32::from_rgb(0x0A, 0x0A, 0x0B) });
        if !primary || !ready {
            p.rect_stroke(r, CornerRadius::same(5), Stroke::new(1.0, if on { FIRE } else if resp.hovered() { TEXT } else { LINE }), egui::StrokeKind::Inside);
        }
        p.text(r.center(), Align2::CENTER_CENTER, label, FontId::proportional(10.0), if primary && ready { ink } else if on { FIRE } else { TEXT });
        if resp.on_hover_text(tip).clicked() {
            match k {
                0 => kr.set_engine(|e| e.on = !e.on),
                1 => kr.set_engine(|e| e.auto = !e.auto),
                _ => kr.request_capture(!capturing),
            }
        }
    }
    if let Some(secs) = kr.captured_secs() {
        if !capturing {
            let r = Rect::from_min_size(pos2(left.min.x, by + 26.0), vec2(left.width(), 18.0));
            let resp = ui.interact(r, ui.id().with("eng-addcap"), Sense::click());
            p.text(r.right_center(), Align2::RIGHT_CENTER, format!("+ Añadir captura ({secs:.1} s) a la sesión"), FontId::proportional(10.5), if resp.hovered() { Color32::WHITE } else { FIRE });
            if resp.clicked() {
                cx.invoke("core.kratos.add_capture", json!({}));
            }
        }
    }

    // ---- Derecha: curva de respuesta y canales ----
    p.text(pos2(right.min.x, right.min.y + 5.0), Align2::LEFT_CENTER, "RPM PITCH & EXHAUST MAPPING CURVE", FontId::proportional(10.5), Color32::WHITE);
    p.text(pos2(right.max.x, right.min.y + 5.0), Align2::RIGHT_CENTER, "CH 1 — CH 4", mono.clone(), FIRE);
    let gh = (right.height() - 130.0).clamp(50.0, 110.0);
    let g = Rect::from_min_size(pos2(right.min.x, right.min.y + 16.0), vec2(right.width(), gh));
    p.rect_filled(g, CornerRadius::same(8), Color32::from_rgb(0x0A, 0x0A, 0x0B));
    p.rect_stroke(g, CornerRadius::same(8), Stroke::new(1.0, LINE), egui::StrokeKind::Inside);
    let gp = p.with_clip_rect(g);
    let mut gx = g.min.x + 24.0;
    while gx < g.max.x {
        gp.line_segment([pos2(gx, g.min.y), pos2(gx, g.max.y)], Stroke::new(1.0, Color32::from_white_alpha(10)));
        gx += 24.0;
    }
    let mut gy = g.min.y + 24.0;
    while gy < g.max.y {
        gp.line_segment([pos2(g.min.x, gy), pos2(g.max.x, gy)], Stroke::new(1.0, Color32::from_white_alpha(10)));
        gy += 24.0;
    }
    let (pad_x, pad_y) = (10.0, 10.0);
    let max_st = 19.0f32;
    let to = |nr: f32, st: f32| pos2(g.min.x + pad_x + nr * (g.width() - 2.0 * pad_x), g.max.y - pad_y - st / max_st * (g.height() - 2.0 * pad_y));
    for ch in 0..4 {
        let pts: Vec<egui::Pos2> = (0..=40).map(|k| {
            let nr = k as f32 / 40.0;
            to(nr, eng_pitch_st(ch, IDLE_RPM + nr * (REDLINE_RPM - IDLE_RPM)))
        }).collect();
        let act = ch == eng.active;
        gp.add(egui::Shape::line(pts, Stroke::new(if act { 2.5 } else { 1.0 }, if act { FIRE } else { theme::with_a(TEXT, 0.28) })));
    }
    let dot = to(n, eng_pitch_st(eng.active, eng.rpm));
    gp.line_segment([pos2(dot.x, g.min.y), pos2(dot.x, g.max.y)], Stroke::new(1.0, theme::orange_a(0.25)));
    gp.circle_filled(dot, 5.5, FIRE);
    gp.circle_stroke(dot, 5.5, Stroke::new(2.0, Color32::WHITE));
    gp.text(pos2(g.max.x - 6.0, g.min.y + 8.0), Align2::RIGHT_CENTER, format!("{} · +{:.1} st · curva ^{ENG_CURVE}", ENG_NAMES[eng.active], eng_pitch_st(eng.active, eng.rpm)), FontId::monospace(8.5), MUTED);

    // Cuatro canales (2 × 2).
    let cy0 = g.max.y + 8.0;
    let cw = (right.width() - 6.0) / 2.0;
    let chh = ((right.max.y - cy0 - 6.0) / 2.0).clamp(40.0, 52.0);
    for i in 0..4 {
        let r = Rect::from_min_size(pos2(right.min.x + (i % 2) as f32 * (cw + 6.0), cy0 + (i / 2) as f32 * (chh + 6.0)), vec2(cw, chh));
        let act = eng.active == i;
        let cv = &chs[i];
        p.rect_filled(r, CornerRadius::same(7), Color32::from_rgb(0x0A, 0x0A, 0x0B));
        p.rect_stroke(r, CornerRadius::same(7), Stroke::new(1.0, if act { theme::orange_a(0.65) } else { LINE }), egui::StrokeKind::Inside);
        if ui.interact(r, ui.id().with(("eng-ch", i)), Sense::click()).on_hover_text("Elige el canal y luego un sonido de la lista").clicked() {
            kr.set_engine(|e| e.active = i);
        }
        p.text(pos2(r.min.x + 8.0, r.min.y + 11.0), Align2::LEFT_CENTER, format!("CH {} // {}", i + 1, ENG_NAMES[i]), FontId::monospace(9.0), if cv.mute { MUTED } else { Color32::WHITE });
        let dotc = pos2(r.max.x - 10.0, r.min.y + 11.0);
        let dresp = ui.interact(Rect::from_center_size(dotc, vec2(14.0, 14.0)), ui.id().with(("eng-by", i)), Sense::click());
        p.circle_filled(dotc, 4.0, if cv.mute { MUTED } else { FIRE });
        if dresp.on_hover_text("Activar / puentear el canal").clicked() {
            kr.set_eng_layer(i, |l| l.mute = !l.mute);
        }
        if !cv.name.is_empty() || cv.loading {
            let xc = pos2(r.max.x - 26.0, r.min.y + 11.0);
            let xr = ui.interact(Rect::from_center_size(xc, vec2(14.0, 14.0)), ui.id().with(("eng-x", i)), Sense::click());
            let col = if xr.hovered() { theme::RED } else { MUTED };
            p.line_segment([xc + vec2(-3.0, -3.0), xc + vec2(3.0, 3.0)], Stroke::new(1.5, col));
            p.line_segment([xc + vec2(-3.0, 3.0), xc + vec2(3.0, -3.0)], Stroke::new(1.5, col));
            if xr.on_hover_text("Quitar el sonido del canal").clicked() {
                kr.clear_eng(i);
            }
        }
        let nm = if let Some(e) = &cv.error { e.clone() } else if cv.loading { "cargando…".into() } else if cv.name.is_empty() { "— sin sonido —".into() } else { cv.name.clone() };
        p.with_clip_rect(r.shrink2(vec2(4.0, 0.0))).text(pos2(r.min.x + 8.0, r.min.y + 25.0), Align2::LEFT_CENTER, nm, FontId::proportional(10.0), if cv.error.is_some() { theme::RED } else { MUTED });
        // Nivel del canal.
        let gs = Rect::from_min_size(pos2(r.min.x + 8.0, r.max.y - 11.0), vec2(r.width() - 16.0, 8.0));
        let gresp = ui.interact(gs.expand2(vec2(0.0, 3.0)), ui.id().with(("eng-g", i)), Sense::click_and_drag());
        if gresp.dragged() || gresp.clicked() {
            if let Some(pp) = ui.input(|i| i.pointer.interact_pos()) {
                let v = ((pp.x - gs.min.x) / gs.width()).clamp(0.0, 1.0);
                kr.set_eng_layer(i, |l| l.gain = v);
            }
        }
        p.rect_filled(Rect::from_center_size(gs.center(), vec2(gs.width(), 3.0)), CornerRadius::same(2), LINE);
        p.rect_filled(Rect::from_min_size(pos2(gs.min.x, gs.center().y - 1.5), vec2(cv.gain * gs.width(), 3.0)), CornerRadius::same(2), FIRE);
        p.circle_filled(pos2(gs.min.x + cv.gain * gs.width(), gs.center().y), 4.0, Color32::WHITE);
    }
}

/// Proteus: pad de morphing de 4 esquinas; cada esquina lleva un sonido real y la posición los mezcla.
fn proteus_ui(ui: &mut egui::Ui, cx: &mut EditorCx, kr: &crate::core::kratos::Kratos, area: Rect) {
    use crate::core::kratos::{morph_weights, MOR_NAMES};
    let p = ui.painter_at(area);
    let mono = FontId::monospace(9.5);
    let ink = Color32::from_rgb(0x0A, 0x0A, 0x0B);
    let m = kr.morph();
    let chs = kr.mor_layers();
    let ready = chs.iter().any(|c| c.secs > 0.0);
    // Fila superior: sostener, aleatorio, captura y envío a la sesión.
    let capturing = kr.capturing();
    let mut x = area.min.x;
    let mut btn = |ui: &mut egui::Ui, id: &str, label: String, on: bool, primary: bool, tip: &str| -> bool {
        let g = p.layout_no_wrap(label, FontId::proportional(10.5), if primary || on { if primary { ink } else { FIRE } } else { TEXT });
        let r = Rect::from_min_size(pos2(x, area.min.y), vec2(g.size().x + 20.0, 22.0));
        let resp = ui.interact(r, ui.id().with(id), Sense::click());
        p.rect_filled(r, CornerRadius::same(5), if primary { if resp.hovered() { Color32::from_rgb(0xFF, 0x7E, 0x45) } else { FIRE } } else if on { theme::orange_a(0.25) } else { ink });
        if !primary {
            p.rect_stroke(r, CornerRadius::same(5), Stroke::new(1.0, if on { FIRE } else if resp.hovered() { TEXT } else { LINE }), egui::StrokeKind::Inside);
        }
        let col = if primary { ink } else if on { FIRE } else { TEXT };
        p.galley(pos2(r.min.x + 10.0, r.center().y - g.size().y / 2.0), g, col);
        x = r.max.x + 6.0;
        resp.on_hover_text(tip).clicked()
    };
    if btn(ui, "mor-hold", if m.on { "■ SOSTENIDO".into() } else { "▶ SOSTENER".into() }, m.on, ready && !m.on, "Sigue sonando sin mantener el clic: mueve el cursor libremente") {
        kr.set_morph(|m| m.on = !m.on);
    }
    let dy = kr.dyn_in();
    if btn(ui, "mor-dyn", if dy.enabled { "◉ ENTRADA ON".into() } else { "○ ENTRADA".into() }, dy.enabled, false, "Entrada dinámica: el micrófono o dispositivo de entrada mueve el cursor (solo se analiza, no se escucha ni se guarda)") {
        kr.set_dyn(|d| d.enabled = !d.enabled);
    }
    if btn(ui, "mor-rand", "RANDOM".into(), false, false, "Elige un sonido al azar para cada esquina") {
        kr.randomize_morph();
    }
    if btn(ui, "mor-cap", if capturing { "■ FIN".into() } else { "● CAPTURAR".into() }, capturing, false, "Graba lo que suena para añadirlo a la sesión") {
        kr.request_capture(!capturing);
    }
    if let Some(secs) = kr.captured_secs() {
        if !capturing && btn(ui, "mor-send", format!("+ SESIÓN ({secs:.1} s)"), false, true, "Añade lo capturado a la Multipista como un clip en el cabezal") {
            cx.invoke("core.kratos.add_capture", json!({}));
        }
    }
    p.text(pos2(area.max.x, area.min.y + 11.0), Align2::RIGHT_CENTER, "PROTEUS · 4-WAY SHIFTER", mono.clone(), MUTED);

    let top = area.min.y + 30.0;
    let pw = (area.width() * 0.46).clamp(170.0, 300.0);
    let left = Rect::from_min_max(pos2(area.min.x, top), pos2(area.min.x + pw, area.max.y));
    let right = Rect::from_min_max(pos2(left.max.x + 12.0, top), area.max);

    // ---- Pad de morphing ----
    p.text(pos2(left.min.x, left.min.y + 5.0), Align2::LEFT_CENTER, "PROTEUS MORPH PAD", FontId::proportional(10.5), Color32::WHITE);
    let pad = Rect::from_min_max(pos2(left.min.x, left.min.y + 16.0), pos2(left.max.x, left.max.y - 28.0));
    p.rect_filled(pad, CornerRadius::same(10), ink);
    let pc = p.with_clip_rect(pad);
    let mut gx = pad.min.x + 24.0;
    while gx < pad.max.x {
        pc.line_segment([pos2(gx, pad.min.y), pos2(gx, pad.max.y)], Stroke::new(1.0, Color32::from_white_alpha(10)));
        gx += 24.0;
    }
    let mut gy = pad.min.y + 24.0;
    while gy < pad.max.y {
        pc.line_segment([pos2(pad.min.x, gy), pos2(pad.max.x, gy)], Stroke::new(1.0, Color32::from_white_alpha(10)));
        gy += 24.0;
    }
    pc.rect_stroke(pad, CornerRadius::same(10), Stroke::new(1.0, LINE), egui::StrokeKind::Inside);
    let w = morph_weights(m.cx, m.cy);
    let corner_name = |i: usize| -> String {
        let n = &chs[i].name;
        format!("{}: {}", MOR_NAMES[i], if n.is_empty() { "—".to_string() } else { n.to_uppercase() })
    };
    let pos = [(pad.min + vec2(10.0, 10.0), Align2::LEFT_TOP), (pos2(pad.max.x - 10.0, pad.min.y + 10.0), Align2::RIGHT_TOP), (pos2(pad.min.x + 10.0, pad.max.y - 10.0), Align2::LEFT_BOTTOM), (pad.max - vec2(10.0, 10.0), Align2::RIGHT_BOTTOM)];
    for i in 0..4 {
        let col = if m.active == i { FIRE } else { theme::with_a(TEXT, 0.35 + 0.65 * w[i]) };
        pc.text(pos[i].0, pos[i].1, corner_name(i), FontId::monospace(9.0), col);
    }
    let presp = ui.interact(pad, ui.id().with("mor-pad"), Sense::click_and_drag());
    let pressed = presp.is_pointer_button_down_on();
    if pressed {
        if let Some(pt) = ui.input(|i| i.pointer.interact_pos()) {
            let (nx, ny) = (((pt.x - pad.min.x) / pad.width()).clamp(0.0, 1.0), ((pt.y - pad.min.y) / pad.height()).clamp(0.0, 1.0));
            kr.set_morph(|m| {
                m.x = nx;
                m.y = ny;
            });
        }
    }
    if pressed != m.pressed {
        kr.set_morph(|m| m.pressed = pressed && ready);
    }
    // Punto elegido (anillo) y cursor (persigue al punto según la velocidad).
    let target = pos2(pad.min.x + m.tx * pad.width(), pad.min.y + m.ty * pad.height());
    let cur = pos2(pad.min.x + m.cx * pad.width(), pad.min.y + m.cy * pad.height());
    pc.circle_stroke(target, 6.0, Stroke::new(1.0, theme::orange_a(0.45)));
    pc.line_segment([target, cur], Stroke::new(1.0, theme::orange_a(0.25)));
    let live = m.on || m.pressed;
    pc.circle_filled(cur, if live { 14.0 } else { 10.0 }, theme::orange_a(if live { 0.30 } else { 0.12 }));
    pc.circle_filled(cur, 8.0, FIRE);
    pc.circle_stroke(cur, 8.0, Stroke::new(2.0, Color32::WHITE));
    if !ready {
        pc.text(pad.center(), Align2::CENTER_CENTER, "Elige un sonido para cada esquina", mono.clone(), MUTED);
    }
    // Velocidad del cursor.
    let bw = (left.width() - 12.0) / 3.0;
    for (k, label) in ["Slow", "Medium", "Fast"].into_iter().enumerate() {
        let r = Rect::from_min_size(pos2(left.min.x + k as f32 * (bw + 6.0), left.max.y - 22.0), vec2(bw, 20.0));
        let resp = ui.interact(r, ui.id().with(("mor-speed", k)), Sense::click());
        let on = m.speed as usize == k;
        p.rect_filled(r, CornerRadius::same(5), if on { FIRE } else { ink });
        if !on {
            p.rect_stroke(r, CornerRadius::same(5), Stroke::new(1.0, if resp.hovered() { TEXT } else { LINE }), egui::StrokeKind::Inside);
        }
        p.text(r.center(), Align2::CENTER_CENTER, label, FontId::monospace(10.0), if on { ink } else { MUTED });
        if resp.on_hover_text("Qué tan rápido persigue el cursor al punto elegido").clicked() {
            kr.set_morph(|m| m.speed = k as u8);
        }
    }

    // ---- Derecha: visualizador radial y esquinas ----
    p.text(pos2(right.min.x, right.min.y + 5.0), Align2::LEFT_CENTER, "METAMORPHOSIS", FontId::proportional(10.5), Color32::WHITE);
    p.text(pos2(right.max.x, right.min.y + 5.0), Align2::RIGHT_CENTER, if live { "EN VIVO" } else { "EN ESPERA" }, mono.clone(), if live { FIRE } else { MUTED });
    let cards_h = 2.0 * 44.0 + 6.0;
    let rad_h = (right.height() - 16.0 - cards_h - 8.0).clamp(50.0, 150.0);
    if dy.enabled {
        let pr = Rect::from_min_size(pos2(right.min.x, right.min.y + 16.0), vec2(right.width(), rad_h));
        p.rect_filled(pr, CornerRadius::same(8), ink);
        p.rect_stroke(pr, CornerRadius::same(8), Stroke::new(1.0, LINE), egui::StrokeKind::Inside);
        let rows: [(&str, f32, &str, &str); 4] = [
            ("Amplitude Sensitivity", dy.amp, "El volumen de la entrada mueve el cursor arriba/abajo (fuerte = arriba)", "amp"),
            ("Frequency Tracking", dy.freq, "El tono aproximado (80 Hz–2 kHz) mueve el cursor izquierda/derecha", "freq"),
            ("Bandwidth", dy.band, "Cuánto del pad puede recorrer la entrada alrededor del punto elegido", "band"),
            ("Transient Density", dy.trans, "Cada ataque (golpe, sílaba fuerte) da un empujón al cursor", "trans"),
        ];
        let rh = ((pr.height() - 24.0) / 4.0).clamp(14.0, 28.0);
        for (k, (label, v, tip, key)) in rows.into_iter().enumerate() {
            let y = pr.min.y + 8.0 + k as f32 * rh;
            p.text(pos2(pr.min.x + 10.0, y + 6.0), Align2::LEFT_CENTER, label, FontId::monospace(8.5), MUTED);
            p.text(pos2(pr.max.x - 10.0, y + 6.0), Align2::RIGHT_CENTER, format!("{:.0}%", v * 100.0), FontId::monospace(8.5), FIRE);
            let sl = Rect::from_min_size(pos2(pr.min.x + 10.0, y + 14.0), vec2(pr.width() - 20.0, 4.0));
            if let Some(nv) = hslider(ui, &p, ui.id().with(("mor-dyn-sl", k)), sl, v, 0.0, 1.0, FIRE) {
                kr.set_dyn(|d| match key {
                    "amp" => d.amp = nv,
                    "freq" => d.freq = nv,
                    "band" => d.band = nv,
                    _ => d.trans = nv,
                });
            }
            let _ = tip;
        }
        let (txt, col) = if let Some(e) = &dy.error { (format!("Error: {e}"), theme::RED) } else if dy.live { (format!("ENTRADA EN VIVO · nivel {:.0}% · tono {}", dy.level * 100.0, if dy.hz > 40.0 { format!("{:.0} Hz", dy.hz) } else { "—".into() }), FIRE) } else { ("Abriendo la entrada…".into(), MUTED) };
        p.with_clip_rect(pr).text(pos2(pr.min.x + 10.0, pr.max.y - 7.0), Align2::LEFT_CENTER, txt, FontId::monospace(8.5), col);
        p.rect_filled(Rect::from_min_size(pos2(pr.min.x + 10.0, pr.max.y - 2.5), vec2((pr.width() - 20.0) * if dy.live { dy.level } else { 0.0 }, 2.0)), CornerRadius::same(1), FIRE);
    } else {
        let rc = pos2(right.center().x, right.min.y + 16.0 + rad_h / 2.0);
        let base = rad_h / 2.0 - 8.0;
        let t = ui.input(|i| i.time) as f32;
        let energy: f32 = (0..4).map(|i| if chs[i].secs > 0.0 && !chs[i].mute { chs[i].gain * w[i].sqrt() } else { 0.0 }).sum::<f32>() * if live { 1.0 } else { 0.18 };
        let ring = |amp: f32, k1: f32, k2: f32, ph: f32, r0: f32| -> Vec<egui::Pos2> {
            (0..=96).map(|i| {
                let a = i as f32 / 96.0 * std::f32::consts::TAU;
                let r = r0 + (a * k1 + ph).sin() * amp + (a * k2 - ph).cos() * amp * 0.6;
                rc + vec2(a.cos(), a.sin()) * r.max(2.0)
            }).collect()
        };
        p.add(egui::Shape::closed_line(ring(base * 0.14 * (0.3 + energy), 4.0 + m.cx * 8.0, 11.0, t * 2.0, base), Stroke::new(2.0, FIRE)));
        p.add(egui::Shape::closed_line(ring(base * 0.12 * (0.3 + energy), 3.0 + m.cy * 5.0, 5.0, t * 2.6, base * 0.62), Stroke::new(1.5, Color32::from_rgb(0xD9, 0xD9, 0xD9))));
    }
    // Cuatro esquinas (2 × 2): nombre, nivel, ✕ y activar.
    let cy0 = right.max.y - cards_h;
    let cw = (right.width() - 6.0) / 2.0;
    for i in 0..4 {
        let r = Rect::from_min_size(pos2(right.min.x + (i % 2) as f32 * (cw + 6.0), cy0 + (i / 2) as f32 * 50.0), vec2(cw, 44.0));
        let act = m.active == i;
        let cv = &chs[i];
        p.rect_filled(r, CornerRadius::same(7), ink);
        p.rect_stroke(r, CornerRadius::same(7), Stroke::new(1.0, if act { theme::orange_a(0.65) } else { LINE }), egui::StrokeKind::Inside);
        if ui.interact(r, ui.id().with(("mor-ch", i)), Sense::click()).on_hover_text("Elige la esquina y luego un sonido de la lista").clicked() {
            kr.set_morph(|m| m.active = i);
        }
        p.text(pos2(r.min.x + 8.0, r.min.y + 11.0), Align2::LEFT_CENTER, format!("{} · {:.0}%", MOR_NAMES[i], w[i] * 100.0), FontId::monospace(9.0), if cv.mute { MUTED } else { Color32::WHITE });
        let dotc = pos2(r.max.x - 10.0, r.min.y + 11.0);
        let dresp = ui.interact(Rect::from_center_size(dotc, vec2(14.0, 14.0)), ui.id().with(("mor-by", i)), Sense::click());
        p.circle_filled(dotc, 4.0, if cv.mute { MUTED } else { FIRE });
        if dresp.on_hover_text("Activar / silenciar la esquina").clicked() {
            kr.set_mor_layer(i, |l| l.mute = !l.mute);
        }
        if !cv.name.is_empty() || cv.loading {
            let xc = pos2(r.max.x - 26.0, r.min.y + 11.0);
            let xr = ui.interact(Rect::from_center_size(xc, vec2(14.0, 14.0)), ui.id().with(("mor-x", i)), Sense::click());
            let col = if xr.hovered() { theme::RED } else { MUTED };
            p.line_segment([xc + vec2(-3.0, -3.0), xc + vec2(3.0, 3.0)], Stroke::new(1.5, col));
            p.line_segment([xc + vec2(-3.0, 3.0), xc + vec2(3.0, -3.0)], Stroke::new(1.5, col));
            if xr.on_hover_text("Quitar el sonido de la esquina").clicked() {
                kr.clear_mor(i);
            }
        }
        let nm = if let Some(e) = &cv.error { e.clone() } else if cv.loading { "cargando…".into() } else if cv.name.is_empty() { "— sin sonido —".into() } else { cv.name.clone() };
        p.with_clip_rect(r.shrink2(vec2(4.0, 0.0))).text(pos2(r.min.x + 8.0, r.min.y + 24.0), Align2::LEFT_CENTER, nm, FontId::proportional(10.0), if cv.error.is_some() { theme::RED } else { MUTED });
        let gs = Rect::from_min_size(pos2(r.min.x + 8.0, r.max.y - 9.0), vec2(r.width() - 16.0, 6.0));
        let gresp = ui.interact(gs.expand2(vec2(0.0, 3.0)), ui.id().with(("mor-g", i)), Sense::click_and_drag());
        if gresp.dragged() || gresp.clicked() {
            if let Some(pp) = ui.input(|i| i.pointer.interact_pos()) {
                let v = ((pp.x - gs.min.x) / gs.width()).clamp(0.0, 1.0);
                kr.set_mor_layer(i, |l| l.gain = v);
            }
        }
        p.rect_filled(Rect::from_center_size(gs.center(), vec2(gs.width(), 3.0)), CornerRadius::same(2), LINE);
        p.rect_filled(Rect::from_min_size(pos2(gs.min.x, gs.center().y - 1.5), vec2(cv.gain * gs.width(), 3.0)), CornerRadius::same(2), FIRE);
        p.circle_filled(pos2(gs.min.x + cv.gain * gs.width(), gs.center().y), 3.5, Color32::WHITE);
    }
}

/// Control deslizante horizontal simple; devuelve el valor nuevo si se movió.
fn hslider(ui: &mut egui::Ui, p: &egui::Painter, id: egui::Id, r: Rect, v: f32, lo: f32, hi: f32, col: Color32) -> Option<f32> {
    let resp = ui.interact(r.expand2(vec2(0.0, 4.0)), id, Sense::click_and_drag());
    let t = ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
    let cy = r.center().y;
    p.line_segment([pos2(r.min.x, cy), pos2(r.max.x, cy)], Stroke::new(3.0, LINE));
    p.line_segment([pos2(r.min.x, cy), pos2(r.min.x + t * r.width(), cy)], Stroke::new(3.0, col));
    p.circle_filled(pos2(r.min.x + t * r.width(), cy), 4.5, Color32::WHITE);
    if resp.dragged() || resp.clicked() {
        if let Some(pp) = ui.input(|i| i.pointer.interact_pos()) {
            return Some(lo + ((pp.x - r.min.x) / r.width()).clamp(0.0, 1.0) * (hi - lo));
        }
    }
    None
}

/// Tartarus: cadena de nodos (pitch, anillo, granular, trigger) sobre una voz; el resultado se envía a la sesión.
fn tartarus_ui(ui: &mut egui::Ui, cx: &mut EditorCx, kr: &crate::core::kratos::Kratos, area: Rect) {
    use crate::core::kratos::TAR_NODES;
    let p = ui.painter_at(area);
    let ink = Color32::from_rgb(0x0A, 0x0A, 0x0B);
    let mono = FontId::monospace(9.0);
    let par = kr.tar_params();
    let active = kr.tar_active();
    let (src, src_loading, trig, trig_loading, rendering, err) = kr.tar_info();
    let out = kr.tar_out_info();
    let src_ready = src.as_ref().map(|(_, s)| *s > 0.0).unwrap_or(false);

    // Fila 1: nodos y disparo.
    p.text(pos2(area.min.x, area.min.y + 11.0), Align2::LEFT_CENTER, "TARTARUS NODES:", mono.clone(), MUTED);
    let mut x = area.min.x + 98.0;
    for (i, name) in TAR_NODES.iter().enumerate() {
        let g = p.layout_no_wrap(name.to_string(), FontId::proportional(10.5), if active == i { Color32::WHITE } else { TEXT });
        let r = Rect::from_min_size(pos2(x, area.min.y), vec2(g.size().x + 16.0, 22.0));
        let resp = ui.interact(r, ui.id().with(("tar-chip", i)), Sense::click());
        p.rect_filled(r, CornerRadius::same(5), if active == i { theme::CARBON } else { ink });
        p.rect_stroke(r, CornerRadius::same(5), Stroke::new(1.0, if active == i { FIRE } else if resp.hovered() { theme::orange_a(0.6) } else { LINE }), egui::StrokeKind::Inside);
        p.galley(pos2(r.min.x + 8.0, r.center().y - g.size().y / 2.0), g, TEXT);
        if resp.clicked() {
            kr.set_tar_active(i);
        }
        x = r.max.x + 5.0;
    }
    let mut rx = area.max.x;
    let mut fbtn = |ui: &mut egui::Ui, id: &str, label: String, primary: bool, enabled: bool, tip: &str| -> bool {
        let g = p.layout_no_wrap(label, FontId::proportional(10.5), if primary { ink } else { TEXT });
        let r = Rect::from_min_size(pos2(rx - g.size().x - 20.0, area.min.y), vec2(g.size().x + 20.0, 22.0));
        let resp = ui.interact(r, ui.id().with(id), if enabled { Sense::click() } else { Sense::hover() });
        p.rect_filled(r, CornerRadius::same(5), if primary { if !enabled { theme::with_a(FIRE, 0.35) } else if resp.hovered() { Color32::from_rgb(0xFF, 0x7E, 0x45) } else { FIRE } } else { ink });
        if !primary {
            p.rect_stroke(r, CornerRadius::same(5), Stroke::new(1.0, if resp.hovered() { FIRE } else { LINE }), egui::StrokeKind::Inside);
        }
        p.galley(pos2(r.min.x + 10.0, r.center().y - g.size().y / 2.0), g, TEXT);
        rx = r.min.x - 6.0;
        resp.on_hover_text(tip).clicked()
    };
    if fbtn(ui, "tar-unleash", if rendering { "PROCESANDO…".into() } else { "UNLEASH TITAN ROAR".into() }, true, src_ready && !rendering, "Procesa la voz con la cadena y la reproduce") {
        if let Err(e) = kr.tar_render(true) {
            cx.toast(&e);
        }
    }
    if out.is_some() && !rendering && fbtn(ui, "tar-send", "+ SESIÓN".into(), false, true, "Añade el resultado a la Multipista como un clip en el cabezal") {
        cx.invoke("core.kratos.add_tartarus", json!({}));
    }

    // Fila 2: la voz de entrada.
    let vy = area.min.y + 30.0;
    let vtxt = match (&src, src_loading, &err) {
        (_, _, Some(e)) => format!("VOZ: {e}"),
        (Some((n, _)), true, _) => format!("VOZ: {n} · cargando…"),
        (Some((n, s)), false, _) => format!("VOZ: {n} · {s:.1} s"),
        (None, ..) => "VOZ: elige un sonido de la lista o usa el archivo activo".into(),
    };
    p.with_clip_rect(Rect::from_min_max(pos2(area.min.x, vy), pos2(area.max.x - 150.0, vy + 18.0))).text(pos2(area.min.x, vy + 9.0), Align2::LEFT_CENTER, vtxt, mono.clone(), if err.is_some() { theme::RED } else { TEXT });
    let ub = Rect::from_min_size(pos2(area.max.x - 146.0, vy), vec2(146.0, 18.0));
    let uresp = ui.interact(ub, ui.id().with("tar-use"), Sense::click());
    p.text(ub.right_center(), Align2::RIGHT_CENTER, "Usar archivo activo / selección", FontId::proportional(10.0), if uresp.hovered() { Color32::WHITE } else { FIRE });
    if uresp.on_hover_text("Toma el archivo activo de la Edición de Onda (o su selección) como voz; la copia no toca el original").clicked() {
        cx.invoke("core.kratos.tartarus_use_active", json!({}));
    }

    // Lienzo de nodos.
    let canvas = Rect::from_min_size(pos2(area.min.x, vy + 24.0), vec2(area.width(), 118.0));
    p.rect_filled(canvas, CornerRadius::same(10), ink);
    let cp = p.with_clip_rect(canvas);
    let mut gx = canvas.min.x + 24.0;
    while gx < canvas.max.x {
        cp.line_segment([pos2(gx, canvas.min.y), pos2(gx, canvas.max.y)], Stroke::new(1.0, Color32::from_white_alpha(8)));
        gx += 24.0;
    }
    let mut gy = canvas.min.y + 24.0;
    while gy < canvas.max.y {
        cp.line_segment([pos2(canvas.min.x, gy), pos2(canvas.max.x, gy)], Stroke::new(1.0, Color32::from_white_alpha(8)));
        gy += 24.0;
    }
    p.rect_stroke(canvas, CornerRadius::same(10), Stroke::new(1.0, LINE), egui::StrokeKind::Inside);
    let nw = (canvas.width() - 12.0 - 4.0 * 16.0) / 5.0;
    let nh = 50.0;
    let ny = canvas.min.y + 8.0;
    let nx = |k: usize| canvas.min.x + 6.0 + k as f32 * (nw + 16.0);
    let node = |k: usize| Rect::from_min_size(pos2(nx(k), ny), vec2(nw, nh));
    let trig_r = Rect::from_min_size(pos2(nx(2), ny + nh + 10.0), vec2(nw, 44.0));
    let cable = |a: egui::Pos2, b: egui::Pos2, col: Color32, dashed: bool| {
        let dx = (b.x - a.x).abs().max(20.0) * 0.5;
        let pts: Vec<egui::Pos2> = (0..=20).map(|i| {
            let t = i as f32 / 20.0;
            let (u, w) = (1.0 - t, t);
            let c1 = pos2(a.x + dx, a.y);
            let c2 = pos2(b.x - dx, b.y);
            pos2(u * u * u * a.x + 3.0 * u * u * w * c1.x + 3.0 * u * w * w * c2.x + w * w * w * b.x, u * u * u * a.y + 3.0 * u * u * w * c1.y + 3.0 * u * w * w * c2.y + w * w * w * b.y)
        }).collect();
        if dashed {
            cp.extend(egui::Shape::dashed_line(&pts, Stroke::new(1.5, col), 4.0, 3.0));
        } else {
            cp.add(egui::Shape::line(pts, Stroke::new(2.0, col)));
        }
    };
    let on_cols = [par.pitch_on, par.ring_on, par.gran_on];
    for k in 0..4 {
        let (a, b) = (node(k), node(k + 1));
        let lit = k == 0 || k == 3 || on_cols[k - 1] || on_cols.get(k).copied().unwrap_or(false);
        cable(a.right_center(), b.left_center(), if lit { FIRE } else { MUTED }, !lit);
    }
    cable(node(0).center_bottom(), trig_r.left_center(), if par.trig_on { FIRE } else { MUTED }, !par.trig_on);
    cable(trig_r.right_center(), node(4).center_bottom(), if par.trig_on { FIRE } else { MUTED }, !par.trig_on);

    // Dibuja un nodo: título, interruptor opcional, texto de valor y deslizador; devuelve (clic en el nodo, interruptor, valor nuevo).
    let mut draw_node = |ui: &mut egui::Ui, id: u32, r: Rect, title: &str, sel: bool, on: Option<bool>, val: String, v: f32, lo: f32, hi: f32| -> (bool, bool, Option<f32>) {
        cp.rect_filled(r, CornerRadius::same(7), theme::GRAPHITE900);
        cp.rect_stroke(r, CornerRadius::same(7), Stroke::new(if sel { 2.0 } else { 1.0 }, if sel { FIRE } else { LINE }), egui::StrokeKind::Inside);
        let body = ui.interact(r, ui.id().with(("tar-node", id)), Sense::click());
        cp.with_clip_rect(r.shrink2(vec2(3.0, 0.0))).text(pos2(r.min.x + 7.0, r.min.y + 10.0), Align2::LEFT_CENTER, title, FontId::proportional(9.5), if sel { FIRE } else { Color32::WHITE });
        let mut toggled = false;
        if let Some(o) = on {
            let b = Rect::from_center_size(pos2(r.max.x - 14.0, r.min.y + 10.0), vec2(20.0, 12.0));
            let br = ui.interact(b, ui.id().with(("tar-on", id)), Sense::click());
            cp.rect_filled(b, CornerRadius::same(3), if o { theme::orange_a(0.25) } else { LINE });
            cp.text(b.center(), Align2::CENTER_CENTER, if o { "ON" } else { "OFF" }, FontId::monospace(7.5), if o { FIRE } else { MUTED });
            toggled = br.clicked();
        }
        cp.text(pos2(r.min.x + 7.0, r.min.y + 24.0), Align2::LEFT_CENTER, val, FontId::monospace(8.5), MUTED);
        let sl = Rect::from_min_size(pos2(r.min.x + 8.0, r.max.y - 12.0), vec2(r.width() - 16.0, 6.0));
        let nv = hslider(ui, &cp, ui.id().with(("tar-sl", id)), sl, v, lo, hi, if sel { FIRE } else { MUTED });
        (body.clicked() && !toggled, toggled, nv)
    };
    let (c, _, nv) = draw_node(ui, 10, node(0), "VOICE INPUT", false, None, format!("Gain: {:+.1} dB", par.in_gain_db), par.in_gain_db, -24.0, 12.0);
    let _ = c;
    if let Some(v) = nv {
        kr.set_tar(|t| t.in_gain_db = v);
    }
    let (c, t, nv) = draw_node(ui, 0, node(1), "ABYSS PITCH", active == 0, Some(par.pitch_on), format!("{:+.1} st", par.pitch_st), par.pitch_st, -24.0, 12.0);
    if c { kr.set_tar_active(0); }
    if t { kr.set_tar(|t| t.pitch_on = !t.pitch_on); }
    if let Some(v) = nv { kr.set_tar(|t| t.pitch_st = v); }
    let (c, t, nv) = draw_node(ui, 1, node(2), "CERBERUS RING", active == 1, Some(par.ring_on), format!("{:.0} Hz", par.ring_hz), par.ring_hz.ln(), 20f32.ln(), 2000f32.ln());
    if c { kr.set_tar_active(1); }
    if t { kr.set_tar(|t| t.ring_on = !t.ring_on); }
    if let Some(v) = nv { kr.set_tar(|t| t.ring_hz = v.exp()); }
    let (c, t, nv) = draw_node(ui, 2, node(3), "CHAOS GRANULAR", active == 2, Some(par.gran_on), format!("Caos {:.0}%", par.chaos * 100.0), par.chaos, 0.0, 1.0);
    if c { kr.set_tar_active(2); }
    if t { kr.set_tar(|t| t.gran_on = !t.gran_on); }
    if let Some(v) = nv { kr.set_tar(|t| t.chaos = v); }
    let (_, _, nv) = draw_node(ui, 11, node(4), "OUTPUT MIX", false, None, format!("Dry/Wet: {:.0}%", par.dry_wet * 100.0), par.dry_wet, 0.0, 1.0);
    if let Some(v) = nv {
        kr.set_tar(|t| t.dry_wet = v);
    }
    let tname = if trig_loading { "cargando…".to_string() } else { trig.clone().unwrap_or_else(|| "— elige un sample —".into()) };
    let (c, t, nv) = draw_node(ui, 3, trig_r, "TITAN TRIGGER", active == 3, Some(par.trig_on), tname, par.trig_level, 0.0, 1.0);
    if c { kr.set_tar_active(3); }
    if t { kr.set_tar(|t| t.trig_on = !t.trig_on); }
    if let Some(v) = nv { kr.set_tar(|t| t.trig_level = v); }

    // Inspector del nodo y forma de onda del resultado.
    let iy = canvas.max.y + 8.0;
    let insp = Rect::from_min_max(pos2(area.min.x, iy), pos2(area.min.x + (area.width() * 0.42).min(230.0), area.max.y));
    p.text(pos2(insp.min.x, insp.min.y + 6.0), Align2::LEFT_CENTER, format!("INSPECTOR // {}", TAR_NODES[active].to_uppercase()), FontId::monospace(9.0), FIRE);
    let (la, va, lo_a, hi_a, lb, vb, lo_b, hi_b) = match active {
        0 => ("GRAIN SIZE", par.grain_ms, 10.0, 200.0, "SEMITONOS", par.pitch_st, -24.0, 12.0),
        1 => ("MIX", par.ring_mix, 0.0, 1.0, "FRECUENCIA", par.ring_hz.ln(), 20f32.ln(), 2000f32.ln()),
        2 => ("GRAIN SIZE", par.grain_ms, 10.0, 200.0, "CAOS", par.chaos, 0.0, 1.0),
        _ => ("THRESHOLD", par.trig_thr_db, -60.0, 0.0, "NIVEL", par.trig_level, 0.0, 1.0),
    };
    let fmt = |which: usize, v: f32| -> String {
        match (active, which) {
            (0, 0) | (2, 0) => format!("{v:.0} ms"),
            (0, _) => format!("{v:+.1} st"),
            (1, 0) => format!("{:.0}%", v * 100.0),
            (1, _) => format!("{:.0} Hz", v.exp()),
            (2, _) => format!("{:.0}%", v * 100.0),
            (3, 0) => format!("{v:.0} dB"),
            _ => format!("{:.0}%", v * 100.0),
        }
    };
    for (k, (lab, v, lo, hi)) in [(la, va, lo_a, hi_a), (lb, vb, lo_b, hi_b)].into_iter().enumerate() {
        let r = Rect::from_min_size(pos2(insp.min.x, insp.min.y + 16.0 + k as f32 * 36.0), vec2(insp.width(), 32.0));
        p.rect_filled(r, CornerRadius::same(6), ink);
        p.rect_stroke(r, CornerRadius::same(6), Stroke::new(1.0, LINE), egui::StrokeKind::Inside);
        p.text(pos2(r.min.x + 8.0, r.min.y + 9.0), Align2::LEFT_CENTER, lab, FontId::monospace(8.5), MUTED);
        p.text(pos2(r.max.x - 8.0, r.min.y + 9.0), Align2::RIGHT_CENTER, fmt(k, v), FontId::monospace(10.0), Color32::WHITE);
        let sl = Rect::from_min_size(pos2(r.min.x + 8.0, r.max.y - 9.0), vec2(r.width() - 16.0, 6.0));
        if let Some(nv) = hslider(ui, &p, ui.id().with(("tar-insp", k)), sl, v, lo, hi, FIRE) {
            kr.set_tar(|t| match (active, k) {
                (0, 0) | (2, 0) => t.grain_ms = nv,
                (0, _) => t.pitch_st = nv,
                (1, 0) => t.ring_mix = nv,
                (1, _) => t.ring_hz = nv.exp(),
                (2, _) => t.chaos = nv,
                (3, 0) => t.trig_thr_db = nv,
                _ => t.trig_level = nv,
            });
        }
    }
    let wv = Rect::from_min_max(pos2(insp.max.x + 12.0, iy), area.max);
    p.rect_filled(wv, CornerRadius::same(8), ink);
    p.rect_stroke(wv, CornerRadius::same(8), Stroke::new(1.0, LINE), egui::StrokeKind::Inside);
    p.text(pos2(wv.min.x + 8.0, wv.min.y + 9.0), Align2::LEFT_CENTER, "RESULTADO", FontId::monospace(8.5), MUTED);
    p.text(pos2(wv.max.x - 8.0, wv.min.y + 9.0), Align2::RIGHT_CENTER, format!("THRESHOLD: {:.0} dB", par.trig_thr_db), FontId::monospace(8.5), FIRE);
    match &out {
        Some((secs, peaks)) => {
            let inner = Rect::from_min_max(wv.min + vec2(8.0, 20.0), wv.max - vec2(8.0, 6.0));
            let cy = inner.center().y;
            let amp = inner.height() * 0.48;
            for (c, (mn, mx)) in peaks.iter().enumerate() {
                let x = inner.min.x + (c as f32 + 0.5) / peaks.len() as f32 * inner.width();
                p.line_segment([pos2(x, cy - mx.min(1.0) * amp), pos2(x, cy - mn.max(-1.0) * amp + 0.5)], Stroke::new(1.0, FIRE));
            }
            p.text(pos2(wv.max.x - 8.0, wv.max.y - 8.0), Align2::RIGHT_CENTER, format!("{secs:.1} s"), FontId::monospace(8.5), MUTED);
        }
        None => {
            p.text(wv.center(), Align2::CENTER_CENTER, "Pulsa UNLEASH TITAN ROAR para procesar la voz", FontId::proportional(10.5), MUTED);
        }
    }
}

/// Fila de presets del módulo: elegir uno guardado, guardar el estado actual con un nombre o borrarlo.
fn presets_bar(ui: &mut egui::Ui, cx: &mut EditorCx, kr: &crate::core::kratos::Kratos, module: u8, bar: Rect) {
    let mut bui = ui.new_child(UiBuilder::new().max_rect(bar).layout(egui::Layout::left_to_right(egui::Align::Center)).id_salt(("kratos-presets", module)));
    let name_id = egui::Id::new(("kratos-preset-name", module));
    let mut name: String = bui.ctx().data(|d| d.get_temp(name_id)).unwrap_or_default();
    let names = kr.preset_names(module);
    bui.label(egui::RichText::new("PRESET").monospace().size(9.5).color(MUTED));
    let mut chosen: Option<String> = None;
    egui::ComboBox::from_id_salt(("kratos-preset-combo", module)).selected_text(if names.is_empty() { "— ninguno —" } else { "Cargar…" }).width(150.0).show_ui(&mut bui, |ui| {
        for n in &names {
            if ui.selectable_label(false, n).clicked() {
                chosen = Some(n.clone());
            }
        }
    });
    bui.add(egui::TextEdit::singleline(&mut name).hint_text("Nombre del preset").desired_width(150.0));
    let can = !name.trim().is_empty();
    if bui.add_enabled(can, egui::Button::new("GUARDAR")).on_hover_text("Guarda los sonidos y ajustes actuales; si el nombre ya existe, lo reemplaza").clicked() {
        match kr.preset_save(module, &name) {
            Ok(()) => cx.toast(&format!("Preset «{}» guardado", name.trim())),
            Err(e) => cx.toast(&e),
        }
    }
    if bui.add_enabled(names.iter().any(|n| *n == name.trim()), egui::Button::new("BORRAR")).on_hover_text("Borra el preset con ese nombre (solo el preset; tus sonidos no se tocan)").clicked() {
        kr.preset_delete(module, name.trim());
        cx.toast(&format!("Preset «{}» borrado", name.trim()));
        name.clear();
    }
    if let Some(n) = chosen {
        match kr.preset_load(module, &n) {
            Ok(m) if m.is_empty() => cx.toast(&format!("Preset «{n}» cargado")),
            Ok(m) => cx.toast(&format!("Preset «{n}» cargado; faltan en la biblioteca: {}", m.join(", "))),
            Err(e) => cx.toast(&e),
        }
        name = n;
    }
    bui.ctx().data_mut(|d| d.insert_temp(name_id, name));
}
