//! Editores del núcleo. Se registran con la misma API que los addons.

pub mod addons_ui;
pub mod console;
pub mod effects;
pub mod files;
pub mod inspector;
pub mod kratos;
pub mod mixer;
pub mod multitrack;
pub mod odeon;
pub mod odeon_view;
pub mod timeline;
pub mod video;
pub mod waveform;

use std::sync::Arc;

use crate::api::{Addon, AddonManifest, Registrar, Stage, API_VERSION};

pub struct CoreEditors;

impl Addon for CoreEditors {
    fn manifest(&self) -> AddonManifest {
        AddonManifest { id: "editors".into(), name: "Editores del núcleo".into(), version: "1.0.0".into(), api_version: API_VERSION, author: "LeonWave".into(), description: "Archivos, onda, multipista, mezclador, bastidor, inspector, consola y addons.".into(), permissions: vec![], stage: Stage::Core }
    }
    fn register(&self, r: &mut Registrar) -> Result<(), String> {
        r.editor("waveform", "Editor de Onda", Arc::new(waveform::WaveformEditor))?;
        r.editor("multitrack", "Multipista", Arc::new(multitrack::MultitrackEditor))?;
        r.editor("mixer", "Mezclador", Arc::new(mixer::MixerEditor))?;
        r.editor("effects", "Bastidor de Efectos", Arc::new(effects::EffectsEditor))?;
        r.editor("odeon", "Odeón", Arc::new(odeon::OdeonEditor))?;
        r.editor("files", "Archivos y Marcadores", Arc::new(files::FilesEditor))?;
        r.editor("inspector", "Inspector / Propiedades", Arc::new(inspector::InspectorEditor))?;
        r.editor("console", "Consola y Registro", Arc::new(console::ConsoleEditor))?;
        r.editor("addons", "Gestor de Addons", Arc::new(addons_ui::AddonsEditor))?;
        r.editor("video", "Video de referencia", Arc::new(video::VideoEditor))?;
        r.editor("kratos", "Kratos", Arc::new(kratos::KratosEditor))?;
        Ok(())
    }
}
