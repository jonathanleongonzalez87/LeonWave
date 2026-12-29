//! Contrato público para addons y módulos del núcleo (versión de API 1).
//!
//! Modelado sobre los plugins de efectos del programa original, que eran DLL separadas con
//! cinco entradas: consultar (datos del plugin), iniciar (valores por defecto), configurar
//! (diálogo), procesar y liberar. Aquí:
//!   manifest()   ≈ consultar  — id, nombre, versión, permisos, etapa
//!   register()   ≈ iniciar + configurar — registra operadores, editores, paneles, atajos, ganchos
//!   operador.exec≈ procesar    — siempre a través del despachador (validación, deshacer, registro)
//!   unregister() ≈ liberar — limpieza propia; el registro quita lo demás por dueño
//!   migrate()    — nuevo: mueve los datos del addon cuando se promueve a núcleo
//!
//! El núcleo usa exactamente esta misma API: por eso un addon puede graduarse sin reescribirse.

use std::sync::Arc;

use eframe::egui;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::addons::host::AddonHost;
use crate::core::caches::Caches;
use crate::core::context::AppContext;
use crate::core::events::{Event, EventLog};
use crate::core::history::History;
use crate::core::meters::Meters;
use crate::core::project::Project;
use crate::core::registry::{EditorDef, HookDef, KeyBinding, OpDef, PanelDef, Registry, Shortcut, Conflict};
use crate::workspaces::AreaView;

pub const API_VERSION: u32 = 1;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum Permission {
    #[serde(rename = "project.read")]
    ReadProject,
    #[serde(rename = "project.write")]
    WriteProject,
    #[serde(rename = "ui.shortcuts")]
    Shortcuts,
    #[serde(rename = "events")]
    Events,
}

impl Permission {
    pub fn label(&self) -> &'static str {
        match self {
            Permission::ReadProject => "Leer el proyecto",
            Permission::WriteProject => "Modificar el proyecto",
            Permission::Shortcuts => "Registrar atajos de teclado",
            Permission::Events => "Escuchar eventos",
        }
    }
}

/// Etapas del ciclo de vida: experimental → en pruebas → aprobado → núcleo.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Stage {
    #[serde(rename = "experimental")]
    Experimental,
    #[serde(rename = "pruebas")]
    Testing,
    #[serde(rename = "aprobado")]
    Approved,
    #[serde(rename = "nucleo")]
    Core,
}

impl Stage {
    pub fn label(&self) -> &'static str {
        match self {
            Stage::Experimental => "Experimental",
            Stage::Testing => "En pruebas",
            Stage::Approved => "Aprobado",
            Stage::Core => "Núcleo",
        }
    }
}

#[derive(Clone, Debug)]
pub struct AddonManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub api_version: u32,
    pub author: String,
    pub description: String,
    pub permissions: Vec<Permission>,
    pub stage: Stage,
}

pub trait Addon: Send + Sync {
    fn manifest(&self) -> AddonManifest;
    /// Registra todo con el espacio de nombres que le da el `Registrar`
    /// (`addon.<id>` como addon, `core.<id>` una vez promovido).
    fn register(&self, r: &mut Registrar) -> Result<(), String>;
    /// Limpieza propia (hilos, archivos temporales). Lo registrado se quita solo.
    fn unregister(&self, _namespace: &str) {}
    /// Migra los datos del proyecto al promoverse (de `addon.<id>` a `core.<id>`).
    fn migrate(&self, data: Value) -> Value {
        data
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Hash)]
pub enum Owner {
    Core(String),
    Addon(String),
}

impl Owner {
    pub fn label(&self) -> String {
        match self {
            Owner::Core(m) => format!("núcleo:{m}"),
            Owner::Addon(a) => format!("addon:{a}"),
        }
    }
    pub fn addon_id(&self) -> Option<&str> {
        match self {
            Owner::Addon(a) => Some(a),
            Owner::Core(_) => None,
        }
    }
}

pub type ExecFn = Arc<dyn Fn(&mut OpCx, &Value) -> Result<String, String> + Send + Sync>;
pub type PollFn = Arc<dyn Fn(&Project, &AppContext) -> Result<(), String> + Send + Sync>;
pub type PanelFn = Arc<dyn Fn(&mut egui::Ui, &mut EditorCx) + Send + Sync>;
pub type HookFn = Arc<dyn Fn(&Event) -> Option<String> + Send + Sync>;

/// Descripción de un operador (comando) antes de registrarlo.
pub struct OperatorSpec {
    pub local_id: String,
    pub label: String,
    pub category: String,
    pub description: String,
    pub undoable: bool,
    pub writes: bool,
    pub shortcut: Option<String>,
    pub poll: Option<PollFn>,
    pub exec: ExecFn,
}

