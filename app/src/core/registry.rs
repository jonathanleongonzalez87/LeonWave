//! Registro central: operadores, editores, paneles, ganchos de eventos y atajos.
//! Cada elemento lleva su dueño (`Owner`), así desactivar un addon quita exactamente lo suyo.
//! Los alias permiten que un id viejo (`addon.x.y`) siga funcionando tras la promoción (`core.x.y`).

use std::collections::BTreeMap;
use std::sync::Arc;

use eframe::egui;

use crate::api::{Editor, ExecFn, HookFn, Owner, PanelFn, PollFn};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Shortcut {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub key: egui::Key,
}

impl Shortcut {
    pub fn parse(s: &str) -> Option<Shortcut> {
        let mut sc = Shortcut { ctrl: false, shift: false, alt: false, key: egui::Key::A };
        let mut key = None;
        for part in s.split('+').map(|p| p.trim()) {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "cmd" => sc.ctrl = true,
                "shift" => sc.shift = true,
                "alt" => sc.alt = true,
                "space" | "espacio" => key = Some(egui::Key::Space),
                "home" | "inicio" => key = Some(egui::Key::Home),
                "delete" | "supr" => key = Some(egui::Key::Delete),
                other => key = egui::Key::from_name(&other.to_ascii_uppercase()).or_else(|| egui::Key::from_name(other)),
            }
        }
        sc.key = key?;
        Some(sc)
    }
    pub fn modifiers(&self) -> egui::Modifiers {
        let mut m = egui::Modifiers::NONE;
        if self.ctrl {
            m = m | egui::Modifiers::COMMAND;
        }
        if self.shift {
            m = m | egui::Modifiers::SHIFT;
        }
        if self.alt {
            m = m | egui::Modifiers::ALT;
        }
        m
    }
    pub fn label(&self) -> String {
        let mut s = String::new();
        if self.ctrl {
            s.push_str("Ctrl+");
        }
        if self.shift {
            s.push_str("Shift+");
        }
        if self.alt {
            s.push_str("Alt+");
        }
        s.push_str(self.key.name());
        s
    }
}

#[derive(Clone)]
pub struct OpDef {
    pub id: String,
    pub label: String,
    pub category: String,
    pub description: String,
    pub owner: Owner,
    pub undoable: bool,
    pub writes: bool,
    pub shortcut: Option<Shortcut>,
    pub poll: Option<PollFn>,
    pub exec: ExecFn,
}

#[derive(Clone)]
pub struct EditorDef {
    pub id: String,
    pub label: String,
    pub owner: Owner,
    pub editor: Arc<dyn Editor>,
}

#[derive(Clone)]
pub struct PanelDef {
    pub id: String,
    pub label: String,
    pub space: String,
    pub owner: Owner,
    pub draw: PanelFn,
}

#[derive(Clone)]
pub struct HookDef {
    pub id: String,
    pub owner: Owner,
    pub f: HookFn,
}

#[derive(Clone)]
pub struct KeyBinding {
    pub shortcut: Shortcut,
    pub op: String,
    pub owner: Owner,
}

#[derive(Clone, Debug)]
pub struct Conflict {
    pub kind: &'static str,
    pub id: String,
    pub owner: Owner,
    pub detail: String,
}

#[derive(Default)]
pub struct Registry {
    pub operators: BTreeMap<String, OpDef>,
    pub editors: Vec<EditorDef>,
    pub panels: Vec<PanelDef>,
    pub hooks: Vec<HookDef>,
    pub keymap: Vec<KeyBinding>,
    pub aliases: BTreeMap<String, String>,
    pub conflicts: Vec<Conflict>,
}

impl Registry {
    /// Sigue alias (máximo 8 saltos para evitar ciclos).
    pub fn resolve(&self, id: &str) -> String {
        let mut cur = id.to_string();
        for _ in 0..8 {
            match self.aliases.get(&cur) {
                Some(n) => cur = n.clone(),
                None => break,
            }
        }
        cur
    }
    pub fn op(&self, id: &str) -> Option<&OpDef> {
        self.operators.get(&self.resolve(id))
    }
    pub fn editor(&self, id: &str) -> Option<&EditorDef> {
        let id = self.resolve(id);
        self.editors.iter().find(|e| e.id == id)
    }
    pub fn panels_for(&self, space: &str) -> Vec<PanelDef> {
        self.panels.iter().filter(|p| p.space == space).cloned().collect()
    }
    pub fn id_taken(&self, id: &str) -> bool {
        self.operators.contains_key(id) || self.editors.iter().any(|e| e.id == id) || self.panels.iter().any(|p| p.id == id) || self.hooks.iter().any(|h| h.id == id)
    }
    pub fn binding_for(&self, sc: &Shortcut) -> Option<&KeyBinding> {
        self.keymap.iter().find(|b| &b.shortcut == sc)
    }
    pub fn shortcut_of(&self, op: &str) -> Option<Shortcut> {
        let op = self.resolve(op);
        self.keymap.iter().find(|b| b.op == op).map(|b| b.shortcut)
    }
    /// Todo lo registrado por un dueño (para mostrarlo en el gestor de addons).
    pub fn items_of(&self, owner: &Owner) -> Vec<String> {
        let mut v = vec![];
        v.extend(self.editors.iter().filter(|e| &e.owner == owner).map(|e| format!("editor  {}", e.id)));
        v.extend(self.operators.values().filter(|o| &o.owner == owner).map(|o| format!("operador  {}", o.id)));
        v.extend(self.panels.iter().filter(|p| &p.owner == owner).map(|p| format!("panel  {} -> {}", p.id, p.space)));
        v.extend(self.hooks.iter().filter(|h| &h.owner == owner).map(|h| format!("gancho  {}", h.id)));
        v.extend(self.keymap.iter().filter(|k| &k.owner == owner).map(|k| format!("atajo  {} -> {}", k.shortcut.label(), k.op)));
        v
    }
    /// Quita todo lo que registró un dueño (desactivar addon, revertir registro fallido).
    pub fn remove_owner(&mut self, owner: &Owner) {
        self.operators.retain(|_, o| &o.owner != owner);
        self.editors.retain(|e| &e.owner != owner);
        self.panels.retain(|p| &p.owner != owner);
        self.hooks.retain(|h| &h.owner != owner);
        self.keymap.retain(|k| &k.owner != owner);
        self.conflicts.retain(|c| &c.owner != owner);
    }
}
