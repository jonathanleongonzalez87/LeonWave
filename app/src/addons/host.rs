//! Anfitrión de addons: catálogo (integrados + carpeta `addons/`), activar/desactivar en
//! caliente, permisos, aislamiento de fallos, etapas y promoción a núcleo con alias.

use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::api::{Addon, AddonManifest, Owner, Permission, Registrar, Stage, API_VERSION};
use crate::core::events::{EventLog, LogKind};
use crate::core::registry::Registry;

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Inactive,
    Active,
    Failed(String),
    Faulted(String),
}

#[derive(Clone, Debug)]
pub enum Source {
    Builtin,
    Disk(PathBuf),
}

pub struct Entry {
    pub addon: Arc<dyn Addon>,
    pub manifest: AddonManifest,
    pub source: Source,
    pub status: Status,
    pub granted: Vec<Permission>,
    pub stage: Stage,
    pub promoted: bool,
    pub warnings: Vec<String>,
}

impl Entry {
    pub fn owner(&self) -> Owner {
        if self.promoted {
            Owner::Core(self.manifest.id.clone())
        } else {
            Owner::Addon(self.manifest.id.clone())
        }
    }
    pub fn namespace(&self) -> String {
        if self.promoted {
            format!("core.{}", self.manifest.id)
        } else {
            format!("addon.{}", self.manifest.id)
        }
    }
    pub fn is_active(&self) -> bool {
        self.status == Status::Active
    }
    pub fn status_label(&self) -> String {
        match &self.status {
            Status::Inactive => "inactivo".into(),
            Status::Active => "activo".into(),
            Status::Failed(e) => format!("no se pudo activar: {e}"),
            Status::Faulted(e) => format!("desactivado por fallo: {e}"),
        }
    }
    pub fn missing_permissions(&self) -> Vec<Permission> {
        self.manifest.permissions.iter().filter(|p| !self.granted.contains(p)).copied().collect()
    }
}

#[derive(Serialize, Deserialize, Clone)]
struct Persisted {
    enabled: bool,
    granted: Vec<Permission>,
    stage: Stage,
    promoted: bool,
}

pub struct AddonHost {
    pub entries: Vec<Entry>,
    pub core: Vec<(String, Arc<dyn Addon>)>,
    pub disk_dirs: Vec<PathBuf>,
    persist: bool,
}

/// Datos que hay que mover en el proyecto al promover o revertir.
pub struct Migration {
    pub addon: Arc<dyn Addon>,
    pub from_ns: String,
    pub to_ns: String,
}

fn state_path() -> PathBuf {
    crate::workspaces::config_dir().join("addons.json")
}

impl AddonHost {
    pub fn new(reg: &mut Registry, log: &mut EventLog, persist: bool) -> Self {
        let mut host = AddonHost { entries: vec![], core: crate::core::modules::core_modules(), disk_dirs: find_disk_dirs(), persist };
        // 1) Núcleo primero: así gana cualquier colisión de ids o atajos.
        for (name, m) in host.core.clone() {
            let mut r = Registrar::new(reg, Owner::Core(name.clone()), format!("core.{name}"), vec![]);
            if let Err(e) = m.register(&mut r) {
                log.push(LogKind::Error, format!("módulo núcleo {name}: {e}"));
            }
        }
        // 2) Catálogo de addons.
        for a in super::builtin() {
            host.add_entry(a, Source::Builtin);
        }
        for (path, a) in super::disk::scan(&host.disk_dirs, log) {
            host.add_entry(a, Source::Disk(path));
        }
        // 3) Estado guardado (o los valores por defecto la primera vez).
        let saved: BTreeMap<String, Persisted> = if persist { std::fs::read_to_string(state_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default() } else { BTreeMap::new() };
        let mut to_enable = vec![];
        for e in host.entries.iter_mut() {
            if let Some(p) = saved.get(&e.manifest.id) {
                e.granted = p.granted.clone();
                e.stage = p.stage;
                e.promoted = p.promoted;
                if p.enabled {
                    to_enable.push(e.manifest.id.clone());
                }
            } else if super::DEFAULT_ENABLED.contains(&e.manifest.id.as_str()) {
                e.granted = e.manifest.permissions.clone();
                to_enable.push(e.manifest.id.clone());
            }
        }
        for id in to_enable {
            let _ = host.enable(&id, reg, log);
        }
        host
    }

    fn add_entry(&mut self, addon: Arc<dyn Addon>, source: Source) {
        let manifest = addon.manifest();
        if self.entries.iter().any(|e| e.manifest.id == manifest.id) {
            return;
        }
        let stage = manifest.stage;
        self.entries.push(Entry { addon, manifest, source, status: Status::Inactive, granted: vec![], stage, promoted: false, warnings: vec![] });
    }

    pub fn find(&self, id: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.manifest.id == id)
    }
    fn idx(&self, id: &str) -> Result<usize, String> {
        self.entries.iter().position(|e| e.manifest.id == id).ok_or_else(|| format!("addon desconocido: {id}"))
    }

