//! Addon «Analizador Espectral» (etapa: aprobado, listo para promover a núcleo).
//! Registra un editor (espectrograma + espectro instantáneo), un operador que guarda su
//! configuración en el proyecto y un gancho de eventos.

use eframe::egui::{self, pos2, vec2, Align2, CornerRadius, FontId, Rect, RichText, Sense, Stroke};
use serde_json::{json, Value};

use crate::api::{op, Addon, AddonManifest, Editor, EditorCx, Permission, Registrar, Stage, API_VERSION};
use crate::core::dsp;
use crate::core::events::Event;
use crate::theme;

pub struct Spectrum;

/// Tamaños de FFT ofrecidos; 1024 por defecto (estimado; el HTML menciona "FFT 2048" en su reducción de ruido).
pub const FFT_SIZES: [usize; 3] = [512, 1024, 2048];
pub const FFT_DEFAULT: usize = 1024;
const ROWS: usize = 48;

struct View {
    ns: String,
}

fn fft_size(cx: &EditorCx, ns: &str) -> usize {
    cx.ext(ns).and_then(|v| v.get("fft_size")).and_then(|v| v.as_u64()).map(|v| v as usize).filter(|v| FFT_SIZES.contains(v)).unwrap_or(FFT_DEFAULT)
}

/// Mapa de intensidades [columna][fila] en 0..1 (fila 0 = graves).
struct Spectrogram {
    cols: usize,
    data: Vec<f32>,
}

fn build(l: &[f32], sr: u32, n: usize, cols: usize) -> Spectrogram {
    let mut data = vec![0.0; cols * ROWS];
    let nyq = sr as f32 / 2.0;
    for c in 0..cols {
        let center = (c as f64 + 0.5) / cols as f64 * l.len() as f64;
        let start = (center as usize).saturating_sub(n / 2);
        let bins = dsp::spectrum_db(l, start, n);
        for row in 0..ROWS {
            // Filas en escala logarítmica de 40 Hz a Nyquist.
            let f0 = 40.0 * (nyq / 40.0).powf(row as f32 / ROWS as f32);
            let f1 = 40.0 * (nyq / 40.0).powf((row + 1) as f32 / ROWS as f32);
            let b0 = ((f0 / nyq) * bins.len() as f32) as usize;
            let b1 = (((f1 / nyq) * bins.len() as f32) as usize).max(b0 + 1).min(bins.len());
            let m = bins[b0.min(bins.len() - 1)..b1].iter().cloned().fold(-120.0f32, f32::max);
            data[c * ROWS + row] = ((m + 84.0) / 84.0).clamp(0.0, 1.0);
        }
    }
    Spectrogram { cols, data }
}

fn cell_color(i: f32) -> Option<egui::Color32> {
    // Umbrales y colores del panel espectral del diseño HTML.
    if i <= 0.05 {
        None
    } else if i > 0.45 {
        Some(theme::orange_a((i * 1.4).min(0.95)))
    } else if i > 0.2 {
        Some(theme::bronze_a((i * 1.6).min(1.0)))
    } else {
        Some(theme::with_a(theme::BRONZE_DEEP, (i * 1.8).min(1.0)))
    }
}

