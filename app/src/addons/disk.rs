//! Addons declarativos desde disco (`addons/<id>/manifest.json`). No ejecutan código:
//! encadenan operadores existentes ("macros") y muestran paneles con botones. Es el
//! formato más seguro para la comunidad: sin acceso a archivos, red ni memoria.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui::{self, RichText};
use serde::Deserialize;
use serde_json::Value;

use crate::api::{op, Addon, AddonManifest, Permission, Registrar, Stage};
use crate::core::events::{EventLog, LogKind};
use crate::theme;

#[derive(Deserialize, Clone)]
struct DiskStep {
    op: String,
    #[serde(default)]
    args: Value,
}

#[derive(Deserialize, Clone)]
struct DiskOp {
    id: String,
    label: String,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    shortcut: Option<String>,
    steps: Vec<DiskStep>,
}

#[derive(Deserialize, Clone)]
struct DiskPanel {
    id: String,
    label: String,
    space: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    buttons: Vec<String>,
}

#[derive(Deserialize, Clone)]
struct DiskManifest {
    id: String,
    name: String,
    version: String,
    api_version: u32,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    stage: Option<Stage>,
    #[serde(default)]
    permissions: Vec<Permission>,
    #[serde(default)]
    operators: Vec<DiskOp>,
    #[serde(default)]
    panels: Vec<DiskPanel>,
}

pub struct DiskAddon {
    m: DiskManifest,
}

fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 48 && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Tamaño máximo de un manifiesto (evita leer archivos enormes por error).
const MAX_MANIFEST_BYTES: u64 = 256 * 1024;

pub fn load(path: &Path) -> Result<DiskAddon, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() > MAX_MANIFEST_BYTES {
        return Err("manifiesto demasiado grande".into());
    }
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let m: DiskManifest = serde_json::from_str(&text).map_err(|e| format!("JSON inválido: {e}"))?;
    if !valid_id(&m.id) {
        return Err(format!("id inválido «{}» (solo minúsculas, dígitos y _)", m.id));
    }
    for o in &m.operators {
        if !valid_id(&o.id) {
            return Err(format!("id de operador inválido «{}»", o.id));
        }
    }
    for p in &m.panels {
        if !valid_id(&p.id) {
            return Err(format!("id de panel inválido «{}»", p.id));
        }
    }
    Ok(DiskAddon { m })
}

pub fn scan(dirs: &[PathBuf], log: &mut EventLog) -> Vec<(PathBuf, Arc<dyn Addon>)> {
    let mut out: Vec<(PathBuf, Arc<dyn Addon>)> = vec![];
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(d) else { continue };
        for ent in rd.flatten() {
            let mf = ent.path().join("manifest.json");
            if !mf.is_file() {
                continue;
            }
            match load(&mf) {
                Ok(a) => {
                    if out.iter().all(|(_, x)| x.manifest().id != a.m.id) {
                        out.push((mf, Arc::new(a)));
                    }
                }
                Err(e) => log.push(LogKind::Warn, format!("{}: {e}", mf.display())),
            }
        }
    }
    out
}

impl Addon for DiskAddon {
    fn manifest(&self) -> AddonManifest {
        AddonManifest {
            id: self.m.id.clone(),
            name: self.m.name.clone(),
            version: self.m.version.clone(),
            api_version: self.m.api_version,
            author: self.m.author.clone().unwrap_or_else(|| "Comunidad".into()),
            description: self.m.description.clone().unwrap_or_default(),
            permissions: self.m.permissions.clone(),
            stage: self.m.stage.unwrap_or(Stage::Experimental),
        }
    }

    fn register(&self, r: &mut Registrar) -> Result<(), String> {
        for o in &self.m.operators {
            let steps = o.steps.clone();
            let mut spec = op(&o.id, &o.label, move |cx, _args: &Value| {
                let mut msgs = vec![];
                for s in &steps {
                    msgs.push(cx.call(&s.op, &s.args)?);
                }
                Ok(msgs.join(" · "))
            })
            .category(o.category.as_deref().unwrap_or("Addons"))
            .desc(o.description.as_deref().unwrap_or("Macro declarativa"));
            if let Some(s) = &o.shortcut {
                spec = spec.shortcut(s);
            }
            r.operator(spec)?;
        }
        for p in &self.m.panels {
            let ns = r.namespace().to_string();
            let text = p.text.clone();
            let buttons: Vec<(String, String)> = p
                .buttons
                .iter()
                .map(|b| {
                    let label = self.m.operators.iter().find(|o| &o.id == b).map(|o| o.label.clone()).unwrap_or_else(|| b.clone());
                    (format!("{ns}.{b}"), label)
                })
                .collect();
            let space = match p.space.as_str() {
                "effects" => "efectos",
                other => other,
            };
            r.panel(&p.id, &p.label, space, move |ui: &mut egui::Ui, cx| {
                if let Some(t) = &text {
                    ui.label(RichText::new(t).size(11.0).color(theme::GRAY300));
                }
                for (id, label) in &buttons {
                    let ok = cx.registry.op(id).is_some();
                    if ui.add_enabled(ok, egui::Button::new(RichText::new(label).size(11.5)).fill(theme::SURFACE)).clicked() {
                        cx.invoke(id, Value::Object(Default::default()));
                    }
                }
            })?;
        }
        Ok(())
    }
}
