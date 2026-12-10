//! Salas de trabajo: un árbol de divisiones cuyas hojas son áreas, y cada área muestra
//! cualquier editor registrado. Cambiar de sala reorganiza la interfaz; el proyecto no cambia.

pub mod layout;

use serde::{Deserialize, Serialize};

use crate::core::context::EditMode;

pub const ED_FILES: &str = "core.editors.files";
pub const ED_WAVE: &str = "core.editors.waveform";
pub const ED_MT: &str = "core.editors.multitrack";
pub const ED_MIXER: &str = "core.editors.mixer";
pub const ED_FX: &str = "core.editors.effects";
pub const ED_INSPECTOR: &str = "core.editors.inspector";
pub const ED_CONSOLE: &str = "core.editors.console";
pub const ED_ADDONS: &str = "core.editors.addons";
pub const ED_VIDEO: &str = "core.editors.video";
pub const ED_ODEON: &str = "core.editors.odeon";
/// Editor del addon de espectro (id de addon: sigue sirviendo tras promoverlo, por alias).
pub const ED_SPECTRUM: &str = "addon.spectrum.view";

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct AreaView {
    pub zoom: f32,
    pub scroll: f64,
    pub tab: u8,
}

impl Default for AreaView {
    fn default() -> Self {
        Self { zoom: 1.0, scroll: 0.0, tab: 0 }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Area {
    pub id: u32,
    pub editor: String,
    #[serde(default)]
    pub view: AreaView,
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Eq)]
pub enum Dir {
    /// Una al lado de la otra.
    Horizontal,
    /// Una encima de la otra.
    Vertical,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub enum Node {
    Leaf(Area),
    Split { dir: Dir, ratio: f32, a: Box<Node>, b: Box<Node> },
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Workspace {
    pub name: String,
    pub mode: EditMode,
    pub root: Node,
    #[serde(default)]
    pub builtin: bool,
    #[serde(skip)]
    pub maximized: Option<u32>,
}

fn leaf(id: u32, editor: &str) -> Node {
    Node::Leaf(Area { id, editor: editor.into(), view: AreaView::default() })
}
fn h(ratio: f32, a: Node, b: Node) -> Node {
    Node::Split { dir: Dir::Horizontal, ratio, a: Box::new(a), b: Box::new(b) }
}
fn v(ratio: f32, a: Node, b: Node) -> Node {
    Node::Split { dir: Dir::Vertical, ratio, a: Box::new(a), b: Box::new(b) }
}

/// Salas predefinidas. Proporciones tomadas del diseño HTML (paneles laterales de 256 px en 1440 px).
pub fn presets() -> Vec<Workspace> {
    vec![
        Workspace { name: "Edición de Onda".into(), mode: EditMode::Destructive, builtin: true, maximized: None, root: h(0.178, leaf(1, ED_FILES), h(0.78, v(0.80, leaf(2, ED_WAVE), leaf(3, ED_SPECTRUM)), leaf(4, ED_FX))) },
        Workspace { name: "Multipista".into(), mode: EditMode::NonDestructive, builtin: true, maximized: None, root: h(0.178, leaf(1, ED_FILES), h(0.78, v(0.6, leaf(2, ED_MT), leaf(3, ED_MIXER)), leaf(4, ED_FX))) },
        Workspace { name: "Mezcla".into(), mode: EditMode::NonDestructive, builtin: true, maximized: None, root: h(0.76, v(0.58, leaf(1, ED_MIXER), leaf(2, ED_MT)), leaf(3, ED_INSPECTOR)) },
        Workspace { name: "Video".into(), mode: EditMode::NonDestructive, builtin: true, maximized: None, root: h(0.40, leaf(1, ED_VIDEO), v(0.62, leaf(2, ED_MT), leaf(3, ED_MIXER))) },
        Workspace { name: "Pruebas y Scripting".into(), mode: EditMode::Destructive, builtin: true, maximized: None, root: h(0.36, leaf(1, ED_ADDONS), v(0.55, h(0.66, leaf(2, ED_WAVE), leaf(3, ED_INSPECTOR)), leaf(4, ED_CONSOLE))) },
        // Issue #125: Odeón (escena acústica) arriba; pistas y mezclador abajo.
        Workspace { name: "Odeón".into(), mode: EditMode::NonDestructive, builtin: true, maximized: None, root: v(0.62, leaf(1, ED_ODEON), h(0.55, leaf(2, ED_MT), leaf(3, ED_MIXER))) },
    ]
}

/// Une una lista guardada con las salas predefinidas actuales: quita las predefinidas que ya no
/// existen (renombradas o retiradas, p. ej. «Espacialización» → «Odeón») y agrega las nuevas.
/// Las salas del usuario no se tocan.
pub fn merge_presets(list: &mut Vec<Workspace>) {
    let presets = presets();
    list.retain(|w| !w.builtin || presets.iter().any(|p| p.name == w.name));
    for p in presets {
        if !list.iter().any(|w| w.builtin && w.name == p.name) {
            list.push(p);
        }
    }
}

impl Node {
    pub fn max_id(&self) -> u32 {
        match self {
            Node::Leaf(a) => a.id,
            Node::Split { a, b, .. } => a.max_id().max(b.max_id()),
        }
    }
    pub fn leaf_mut(&mut self, id: u32) -> Option<&mut Area> {
        match self {
            Node::Leaf(a) => (a.id == id).then_some(a),
            Node::Split { a, b, .. } => a.leaf_mut(id).or_else(|| b.leaf_mut(id)),
        }
    }
    pub fn leaf(&self, id: u32) -> Option<&Area> {
        match self {
            Node::Leaf(a) => (a.id == id).then_some(a),
            Node::Split { a, b, .. } => a.leaf(id).or_else(|| b.leaf(id)),
        }
    }
    pub fn areas(&self, out: &mut Vec<Area>) {
        match self {
            Node::Leaf(a) => out.push(a.clone()),
            Node::Split { a, b, .. } => {
                a.areas(out);
                b.areas(out);
            }
        }
    }
    pub fn split(&mut self, id: u32, dir: Dir, new_id: u32) -> bool {
        match self {
            Node::Leaf(a) if a.id == id => {
                let mut copy = a.clone();
                copy.id = new_id;
                let old = std::mem::replace(self, leaf(0, ""));
                *self = Node::Split { dir, ratio: 0.5, a: Box::new(old), b: Box::new(Node::Leaf(copy)) };
                true
            }
            Node::Leaf(_) => false,
            Node::Split { a, b, .. } => a.split(id, dir, new_id) || b.split(id, dir, new_id),
        }
    }
    /// Une un área con su vecina: el área desaparece y la vecina ocupa su espacio.
    pub fn join(&mut self, id: u32) -> bool {
        if let Node::Split { a, b, .. } = self {
            let a_is = matches!(a.as_ref(), Node::Leaf(x) if x.id == id);
            let b_is = matches!(b.as_ref(), Node::Leaf(x) if x.id == id);
            if a_is || b_is {
                let keep = if a_is { std::mem::replace(b.as_mut(), leaf(0, "")) } else { std::mem::replace(a.as_mut(), leaf(0, "")) };
                *self = keep;
                return true;
            }
            return a.join(id) || b.join(id);
        }
        false
    }
}

impl Workspace {
    pub fn swap(&mut self, x: u32, y: u32) {
        let (Some(ax), Some(ay)) = (self.root.leaf(x).cloned(), self.root.leaf(y).cloned()) else { return };
        if let Some(a) = self.root.leaf_mut(x) {
            a.editor = ay.editor;
            a.view = ay.view;
        }
        if let Some(a) = self.root.leaf_mut(y) {
            a.editor = ax.editor;
            a.view = ax.view;
        }
    }
}

pub fn config_dir() -> std::path::PathBuf {
    let base = std::env::var_os("APPDATA").map(std::path::PathBuf::from).unwrap_or_else(|| std::path::PathBuf::from("."));
    base.join("LeonWave")
}

#[derive(Serialize, Deserialize)]
pub struct SavedWorkspaces {
    pub active: usize,
    pub list: Vec<Workspace>,
}

pub fn save(list: &[Workspace], active: usize) -> Result<std::path::PathBuf, String> {
    let dir = config_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("workspaces.json");
    let data = serde_json::to_string_pretty(&SavedWorkspaces { active, list: list.to_vec() }).map_err(|e| e.to_string())?;
    std::fs::write(&path, data).map_err(|e| e.to_string())?;
    Ok(path)
}

pub fn load() -> Option<SavedWorkspaces> {
    let data = std::fs::read_to_string(config_dir().join("workspaces.json")).ok()?;
    let s: SavedWorkspaces = serde_json::from_str(&data).ok()?;
    (!s.list.is_empty()).then_some(s)
}
