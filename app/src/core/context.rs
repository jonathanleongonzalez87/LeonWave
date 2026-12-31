//! Contexto de la interfaz (equivalente a `bpy.context`): qué archivo está activo, la
//! selección, el cabezal y el transporte. No entra en el deshacer (como en un DAW real,
//! deshacer no mueve el cabezal), pero los operadores lo leen y pueden ajustarlo.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum EditMode {
    /// Edición de Onda: los operadores cambian las muestras del archivo.
    #[default]
    Destructive,
    /// Multipista: se mueven clips y se ajusta la mezcla sin tocar los archivos.
    NonDestructive,
}

/// Qué envolvente se muestra / edita.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EnvKind {
    Vol,
    Pan,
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
    /// Inicio (s) de la toma en curso, toma terminada pendiente de insertar, y estado para mostrar (segundos, picos).
    pub rec_start: f64,
    /// Latencia de entrada (ms) y canales del dispositivo de entrada, copiados de las preferencias de audio.
    pub input_latency_ms: f32,
    pub input_channels: u16,
    /// Biblioteca y preescucha de Kratos.
    pub kratos: crate::core::kratos::Kratos,
    /// Metrónomo, monitoreo y cuenta previa (compases); `counting` = clics restantes de la cuenta previa.
    pub metronome: bool,
    pub monitor: bool,
    pub count_in: u8,
    pub counting: u32,
    /// Punch in/out: graba solo dentro de la selección de tiempo (Multipista). `punch_end` = fin del rango de la toma en curso.
    pub punch: bool,
    pub punch_end: Option<f64>,
    /// Grabación en bucle en curso: inicio y fin de la selección que se repite.
    pub rec_loop: Option<(f64, f64)>,
    pub takes: Vec<crate::core::record::Take>,
    pub rec_info: Option<(f64, f32, f32)>,
    /// Onda en vivo de la toma (resumen compartido con la captura).
    pub rec_rate: u32,
    pub rec_waves: Vec<(u32, crate::core::record::Wave)>,
    pub selected_track: Option<u32>,
    pub selected_clip: Option<(u32, u32)>,
    /// Clip de la pista de video seleccionado.
    pub selected_video_clip: Option<u32>,
    /// Selección múltiple (ids de clips de audio y de video), junto con la selección principal.
    pub multi: BTreeSet<u32>,
    /// Portapapeles de clips (copiar / cortar / pegar).
    pub clipboard: Vec<ClipItem>,
    /// Clip cuyo nombre se está editando (F2).
    pub renaming: Option<u32>,
    /// Envolvente de clips a la vista (botones del Multipista) y envolvente visible por pista (V / P).
    pub clip_env_view: HashMap<u32, EnvKind>,
    pub track_env_view: HashMap<u32, EnvKind>,
    pub mode: EditMode,
    pub tool: Tool,
    pub snap: bool,
    /// Área de video a pantalla completa (la ventana entera muestra solo el video).
    pub video_fullscreen: Option<u32>,
    /// Importación de video en segundo plano (cola, progreso y resultados por aplicar).
    pub video_import: super::video_import::VideoImport,
    /// El ajuste magnético va al cuadro (según la tasa de la sesión) en vez de a la cuadrícula de compases.
    pub snap_frames: bool,
    /// Contador y regla: segundos o timecode SMPTE.
    pub show_timecode: bool,
    /// Archivo de origen de cada medio (para «Guardar» en Edición de Onda).
    pub paths: HashMap<u32, PathBuf>,
    /// Versión del archivo en el último guardado: distinta de la actual = cambios sin guardar.
    /// Vive aquí y no en el proyecto para que deshacer no la falsee.
    pub saved: HashMap<u32, u64>,
    /// Qué se sabe del archivo de origen de cada medio (canales, avisos, fecha en disco).
    pub src: HashMap<u32, SrcInfo>,
    /// Última medición de loudness (material medido, resultado) y objetivo elegido.
    pub loudness: Option<(String, super::loudness::Loudness)>,
    /// Huella de ruido capturada (no se guarda en la sesión) y cuánto reducir (dB).
    pub noise_print: Option<super::denoise::NoisePrint>,
    pub noise_db: f32,
    pub loudness_preset: usize,
    /// Lo que midió la cadena del bastidor en el último buffer de reproducción (y su frecuencia).
    pub fx_report: Option<(std::sync::Arc<super::fx::FxReport>, f64)>,
    /// Qué cadena muestra el Bastidor en Multipista (Issue #110). Vuelve a `Auto` al cambiar la selección.
    pub fx_scope: FxScope,
    /// Selección (pista, clip) con la que se eligió `fx_scope`.
    pub fx_scope_sel: (Option<u32>, Option<(u32, u32)>),
    /// Escena acústica (Issue #125): modo Avanzado (más controles del mismo estado; no cambia el
    /// sonido) y si lo seleccionado en el visor es el oyente.
    pub spatial_advanced: bool,
    pub spatial_listener: bool,
}