impl Editor for View {
    fn ui(&self, ui: &mut egui::Ui, cx: &mut EditorCx) {
        let n = fft_size(cx, &self.ns);
        let Some(file) = cx.project.file(cx.ctx.active_file).cloned() else {
            ui.label("Sin archivo activo");
            return;
        };
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            ui.label(RichText::new(format!("Vista espectral · 0 Hz — {:.2} kHz", file.sample_rate as f32 / 2000.0)).size(10.5).color(theme::BRONZE));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                for s in FFT_SIZES.iter().rev() {
                    if ui.selectable_label(n == *s, RichText::new(format!("FFT {s}")).size(10.0)).clicked() && n != *s {
                        cx.invoke(&format!("{}.set_fft", self.ns), json!({"size": s}));
                    }
                }
                ui.separator();
                let tabs = ["Espectrograma", "Instantáneo"];
                for (i, t) in tabs.iter().enumerate().rev() {
                    if ui.selectable_label(cx.view.tab == i as u8, RichText::new(*t).size(10.0)).clicked() {
                        cx.view.tab = i as u8;
                    }
                }
            });
        });
        let rect = ui.available_rect_before_wrap();
        let resp = ui.allocate_rect(rect, Sense::click());
        let p = ui.painter_at(rect);
        p.rect_filled(rect, CornerRadius::ZERO, theme::DEEP);
        if rect.width() < 20.0 || rect.height() < 20.0 {
            return;
        }
        let dur = file.duration().max(1e-6);
        if cx.view.tab == 0 {
            let cols = ((rect.width() / 4.0) as usize).clamp(16, 320);
            let key = format!("{}:spectro:{}:{}:{}", self.ns, file.id, n, cols);
            let sg = cx.caches.get_or(&key, file.version, || build(&file.l, file.sample_rate, n, cols));
            let cw = rect.width() / sg.cols as f32;
            let rh = rect.height() / ROWS as f32;
            for c in 0..sg.cols {
                for r in 0..ROWS {
                    if let Some(col) = cell_color(sg.data[c * ROWS + r]) {
                        let x = rect.min.x + c as f32 * cw;
                        let y = rect.max.y - (r + 1) as f32 * rh;
                        p.rect_filled(Rect::from_min_size(pos2(x, y), vec2((cw - 1.0).max(1.0), (rh - 1.0).max(1.0))), CornerRadius::ZERO, col);
                    }
                }
            }
            if cx.ctx.mode == crate::core::context::EditMode::Destructive {
                let (s0, s1) = cx.ctx.sel_sorted();
                if cx.ctx.has_selection() {
                    let x0 = rect.min.x + (s0 / dur) as f32 * rect.width();
                    let x1 = rect.min.x + (s1 / dur) as f32 * rect.width();
                    p.rect_filled(Rect::from_min_max(pos2(x0, rect.min.y), pos2(x1, rect.max.y)), CornerRadius::ZERO, theme::cream_a(0.08));
                }
                let x = rect.min.x + (cx.ctx.playhead / dur) as f32 * rect.width();
                p.line_segment([pos2(x, rect.min.y), pos2(x, rect.max.y)], Stroke::new(1.2, theme::CREAM));
                if resp.clicked() {
                    if let Some(pp) = resp.interact_pointer_pos() {
                        cx.ctx.playhead = ((pp.x - rect.min.x) / rect.width()) as f64 * dur;
                    }
                }
            }
        } else {
            let t = if cx.ctx.mode == crate::core::context::EditMode::Destructive { cx.ctx.playhead } else { 0.0 };
            let start = file.to_index(t).saturating_sub(n / 2);
            let bins = dsp::spectrum_db(&file.l, start, n);
            let bands = 64;
            let nyq = file.sample_rate as f32 / 2.0;
            let bw = rect.width() / bands as f32;
            for bnd in 0..bands {
                let f0 = 40.0 * (nyq / 40.0).powf(bnd as f32 / bands as f32);
                let f1 = 40.0 * (nyq / 40.0).powf((bnd + 1) as f32 / bands as f32);
                let b0 = ((f0 / nyq) * bins.len() as f32) as usize;
                let b1 = (((f1 / nyq) * bins.len() as f32) as usize).max(b0 + 1).min(bins.len());
                let m = bins[b0.min(bins.len() - 1)..b1].iter().cloned().fold(-120.0f32, f32::max);
                let h = ((m + 84.0) / 84.0).clamp(0.0, 1.0);
                let r = Rect::from_min_max(pos2(rect.min.x + bnd as f32 * bw + 1.0, rect.max.y - h * rect.height()), pos2(rect.min.x + (bnd + 1) as f32 * bw - 1.0, rect.max.y));
                p.rect_filled(r, CornerRadius::same(1), theme::meter_color(h));
            }
            for (f, label) in [(100.0, "100 Hz"), (1000.0, "1 kHz"), (10000.0, "10 kHz")] {
                let x = rect.min.x + ((f / 40.0f32).ln() / (nyq / 40.0).ln()) * rect.width();
                p.line_segment([pos2(x, rect.min.y), pos2(x, rect.max.y)], Stroke::new(1.0, theme::cream_a(0.12)));
                p.text(pos2(x + 3.0, rect.min.y + 4.0), Align2::LEFT_TOP, label, FontId::proportional(9.5), theme::GRAY300);
            }
        }
    }
}

impl Addon for Spectrum {
    fn manifest(&self) -> AddonManifest {
        AddonManifest {
            id: "spectrum".into(),
            name: "Analizador Espectral".into(),
            version: "0.9.0".into(),
            api_version: API_VERSION,
            author: "Comunidad LeonWave".into(),
            description: "Espectrograma del archivo activo y espectro instantáneo en el cabezal (FFT con ventana de Hann).".into(),
            permissions: vec![Permission::ReadProject, Permission::WriteProject, Permission::Events],
            stage: Stage::Approved,
        }
    }

    fn register(&self, r: &mut Registrar) -> Result<(), String> {
        let ns = r.namespace().to_string();
        r.editor("view", "Espectro (FFT)", std::sync::Arc::new(View { ns: ns.clone() }))?;
        let ns2 = ns.clone();
        r.operator(
            op("set_fft", "Espectro: tamaño de FFT", move |cx, a: &Value| {
                let size = a.get("size").and_then(|v| v.as_u64()).unwrap_or(FFT_DEFAULT as u64);
                if !FFT_SIZES.contains(&(size as usize)) {
                    return Err(format!("tamaño no válido: {size}"));
                }
                let entry = cx.project.ext.entry(ns2.clone()).or_insert_with(|| json!({}));
                entry["fft_size"] = json!(size);
                Ok(format!("FFT de {size} puntos"))
            })
            .category("Vista"),
        )?;
        r.on_event("on_wave_edit", |e| match e {
            Event::OpDone { id, label } if id.starts_with("core.wave.") && id != "core.wave.set_selection" => Some(format!("Espectro: análisis actualizado tras «{label}»")),
            _ => None,
        })?;
        Ok(())
    }

    /// Al pasar a núcleo, la configuración se conserva y queda marcada con su origen.
    fn migrate(&self, mut data: Value) -> Value {
        if let Some(o) = data.as_object_mut() {
            o.insert("schema".into(), json!(2));
            o.insert("migrated".into(), json!(true));
        }
        data
    }
}