    pub fn enable(&mut self, id: &str, reg: &mut Registry, log: &mut EventLog) -> Result<(), String> {
        let i = self.idx(id)?;
        let e = &mut self.entries[i];
        if e.is_active() {
            return Ok(());
        }
        if e.manifest.api_version != API_VERSION {
            let msg = format!("pide la API v{}, LeonWave ofrece v{}", e.manifest.api_version, API_VERSION);
            e.status = Status::Failed(msg.clone());
            return Err(msg);
        }
        let owner = e.owner();
        let ns = e.namespace();
        let addon = e.addon.clone();
        let mut r = Registrar::new(reg, owner.clone(), ns.clone(), e.granted.clone());
        let res = catch_unwind(AssertUnwindSafe(|| addon.register(&mut r)));
        let warnings = std::mem::take(&mut r.warnings);
        let e = &mut self.entries[i];
        e.warnings = warnings;
        let outcome: Result<(), String> = match res {
            Ok(r) => r,
            Err(_) => Err("pánico durante register()".into()),
        };
        match outcome {
            Ok(()) => {
                e.status = Status::Active;
                for w in &e.warnings {
                    log.push(LogKind::Warn, format!("{}: {w}", e.manifest.name));
                }
                log.push(LogKind::Addon, format!("Addon activado: {} {} ({})", e.manifest.name, e.manifest.version, ns));
                self.save();
                Ok(())
            }
            Err(msg) => {
                // Registro atómico: si algo falla, se quita lo poco que llegó a registrar.
                reg.remove_owner(&owner);
                e.status = Status::Failed(msg.clone());
                log.push(LogKind::Error, format!("No se pudo activar {}: {msg}", e.manifest.name));
                Err(msg)
            }
        }
    }

    pub fn disable(&mut self, id: &str, reg: &mut Registry, log: &mut EventLog) {
        let Ok(i) = self.idx(id) else { return };
        let e = &mut self.entries[i];
        let ns = e.namespace();
        let addon = e.addon.clone();
        let _ = catch_unwind(AssertUnwindSafe(|| addon.unregister(&ns)));
        reg.remove_owner(&e.owner());
        if e.is_active() {
            log.push(LogKind::Addon, format!("Addon desactivado: {}", e.manifest.name));
        }
        e.status = Status::Inactive;
        self.save();
    }

    /// Un addon falló (pánico en un editor u operador): se desactiva y queda marcado.
    pub fn fault(&mut self, id: &str, msg: String, reg: &mut Registry, log: &mut EventLog) {
        self.disable(id, reg, log);
        if let Ok(i) = self.idx(id) {
            self.entries[i].status = Status::Faulted(msg.clone());
            log.push(LogKind::Error, format!("Aislado y desactivado {}: {msg}", self.entries[i].manifest.name));
        }
    }

    pub fn grant(&mut self, id: &str, p: Permission, on: bool) {
        if let Ok(i) = self.idx(id) {
            let g = &mut self.entries[i].granted;
            g.retain(|x| *x != p);
            if on {
                g.push(p);
            }
            self.save();
        }
    }

    pub fn set_stage(&mut self, id: &str, stage: Stage, reg: &Registry) -> Result<(), String> {
        let i = self.idx(id)?;
        let e = &self.entries[i];
        if stage == Stage::Approved {
            // Revisión mínima antes de aprobar.
            if !e.is_active() {
                return Err("Actívalo y pruébalo antes de aprobarlo".into());
            }
            if reg.conflicts.iter().any(|c| c.owner == e.owner()) {
                return Err("Tiene conflictos de atajos o ids sin resolver".into());
            }
        }
        if stage == Stage::Core {
            return Err("Usa «Promover a núcleo»".into());
        }
        self.entries[i].stage = stage;
        self.save();
        Ok(())
    }

    /// Gradúa un addon aprobado: se vuelve a registrar como `core.<id>` con dueño núcleo y los
    /// ids viejos `addon.<id>.*` quedan como alias. Devuelve la migración de datos pendiente.
    pub fn promote(&mut self, id: &str, reg: &mut Registry, log: &mut EventLog) -> Result<Migration, String> {
        let i = self.idx(id)?;
        {
            let e = &self.entries[i];
            if e.promoted {
                return Err("Ya es parte del núcleo".into());
            }
            if e.stage != Stage::Approved {
                return Err(format!("Debe estar «Aprobado» (ahora: {})", e.stage.label()));
            }
            if !e.is_active() {
                return Err("Debe estar activo y sin fallos".into());
            }
        }
        let from_ns = self.entries[i].namespace();
        self.disable(id, reg, log);
        self.entries[i].promoted = true;
        self.entries[i].stage = Stage::Core;
        if let Err(e) = self.enable(id, reg, log) {
            self.entries[i].promoted = false;
            self.entries[i].stage = Stage::Approved;
            let _ = self.enable(id, reg, log);
            return Err(format!("La promoción falló y se revirtió: {e}"));
        }
        let to_ns = self.entries[i].namespace();
        let new_ids: Vec<String> = all_ids(reg, &self.entries[i].owner());
        for nid in new_ids {
            if let Some(rest) = nid.strip_prefix(&format!("{to_ns}.")) {
                reg.aliases.insert(format!("{from_ns}.{rest}"), nid.clone());
                reg.aliases.remove(&nid);
            }
        }
        log.push(LogKind::Addon, format!("Promovido a núcleo: {} ({from_ns} -> {to_ns}); los ids viejos siguen funcionando por alias", self.entries[i].manifest.name));
        self.save();
        Ok(Migration { addon: self.entries[i].addon.clone(), from_ns, to_ns })
    }

