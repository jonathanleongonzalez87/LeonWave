//! Editor «Video»: muestra el video de referencia al ritmo del cabezal (el audio es el reloj
//! maestro). Los cuadros los decodifica ffmpeg en otro proceso; aquí solo se pintan.

use std::sync::{Arc, Mutex};

use eframe::egui::{self, vec2, Align2, Color32, FontId, RichText, Sense, TextureHandle, TextureOptions};
use serde_json::json;

use crate::api::{Editor, EditorCx};
use crate::core::dsp::fmt_time;
use crate::core::modules::video::current;
use crate::core::video::{self, Player, ProxyState};
use crate::theme;

pub struct VideoEditor;

#[derive(Default)]
struct View {
    path: String,
    player: Option<Player>,
    tex: Option<TextureHandle>,
    error: Option<String>,
    /// Velocidad J-K-L en silencio (múltiplos de 1×); 0 = detenido.
    shuttle: f64,
}

type Shared = Arc<Mutex<View>>;

fn open_dialog() -> Option<std::path::PathBuf> {
    rfd::FileDialog::new().add_filter("Video", &video::VIDEO_EXTS).pick_file()
}

impl Editor for VideoEditor {
    fn ui(&self, ui: &mut egui::Ui, cx: &mut EditorCx) {
        let id = ui.id().with(("video-view", cx.area_id));
        let shared: Shared = ui.ctx().data_mut(|d| d.get_temp_mut_or_insert_with::<Shared>(id, Default::default).clone());
        let mut v = shared.lock().unwrap();
        let cur = current(&cx.project.ext);

        // Sincroniza el reproductor con el video de la sesión.
        match &cur {
            Some((path, _)) if v.path != *path => {
                v.path = path.clone();
                v.tex = None;
                v.error = None;
                v.player = None;
                match video::find_tools().and_then(|t| video::probe(&t, std::path::Path::new(path)).map(|i| (t, i))) {
                    Ok((t, i)) => v.player = Some(Player::new(t, i)),
                    Err(e) => v.error = Some(e),
                }
            }
            None if !v.path.is_empty() => {
                *v = View::default();
            }
            _ => {}
        }

        let Some((_, offset)) = cur else {
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.3);
                ui.label(RichText::new("Sin video de referencia").size(13.0).color(theme::CREAM));
                ui.label(RichText::new("Arrastra un MP4 o MOV a la ventana, o ábrelo aquí.").size(11.0).color(theme::GRAY300));
                ui.add_space(6.0);
                if theme::button(ui, "Abrir video…", true).clicked() {
                    if let Some(p) = open_dialog() {
                        cx.invoke("core.video.open", json!({"path": p.to_string_lossy()}));
                    }
                }
            });
            return;
        };

        if let Some(e) = v.error.clone() {
            ui.add_space(10.0);
            ui.label(RichText::new(e).size(11.0).color(theme::ORANGE));
            if theme::button(ui, "Quitar video", false).clicked() {
                cx.invoke("core.video.close", json!({}));
            }
            return;
        }
        let Some(info) = v.player.as_ref().map(|p| p.info.clone()) else { return };

        // Atajos J-K-L y flechas solo con el puntero sobre el área (no pisan los campos de texto).
        let hovered = ui.rect_contains_pointer(ui.max_rect());
        let (j, k, l, left, right) = if hovered && !ui.ctx().wants_keyboard_input() {
            ui.input(|i| (i.key_pressed(egui::Key::J), i.key_pressed(egui::Key::K), i.key_pressed(egui::Key::L), i.key_pressed(egui::Key::ArrowLeft), i.key_pressed(egui::Key::ArrowRight)))
        } else {
            (false, false, false, false, false)
        };
        let full_key = hovered && !ui.ctx().wants_keyboard_input() && ui.input(|i| i.key_pressed(egui::Key::F));
        let is_full = cx.ctx.video_fullscreen == Some(cx.area_id);
        if full_key {
            cx.ctx.video_fullscreen = if is_full { None } else { Some(cx.area_id) };
        }
        let fps = info.fps;
        let step = |cx: &mut EditorCx, n: f64| cx.invoke("core.video.step", json!({"frames": n, "fps": fps}));
        if left {
            step(cx, -1.0);
        }
        if right {
            step(cx, 1.0);
        }
        if k {
            v.shuttle = 0.0;
            if cx.ctx.playing {
                cx.invoke("core.transport.play", json!({}));
            }
        }
        if !cx.ctx.playing {
            if l {
                v.shuttle = if v.shuttle > 0.0 { (v.shuttle * 2.0).min(8.0) } else { 1.0 };
            }
            if j {
                v.shuttle = if v.shuttle < 0.0 { (v.shuttle * 2.0).max(-8.0) } else { -1.0 };
            }
            if v.shuttle != 0.0 {
                let dt = ui.input(|i| i.stable_dt) as f64;
                let end = info.duration + offset;
                let t = (cx.ctx.playhead + v.shuttle * dt).clamp(0.0, end.max(0.0));
                if t <= 0.0 || t >= end {
                    v.shuttle = 0.0;
                }
                cx.invoke("core.transport.seek", json!({"time": t}));
                ui.ctx().request_repaint();
            }
        } else {
            v.shuttle = 0.0;
        }

        // Cuadro a mostrar.
        let vt = cx.ctx.playhead - offset;
        let playing = cx.ctx.playing;
        let mut new_img = None;
        let mut proxy_note = String::new();
        let had_tex = v.tex.is_some();
        if let Some(p) = v.player.as_mut() {
            if p.update(vt, playing) || (p.current.is_some() && !had_tex) {
                if let Some(f) = &p.current {
                    new_img = Some(egui::ColorImage::from_rgba_unmultiplied([f.w, f.h], &f.rgba));
                }
            }
            proxy_note = match &*p.proxy.lock().unwrap() {
                ProxyState::Building => "creando proxy…".into(),
                ProxyState::Ready(_) => "proxy 540p".into(),
                ProxyState::Failed(e) => format!("sin proxy ({e})"),
                ProxyState::Idle => String::new(),
            };
            if p.busy() {
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(if playing { 16 } else { 40 }));
            }
        }
        if let Some(img) = new_img {
            match &mut v.tex {
                Some(t) => t.set(img, TextureOptions::LINEAR),
                None => v.tex = Some(ui.ctx().load_texture(format!("video-{}", cx.area_id), img, TextureOptions::LINEAR)),
            }
        }

        // Imagen centrada, respetando la proporción.
        let bar_h = 34.0;
        let avail = ui.available_size();
        let (rect, _) = ui.allocate_exact_size(vec2(avail.x, (avail.y - bar_h).max(40.0)), Sense::hover());
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 0.0, Color32::BLACK);
        let aspect = info.width as f32 / info.height as f32;
        let size = if rect.width() / rect.height() > aspect { vec2(rect.height() * aspect, rect.height()) } else { vec2(rect.width(), rect.width() / aspect) };
        let img_rect = egui::Rect::from_center_size(rect.center(), size);
        match &v.tex {
            Some(t) => {
                p.image(t.id(), img_rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
            }
            None => {
                p.text(rect.center(), Align2::CENTER_CENTER, "cargando cuadro…", FontId::proportional(11.0), theme::GRAY300);
            }
        }
        let fr = (vt.max(0.0) * info.fps + 1e-6).floor() as i64;
        p.text(rect.left_bottom() + vec2(8.0, -8.0), Align2::LEFT_BOTTOM, format!("{}  ·  cuadro {fr}", fmt_time(vt.max(0.0))), FontId::monospace(11.0), theme::CREAM);
        if v.shuttle != 0.0 {
            p.text(rect.right_top() + vec2(-8.0, 8.0), Align2::RIGHT_TOP, format!("{:+}×", v.shuttle), FontId::monospace(12.0), theme::ORANGE);
        }

        // Barra de controles.
        let mut stop_shuttle = false;
        ui.horizontal(|ui| {
            if theme::button(ui, "◀ cuadro", false).on_hover_text("Retrocede un cuadro (←)").clicked() {
                step(cx, -1.0);
            }
            if theme::button(ui, if playing { "Pausa" } else { "Play" }, true).clicked() {
                stop_shuttle = true;
                cx.invoke("core.transport.play", json!({}));
            }
            if theme::button(ui, "cuadro ▶", false).on_hover_text("Avanza un cuadro (→)").clicked() {
                step(cx, 1.0);
            }
            ui.label(RichText::new(format!("{}×{} · {:.3} fps · {} · {}", info.width, info.height, info.fps, info.codec, proxy_note)).size(10.0).color(theme::GRAY300));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !is_full && theme::button(ui, "Quitar", false).clicked() {
                    cx.invoke("core.video.close", json!({}));
                }
                if theme::button(ui, if is_full { "Salir (Esc)" } else { "Pantalla completa (F)" }, false).clicked() {
                    cx.ctx.video_fullscreen = if is_full { None } else { Some(cx.area_id) };
                }
                let mut off = offset;
                let r = ui.add(egui::DragValue::new(&mut off).speed(0.01).max_decimals(3).suffix(" s").prefix("desfase "));
                if r.changed() {
                    let key = super::multitrack::gesture_key(ui, &r, "video-offset");
                    cx.invoke_coalesced("core.video.set_offset", json!({"seconds": off}), key);
                }
            });
        });
        if stop_shuttle {
            v.shuttle = 0.0;
        }
    }
}
