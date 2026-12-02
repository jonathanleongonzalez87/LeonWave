//! Contexto de la interfaz (equivalente a `bpy.context`): qué archivo está activo, la
//! selección, el cabezal y el transporte. No entra en el deshacer (como en un DAW real,
//! deshacer no mueve el cabezal), pero los operadores lo leen y pueden ajustarlo.

use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum EditMode {
    /// Edición de Onda: los operadores cambian las muestras del archivo.
    #[default]
    Destructive,
    /// Multipista: se mueven clips y se ajusta la mezcla sin tocar los archivos.
    NonDestructive,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Select,
    Move,
    Razor,
}

#[derive(Clone, Debug)]
pub struct AppContext {
    pub active_file: u32,
    pub selection: (f64, f64),
    /// Cabezal en segundos (del archivo en modo destructivo, de la sesión en multipista).
    pub playhead: f64,
    pub playing: bool,
    pub looping: bool,
    pub recording: bool,
    pub selected_track: Option<u32>,
    pub selected_clip: Option<(u32, u32)>,
    pub mode: EditMode,
    pub tool: Tool,
    pub snap: bool,
    /// Archivo de origen de cada medio (para «Guardar» en Edición de Onda).
    pub paths: HashMap<u32, PathBuf>,
    /// Versión del archivo en el último guardado: distinta de la actual = cambios sin guardar.
    /// Vive aquí y no en el proyecto para que deshacer no la falsee.
    pub saved: HashMap<u32, u64>,
}

impl Default for AppContext {
    fn default() -> Self {
        Self {
            active_file: 1,
            // Selección y cabezal iniciales del diseño HTML (25 %–48 % y 18 % de 32.4 s).
            selection: (8.10, 15.55),
            playhead: 5.76,
            playing: false,
            looping: false,
            recording: false,
            selected_track: None,
            selected_clip: None,
            mode: EditMode::Destructive,
            tool: Tool::Select,
            snap: true,
            paths: HashMap::new(),
            saved: HashMap::new(),
        }
    }
}

impl AppContext {
    pub fn file_dirty(&self, f: &super::project::AudioFile) -> bool {
        match self.saved.get(&f.id) {
            Some(v) => *v != f.version,
            None => f.dirty,
        }
    }
    pub fn has_selection(&self) -> bool {
        (self.selection.1 - self.selection.0).abs() > 0.0005
    }
    pub fn sel_sorted(&self) -> (f64, f64) {
        (self.selection.0.min(self.selection.1), self.selection.0.max(self.selection.1))
    }
}