/// Un clip copiado: de audio (con su pista de origen) o de video.
#[derive(Clone, Debug)]
pub enum ClipItem {
    Audio { track: u32, clip: super::project::Clip },
    Video { clip: super::project::VideoClip },
}

impl ClipItem {
    pub fn start(&self) -> f64 {
        match self {
            ClipItem::Audio { clip, .. } => clip.start,
            ClipItem::Video { clip } => clip.start,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct SrcInfo {
    pub channels: usize,
    pub note: Option<String>,
    pub mtime: Option<std::time::SystemTime>,
}

/// Cadena que muestra el Bastidor en Multipista.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FxScope {
    /// La de lo seleccionado: el clip; si no hay, la pista; si no hay, el master.
    #[default]
    Auto,
    /// La pista de lo seleccionado (o el master si no hay pista).
    Track,
    Master,
}

impl AppContext {
    /// Cadena de efectos que muestra y edita el Bastidor. En Edición de Onda, siempre el master.
    pub fn fx_target(&self, p: &super::project::Project) -> super::fx::FxTarget {
        use super::fx::FxTarget;
        if self.mode == EditMode::Destructive {
            return FxTarget::Master;
        }
        let clip = self.selected_clip.filter(|&(t, c)| p.clip(t, c).is_some());
        let track = clip.map(|(t, _)| t).or(self.selected_track).filter(|&t| p.track(t).is_some());
        match self.fx_scope {
            FxScope::Auto => clip.map(|(t, c)| FxTarget::Clip(t, c)).or(track.map(FxTarget::Track)).unwrap_or(FxTarget::Master),
            FxScope::Track => track.map(FxTarget::Track).unwrap_or(FxTarget::Master),
            FxScope::Master => FxTarget::Master,
        }
    }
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
            rec_start: 0.0,
            input_latency_ms: 0.0,
            input_channels: 0,
            kratos: Default::default(),
            metronome: false,
            monitor: false,
            count_in: 0,
            counting: 0,
            punch: false,
            punch_end: None,
            rec_loop: None,
            takes: vec![],
            rec_info: None,
            rec_rate: 48_000,
            rec_waves: vec![],
            selected_track: None,
            selected_clip: None,
            selected_video_clip: None,
            multi: BTreeSet::new(),
            clipboard: vec![],
            renaming: None,
            clip_env_view: HashMap::new(),
            track_env_view: HashMap::new(),
            mode: EditMode::Destructive,
            tool: Tool::Select,
            snap: true,
            video_fullscreen: None,
            video_import: Default::default(),
            snap_frames: false,
            show_timecode: false,
            paths: HashMap::new(),
            saved: HashMap::new(),
            src: HashMap::new(),
            loudness: None,
            noise_print: None,
            noise_db: 12.0,
            loudness_preset: 0,
            fx_report: None,
            fx_scope: FxScope::Auto,
            fx_scope_sel: (None, None),
            spatial_advanced: false,
            spatial_listener: false,
        }
    }
}

impl AppContext {
    /// Anota de dónde salió un medio, para «Guardar» en Edición de Onda.
    pub fn register_source(&mut self, id: u32, path: &std::path::Path, version: u64, channels: usize, note: Option<String>) {
        self.paths.insert(id, path.to_path_buf());
        self.saved.insert(id, version);
        let mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        self.src.insert(id, SrcInfo { channels, note, mtime });
    }

    pub fn file_dirty(&self, f: &super::project::AudioFile) -> bool {
        match self.saved.get(&f.id) {
            Some(v) => *v != f.version,
            None => f.dirty,
        }
    }
    /// Todos los clips seleccionados (la selección principal y la múltiple).
    pub fn selected_ids(&self) -> BTreeSet<u32> {
        let mut s = self.multi.clone();
        s.extend(self.selected_clip.map(|(_, c)| c));
        s.extend(self.selected_video_clip);
        s
    }
    pub fn has_selection(&self) -> bool {
        (self.selection.1 - self.selection.0).abs() > 0.0005
    }
    pub fn sel_sorted(&self) -> (f64, f64) {
        (self.selection.0.min(self.selection.1), self.selection.0.max(self.selection.1))
    }
}