    /// Revierte una promoción (útil para probar el ciclo completo).
    pub fn demote(&mut self, id: &str, reg: &mut Registry, log: &mut EventLog) -> Result<Migration, String> {
        let i = self.idx(id)?;
        if !self.entries[i].promoted {
            return Err("No está promovido".into());
        }
        let from_ns = self.entries[i].namespace();
        self.disable(id, reg, log);
        self.entries[i].promoted = false;
        self.entries[i].stage = Stage::Approved;
        let to_ns = self.entries[i].namespace();
        reg.aliases.retain(|k, _| !k.starts_with(&format!("{to_ns}.")));
        self.enable(id, reg, log)?;
        for nid in all_ids(reg, &self.entries[i].owner()) {
            if let Some(rest) = nid.strip_prefix(&format!("{to_ns}.")) {
                reg.aliases.insert(format!("{from_ns}.{rest}"), nid.clone());
            }
        }
        log.push(LogKind::Addon, format!("Revertido a addon: {} ({from_ns} -> {to_ns})", self.entries[i].manifest.name));
        self.save();
        Ok(Migration { addon: self.entries[i].addon.clone(), from_ns, to_ns })
    }

    /// Vuelve a leer la carpeta `addons/`: nuevos se agregan; los ya cargados se recargan en caliente.
    pub fn reload_disk(&mut self, reg: &mut Registry, log: &mut EventLog) -> usize {
        self.disk_dirs = find_disk_dirs();
        let found = super::disk::scan(&self.disk_dirs, log);
        let n = found.len();
        for (path, a) in found {
            let m = a.manifest();
            if let Ok(i) = self.idx(&m.id) {
                if matches!(self.entries[i].source, Source::Builtin) {
                    log.push(LogKind::Warn, format!("{}: el id «{}» ya lo usa un addon integrado", path.display(), m.id));
                    continue;
                }
                let was_active = self.entries[i].is_active();
                self.disable(&m.id, reg, log);
                self.entries[i].addon = a;
                self.entries[i].manifest = m.clone();
                self.entries[i].source = Source::Disk(path);
                if was_active {
                    let _ = self.enable(&m.id, reg, log);
                }
            } else {
                self.add_entry(a, Source::Disk(path));
            }
        }
        log.push(LogKind::Addon, format!("Carpeta de addons releída: {n} manifiesto(s)"));
        n
    }

    pub fn save(&self) {
        if !self.persist {
            return;
        }
        let map: BTreeMap<String, Persisted> = self.entries.iter().map(|e| (e.manifest.id.clone(), Persisted { enabled: e.is_active(), granted: e.granted.clone(), stage: e.stage, promoted: e.promoted })).collect();
        let _ = std::fs::create_dir_all(crate::workspaces::config_dir());
        if let Ok(s) = serde_json::to_string_pretty(&map) {
            let _ = std::fs::write(state_path(), s);
        }
    }
}

fn all_ids(reg: &Registry, owner: &Owner) -> Vec<String> {
    let mut v: Vec<String> = reg.operators.values().filter(|o| &o.owner == owner).map(|o| o.id.clone()).collect();
    v.extend(reg.editors.iter().filter(|e| &e.owner == owner).map(|e| e.id.clone()));
    v.extend(reg.panels.iter().filter(|p| &p.owner == owner).map(|p| p.id.clone()));
    v.extend(reg.hooks.iter().filter(|h| &h.owner == owner).map(|h| h.id.clone()));
    v
}

/// Carpetas `addons/` junto al ejecutable (y hasta tres niveles arriba) y en la carpeta actual.
fn find_disk_dirs() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = vec![];
    let mut push = |p: PathBuf| {
        if p.is_dir() {
            let c = p.canonicalize().unwrap_or(p);
            if !out.contains(&c) {
                out.push(c);
            }
        }
    };
    if let Ok(exe) = std::env::current_exe() {
        let mut d = exe.parent().map(|p| p.to_path_buf());
        for _ in 0..4 {
            if let Some(dir) = d {
                push(dir.join("addons"));
                d = dir.parent().map(|p| p.to_path_buf());
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        push(cwd.join("addons"));
    }
    push(crate::workspaces::config_dir().join("addons"));
    out
}
