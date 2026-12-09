//! Editor «Video»: muestra el video de la línea de tiempo al ritmo del cabezal (el audio es el
//! reloj maestro). Cada clip de la pista de video se ve en su tramo; los cuadros los decodifica
//! ffmpeg en otro proceso y aquí solo se pintan.

use std::sync::{Arc, Mutex};

use eframe::egui::{self, vec2, Align2, Color32, FontId, RichText, Sense, TextureHandle, TextureOptions};
use serde_json::json;

use crate::api::{Editor, EditorCx};
use crate::core::dsp::fmt_time;
use crate::core::video::{self, Player, ProxyState, VideoInfo};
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
        let project = cx.project;

        if project.video_clips.is_empty() {
            *v = View::default();
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.3);
                ui.label(RichText::new("Sin video en la línea de tiempo").size(13.0).color(theme::CREAM));
                ui.label(RichText::new("Arrastra un MP4 o MOV a la ventana, o impórtalo aquí.").size(11.0).color(theme::GRAY300));
                ui.add_space(6.0);
                if theme::button(ui, "Importar video…", true).clicked() {
                    if let Some(p) = open_dialog() {
                        cx.invoke("core.video.open", json!({"path": p.to_string_lossy()}));
                    }
                }
            });
            return;
        }

        // Clip visible en el cabezal; sin clip en este punto, el último que lo precede (o el primero).
        let t = cx.ctx.playhead;
        let active = project.video_clip_at(t).or_else(|| project.video_clips.iter().filter(|c| c.end() <= t).max_by(|a, b| a.end().total_cmp(&b.end()))).or(project.video_clips.first()).cloned();
        let Some(clip) = active else { return };
        let on_clip = project.video_clip_at(t).is_some();

        // Sincroniza el reproductor con el archivo del clip activo (sin volver a leerlo con ffprobe).
        if v.path != clip.path {
            v.path = clip.path.clone();
            v.tex = None;
            v.error = None;
            v.player = None;
            match video::find_tools() {
                Ok(tools) => {
                    let info = VideoInfo { path: std::path::PathBuf::from(&clip.path), width: clip.width, height: clip.height, fps: clip.fps, duration: clip.src_len, codec: clip.codec.clone(), has_audio: false };
                    v.player = Some(Player::new(tools, info));
                }
                Err(e) => v.error = Some(e),
            }
        }
        if let Some(e) = v.error.clone() {
            ui.add_space(10.0);
            ui.label(RichText::new(e).size(11.0).color(theme::ORANGE));
            return;
        }
        let Some(info) = v.player.as_ref().map(|p| p.info.clone()) else { return };

        // Atajos J-K-L y flechas solo con el puntero sobre el área (no pisan los campos de texto).
        let hovered = ui.rect_contains_pointer(ui.max_rect());
        let keys_ok = hovered && !ui.ctx().wants_keyboard_input();
        let (j, k, l, left, right, full_key) = if keys_ok {
            ui.input(|i| (i.key_pressed(egui::Key::J), i.key_pressed(egui::Key::K), i.key_pressed(egui::Key::L), i.key_pressed(egui::Key::ArrowLeft), i.key_pressed(egui::Key::ArrowRight), i.key_pressed(egui::Key::F)))
        } else {
            (false, false, false, false, false, false)
        };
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
                let end = project.session_len();
                let nt = (cx.ctx.playhead + v.shuttle * dt).clamp(0.0, end);
                if nt <= 0.0 || nt >= end {
                    v.shuttle = 0.0;
                }
                cx.invoke("core.transport.seek", json!({"time": nt}));
                ui.ctx().request_repaint();
            }
        } else {
            v.shuttle = 0.0;
        }

        // Cuadro a mostrar: tiempo dentro del video = cabezal − inicio del clip + punto de entrada.
        let vt = t - clip.start + clip.offset;
        let playing = cx.ctx.playing;
        let mut new_img = None;
        let mut proxy_note = String::new();
        let had_tex = v.tex.is_some();
        if let Some(p) = v.player.as_mut() {
            if p.update(vt.clamp(clip.offset, clip.offset + clip.len), playing && on_clip) || (p.current.is_some() && !had_tex) {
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
                Some(tx) => tx.set(img, TextureOptions::LINEAR),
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
        if !on_clip {
            p.text(rect.center(), Align2::CENTER_CENTER, "sin video en este punto", FontId::proportional(12.0), theme::GRAY300);
        } else {
            match &v.tex {
                Some(tx) => {
                    p.image(tx.id(), img_rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                }
                None => {
                    p.text(rect.center(), Align2::CENTER_CENTER, "cargando cuadro…", FontId::proportional(11.0), theme::GRAY300);
                }
            }
        }
        let fr = (vt.max(0.0) * info.fps + 1e-6).floor() as i64;
        p.text(rect.left_bottom() + vec2(8.0, -8.0), Align2::LEFT_BOTTOM, format!("{}  ·  cuadro {fr}  ·  {}", fmt_time(t.max(0.0)), clip.title), FontId::monospace(11.0), theme::CREAM);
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
                if theme::button(ui, if is_full { "Salir (Esc)" } else { "Pantalla completa (F)" }, false).clicked() {
                    cx.ctx.video_fullscreen = if is_full { None } else { Some(cx.area_id) };
                }
                if !is_full && theme::button(ui, "Importar…", false).on_hover_text("Añade otro video a la línea de tiempo, en el cabezal").clicked() {
                    if let Some(pth) = open_dialog() {
                        cx.invoke("core.video.open", json!({"path": pth.to_string_lossy()}));
                    }
                }
            });
        });
        if stop_shuttle {
            v.shuttle = 0.0;
        }
    }
}
