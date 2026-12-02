//! Addon «Laboratorio de Fallos» (experimental): existe para demostrar el aislamiento.
//! Su editor puede provocar un pánico al dibujarse y su operador siempre falla; además pide
//! el atajo Espacio, que ya es del núcleo, para mostrar cómo se detecta la colisión.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use eframe::egui::{self, RichText};
use serde_json::Value;

use crate::api::{op, Addon, AddonManifest, Editor, EditorCx, Permission, Registrar, Stage, API_VERSION};
use crate::theme;

pub struct CrashLab;

static EVENTS_SEEN: AtomicU32 = AtomicU32::new(0);

struct LabView {
    ns: String,
}

impl Editor for LabView {
    fn ui(&self, ui: &mut egui::Ui, cx: &mut EditorCx) {
        let flag = ui.id().with("crash-next-frame");
        if ui.ctx().data(|d| d.get_temp::<bool>(flag)).unwrap_or(false) {
            ui.ctx().data_mut(|d| d.remove::<bool>(flag));
            panic!("fallo provocado a propósito en el editor del laboratorio");
        }
        ui.add_space(8.0);
        ui.label(RichText::new("Laboratorio de fallos").size(15.0).color(theme::AMBER));
        ui.label(RichText::new("Prueba que un addon defectuoso no tumba LeonWave: el fallo se aísla, el proyecto se restaura y el addon se desactiva.").size(11.0).color(theme::GRAY300));
        ui.add_space(6.0);
        ui.label(format!("Eventos vistos por su gancho: {}", EVENTS_SEEN.load(Ordering::Relaxed)));
        ui.add_space(6.0);
        if theme::button(ui, "Provocar pánico al dibujar este editor", false).clicked() {
            ui.ctx().data_mut(|d| d.insert_temp(flag, true));
        }
        if theme::button(ui, "Ejecutar el operador que falla", false).clicked() {
            cx.invoke(&format!("{}.boom", self.ns), Value::Null);
        }
    }
}

impl Addon for CrashLab {
    fn manifest(&self) -> AddonManifest {
        AddonManifest {
            id: "crash_lab".into(),
            name: "Laboratorio de Fallos".into(),
            version: "0.1.0".into(),
            api_version: API_VERSION,
            author: "Equipo de pruebas".into(),
            description: "Demuestra aislamiento de fallos y detección de colisiones de atajos.".into(),
            permissions: vec![Permission::ReadProject, Permission::WriteProject, Permission::Shortcuts, Permission::Events],
            stage: Stage::Experimental,
        }
    }

    fn register(&self, r: &mut Registrar) -> Result<(), String> {
        let ns = r.namespace().to_string();
        r.editor("view", "Laboratorio de fallos", Arc::new(LabView { ns }))?;
        r.operator(
            op("boom", "Operador que falla (prueba)", |cx, _| {
                // Primero ensucia el proyecto, luego entra en pánico: el despachador debe restaurarlo.
                cx.project.tracks.clear();
                panic!("operador de prueba: fallo intencional");
            })
            .category("Pruebas")
            .shortcut("Space"),
        )?;
        r.on_event("count", |_| {
            EVENTS_SEEN.fetch_add(1, Ordering::Relaxed);
            None
        })?;
        Ok(())
    }
}
