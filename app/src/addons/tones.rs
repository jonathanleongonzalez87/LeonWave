//! Addon «Generador de Tonos» (etapa: en pruebas). Inspirado en el plugin de tonos del
//! software de referencia (su generador de tonos). Registra un operador con atajo y un panel en el bastidor.

use eframe::egui::{self, RichText};
use serde_json::{json, Value};

use crate::api::{op, Addon, AddonManifest, Permission, Registrar, Stage, API_VERSION};
use crate::core::{dsp, synth};
use crate::theme;

pub struct Tones;

/// Valores por defecto del generador (estimados: La 440 Hz, -6 dB, 2 s).
pub const DEFAULT_FREQ: f64 = 440.0;
pub const DEFAULT_AMP_DB: f64 = -6.0;
pub const DEFAULT_SECONDS: f64 = 2.0;

#[derive(Clone)]
struct PanelState {
    freq: f64,
    amp_db: f64,
    secs: f64,
}
impl Default for PanelState {
    fn default() -> Self {
        Self { freq: DEFAULT_FREQ, amp_db: DEFAULT_AMP_DB, secs: DEFAULT_SECONDS }
    }
}

impl Addon for Tones {
    fn manifest(&self) -> AddonManifest {
        AddonManifest {
            id: "tones".into(),
            name: "Generador de Tonos".into(),
            version: "0.4.1".into(),
            api_version: API_VERSION,
            author: "Comunidad LeonWave".into(),
            description: "Reemplaza la selección por un tono senoidal o lo inserta en el cabezal.".into(),
            permissions: vec![Permission::ReadProject, Permission::WriteProject, Permission::Shortcuts],
            stage: Stage::Testing,
        }
    }

    fn register(&self, r: &mut Registrar) -> Result<(), String> {
        let gen_id = r.operator(
            op("generate", "Generar tono", |cx, a: &Value| {
                let freq = a.get("freq").and_then(|v| v.as_f64()).unwrap_or(DEFAULT_FREQ).clamp(10.0, 22_000.0) as f32;
                let amp = dsp::db_to_lin(a.get("amp_db").and_then(|v| v.as_f64()).unwrap_or(DEFAULT_AMP_DB).min(0.0)) as f32;
                let has_sel = cx.ctx.has_selection();
                let (s0, s1) = cx.ctx.sel_sorted();
                let playhead = cx.ctx.playhead;
                let file = cx.project.file_mut(cx.ctx.active_file).ok_or("No hay archivo activo")?;
                let (a0, b0, secs) = if has_sel {
                    let a0 = file.to_index(s0);
                    let b0 = file.to_index(s1);
                    (a0, b0, (b0 - a0) as f64 / file.sample_rate as f64)
                } else {
                    let at = file.to_index(playhead);
                    (at, at, a.get("seconds").and_then(|v| v.as_f64()).unwrap_or(DEFAULT_SECONDS).clamp(0.01, 600.0))
                };
                let tone = synth::sine(file.sample_rate, secs, freq, amp);
                dsp::replace(file, a0, b0, &tone, &tone);
                Ok(format!("Tono de {freq:.0} Hz, {:.1} s {}", secs, if has_sel { "en la selección" } else { "insertado en el cabezal" }))
            })
            .category("Generar")
            .shortcut("Ctrl+Shift+T")
            .desc("Senoidal pura; amplitud en dBFS."),
        )?;
        r.panel("panel", "Generador de Tonos", "efectos", move |ui: &mut egui::Ui, cx| {
            let id = ui.id().with("tones-state");
            let mut st: PanelState = ui.ctx().data_mut(|d| d.get_temp_mut_or_default::<PanelState>(id).clone());
            egui::Grid::new(ui.id().with("tones-grid")).num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
                ui.label(RichText::new("Frecuencia").size(11.0).color(theme::GRAY300));
                ui.add(egui::Slider::new(&mut st.freq, 20.0..=20_000.0).logarithmic(true).suffix(" Hz").max_decimals(0));
                ui.end_row();
                ui.label(RichText::new("Amplitud").size(11.0).color(theme::GRAY300));
                ui.add(egui::Slider::new(&mut st.amp_db, -48.0..=0.0).suffix(" dB").max_decimals(1));
                ui.end_row();
                ui.label(RichText::new("Duración").size(11.0).color(theme::GRAY300));
                ui.add(egui::DragValue::new(&mut st.secs).range(0.05..=60.0).speed(0.05).suffix(" s"));
                ui.end_row();
            });
            let hint = if cx.ctx.has_selection() { "Reemplaza la selección" } else { "Se inserta en el cabezal" };
            ui.horizontal(|ui| {
                if theme::button(ui, "Generar", true).clicked() {
                    cx.invoke(&gen_id, json!({"freq": st.freq, "amp_db": st.amp_db, "seconds": st.secs}));
                }
                ui.label(RichText::new(hint).size(10.5).color(theme::GRAY300));
            });
            ui.ctx().data_mut(|d| d.insert_temp(id, st));
        })?;
        Ok(())
    }
}