pub fn op(local_id: &str, label: &str, exec: impl Fn(&mut OpCx, &Value) -> Result<String, String> + Send + Sync + 'static) -> OperatorSpec {
    OperatorSpec { local_id: local_id.into(), label: label.into(), category: "General".into(), description: String::new(), undoable: true, writes: true, shortcut: None, poll: None, exec: Arc::new(exec) }
}

impl OperatorSpec {
    pub fn category(mut self, c: &str) -> Self {
        self.category = c.into();
        self
    }
    pub fn desc(mut self, d: &str) -> Self {
        self.description = d.into();
        self
    }
    /// Operador que no cambia datos (transporte, vista): ni deshacer ni permiso de escritura.
    pub fn ui_only(mut self) -> Self {
        self.undoable = false;
        self.writes = false;
        self
    }
    pub fn shortcut(mut self, s: &str) -> Self {
        self.shortcut = Some(s.into());
        self
    }
    pub fn poll(mut self, f: impl Fn(&Project, &AppContext) -> Result<(), String> + Send + Sync + 'static) -> Self {
        self.poll = Some(Arc::new(f));
        self
    }
}

/// Lo que recibe `register()`: registra con espacio de nombres, dueño y permisos verificados.
pub struct Registrar<'a> {
    pub(crate) reg: &'a mut Registry,
    pub(crate) owner: Owner,
    pub(crate) ns: String,
    pub(crate) granted: Vec<Permission>,
    pub warnings: Vec<String>,
}

impl<'a> Registrar<'a> {
    pub fn new(reg: &'a mut Registry, owner: Owner, ns: String, granted: Vec<Permission>) -> Self {
        Self { reg, owner, ns, granted, warnings: vec![] }
    }
    pub fn namespace(&self) -> &str {
        &self.ns
    }
    pub fn full_id(&self, local: &str) -> String {
        format!("{}.{}", self.ns, local)
    }
    fn is_core(&self) -> bool {
        matches!(self.owner, Owner::Core(_))
    }
    fn need(&self, p: Permission) -> Result<(), String> {
        if self.is_core() || self.granted.contains(&p) {
            Ok(())
        } else {
            Err(format!("permiso no concedido: «{}»", p.label()))
        }
    }
    fn claim(&self, id: &str) -> Result<(), String> {
        if self.reg.id_taken(id) {
            Err(format!("el id «{id}» ya está registrado"))
        } else {
            Ok(())
        }
    }

    pub fn operator(&mut self, spec: OperatorSpec) -> Result<String, String> {
        if spec.writes {
            self.need(Permission::WriteProject)?;
        }
        let id = self.full_id(&spec.local_id);
        self.claim(&id)?;
        let mut shortcut = None;
        if let Some(s) = &spec.shortcut {
            match Shortcut::parse(s) {
                None => self.warnings.push(format!("atajo inválido «{s}» en {id}")),
                Some(sc) => {
                    if let Err(e) = self.need(Permission::Shortcuts) {
                        self.warnings.push(format!("{id}: atajo {s} ignorado ({e})"));
                    } else if let Some(b) = self.reg.binding_for(&sc) {
                        // Colisión: gana quien ya lo tenía (el núcleo se carga primero).
                        let detail = format!("{} ya está asignado a {} ({})", sc.label(), b.op, b.owner.label());
                        self.warnings.push(format!("conflicto de atajo: {detail}"));
                        self.reg.conflicts.push(Conflict { kind: "atajo", id: id.clone(), owner: self.owner.clone(), detail });
                    } else {
                        shortcut = Some(sc);
                        self.reg.keymap.push(KeyBinding { shortcut: sc, op: id.clone(), owner: self.owner.clone() });
                    }
                }
            }
        }
        self.reg.operators.insert(
            id.clone(),
            OpDef { id: id.clone(), label: spec.label, category: spec.category, description: spec.description, owner: self.owner.clone(), undoable: spec.undoable, writes: spec.writes, shortcut, poll: spec.poll, exec: spec.exec },
        );
        Ok(id)
    }

    pub fn editor(&mut self, local: &str, label: &str, editor: Arc<dyn Editor>) -> Result<String, String> {
        self.need(Permission::ReadProject)?;
        let id = self.full_id(local);
        self.claim(&id)?;
        self.reg.editors.push(EditorDef { id: id.clone(), label: label.into(), owner: self.owner.clone(), editor });
        Ok(id)
    }

    /// Panel dentro de un editor existente: espacios "efectos" e "inspector".
    pub fn panel(&mut self, local: &str, label: &str, space: &str, draw: impl Fn(&mut egui::Ui, &mut EditorCx) + Send + Sync + 'static) -> Result<String, String> {
        self.need(Permission::ReadProject)?;
        let id = self.full_id(local);
        self.claim(&id)?;
        self.reg.panels.push(PanelDef { id: id.clone(), label: label.into(), space: space.into(), owner: self.owner.clone(), draw: Arc::new(draw) });
        Ok(id)
    }

    pub fn on_event(&mut self, local: &str, f: impl Fn(&Event) -> Option<String> + Send + Sync + 'static) -> Result<String, String> {
        self.need(Permission::Events)?;
        let id = self.full_id(local);
        self.claim(&id)?;
        self.reg.hooks.push(HookDef { id: id.clone(), owner: self.owner.clone(), f: Arc::new(f) });
        Ok(id)
    }
}

/// Lo que recibe un operador al ejecutarse.
pub struct OpCx<'a> {
    pub project: &'a mut Project,
    pub ctx: &'a mut AppContext,
    pub(crate) reg: &'a Registry,
    pub(crate) depth: u32,
}

impl<'a> OpCx<'a> {
    /// Llama a otro operador dentro del mismo paso de deshacer (macros, composición).
    pub fn call(&mut self, id: &str, args: &Value) -> Result<String, String> {
        if self.depth > 8 {
            return Err("demasiadas llamadas anidadas".into());
        }
        let op = self.reg.op(id).ok_or_else(|| format!("operador desconocido: {id}"))?;
        if let Some(p) = &op.poll {
            p(self.project, self.ctx)?;
        }
        let exec = op.exec.clone();
        let mut sub = OpCx { project: &mut *self.project, ctx: &mut *self.ctx, reg: self.reg, depth: self.depth + 1 };
        exec(&mut sub, args)
    }
}

pub trait Editor: Send + Sync {
    fn ui(&self, ui: &mut egui::Ui, cx: &mut EditorCx);
}

#[derive(Clone, Debug)]
pub struct Invocation {
    pub op: String,
    pub args: Value,
    pub coalesce: Option<String>,
}

#[derive(Clone, Debug)]
pub enum AddonAction {
    Enable(String),
    Disable(String),
    Grant(String, Permission, bool),
    SetStage(String, Stage),
    Promote(String),
    Demote(String),
    Reload,
}

#[derive(Clone, Debug)]
pub enum Request {
    Invoke(Invocation),
    Toast(String),
    Undo,
    Redo,
    UndoSteps(usize),
    Addon(AddonAction),
    OpenWorkspaceMode(crate::core::context::EditMode),
    Import,
    Export,
    NewSession,
    OpenSession,
    SaveSession,
    SaveSessionAs,
    CollectFiles,
    RelinkFiles,
    SaveFile,
    /// Audio soltado sobre el Multipista: archivos, pista de destino (None = pista nueva) y tiempo.
    DropAudio { paths: Vec<std::path::PathBuf>, track: Option<u32>, time: f64 },
    /// Un medio de la sesión arrastrado desde «Archivos» al Multipista.
    DropMedia { file: u32, track: Option<u32>, time: f64 },
    SaveFileAs,
    ClearLog,
}

/// Lo que recibe un editor al dibujarse: lee datos, cambia contexto y pide operadores.
pub struct EditorCx<'a> {
    pub project: &'a Project,
    pub ctx: &'a mut AppContext,
    pub view: &'a mut AreaView,
    pub registry: &'a Registry,
    pub host: &'a AddonHost,
    pub log: &'a EventLog,
    pub history: &'a History,
    pub caches: &'a mut Caches,
    pub meters: &'a Meters,
    pub requests: &'a mut Vec<Request>,
    pub area_id: u32,
}

impl<'a> EditorCx<'a> {
    pub fn invoke(&mut self, op: &str, args: Value) {
        self.requests.push(Request::Invoke(Invocation { op: op.into(), args, coalesce: None }));
    }
    /// Para arrastres: todas las llamadas con la misma llave forman un solo paso de deshacer.
    pub fn invoke_coalesced(&mut self, op: &str, args: Value, key: String) {
        self.requests.push(Request::Invoke(Invocation { op: op.into(), args, coalesce: Some(key) }));
    }
    pub fn toast(&mut self, msg: impl Into<String>) {
        self.requests.push(Request::Toast(msg.into()));
    }
    /// Datos del proyecto de un espacio de nombres (addon o módulo).
    pub fn ext(&self, ns: &str) -> Option<&Value> {
        self.project.ext.get(ns)
    }
}

/// Medio de la sesión que se está arrastrando desde «Archivos» (payload de arrastrar y soltar interno).
#[derive(Clone, Debug)]
pub struct MediaDrag {
    pub file: u32,
    pub name: String,
}
