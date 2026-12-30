//! Ventana principal: barra de menús + salas de trabajo, barra de herramientas, árbol de
//! áreas, transporte. Aquí vive el despachador de operadores (validación, ejecución aislada,
//! deshacer, registro y eventos) que usan por igual la interfaz nativa y los addons.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, CornerRadius, FontId, KeyboardShortcut, Layout, Margin, Modifiers, RichText, Sense, Stroke};
use serde_json::{json, Value};

use crate::addons::host::AddonHost;
use crate::api::{AddonAction, Invocation, OpCx, Owner, Request};
use crate::core::audio::{AudioEngine, AudioPrefs, DeviceList, PlayBuf};
use crate::core::caches::Caches;
use crate::core::context::{AppContext, EditMode, Tool};
use crate::core::dsp::{self, fmt_time};
use crate::core::events::{Event, EventLog, LogKind};
use crate::core::history::History;
use crate::core::meters::Meters;
use crate::core::project::{Project, SESSION_RATE};
use crate::core::autosave;
use crate::core::registry::Registry;
use crate::editors::timeline::{self, TimeMap};
use crate::theme::{self, Icon};
use crate::workspaces::{self, layout, Workspace};

/// Duración del aviso flotante (prototipo HTML: 2400 ms).
pub const TOAST_SECS: f64 = 2.4;
/// Fotogramas antes de la captura con --screenshot.
pub const SCREENSHOT_FRAMES: u64 = 120;

pub struct LeonWaveApp {
    project: Project,
    ctx: AppContext,
    registry: Registry,
    host: AddonHost,
    history: History,
    log: EventLog,
    caches: Caches,
    meters: Meters,
    workspaces: Vec<Workspace>,
    active_ws: usize,
    swap_source: Option<u32>,
    hovered_area: Option<(u32, String)>,
    last_timeline_area: Option<u32>,
    requests: Vec<Request>,
    /// Texto del cuadro «Renombrar clip» (id del clip, texto).
    rename_buf: (u32, String),
    toast: Option<(String, f64)>,
    /// Cuándo apareció el aviso y cuándo cambió su texto por última vez (para animarlo).
    toast_t: (f64, f64),
    /// Varios archivos soltados: se pregunta si van en una pista o en pistas separadas.
    drop_ask: Option<(Vec<PathBuf>, Option<u32>, f64)>,
    audio: AudioEngine,
    recorder: Option<crate::core::record::Recorder>,
    /// El WAV en que se va escribiendo la toma en curso.
    take_files: Vec<crate::core::take_file::TakeFile>,
    /// Pista que pidió cada toma en curso (mismo orden que `take_files`).
    take_tracks: Vec<Option<u32>>,
    dyn_input: Option<crate::core::dyninput::DynInput>,
    /// Edición de Onda: archivo sobre el que se escribe la grabación y último volcado.
    rec_file: Option<u32>,
    /// Autoguardado (Issue #152); `None` en capturas de pantalla o si no se pudo crear.
    autosave: Option<autosave::Autosave>,
    /// Muestras de la toma de Multipista ya copiadas al autoguardado.
    /// Trabajo sin guardar de ejecuciones anteriores, a la espera de respuesta.
    orphans: Vec<autosave::Orphan>,
    /// Momento de la última copia y estado del proyecto que se copió.
    autosave_at: f64,
    autosave_sig: u64,
    /// Cuenta previa: 0 = no, 1 = sonando, 2 = terminada; y cuándo toca el próximo clic.
    count_state: u8,
    /// Punch: 0 = libre, 1 = reproduciendo hasta el punto de entrada, 2 = grabando dentro del rango.
    punch_state: u8,
    count_next: f64,
    rec_flush: f64,
    /// La entrada llegó al máximo durante la toma en curso.
    rec_clipped: bool,
    /// Preferencias de audio y ventana que las edita (lista de dispositivos, borrador, mensaje).
    audio_prefs: AudioPrefs,
    /// Último intento de reabrir una salida desconectada.
    audio_retry: f64,
    audio_win: Option<(DeviceList, AudioPrefs, String)>,
    mix_dirty: bool,
    last_mix_build: f64,
    /// Multipista: mezcla en segundo plano (ventana del cabezal primero, después la completa).
    mix_worker: crate::core::mix_worker::MixWorker,
    /// Número del último pedido al hilo de mezcla y del último resultado aplicado.
    mix_seq: u64,
    mix_applied: u64,
    /// Última mezcla completa que suena: la base donde se empalma la ventana.
    mix_full: Option<(crate::core::samples::Samples, crate::core::samples::Samples)>,
    /// Sesión larga: instantes que cubre el tramo que suena, y para qué cabezal se pidió otro.
    mix_block: Option<(f64, f64)>,
    mix_block_req: Option<f64>,
    was_playing: bool,
    last_play_file_version: u64,
    /// Cadena del bastidor con la que se armó el último buffer de Edición de Onda.
    last_play_fx: Vec<crate::core::project::FxSlot>,
    saved_playhead: [f64; 2],
    screenshot: Option<PathBuf>,
    frame: u64,
    shot_requested: bool,
    /// La ventana está en pantalla completa por el video (para enviar la orden solo al cambiar).
    fs_applied: bool,
    persist: bool,
    rename: Option<(usize, String)>,
    logo: egui::TextureHandle,
    splash: Option<Splash>,
    /// Archivo .lwx de la sesión actual (None = sesión sin guardar todavía).
    session_path: Option<PathBuf>,
    /// Aviso de audios que no se encontraron al abrir.
    show_missing: bool,
    /// Audios cuyo estado anterior ya se conservó antes de reemplazarlos.
    kept: std::collections::HashSet<PathBuf>,
    /// Cambios hechos / cambios al momento de guardar: distintos = hay cambios sin guardar.
    edits: u64,
    saved_edits: u64,
    pending: Option<Pending>,
    /// Archivo cuyo reemplazo espera confirmación (primer guardado sobre el original).
    overwrite_ask: Option<u32>,
    /// El usuario ya respondió al aviso de cierre: la próxima petición de cerrar es definitiva.
    force_close: bool,
    /// Archivos originales que el usuario ya aceptó reemplazar en esta ejecución.
    overwrite_ok: std::collections::HashSet<u32>,
    title: String,
}

/// Largo máximo de una toma en Edición de Onda.
const ONDA_MAX_SECS: f64 = 1800.0;

/// Acción que espera la respuesta del aviso "cambios sin guardar".
enum Pending {
    Close,
    New,
    Open(PathBuf),
}

/// Pantalla de inicio: imagen de marca, sin bordes, antes de pasar a la ventana normal.
struct Splash {
    tex: egui::TextureHandle,
    /// Con --screenshot --splash no termina nunca, para poder capturarla.
    hold: bool,
}


/// Pico de entrada desde el que se avisa de saturación (-0,01 dBFS).
const CLIP_LEVEL: f32 = 0.999;
/// Segundos que suena antes de la selección al grabar en bucle: así la primera vuelta entra entera.
const LOOP_PREROLL: f64 = 1.0;
/// Segundos que suena la sesión antes del punto de entrada del punch.
const PUNCH_PREROLL: f64 = 2.0;

/// Clave de `Project::ext` donde la sesión guarda su disposición de paneles.
const LAYOUT_KEY: &str = "ui.layout";

/// Ícono de cada operador en los menús (los que no tienen, dejan el hueco para alinear).
fn op_icon(id: &str) -> Option<Icon> {
    Some(match id {
        "core.wave.crop" => Icon::Crop,
        "core.wave.delete" | "core.mt.delete_clip" => Icon::Trash,
        "core.wave.add_marker" => Icon::Marker,
        "core.wave.new_audio" | "core.mt.add_track" | "core.mt.add_clip" => Icon::Plus,
        "core.wave.import" => Icon::Import,
        "core.mt.split" => Icon::Split,
        "core.wave.normalize" => Icon::Normalize,
        "core.wave.silence" => Icon::Silence,
        "core.wave.reverse" => Icon::Reverse,
        "core.transport.play" => Icon::Play,
        "core.transport.stop" => Icon::Stop,
        "core.transport.to_start" => Icon::ToStart,
        "core.transport.loop" => Icon::Loop,
        "core.transport.record" => Icon::Record,
        _ => return None,
    })
}

impl LeonWaveApp {
    pub fn new(cc: &eframe::CreationContext<'_>, screenshot: Option<PathBuf>, start_ws: Option<usize>, show_splash: bool, hold_splash: bool, empty: bool, video: Option<PathBuf>) -> Self {
        theme::apply(&cc.egui_ctx);
        let logo = theme::load_png(&cc.egui_ctx, "isotipo", theme::ISOTIPO_PNG);
        let splash = show_splash.then(|| Splash { tex: theme::load_png(&cc.egui_ctx, "splash", theme::SPLASH_PNG), hold: hold_splash });
        let persist = screenshot.is_none();
        let mut registry = Registry::default();
        let mut log = EventLog::default();
        log.push(LogKind::Info, "LeonWave iniciado · API de addons v1");
        let host = AddonHost::new(&mut registry, &mut log, persist);
        let (workspaces, active_ws) = match persist.then(workspaces::load).flatten() {
            Some(s) => {
                let mut list = s.list;
                // Salas predefinidas nuevas (p. ej. «Video») que la lista guardada todavía no tiene,
                // y fuera las predefinidas que ya no existen.
                workspaces::merge_presets(&mut list);
                let a = s.active.min(list.len() - 1);
                (list, a)
            }
            None => (workspaces::presets(), 0),
        };
        let active_ws = start_ws.filter(|i| *i < workspaces.len()).unwrap_or(active_ws);
        let audio_prefs = if persist { AudioPrefs::load() } else { AudioPrefs::default() };
        let (audio, audio_err) = if persist { AudioEngine::with_prefs(&audio_prefs) } else { (AudioEngine::disabled(), None) };
        if let Some(e) = audio_err {
            log.push(LogKind::Warn, format!("Dispositivo de audio elegido no disponible, se usa el del sistema: {e}"));
        }
        log.push(LogKind::Info, format!("Salida de audio: {} ({} Hz)", audio.device_name, audio.device_rate));
        let mut ctx = AppContext::default();
        if persist {
            ctx.kratos.init();
        }
        ctx.metronome = audio_prefs.metronome;
        ctx.monitor = audio_prefs.monitor;
        ctx.count_in = audio_prefs.count_in;
        ctx.mode = workspaces[active_ws].mode;
        if ctx.mode == EditMode::NonDestructive {
            ctx.playhead = 0.18 * Project::demo_session_len();
        }
        let mut app = Self {
            project: Project::demo(),
            ctx,
            registry,
            host,
            history: History::default(),
            log,
            caches: Caches::with_disk(),
            meters: Meters::default(),
            workspaces,
            active_ws,
            swap_source: None,
            hovered_area: None,
            last_timeline_area: None,
            requests: vec![],
            rename_buf: (0, String::new()),
            toast: None,
            toast_t: (0.0, 0.0),
            drop_ask: None,
            audio,
            recorder: None,
            take_files: vec![],
            take_tracks: vec![],
            dyn_input: None,
            rec_file: None,
            autosave: None,
            orphans: vec![],
            autosave_at: 0.0,
            autosave_sig: 0,
            count_state: 0,
            punch_state: 0,
            count_next: 0.0,
            rec_flush: 0.0,
            rec_clipped: false,
            audio_prefs,
            audio_retry: f64::NEG_INFINITY,
            audio_win: None,
            mix_dirty: true,
            last_mix_build: 0.0,
            mix_worker: crate::core::mix_worker::MixWorker::spawn(),
            mix_seq: 0,
            mix_applied: 0,
            mix_full: None,
            mix_block: None,
            mix_block_req: None,
            was_playing: false,
            last_play_file_version: 0,
            last_play_fx: vec![],
            saved_playhead: [5.76, 0.18 * Project::demo_session_len()],
            screenshot,
            frame: 0,
            shot_requested: false,
            fs_applied: false,
            persist,
            rename: None,
            logo,
            splash,
            session_path: None,
            show_missing: false,
            kept: Default::default(),
            edits: 0,
            saved_edits: 0,
            pending: None,
            overwrite_ask: None,
            force_close: false,
            overwrite_ok: Default::default(),
            title: String::new(),
        };
        app.ctx.selected_track = app.project.tracks.first().map(|t| t.id);
        if persist {
            app.init_autosave();
        }
        if empty {
            app.replace_session(Project::empty(), None);
        }
        if let Some(p) = video {
            app.run(Invocation { op: "core.video.open".into(), args: json!({"path": p.to_string_lossy()}), coalesce: None }, 0.0);
        }
        app
    }

    /// Opciones de arranque `--op` y `--vista-odeon` (para preparar pantallazos y demos).
    pub fn startup(&mut self, ops: Vec<(String, serde_json::Value)>, odeon_view: Option<u8>) {
        for (op, args) in ops {
            self.run(Invocation { op, args, coalesce: None }, 0.0);
        }
        // El aviso del último operador no es parte del arranque.
        self.toast = None;
        if let Some(tab) = odeon_view {
            fn walk(n: &mut crate::workspaces::Node, tab: u8) {
                match n {
                    crate::workspaces::Node::Leaf(a) if a.editor == crate::workspaces::ED_ODEON => a.view.tab = tab,
                    crate::workspaces::Node::Leaf(_) => {}
                    crate::workspaces::Node::Split { a, b, .. } => {
                        walk(a, tab);
                        walk(b, tab);
                    }
                }
            }
            for w in &mut self.workspaces {
                walk(&mut w.root, tab);
            }
        }
    }

    fn ws(&self) -> &Workspace {
        &self.workspaces[self.active_ws]
    }

    fn toast(&mut self, msg: impl Into<String>, now: f64) {
        let m = msg.into();
        if !m.is_empty() {
            let visible = matches!(&self.toast, Some((_, until)) if *until > now);
            if !visible {
                self.toast_t = (now, now);
            } else if self.toast.as_ref().map(|t| t.0 != m).unwrap_or(true) {
                self.toast_t.1 = now;
            }
            self.toast = Some((m, now + TOAST_SECS));
        }
    }

    // ------------------------------------------------------------------
    // Despachador de operadores
    // ------------------------------------------------------------------
    fn run(&mut self, inv: Invocation, now: f64) {
        let Some(op) = self.registry.op(&inv.op).cloned() else {
            self.log.push(LogKind::Error, format!("Operador desconocido: {}", inv.op));
            self.toast(format!("Operador desconocido: {}", inv.op), now);
            return;
        };
        if let Some(p) = &op.poll {
            if let Err(e) = p(&self.project, &self.ctx) {
                self.toast(e.clone(), now);
                self.log.push(LogKind::Warn, format!("{}: {e}", op.label));
                return;
            }
        }
        if op.writes {
            if let Owner::Addon(a) = &op.owner {
                let allowed = self.host.find(a).map(|e| e.granted.contains(&crate::api::Permission::WriteProject)).unwrap_or(false);
                if !allowed {
                    self.toast(format!("{}: el addon no tiene permiso para modificar el proyecto", op.label), now);
                    return;
                }
            }
        }
        let before = self.project.clone();
        let exec = op.exec.clone();
        let registry = &self.registry;
        let project = &mut self.project;
        let ctx = &mut self.ctx;
        let res = catch_unwind(AssertUnwindSafe(|| {
            let mut cx = OpCx { project, ctx, reg: registry, depth: 0 };
            exec(&mut cx, &inv.args)
        }));
        let quiet = inv.coalesce.is_some();
        match res {
            Ok(Ok(msg)) => {
                if op.undoable {
                    let coalesced = inv.coalesce.is_some() && self.history.undo.last().and_then(|e| e.coalesce.clone()) == inv.coalesce;
                    self.history.push(op.label.clone(), before, inv.coalesce.clone());
                    if self.ctx.mode == EditMode::NonDestructive {
                        self.edits += 1;
                    }
                    self.mix_dirty = true;
                    if !coalesced {
                        self.log.push(LogKind::Op, format!("{} -> {}", op.id, if msg.is_empty() { &op.label } else { &msg }));
                        self.emit(Event::OpDone { id: op.id.clone(), label: op.label.clone() });
                    }
                } else if !msg.is_empty() && !quiet && op.id != "core.transport.seek" {
                    self.log.push(LogKind::Info, msg.clone());
                }
                if !quiet && !msg.is_empty() && op.id != "core.wave.set_selection" {
                    self.toast(msg, now);
                }
            }
            Ok(Err(e)) => {
                self.project = before;
                self.log.push(LogKind::Warn, format!("{} falló: {e}", op.id));
                self.emit(Event::OpFailed { id: op.id.clone(), error: e.clone() });
                self.toast(e, now);
            }
            Err(_) => {
                // Pánico: se restaura el proyecto y, si es de un addon, se aísla.
                self.project = before;
                let msg = format!("pánico en el operador {}", op.id);
                self.log.push(LogKind::Error, msg.clone());
                if let Owner::Addon(a) = &op.owner {
                    let a = a.clone();
                    self.host.fault(&a, msg.clone(), &mut self.registry, &mut self.log);
                    self.emit(Event::AddonFault { id: a, error: msg.clone() });
                }
                self.toast(format!("{msg}: proyecto restaurado"), now);
            }
        }
    }

    fn emit(&mut self, e: Event) {
        let hooks = self.registry.hooks.clone();
        let mut faulted = vec![];
        for h in hooks {
            match catch_unwind(AssertUnwindSafe(|| (h.f)(&e))) {
                Ok(Some(msg)) => self.log.push(LogKind::Addon, msg),
                Ok(None) => {}
                Err(_) => faulted.push(h.owner.clone()),
            }
        }
        for o in faulted {
            if let Owner::Addon(a) = o {
                self.host.fault(&a, "pánico en un gancho de eventos".into(), &mut self.registry, &mut self.log);
            }
        }
    }

    fn undo(&mut self, now: f64) {
        // Barato: clonar el proyecto comparte el audio.
        let before = self.project.clone();
        match self.history.undo(&mut self.project) {
            Some(l) => {
                let kept = crate::core::take_file::removed_takes(&before, &self.project);
                for p in &kept {
                    self.log.push(LogKind::Info, format!("La grabación no se borró: {}", p.display()));
                }
                if self.ctx.mode == EditMode::NonDestructive {
                    self.edits += 1;
                }
                self.mix_dirty = true;
                self.log.push(LogKind::Op, format!("Deshacer: {l}"));
                match kept.first().and_then(|p| p.parent()) {
                    Some(dir) => self.toast(format!("Deshacer: {l} · el audio grabado sigue en «{}»", dir.display()), now),
                    None => self.toast(format!("Deshacer: {l}"), now),
                }
                self.emit(Event::Undo(l));
                self.fix_context();
            }
            None => self.toast("No hay más acciones para deshacer", now),
        }
    }

    fn redo(&mut self, now: f64) {
        match self.history.redo(&mut self.project) {
            Some(l) => {
                if self.ctx.mode == EditMode::NonDestructive {
                    self.edits += 1;
                }
                self.mix_dirty = true;
                self.log.push(LogKind::Op, format!("Rehacer: {l}"));
                self.toast(format!("Rehacer: {l}"), now);
                self.emit(Event::Redo(l));
                self.fix_context();
            }
            None => self.toast("No hay nada para rehacer", now),
        }
    }

    /// Tras deshacer, el contexto puede apuntar a algo que ya no existe.
    fn fix_context(&mut self) {
        if self.project.file(self.ctx.active_file).is_none() {
            self.ctx.active_file = self.project.files.first().map(|f| f.id).unwrap_or(0);
        }
        if let Some((t, c)) = self.ctx.selected_clip {
            if self.project.clip(t, c).is_none() {
                self.ctx.selected_clip = None;
            }
        }
        if !self.ctx.multi.is_empty() {
            let alive: std::collections::BTreeSet<u32> = self.project.tracks.iter().flat_map(|t| t.clips.iter().map(|c| c.id)).chain(self.project.video_clips.iter().map(|v| v.id)).collect();
            self.ctx.multi.retain(|id| alive.contains(id));
        }
        if let Some(f) = self.project.file(self.ctx.active_file) {
            let d = f.duration();
            if self.ctx.mode == EditMode::Destructive {
                self.ctx.playhead = self.ctx.playhead.min(d);
                self.ctx.selection = (self.ctx.selection.0.min(d), self.ctx.selection.1.min(d));
            }
        }
    }

    fn set_workspace(&mut self, i: usize, now: f64) {
        if i >= self.workspaces.len() || i == self.active_ws {
            return;
        }
        let old_mode = self.ctx.mode;
        self.active_ws = i;
        let new_mode = self.workspaces[i].mode;
        if new_mode != old_mode {
            self.ctx.playing = false;
            let oi = if old_mode == EditMode::Destructive { 0 } else { 1 };
            let ni = if new_mode == EditMode::Destructive { 0 } else { 1 };
            self.saved_playhead[oi] = self.ctx.playhead;
            self.ctx.playhead = self.saved_playhead[ni];
            self.ctx.mode = new_mode;
        }
        self.swap_source = None;
        let name = self.workspaces[i].name.clone();
        self.log.push(LogKind::Info, format!("Sala de trabajo: {name}"));
        self.emit(Event::Workspace(name.clone()));
        self.toast(format!("Sala: {name}"), now);
    }

    fn save_workspaces(&mut self, now: f64) {
        match workspaces::save(&self.workspaces, self.active_ws) {
            Ok(p) => self.toast(format!("Salas guardadas en {}", p.display()), now),
            Err(e) => self.toast(format!("No se pudieron guardar las salas: {e}"), now),
        }
    }

    fn handle_addon(&mut self, a: AddonAction, now: f64) {
        match a {
            AddonAction::Enable(id) => match self.host.enable(&id, &mut self.registry, &mut self.log) {
                Ok(()) => {
                    self.toast(format!("Addon activado: {id}"), now);
                    self.emit(Event::AddonEnabled(id));
                }
                Err(e) => self.toast(format!("No se pudo activar {id}: {e}"), now),
            },
            AddonAction::Disable(id) => {
                self.host.disable(&id, &mut self.registry, &mut self.log);
                self.toast(format!("Addon desactivado: {id} (sus áreas muestran un aviso)"), now);
                self.emit(Event::AddonDisabled(id));
            }
            AddonAction::Grant(id, p, on) => self.host.grant(&id, p, on),
            AddonAction::SetStage(id, s) => match self.host.set_stage(&id, s, &self.registry) {
                Ok(()) => {
                    self.log.push(LogKind::Addon, format!("{id}: etapa «{}»", s.label()));
                    self.toast(format!("{id}: {}", s.label()), now);
                }
                Err(e) => self.toast(e, now),
            },
            AddonAction::Promote(id) | AddonAction::Demote(id) => {
                let promote = !self.host.find(&id).map(|e| e.promoted).unwrap_or(false);
                let res = if promote { self.host.promote(&id, &mut self.registry, &mut self.log) } else { self.host.demote(&id, &mut self.registry, &mut self.log) };
                match res {
                    Ok(m) => {
                        // Migración de datos del proyecto, como un paso de deshacer más.
                        if let Some(data) = self.project.ext.get(&m.from_ns).cloned() {
                            let before = self.project.clone();
                            self.project.ext.remove(&m.from_ns);
                            let migrated = m.addon.migrate(data);
                            self.project.ext.insert(m.to_ns.clone(), migrated);
                            self.history.push(format!("Migrar datos {} -> {}", m.from_ns, m.to_ns), before, None);
                            self.log.push(LogKind::Addon, format!("Datos migrados: {} -> {}", m.from_ns, m.to_ns));
                        }
                        // Las áreas guardadas con el id viejo siguen funcionando por alias.
                        self.emit(Event::AddonPromoted { id: id.clone(), to: m.to_ns.clone() });
                        self.toast(if promote { format!("«{id}» ahora es parte del núcleo ({})", m.to_ns) } else { format!("«{id}» volvió a ser addon") }, now);
                    }
                    Err(e) => self.toast(e, now),
                }
            }
            AddonAction::Reload => {
                let n = self.host.reload_disk(&mut self.registry, &mut self.log);
                self.toast(format!("Addons de disco releídos: {n}"), now);
            }
        }
    }

    fn process_requests(&mut self, ctx: &egui::Context, now: f64) {
        let reqs = std::mem::take(&mut self.requests);
        for r in reqs {
            match r {
                Request::Invoke(inv) => self.run(inv, now),
                Request::Toast(m) => self.toast(m, now),
                Request::Undo => self.undo(now),
                Request::Redo => self.redo(now),
                Request::UndoSteps(n) => {
                    for _ in 0..n {
                        self.undo(now);
                    }
                }
                Request::Addon(a) => self.handle_addon(a, now),
                Request::OpenWorkspaceMode(m) => {
                    if self.ctx.mode != m {
                        if let Some(i) = self.workspaces.iter().position(|w| w.mode == m) {
                            self.set_workspace(i, now);
                        }
                    }
                }
                Request::Import => {
                    if let Some(paths) = rfd::FileDialog::new().add_filter("Audio (WAV, MP3, FLAC, OGG, M4A, AAC, AIFF)", crate::core::audio_io::OPEN_EXTS).pick_files() {
                        for path in paths.into_iter().take(32) {
                            self.run(Invocation { op: "core.wave.import".into(), args: json!({"path": path.to_string_lossy()}), coalesce: None }, now);
                        }
                    }
                }
                Request::Export => self.export(now),
                Request::NewSession => {
                    self.end_take(now);
                    if self.unsaved() {
                        self.pending = Some(Pending::New);
                    } else {
                        self.new_session(now);
                    }
                }
                Request::SaveSession => {
                    self.save_session(false, now);
                }
                Request::DropAudio { paths, track, time } => {
                    if paths.len() > 1 {
                        self.drop_ask = Some((paths, track, time));
                    } else {
                        self.run_drop(&paths, track, time, "separate", now);
                    }
                }
                Request::DropMedia { file, track, time } => {
                    let args = json!({"files": [file], "track": track, "time": time});
                    self.run(Invocation { op: "core.mt.drop_audio".into(), args, coalesce: None }, now);
                }
                Request::SaveFile => {
                    self.save_file(false, now);
                }
                Request::SaveFileAs => {
                    self.save_file(true, now);
                }
                Request::SaveSessionAs => {
                    self.save_session(true, now);
                }
                Request::CollectFiles => self.collect_files(now),
                Request::RelinkFiles => self.relink_files(now),
                Request::OpenSession => {
                    if let Some(path) = rfd::FileDialog::new().add_filter("Sesión de LeonWave", &["lwx"]).pick_file() {
                        self.end_take(now);
                        if self.unsaved() {
                            self.pending = Some(Pending::Open(path));
                        } else {
                            self.open_session(path, now);
                        }
                    }
                }
                Request::ClearLog => self.log.entries.clear(),
            }
        }
        if !self.requests.is_empty() {
            ctx.request_repaint();
        }
    }

    /// Audio soltado fuera de las pistas del Multipista (o en cualquier otra sala): se abre en «Medios».
    /// También muestra el aviso mientras se arrastra.
    fn handle_leftover_drops(&mut self, ctx: &egui::Context, now: f64) {
        if self.splash.is_some() {
            return;
        }
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let msg = if self.ctx.mode == EditMode::Destructive { "Suelta para abrir el audio" } else { "Suelta sobre una pista para colocarlo ahí, o debajo para crear una pista nueva" };
            let screen = ctx.screen_rect();
            egui::Area::new(egui::Id::new("drop-hint")).fixed_pos(pos2(screen.center().x, screen.min.y + 96.0)).pivot(Align2::CENTER_TOP).interactable(false).order(egui::Order::Tooltip).show(ctx, |ui| {
                egui::Frame::new().fill(theme::CREAM).corner_radius(CornerRadius::same(255)).inner_margin(Margin::symmetric(16, 8)).show(ui, |ui| {
                    ui.label(RichText::new(msg).size(12.0).color(theme::CARBON));
                });
            });
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
        }
        let files = ctx.input_mut(|i| std::mem::take(&mut i.raw.dropped_files));
        let mut skipped = 0;
        if files.len() > 32 {
            skipped += files.len() - 32;
        }
        for f in files.into_iter().take(32) {
            match f.path {
                Some(p) if crate::core::video::is_video(&p) && !crate::core::audio_io::is_openable(&p) => {
                    self.run(Invocation { op: "core.video.open".into(), args: json!({"path": p.to_string_lossy()}), coalesce: None }, now);
                }
                Some(p) if crate::core::audio_io::is_openable(&p) => {
                    self.run(Invocation { op: "core.wave.import".into(), args: json!({"path": p.to_string_lossy()}), coalesce: None }, now);
                }
                _ => skipped += 1,
            }
        }
        if skipped > 0 {
            self.toast(format!("{skipped} archivo(s) no son audio compatible (WAV, MP3, FLAC, OGG, M4A/AAC, AIFF)"), now);
        }
    }

    fn run_drop(&mut self, paths: &[PathBuf], track: Option<u32>, time: f64, layout: &str, now: f64) {
        let args = json!({"paths": paths.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>(), "track": track, "time": time, "layout": layout});
        self.run(Invocation { op: "core.mt.drop_audio".into(), args, coalesce: None }, now);
    }

    /// Pregunta cómo colocar varios archivos soltados a la vez.
    fn drop_dialog(&mut self, ctx: &egui::Context, now: f64) {
        let Some((paths, track, time)) = self.drop_ask.clone() else { return };
        let mut ans: Option<&str> = None;
        let mut cancel = false;
        egui::Window::new("Soltar varios archivos").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
            ui.label(format!("Soltaste {} archivos. ¿Cómo los coloco?", paths.len()));
            ui.add_space(8.0);
            if ui.button("En una sola pista, uno tras otro (horizontal)").clicked() {
                ans = Some("sequence");
            }
            if ui.button("Cada uno en su propia pista").clicked() {
                ans = Some("separate");
            }
            if ui.button("Cancelar").clicked() {
                cancel = true;
            }
        });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            cancel = true;
        }
        if let Some(l) = ans {
            self.drop_ask = None;
            self.run_drop(&paths, track, time, l, now);
        } else if cancel {
            self.drop_ask = None;
        }
    }

    fn is_dirty(&self) -> bool {
        self.edits != self.saved_edits
    }

    /// Guarda la sesión; con `as_new` (o si aún no tiene archivo) pregunta dónde. Devuelve true si quedó guardada.
    fn save_session(&mut self, as_new: bool, now: f64) -> bool {
        let path = match (&self.session_path, as_new) {
            (Some(p), false) => p.clone(),
            _ => {
                let name = if self.project.session_name.ends_with(".lwx") { self.project.session_name.clone() } else { format!("{}.lwx", self.project.session_name) };
                let Some(mut p) = rfd::FileDialog::new().add_filter("Sesión de LeonWave", &["lwx"]).set_file_name(&name).save_file() else { return false };
                if p.extension().map(|e| !e.eq_ignore_ascii_case("lwx")).unwrap_or(true) {
                    p.set_extension("lwx");
                }
                p
            }
        };
        let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("sesion.lwx").to_string();
        // La sesión lleva su disposición de paneles (salas y sala activa) para abrirse como se dejó.
        if let Ok(v) = serde_json::to_value(workspaces::SavedWorkspaces { active: self.active_ws, list: self.workspaces.clone() }) {
            self.project.ext.insert(LAYOUT_KEY.into(), v);
        }
        let old = std::mem::replace(&mut self.project.session_name, file_name.clone());
        match crate::core::session::save(&path, &self.project) {
            Ok(()) => {
                // El nombre sigue al archivo también en los pasos de deshacer, para que no vuelva atrás.
                for e in self.history.undo.iter_mut().chain(self.history.redo.iter_mut()) {
                    e.before.session_name = file_name.clone();
                }
                self.saved_edits = self.edits;
                self.log.push(LogKind::Info, format!("Sesión guardada: {}", path.display()));
                self.toast(format!("Sesión guardada: {file_name}"), now);
                self.session_path = Some(path);
                true
            }
            Err(e) => {
                self.project.session_name = old;
                self.log.push(LogKind::Error, format!("No se pudo guardar la sesión: {e}"));
                self.toast(format!("No se pudo guardar: {e}"), now);
                false
            }
        }
    }

    /// Reemplaza la sesión actual: contexto, historial y cachés vuelven a empezar.
    /// Cuadro «Renombrar clip» (F2): Enter acepta, Esc cancela.
    /// Ventana «Dispositivos de audio»: salida, entrada y buffer. Aplicar reabre la salida y guarda.
    fn audio_window(&mut self, ctx: &egui::Context) {
        let (block, rate) = (self.audio.block_frames(), self.audio.device_rate);
        let Some((list, draft, msg)) = self.audio_win.as_mut() else { return };
        let (mut apply, mut close, mut refresh) = (false, false, false);
        let mut open = true;
        let combo = |ui: &mut egui::Ui, id: &str, cur: &mut Option<String>, items: &[String], default: &Option<String>| {
            let label = match cur {
                Some(n) if items.contains(n) => n.clone(),
                Some(n) => format!("{n} (desconectado)"),
                None => format!("Predeterminado del sistema{}", default.as_ref().map(|d| format!(" · {d}")).unwrap_or_default()),
            };
            egui::ComboBox::from_id_salt(id).width(360.0).selected_text(label).show_ui(ui, |ui| {
                ui.selectable_value(cur, None, "Predeterminado del sistema");
                for n in items {
                    ui.selectable_value(cur, Some(n.clone()), n);
                }
            });
        };
        egui::Window::new("Dispositivos de audio").open(&mut open).collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
            ui.label("Salida (reproducción)");
            combo(ui, "aud-out", &mut draft.output, &list.outputs, &list.default_output);
            ui.add_space(6.0);
            ui.label("Entrada (grabación)");
            combo(ui, "aud-in", &mut draft.input, &list.inputs, &list.default_input);
            match crate::core::audio::input_info(draft.input.as_deref()) {
                Ok((n, ch, sr)) => ui.label(RichText::new(format!("{n}: {ch} canal(es), {sr} Hz")).size(10.5).color(theme::GRAY300)),
                Err(e) => ui.label(RichText::new(format!("Entrada no disponible: {e}")).size(10.5).color(theme::GRAY300)),
            };
            ui.add_space(6.0);
            ui.label("Tamaño de buffer de salida (menor = menos latencia, más riesgo de cortes)");
            let cur = draft.buffer.map(|b| format!("{b} muestras")).unwrap_or_else(|| "Automático".into());
            egui::ComboBox::from_id_salt("aud-buf").width(200.0).selected_text(cur).show_ui(ui, |ui| {
                ui.selectable_value(&mut draft.buffer, None, "Automático");
                for b in crate::core::audio::BUFFER_SIZES {
                    ui.selectable_value(&mut draft.buffer, Some(b), format!("{b} muestras"));
                }
            });
            if block > 0 {
                let ms = crate::core::audio::block_ms(block, rate);
                ui.label(RichText::new(format!("En uso: bloque de {block} muestras a {rate} Hz. Latencia de salida estimada: {ms:.1} ms; la entrada suma unos 10 ms más (sin contar la del dispositivo)")).size(10.5).color(theme::GRAY300));
            }
            ui.label(RichText::new("La frecuencia la fija Windows en las propiedades del dispositivo.").size(10.5).color(theme::GRAY300));
            ui.add_space(6.0);
            ui.label("Compensación de latencia de entrada (ms): adelanta las tomas grabadas");
            ui.add(egui::DragValue::new(&mut draft.input_latency_ms).range(0.0..=500.0).speed(0.5).suffix(" ms")).on_hover_text("Se resta al punto donde se inserta la toma. Mide el desfase grabando un clic y ajusta hasta que coincida; 0 = sin compensar");
            if !msg.is_empty() {
                ui.add_space(4.0);
                ui.label(RichText::new(msg.as_str()).size(10.5).color(theme::CREAM));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if theme::button(ui, "Aplicar", true).clicked() {
                    apply = true;
                }
                if theme::button(ui, "Actualizar lista", false).clicked() {
                    refresh = true;
                }
                if theme::button(ui, "Cerrar", false).clicked() {
                    close = true;
                }
            });
        });
        if refresh {
            *list = crate::core::audio::list_devices();
        }
        if apply {
            let d = draft.clone();
            self.ctx.playing = false;
            self.audio.stop();
            let (engine, err) = AudioEngine::with_prefs(&d);
            self.audio = engine;
            self.mix_dirty = true;
            let text = match &err {
                Some(e) => format!("No se pudo usar el dispositivo elegido ({e}); se usa el del sistema."),
                None => format!("Salida activa: {} ({} Hz)", self.audio.device_name, self.audio.device_rate),
            };
            if err.is_none() {
                self.ctx.input_channels = crate::core::audio::input_info(d.input.as_deref()).map(|i| i.1).unwrap_or(2);
                self.audio_prefs = d;
                if self.persist {
                    if let Err(e) = self.audio_prefs.save() {
                        self.log.push(LogKind::Warn, format!("No se pudieron guardar las preferencias de audio: {e}"));
                    }
                }
            }
            if let Some((_, _, m)) = self.audio_win.as_mut() {
                *m = text.clone();
            }
            self.log.push(LogKind::Info, text);
        }
        if close || !open {
            self.audio_win = None;
        }
    }

    /// Si el dispositivo de salida desaparece, se para y se abre otro (el elegido o el del sistema).
    fn audio_watch(&mut self, now: f64) {
        if !self.audio.failed() || now - self.audio_retry < 2.0 {
            return;
        }
        self.audio_retry = now;
        // Sin salida no hay acompañamiento ni avanza el cabezal (el punch no llegaría): se cierra la toma.
        self.end_take(now);
        self.ctx.playing = false;
        self.was_playing = false;
        self.audio.stop();
        let (engine, _) = self.audio.reopen(&self.audio_prefs);
        self.audio = engine;
        self.mix_dirty = true;
        let text = if self.audio.available() {
            format!("Se desconectó la salida de audio; ahora suena por {}", self.audio.device_name)
        } else {
            "Se desconectó la salida de audio y no hay otra: conéctala y aplica en «Dispositivos de audio»".to_string()
        };
        self.log.push(LogKind::Warn, text.clone());
        self.toast(text, now);
    }

    /// Kratos: trae los resultados de los hilos y maneja la preescucha por el motor de audio.
    fn kratos_tick(&mut self, ctx: &egui::Context, now: f64) {
        self.ctx.kratos.poll();
        if self.ctx.kratos.take_stop_req() && !self.ctx.playing {
            self.audio.stop();
        }
        if let Some((l, r, sr, looping)) = self.ctx.kratos.take_play_req() {
            // La preescucha corta la reproducción de la sesión (comparten salida).
            self.ctx.playing = false;
            self.was_playing = false;
            let len = l.len() as f64 / sr as f64;
            self.audio.start(PlayBuf::whole(crate::core::samples::Samples::from_vec(l), crate::core::samples::Samples::from_vec(r), sr, 1.0), 0.0, (0.0, len), looping);
        }
        // Hephaestus: RPM, canales y sus muestras viajan al motor de audio cada cuadro.
        self.ctx.kratos.engine_tick(ctx.input(|i| i.time));
        for i in 0..4 {
            if let Some(src) = self.ctx.kratos.take_eng_src(i) {
                self.audio.engine_source(i, src);
            }
        }
        // Proteus: entrada dinámica (solo analiza el dispositivo de entrada mientras está activada).
        let want = self.ctx.kratos.dyn_in().enabled;
        if want && self.dyn_input.is_none() {
            match crate::core::dyninput::DynInput::start(self.audio_prefs.input.as_deref()) {
                Ok(d) => {
                    self.dyn_input = Some(d);
                    self.ctx.kratos.dyn_status(true, None);
                }
                Err(e) => {
                    self.ctx.kratos.dyn_status(false, Some(e.clone()));
                    self.toast(format!("Entrada dinámica: {e}"), now);
                }
            }
        } else if !want && self.dyn_input.is_some() {
            self.dyn_input = None;
        }
        if let Some(d) = &self.dyn_input {
            if d.failed() {
                self.ctx.kratos.dyn_status(false, Some("El dispositivo de entrada falló".into()));
                self.dyn_input = None;
            } else {
                let f = d.read();
                self.ctx.kratos.dyn_feed(f.level, f.hz, f.onsets);
                ctx.request_repaint();
            }
        }
        // Proteus: el cursor persigue su punto; las 4 esquinas suenan según sus pesos.
        self.ctx.kratos.morph_tick(ctx.input(|i| i.stable_dt));
        for i in 0..4 {
            if let Some(src) = self.ctx.kratos.take_mor_src(i) {
                self.audio.engine_source(4 + i, src);
            }
        }
        let (mg, mp, ml, mlp) = self.ctx.kratos.morph_audio();
        self.audio.engine_params(1, mg, mp, ml, mlp);
        if mg {
            ctx.request_repaint();
        }
        let (eg, ep, el, elp) = self.ctx.kratos.engine_audio();
        self.audio.engine_params(0, eg, ep, el, elp);
        if eg || self.ctx.kratos.engine().auto {
            ctx.request_repaint();
        }
        // Ares: cabezal, bucle en vivo y cambios de capas sin cortar la reproducción.
        if self.ctx.kratos.ares_playing().is_some() {
            if !self.audio.is_playing() {
                self.ctx.kratos.set_ares_pos(None);
            } else {
                self.audio.set_looping(self.ctx.kratos.ares_loop());
                self.ctx.kratos.set_ares_pos(Some(self.audio.position()));
                if let Some((rate, l, r)) = self.ctx.kratos.take_ares_refresh() {
                    let len = l.len() as f64 / rate as f64;
                    let pos = self.audio.position().min(len);
                    self.audio.start(PlayBuf::whole(crate::core::samples::Samples::from_vec(l), crate::core::samples::Samples::from_vec(r), rate, 1.0), pos, (0.0, len), self.ctx.kratos.ares_loop());
                }
                ctx.request_repaint();
            }
        }
        // Pad de Olympus: los parámetros viajan al motor cada cuadro; la captura se pide y se recoge aquí.
        let pad = self.ctx.kratos.pad();
        if let Some(src) = self.ctx.kratos.take_voice_src() {
            self.audio.voice_source(src);
        }
        self.audio.voice_params(pad.gate, pad.pitch_st(), pad.level(), pad.tx, pad.ty);
        if let Some(on) = self.ctx.kratos.take_capture_req() {
            if on {
                self.audio.voice_capture(true);
            } else {
                let d = self.audio.voice_capture(false);
                let (mut l, mut r): (Vec<f32>, Vec<f32>) = d.into_iter().unzip();
                crate::core::kratos::trim_silence(&mut l, &mut r, self.audio.device_rate);
                if l.len() > self.audio.device_rate as usize / 20 {
                    let secs = l.len() as f64 / self.audio.device_rate as f64;
                    self.ctx.kratos.set_captured(Some((self.audio.device_rate, l, r)));
                    self.toast(format!("Captura lista ({secs:.1} s): pulsa «+ SESIÓN» para añadirla a la Multipista"), now);
                } else {
                    self.ctx.kratos.set_captured(None);
                    self.toast("La captura quedó vacía: enciende el motor o toca un pad mientras captura", now);
                }
            }
        }
        if pad.gate || self.ctx.kratos.capturing() {
            ctx.request_repaint();
        }
        if self.ctx.kratos.view(|v| v.preview().is_some()) {
            if !self.audio.is_playing() {
                self.ctx.kratos.set_preview_done();
            } else {
                ctx.request_repaint();
            }
        }
        if self.ctx.kratos.busy() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    /// Grabación: abre la captura al activar Grabar y, al detener, inserta la toma (un paso de deshacer).
    fn record_tick(&mut self, now: f64) {
        // Metrónomo y monitoreo siguen a los botones; se guardan en las preferencias al cambiar.
        self.audio.set_metronome(self.ctx.metronome, self.project.tempo as f64);
        self.audio.set_monitor(self.ctx.monitor);
        self.ctx.input_latency_ms = self.audio_prefs.input_latency_ms;
        if self.persist && self.ctx.input_channels == 0 {
            self.ctx.input_channels = crate::core::audio::input_info(self.audio_prefs.input.as_deref()).map(|i| i.1).unwrap_or(2);
        }
        let (m, mo, ci) = (self.ctx.metronome, self.ctx.monitor, self.ctx.count_in);
        if self.persist && (self.audio_prefs.metronome, self.audio_prefs.monitor, self.audio_prefs.count_in) != (m, mo, ci) {
            (self.audio_prefs.metronome, self.audio_prefs.monitor, self.audio_prefs.count_in) = (m, mo, ci);
            let _ = self.audio_prefs.save();
        }
        if !self.persist {
            return;
        }
        // Cuenta previa: clics al tempo de la sesión antes de empezar a grabar.
        if self.ctx.recording && self.recorder.is_none() && self.count_state != 2 {
            if self.count_state == 0 && self.ctx.count_in > 0 {
                self.count_state = 1;
                self.ctx.counting = self.ctx.count_in as u32 * 4;
                self.count_next = now;
            } else if self.count_state == 0 {
                self.count_state = 2;
            }
            if self.count_state == 1 {
                if now >= self.count_next {
                    if self.ctx.counting > 0 {
                        let idx = self.ctx.count_in as u32 * 4 - self.ctx.counting;
                        self.audio.click(idx % 4 == 0);
                        self.ctx.counting -= 1;
                    } else {
                        self.count_state = 2;
                    }
                    self.count_next += 60.0 / self.project.tempo.max(20.0) as f64;
                }
                if self.count_state == 1 {
                    return;
                }
            }
        }
        if !self.ctx.recording {
            self.count_state = 0;
            self.ctx.counting = 0;
        }
        if !self.ctx.recording {
            self.punch_state = 0;
            if self.recorder.is_none() {
                self.ctx.rec_loop = None;
            }
        }
        if self.ctx.recording && self.recorder.is_none() && self.ctx.punch && self.ctx.mode == EditMode::NonDestructive {
            let (s, _) = self.ctx.sel_sorted();
            if self.punch_state == 0 {
                // Se arranca unos segundos antes del punto de entrada para oír el contexto.
                self.ctx.playhead = (s - PUNCH_PREROLL).max(0.0);
                self.ctx.playing = true;
                self.punch_state = 1;
                return;
            }
            if !self.ctx.playing {
                self.ctx.recording = false;
                return;
            }
            if self.ctx.playhead < s {
                return;
            }
        }
        // Con el bucle activo y una selección, cada vuelta es una toma. Se arranca antes, como en el punch.
        if self.ctx.recording && self.recorder.is_none() && !self.ctx.punch && self.ctx.looping && self.ctx.sel_sorted().1 - self.ctx.sel_sorted().0 >= 0.5 && self.ctx.mode == EditMode::NonDestructive {
            if self.punch_state == 0 {
                self.ctx.rec_loop = Some(self.ctx.sel_sorted());
                self.ctx.playhead = (self.ctx.sel_sorted().0 - LOOP_PREROLL).max(0.0);
                if self.was_playing {
                    self.audio.seek(self.ctx.playhead);
                }
                self.ctx.playing = true;
                self.punch_state = 1;
                return;
            }
            if !self.ctx.playing {
                self.ctx.recording = false;
                return;
            }
        }
        if self.ctx.recording && self.recorder.is_none() {
            self.count_state = 0;
            if self.ctx.mode == EditMode::Destructive {
                self.ctx.rec_loop = None;
            }
            // Cada pista armada graba su entrada en su propio archivo (en Edición de Onda no hay pista: 1+2).
            let mut targets: Vec<(Option<u32>, u8)> = vec![];
            if self.ctx.mode == EditMode::NonDestructive {
                targets.extend(self.project.tracks.iter().filter(|t| t.arm).map(|t| (Some(t.id), t.input)));
                // La seleccionada va primero: es la que queda marcada al terminar.
                targets.sort_by_key(|t| t.0 != self.ctx.selected_track);
                targets.truncate(crate::core::record::MAX_SOURCES);
            }
            if targets.is_empty() {
                targets.push((None, 0));
            }
            let sources: Vec<u8> = targets.iter().map(|t| t.1).collect();
            let started = crate::core::record::Recorder::start(&self.audio_prefs, Some(self.audio.monitor_tap()), &sources).and_then(|r| {
                let heard = self.audio.is_playing().then(|| self.audio.position());
                // Sin un archivo donde escribir no se graba.
                let dir = crate::core::take_file::folder(self.session_path.as_deref())?;
                // Edición de Onda graba siempre en estéreo sobre su archivo.
                let onda = self.ctx.mode == EditMode::Destructive;
                let files = r.stereo.iter().map(|&s| crate::core::take_file::TakeFile::create(&dir, r.rate, s || onda)).collect::<Result<Vec<_>, _>>()?;
                Ok((r, files, heard))
            });
            match started {
                Ok((r, mut files, heard)) => {
                    let channels: usize = r.stereo.iter().map(|&s| if s { 2 } else { 1 }).sum();
                    files.iter_mut().for_each(|f| f.share_memory(channels));
                    for f in &files {
                        self.log.push(LogKind::Info, format!("La toma se guarda en {}", f.path.display()));
                    }
                    self.take_files = files;
                    self.take_tracks = targets.iter().map(|t| t.0).collect();
                    if self.ctx.mode == EditMode::NonDestructive {
                        // En la Multipista se oye el resto de la sesión mientras se graba.
                        self.ctx.playing = true;
                    }
                    self.ctx.rec_start = heard.unwrap_or(self.ctx.playhead);
                    if self.punch_state == 1 && self.ctx.rec_loop.is_none() {
                        self.punch_state = 2;
                        self.ctx.punch_end = Some(self.ctx.sel_sorted().1);
                    }
                    if self.ctx.mode == EditMode::Destructive {
                        // Como en los editores de audio profesionales: se escribe sobre un archivo vacío. Si el activo no está vacío, se crea uno nuevo.
                        let empty = self.project.file(self.ctx.active_file).map(|f| f.len() == 0).unwrap_or(false);
                        if !empty {
                            self.run(Invocation { op: "core.wave.new_audio".into(), args: json!({"rate": r.rate}), coalesce: None }, now);
                        }
                        let id = self.ctx.active_file;
                        if let Some(f) = self.project.file_mut(id) {
                            f.sample_rate = r.rate;
                            f.stereo = true;
                            f.r = crate::core::samples::Samples::from_vec(vec![]);
                            // Reserva para ~5 min: evita copias grandes de memoria en pleno registro.
                            let (fl, fr) = f.channels_mut();
                            fl.reserve(r.rate as usize * 300);
                            fr.reserve(r.rate as usize * 300);
                        }
                        self.rec_file = Some(id);
                        self.rec_flush = now;
                        self.ctx.playing = false;
                    }
                    self.log.push(LogKind::Info, format!("Grabando desde «{}» ({} Hz, {} canal(es))", r.device, r.rate, r.channels));
                    let wavs: Vec<PathBuf> = self.take_files.iter().map(|f| f.path.clone()).collect();
                    if let Some(Err(e)) = self.autosave.as_mut().map(|a| a.take_start(&wavs)) {
                        self.log.push(LogKind::Warn, format!("La grabación no tiene copia de seguridad: {e}"));
                    }
                    self.ctx.rec_waves = self.take_tracks.iter().zip(r.waves()).filter_map(|(t, w)| t.map(|t| (t, w))).collect();
                    self.ctx.rec_rate = r.rate;
                    self.rec_clipped = false;
                    self.recorder = Some(r);
                }
                Err(e) => {
                    self.ctx.recording = false;
                    self.ctx.playing = false;
                    self.log.push(LogKind::Warn, format!("No se pudo grabar: {e}"));
                    self.toast(format!("No se pudo grabar: {e}"), now);
                }
            }
        }
        let mut low_mem = false;
        let mut disk_error = None;
        if let Some(r) = self.recorder.take() {
            let (pl, pr) = r.take_peaks();
            self.ctx.rec_info = Some((r.seconds(), pl, pr));
            self.rec_clipped |= pl.max(pr) >= CLIP_LEVEL;
            // Lo capturado se escribe cada pocos cuadros en el WAV y en la copia de seguridad.
            if now - self.rec_flush > 0.015 {
                self.rec_flush = now;
                let chunks = r.drain();
                if let Err(e) = self.write_takes(&chunks) {
                    disk_error = Some(e);
                    self.ctx.recording = false;
                }
                // Edición de Onda: además el archivo abierto crece y se ve la onda.
                if let (Some(id), Some((l, rr))) = (self.rec_file, chunks.first()) {
                    // Con una entrada mono el derecho llega vacío.
                    let rr = if rr.is_empty() { l } else { rr };
                    let room = crate::core::audio_io::MEMORY_FRAMES_BUDGET.saturating_sub(self.project.memory_frames());
                    if l.len() > room {
                        low_mem = true;
                        self.ctx.recording = false;
                    }
                    if let Some(f) = self.project.file_mut(id) {
                        if l.len() <= room {
                            f.append(l, rr);
                        }
                        self.ctx.playhead = f.duration();
                    }
                }
            }
            // La vista en vivo de Edición de Onda tiene la toma entera en memoria.
            if self.rec_file.is_some() && r.seconds() >= ONDA_MAX_SECS && self.ctx.recording {
                self.ctx.recording = false;
                self.log.push(LogKind::Warn, "En Edición de Onda cada toma llega hasta 30 minutos; para más, graba en la Multipista");
            }
            if self.punch_state == 2 && self.ctx.punch_end.map(|e| self.ctx.playhead >= e).unwrap_or(false) {
                self.ctx.recording = false;
            }
            if r.is_full() || r.failed() {
                if r.failed() {
                    self.toast("La entrada de audio se interrumpió; se guarda lo grabado", now);
                }
                self.ctx.recording = false;
            }
            self.recorder = Some(r);
        } else {
            self.ctx.rec_info = None;
        }
        if let Some(e) = disk_error {
            self.toast(e, now);
        }
        if low_mem {
            self.toast("No hay memoria suficiente en la sesión: se detiene la grabación", now);
        }
        if !self.ctx.recording {
            if let Some(r) = self.recorder.take() {
                self.finish_take(r, now);
            }
        }
    }

    /// Detiene y guarda la toma en curso antes de cambiar o cerrar la sesión: si no, acabaría en otra.
    fn end_take(&mut self, now: f64) {
        if let Some(r) = self.recorder.take() {
            self.ctx.recording = false;
            self.finish_take(r, now);
        }
    }

    /// Escribe lo capturado en los WAV.
    fn write_takes(&mut self, chunks: &crate::core::record::Chunks) -> Result<(), String> {
        let mut res = Ok(());
        for (i, (l, r)) in chunks.iter().enumerate() {
            let right = if r.is_empty() { l } else { r };
            // Un fallo en un archivo no impide escribir los demás.
            if let Some(Err(e)) = self.take_files.get_mut(i).map(|t| t.push(l, right)) {
                self.log.push(LogKind::Warn, e.clone());
                res = Err(e);
            }
        }
        res
    }

    /// Cierra la toma: completa los WAV y los pone en la sesión.
    fn finish_take(&mut self, r: crate::core::record::Recorder, now: f64) {
        let (rate, truncated, stereo) = (r.rate, r.is_full(), r.stereo.clone());
        let chunks = r.finish();
        let _ = self.write_takes(&chunks);
        if let Some(a) = self.autosave.as_mut() {
            a.take_end();
        }
        self.autosave_at = f64::NEG_INFINITY;
        self.ctx.rec_info = None;
        self.ctx.rec_waves.clear();
        let rec_loop = self.ctx.rec_loop.take();
        if std::mem::take(&mut self.rec_clipped) {
            let msg = "La entrada saturó durante la toma: baja la ganancia de la interfaz".to_string();
            self.log.push(LogKind::Warn, msg.clone());
            self.toast(msg, now);
        }
        let wave_file = self.rec_file.take();
        let mut takes = vec![];
        let tracks = std::mem::take(&mut self.take_tracks);
        for (i, (file, track)) in std::mem::take(&mut self.take_files).into_iter().zip(tracks).enumerate() {
            match file.finish() {
                Ok(x) => {
                    if let Some(w) = x.warning {
                        self.log.push(LogKind::Warn, w.clone());
                        self.toast(w, now);
                    }
                    let name = x.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Toma.wav".into());
                    let stereo = stereo.get(i).copied().unwrap_or(true) || wave_file.is_some();
                    takes.push(crate::core::record::Take { rate, l: x.l, r: x.r, truncated, name: Some(name), track, stereo });
                }
                Err(e) => {
                    self.log.push(LogKind::Warn, e.clone());
                    self.toast(e, now);
                }
            }
        }
        if takes.is_empty() {
            return;
        }
        if let Some(id) = wave_file {
            // Edición de Onda: el archivo abierto pasa a ser el WAV grabado.
            let take = takes.remove(0);
            if let Some(f) = self.project.file_mut(id) {
                f.set_take(take.l, take.r);
                f.name = take.name.unwrap_or_else(|| "Toma.wav".into());
                self.edits += 1;
                self.ctx.playhead = f.duration();
                self.ctx.selection = (0.0, 0.0);
                let msg = format!("Grabación lista: «{}» ({:.1} s){}", f.name, f.duration(), if truncated { " · cortada en el tamaño máximo de un WAV" } else { "" });
                self.log.push(LogKind::Info, msg.clone());
                self.toast(msg, now);
            }
        } else {
            self.ctx.takes = takes;
            self.ctx.rec_loop = rec_loop;
            self.ctx.playing = false;
            self.run(Invocation { op: "core.mt.add_take".into(), args: json!({}), coalesce: None }, now);
            self.ctx.takes.clear();
            self.ctx.rec_loop = None;
        }
    }

    fn rename_window(&mut self, ctx: &egui::Context) {
        let Some(id) = self.ctx.renaming else { return };
        if self.rename_buf.0 != id {
            let cur = self.project.tracks.iter().flat_map(|t| t.clips.iter()).find(|c| c.id == id).map(|c| c.title.clone()).or_else(|| self.project.video_clips.iter().find(|v| v.id == id).map(|v| v.title.clone()));
            let Some(cur) = cur else {
                self.ctx.renaming = None;
                return;
            };
            self.rename_buf = (id, cur);
        }
        let (mut accept, mut cancel) = (false, false);
        egui::Window::new("Renombrar clip").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut self.rename_buf.1).desired_width(260.0).char_limit(120));
            if !r.has_focus() && !r.lost_focus() {
                r.request_focus();
            }
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                accept = true;
            }
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                cancel = true;
            }
            ui.horizontal(|ui| {
                if theme::button(ui, "Aceptar", true).clicked() {
                    accept = true;
                }
                if theme::button(ui, "Cancelar", false).clicked() {
                    cancel = true;
                }
            });
        });
        if accept {
            let title = self.rename_buf.1.clone();
            self.requests.push(Request::Invoke(Invocation { op: "core.edit.rename".into(), args: json!({"id": id, "title": title}), coalesce: None }));
        }
        if accept || cancel {
            self.ctx.renaming = None;
        }
    }

    /// Importación de video en segundo plano: aplica lo que terminó (un paso deshacible por video),
    /// lanza el siguiente de la cola y dibuja el progreso con su botón de cancelar.
    fn video_import_tick(&mut self, ctx: &egui::Context, now: f64) {
        loop {
            self.ctx.video_import.poll();
            if !self.ctx.video_import.has_ready() {
                break;
            }
            self.run(Invocation { op: "core.video.apply".into(), args: json!({}), coalesce: None }, now);
        }
        self.ctx.video_import.start_next(crate::core::audio_io::PROJECT_FRAMES_BUDGET.saturating_sub(self.project.loaded_frames()));
        for e in self.ctx.video_import.take_errors() {
            self.log.push(LogKind::Warn, e.clone());
            self.toast(e, now);
        }
        let Some(st) = self.ctx.video_import.status() else { return };
        let mut cancel = false;
        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("video-import")).fixed_pos(pos2(screen.max.x - 16.0, screen.max.y - 84.0)).pivot(Align2::RIGHT_BOTTOM).order(egui::Order::Foreground).show(ctx, |ui| {
            egui::Frame::new().fill(theme::SURFACE).stroke(Stroke::new(1.0, theme::cream_a(0.2))).inner_margin(Margin::symmetric(12, 8)).corner_radius(6.0).show(ui, |ui| {
                ui.set_width(260.0);
                let more = if st.queued > 0 { format!(" (+{} en cola)", st.queued) } else { String::new() };
                ui.label(RichText::new(format!("Importando video: {}{more}", st.label)).size(11.0).color(theme::CREAM));
                let bar = match st.fraction {
                    Some(fr) => egui::ProgressBar::new(fr).text(format!("Extrayendo audio {:.0} %", fr * 100.0)),
                    None => egui::ProgressBar::new(0.0).text("Analizando el archivo…"),
                };
                ui.add(bar);
                if theme::button(ui, "Cancelar", false).clicked() {
                    cancel = true;
                }
            });
        });
        if cancel {
            self.ctx.video_import.cancel_all();
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
    }

    fn init_autosave(&mut self) {
        let dir = autosave::default_dir();
        for line in autosave::purge(&dir, std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0), false) {
            self.log.push(LogKind::Info, line);
        }
        self.orphans = autosave::orphans(&dir);
        match autosave::Autosave::start(dir) {
            Ok(a) => self.autosave = Some(a),
            Err(e) => self.log.push(LogKind::Warn, e),
        }
    }

    fn retire_autosave(&mut self) {
        self.autosave_sig = 0;
        if let Some(Err(e)) = self.autosave.as_mut().map(|a| a.retire()) {
            self.log.push(LogKind::Warn, e);
        }
    }

    /// Cambia con cualquier edición de la sesión o de un archivo de audio.
    fn work_signature(&self) -> u64 {
        self.project.files.iter().fold(self.edits.wrapping_add(1), |h, f| h.wrapping_mul(1_000_003).wrapping_add(f.version))
    }

    /// Copia junto a la sesión el audio que está en otras carpetas y la vuelve a guardar.
    fn collect_files(&mut self, now: f64) {
        if self.session_path.is_none() && !self.save_session(false, now) {
            return;
        }
        let Some(path) = self.session_path.clone() else { return };
        let result = crate::core::session::collect(&mut self.project, &path);
        // Aun si falló a mitad, lo ya copiado queda apuntado y se guarda.
        self.edits += 1;
        let saved = self.save_session(false, now);
        match result {
            Ok(n) if saved => self.toast(format!("Archivos recogidos: {n}"), now),
            Ok(_) => {}
            Err(e) => {
                self.log.push(LogKind::Error, e.clone());
                self.toast(e, now);
            }
        }
    }

    fn relink_files(&mut self, now: f64) {
        let Some(folder) = rfd::FileDialog::new().set_title("Carpeta donde están los audios").pick_folder() else { return };
        let found = crate::core::session::relink(&mut self.project, &folder);
        let left = crate::core::session::missing(&self.project).len();
        if found > 0 {
            // Deshacer no debe devolver el silencio de relleno.
            self.history = History::default();
            self.caches = Caches::with_disk();
            self.mix_dirty = true;
            self.edits += 1;
        }
        self.show_missing = left > 0;
        let msg = format!("Archivos encontrados: {found}. Faltan: {left}");
        self.log.push(LogKind::Info, msg.clone());
        self.toast(msg, now);
    }

    fn missing_dialog(&mut self, ctx: &egui::Context) {
        if !self.show_missing || self.pending.is_some() {
            return;
        }
        let missing = crate::core::session::missing(&self.project);
        let (mut search, mut close) = (false, missing.is_empty());
        egui::Window::new("Archivos que faltan").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
            ui.label("No se encontraron estos audios (o cambiaron). Suenan en silencio:");
            for p in missing.iter().take(8) {
                ui.label(RichText::new(format!("• {}", p.display())).color(theme::CREAM));
            }
            if missing.len() > 8 {
                ui.label(format!("... y {} más", missing.len() - 8));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                search = ui.button("Buscar en una carpeta...").clicked();
                close |= ui.button("Dejar en silencio").clicked();
            });
        });
        if search {
            self.requests.push(Request::RelinkFiles);
        }
        if close || search {
            self.show_missing = false;
        }
    }

    /// Copia periódica en otro hilo. No mientras se graba: la toma se escribe aparte.
    fn autosave_tick(&mut self, ctx: &egui::Context, now: f64) {
        if self.autosave.is_none() {
            return;
        }
        if let Some(Err(e)) = self.autosave.as_mut().and_then(|a| a.poll()) {
            self.autosave_sig = 0;
            self.log.push(LogKind::Warn, format!("No se pudo autoguardar: {e}"));
            self.toast(format!("No se pudo autoguardar: {e}"), now);
        }
        if self.recorder.is_some() {
            return;
        }
        if !self.unsaved() {
            // Todo quedó guardado: la copia automática sobra y no debe ofrecerse como recuperación.
            if self.autosave.as_ref().is_some_and(|a| a.has_copy()) {
                self.retire_autosave();
            }
            return;
        }
        let wait = autosave::INTERVAL_SECS - (now - self.autosave_at);
        if wait > 0.0 {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
            return;
        }
        let sig = self.work_signature();
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(autosave::INTERVAL_SECS));
        if sig == self.autosave_sig {
            return;
        }
        // La copia incrusta el audio: con archivos muy largos llenaría el disco cada minuto.
        // Lo referenciado no se copia: solo cuenta lo que iría dentro.
        let inside = || self.project.files.iter().filter(|f| f.source().is_none());
        if inside().any(|f| f.is_long()) || inside().map(|f| f.len()).sum::<usize>() > crate::core::audio_io::MEMORY_FRAMES_BUDGET {
            let msg = "Sin autoguardado: la sesión tiene demasiado audio. Guarda a mano con Ctrl+S";
            self.log.push(LogKind::Warn, msg.to_string());
            self.toast(msg, now);
            self.autosave_sig = sig;
            return;
        }
        let mut copy = self.project.clone();
        if let Ok(v) = serde_json::to_value(workspaces::SavedWorkspaces { active: self.active_ws, list: self.workspaces.clone() }) {
            copy.ext.insert(LAYOUT_KEY.into(), v);
        }
        if self.autosave.as_mut().is_some_and(|a| a.request(copy)) {
            self.autosave_at = now;
            self.autosave_sig = sig;
        }
    }

    fn recovery_dialog(&mut self, ctx: &egui::Context, now: f64) {
        if self.splash.is_some() || self.pending.is_some() {
            return;
        }
        let Some(o) = self.orphans.first().cloned() else { return };
        let mins = o.modified.elapsed().map(|d| d.as_secs() / 60).unwrap_or(0);
        let (mut recover, mut discard, mut later) = (false, false, false);
        egui::Window::new("Recuperar trabajo sin guardar").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
            ui.label("LeonWave se cerró sin guardar.");
            ui.label(format!("Última copia automática: hace {mins} min."));
            if !o.takes.is_empty() {
                ui.label(format!("Incluye {} grabación(es) en curso.", o.takes.len()));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                recover = ui.button("Recuperar").clicked();
                discard = ui.button("Descartar").clicked();
                later = ui.button("Más tarde").clicked();
            });
        });
        let dir = autosave::default_dir();
        if later {
            self.orphans.remove(0);
        } else if discard {
            self.orphans.remove(0);
            if let Err(e) = autosave::discard(&dir, &o) {
                self.toast(e, now);
            }
        } else if recover {
            self.orphans.remove(0);
            // Lo que ya haya sin guardar en esta ejecución (sesión, archivos o grabación) no se pisa.
            if self.unsaved() || self.ctx.recording || self.recorder.is_some() {
                self.orphans.insert(0, o);
                self.toast("Guarda primero los cambios de la sesión actual", now);
                return;
            }
            match autosave::load_orphan(&o) {
                Ok(mut project) => {
                    let name = project.session_name.trim_end_matches(".lwx").to_string();
                    project.session_name = format!("{name} (recuperada).lwx");
                    let layout = project.ext.get(LAYOUT_KEY).cloned();
                    // Sin ruta: al guardar se pregunta dónde, nunca se pisa el original.
                    self.replace_session(project, None);
                    if let Some(v) = layout {
                        self.restore_layout(v);
                    }
                    self.edits = 1;
                    // La copia vieja se retira recién cuando hay una nueva.
                    let copy = self.project.clone();
                    let saved = self.autosave.as_mut().is_some_and(|a| {
                        a.request(copy);
                        while a.busy() {
                            if let Some(r) = a.poll() {
                                return r.is_ok();
                            }
                            std::thread::sleep(std::time::Duration::from_millis(10));
                        }
                        false
                    });
                    if saved {
                        if let Err(e) = autosave::discard(&dir, &o) {
                            self.log.push(LogKind::Warn, e);
                        }
                    }
                    self.log.push(LogKind::Info, "Trabajo recuperado del autoguardado");
                    self.toast("Trabajo recuperado. Guarda la sesión para conservarlo", now);
                }
                Err(e) => {
                    // Se deja donde está: se volverá a ofrecer.
                    self.log.push(LogKind::Error, format!("No se pudo recuperar: {e}"));
                    self.toast(format!("No se pudo recuperar: {e}"), now);
                }
            }
        }
    }

    fn replace_session(&mut self, project: Project, path: Option<PathBuf>) {
        // Se llega acá con los cambios ya guardados o descartados por el usuario.
        self.retire_autosave();
        // Un video a medio importar pertenece a la sesión anterior.
        self.ctx.video_import.cancel_all();
        self.ctx.playing = false;
        self.ctx.recording = false;
        self.ctx.active_file = project.files.first().map(|f| f.id).unwrap_or(0);
        self.ctx.selection = (0.0, 0.0);
        self.ctx.playhead = 0.0;
        self.ctx.selected_track = project.tracks.first().map(|t| t.id);
        self.ctx.selected_clip = None;
        self.project = project;
        self.history = History::default();
        self.caches = Caches::with_disk();
        self.mix_dirty = true;
        self.edits = 0;
        self.saved_edits = 0;
        self.session_path = path;
        self.ctx.paths.clear();
        self.ctx.saved.clear();
        self.ctx.src.clear();
        self.overwrite_ok.clear();
        self.overwrite_ask = None;
        self.show_missing = !crate::core::session::missing(&self.project).is_empty();
    }

    /// Aplica la disposición guardada en la sesión; si está dañada o vacía, se deja la actual.
    fn restore_layout(&mut self, v: serde_json::Value) {
        let Ok(s) = serde_json::from_value::<workspaces::SavedWorkspaces>(v) else { return };
        if s.list.is_empty() || s.list.len() > 64 {
            return;
        }
        let mut list = s.list;
        workspaces::merge_presets(&mut list);
        self.active_ws = s.active.min(list.len() - 1);
        self.workspaces = list;
        self.ctx.mode = self.workspaces[self.active_ws].mode;
    }

    fn new_session(&mut self, now: f64) {
        self.replace_session(Project::empty(), None);
        self.log.push(LogKind::Info, "Sesión nueva");
        self.toast("Sesión nueva", now);
    }

    fn open_session(&mut self, path: PathBuf, now: f64) {
        match crate::core::session::load(&path) {
            Ok(mut project) => {
                project.session_name = path.file_name().and_then(|n| n.to_str()).unwrap_or(&project.session_name).to_string();
                self.log.push(LogKind::Info, format!("Sesión abierta: {}", path.display()));
                self.toast(format!("Sesión abierta: {}", project.session_name), now);
                let layout = project.ext.get(LAYOUT_KEY).cloned();
                self.replace_session(project, Some(path));
                if let Some(v) = layout {
                    self.restore_layout(v);
                }
            }
            Err(e) => {
                self.log.push(LogKind::Error, format!("No se pudo abrir la sesión: {e}"));
                self.toast(format!("No se pudo abrir: {e}"), now);
            }
        }
    }

    /// Aviso de cambios sin guardar (al cerrar o al abrir otra sesión).
    fn pending_dialog(&mut self, ctx: &egui::Context, now: f64) {
        if self.pending.is_none() {
            return;
        }
        #[derive(PartialEq)]
        enum Ans {
            None,
            Save,
            Discard,
            Cancel,
        }
        let mut ans = Ans::None;
        let dirty_names: Vec<String> = self.dirty_files().into_iter().map(|(_, n)| n).collect();
        let files_mode = !dirty_names.is_empty();
        let session_dirty = self.is_dirty();
        egui::Window::new("Cambios sin guardar").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
            if files_mode {
                ui.label("Estos archivos tienen cambios sin guardar:");
                for n in &dirty_names {
                    ui.label(RichText::new(format!("• {n}")).color(theme::CREAM));
                }
                ui.label(RichText::new("«Guardar» reemplaza los archivos originales.").size(10.5).color(theme::GRAY300));
            }
            if session_dirty {
                ui.label(format!("La sesión «{}» tiene cambios sin guardar.", self.project.session_name));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Guardar").clicked() {
                    ans = Ans::Save;
                }
                if ui.button("No guardar").clicked() {
                    ans = Ans::Discard;
                }
                if ui.button("Cancelar").clicked() {
                    ans = Ans::Cancel;
                }
            });
        });
        if ans == Ans::None {
            return;
        }
        let Some(action) = self.pending.take() else { return };
        let saved = ans != Ans::Save || ((!files_mode || self.save_all_files(now)) && (!session_dirty || self.save_session(false, now)));
        if ans == Ans::Cancel || !saved {
            return;
        }
        match action {
            Pending::Close => {
                self.force_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Pending::New => self.new_session(now),
            Pending::Open(p) => self.open_session(p, now),
        }
    }

    fn export(&mut self, now: f64) {
        let (name, sr, l, r) = if self.ctx.mode == EditMode::Destructive {
            let Some(f) = self.project.file(self.ctx.active_file) else { return };
            if let Some(msg) = f.locked() {
                self.toast(msg, now);
                return;
            }
            let g = dsp::db_to_lin(self.project.out_gain_db as f64) as f32;
            // El mismo bus master que se oye al reproducir.
            let (mut l, mut r) = (f.l.to_vec(), f.r.to_vec());
            crate::core::fx::render_master(&self.project.fx_slots, f.sample_rate as f64, &mut l, &mut r, g);
            (f.name.clone(), f.sample_rate, l, r)
        } else {
            if self.project.files.iter().any(|f| f.is_missing()) {
                self.toast("Faltan archivos de audio: la mezcla saldría incompleta. Búscalos antes de exportar", now);
                return;
            }
            let (l, r) = dsp::mixdown(&self.project);
            (self.project.session_name.replace(".lwx", "_mezcla.wav"), SESSION_RATE, l, r)
        };
        let stem = std::path::Path::new(&name).file_stem().and_then(|n| n.to_str()).unwrap_or("audio").to_string();
        let stereo = self.ctx.mode != EditMode::Destructive || self.project.file(self.ctx.active_file).map(|f| f.stereo).unwrap_or(true);
        if let Some(mut path) = save_dialog(&format!("{stem}.wav")) {
            if crate::core::audio_io::Format::from_path(&path).is_none() {
                path.set_extension("wav");
            }
            if let Err(e) = self.keep_original(&path) {
                self.toast(e, now);
                return;
            }
            match crate::core::audio_io::write(&path, sr, &l, &r, stereo) {
                Ok(fmt) => {
                    self.log.push(LogKind::Info, format!("Exportado {} ({})", path.display(), fmt.label()));
                    self.toast(format!("Exportado: {} ({})", path.file_name().and_then(|n| n.to_str()).unwrap_or(""), fmt.label()), now);
                }
                Err(e) => self.toast(format!("No se pudo exportar: {e}"), now),
            }
        }
    }

    // ------------------------------------------------------------------
    // Edición de Onda: los cambios se guardan directo en los archivos
    // ------------------------------------------------------------------
    fn dirty_files(&self) -> Vec<(u32, String)> {
        self.project.files.iter().filter(|f| self.ctx.file_dirty(f)).map(|f| (f.id, f.name.clone())).collect()
    }

    /// Hay cambios sin guardar según la sala: archivos en Edición de Onda, sesión en Multipista.
    fn unsaved(&self) -> bool {
        !self.dirty_files().is_empty() || self.is_dirty()
    }

    /// Guarda el archivo activo. Sin `as_new`, reemplaza el original (con confirmación la primera vez).
    fn save_file(&mut self, as_new: bool, now: f64) -> bool {
        let id = self.ctx.active_file;
        let Some(f) = self.project.file(id) else {
            self.toast("No hay un archivo abierto para guardar", now);
            return false;
        };
        let name = f.name.clone();
        let existing = self.ctx.paths.get(&id).cloned().filter(|p| crate::core::audio_io::Format::from_path(p).is_some());
        let path = match (existing, as_new) {
            (Some(p), false) => {
                if self.disk_changed(id) {
                    self.overwrite_ok.remove(&id);
                }
                if self.replace_blocked(id) || !self.overwrite_ok.contains(&id) {
                    self.overwrite_ask = Some(id);
                    return false;
                }
                p
            }
            _ => {
                let stem = std::path::Path::new(&name).file_stem().and_then(|n| n.to_str()).unwrap_or("audio").to_string();
                let Some(mut p) = save_dialog(&format!("{stem}.wav")) else { return false };
                if crate::core::audio_io::Format::from_path(&p).is_none() {
                    p.set_extension("wav");
                }
                p
            }
        };
        self.write_file(id, path, now)
    }

    /// El archivo original cambió en disco desde que se abrió (otro programa lo modificó).
    fn disk_changed(&self, id: u32) -> bool {
        let Some(path) = self.ctx.paths.get(&id) else { return false };
        match self.ctx.src.get(&id).and_then(|s| s.mtime) {
            Some(m) => std::fs::metadata(path).and_then(|x| x.modified()).map(|now| now != m).unwrap_or(true),
            None => false,
        }
    }

    /// Reemplazar el original perdería canales (más de 2): solo «Guardar como».
    fn replace_blocked(&self, id: u32) -> bool {
        self.ctx.src.get(&id).map(|s| s.channels > 2).unwrap_or(false)
    }

    /// La primera vez que se reemplaza un audio en esta ejecución, queda una copia de cómo estaba.
    fn keep_original(&mut self, path: &std::path::Path) -> Result<(), String> {
        if !self.kept.contains(path) {
            crate::core::session::keep_original(path)?;
            self.kept.insert(path.to_path_buf());
        }
        Ok(())
    }

    fn write_file(&mut self, id: u32, path: PathBuf, now: f64) -> bool {
        let Some(f) = self.project.file(id) else { return false };
        if let Some(msg) = f.locked() {
            self.toast(msg, now);
            return false;
        }
        let (sr, stereo, version, l, r) = (f.sample_rate, f.stereo, f.version, f.l.clone(), f.r.clone());
        if let Err(e) = self.keep_original(&path) {
            self.log.push(LogKind::Error, e.clone());
            self.toast(e, now);
            return false;
        }
        match crate::core::audio_io::write(&path, sr, &l, &r, stereo) {
            Ok(fmt) => {
                let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("audio").to_string();
                // El archivo pasa a llamarse como el que se guardó, también en los pasos de deshacer.
                if let Some(f) = self.project.file_mut(id) {
                    f.name = file_name.clone();
                }
                for e in self.history.undo.iter_mut().chain(self.history.redo.iter_mut()) {
                    if let Some(f) = e.before.file_mut(id) {
                        f.name = file_name.clone();
                    }
                }
                self.ctx.saved.insert(id, version);
                self.ctx.paths.insert(id, path.clone());
                self.ctx.src.insert(id, crate::core::context::SrcInfo { channels: if stereo { 2 } else { 1 }, note: None, mtime: std::fs::metadata(&path).and_then(|m| m.modified()).ok() });
                self.overwrite_ok.insert(id);
                self.log.push(LogKind::Info, format!("Guardado {} ({})", path.display(), fmt.label()));
                self.toast(format!("Guardado: {file_name} ({})", fmt.label()), now);
                true
            }
            Err(e) => {
                self.log.push(LogKind::Error, format!("No se pudo guardar {}: {e}", path.display()));
                self.toast(format!("No se pudo guardar: {e}"), now);
                false
            }
        }
    }

    /// Guarda todos los archivos con cambios (al cerrar). Los que no tienen archivo propio piden dónde.
    fn save_all_files(&mut self, now: f64) -> bool {
        for (id, _) in self.dirty_files() {
            let path = self.ctx.paths.get(&id).cloned().filter(|p| crate::core::audio_io::Format::from_path(p).is_some() && !self.replace_blocked(id) && !self.disk_changed(id));
            let path = match path {
                Some(p) => p,
                None => {
                    let name = self.project.file(id).map(|f| f.name.clone()).unwrap_or_default();
                    let stem = std::path::Path::new(&name).file_stem().and_then(|n| n.to_str()).unwrap_or("audio").to_string();
                    let Some(mut p) = save_dialog(&format!("{stem}.wav")) else { return false };
                    if crate::core::audio_io::Format::from_path(&p).is_none() {
                        p.set_extension("wav");
                    }
                    p
                }
            };
            if !self.write_file(id, path, now) {
                return false;
            }
        }
        true
    }

    fn overwrite_dialog(&mut self, ctx: &egui::Context, now: f64) {
        let Some(id) = self.overwrite_ask else { return };
        let Some(f) = self.project.file(id) else {
            self.overwrite_ask = None;
            return;
        };
        let path = self.ctx.paths.get(&id).cloned().unwrap_or_default();
        let lossy = path.extension().map(|e| e.eq_ignore_ascii_case("mp3")).unwrap_or(false);
        let name = f.name.clone();
        let note = self.ctx.src.get(&id).and_then(|s| s.note.clone());
        let blocked = self.replace_blocked(id);
        let changed = self.disk_changed(id);
        #[derive(PartialEq)]
        enum Ans {
            None,
            Replace,
            SaveAs,
            Cancel,
        }
        let mut ans = Ans::None;
        egui::Window::new("Reemplazar el archivo original").collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
            ui.label(format!("Edición de Onda guarda los cambios directo en «{name}»."));
            ui.label(RichText::new(path.display().to_string()).size(10.5).color(theme::GRAY300));
            ui.label("El original se reemplaza. La primera vez queda una copia en la carpeta «_originales», al lado del archivo.");
            if lossy {
                ui.label(RichText::new("Es un MP3: se vuelve a codificar y pierde algo de calidad.").color(theme::AMBER));
            }
            if let Some(n) = &note {
                ui.label(RichText::new(n).color(theme::AMBER));
            }
            if changed {
                ui.label(RichText::new("Otro programa modificó este archivo después de abrirlo: reemplazarlo descartaría esos cambios.").color(theme::AMBER));
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(!blocked, egui::Button::new("Reemplazar")).clicked() {
                    ans = Ans::Replace;
                }
                if ui.button("Guardar como...").clicked() {
                    ans = Ans::SaveAs;
                }
                if ui.button("Cancelar").clicked() {
                    ans = Ans::Cancel;
                }
            });
        });
        match ans {
            Ans::None => {}
            Ans::Replace => {
                self.overwrite_ask = None;
                self.ctx.src.entry(id).or_default().mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
                self.overwrite_ok.insert(id);
                self.save_file(false, now);
            }
            Ans::SaveAs => {
                self.overwrite_ask = None;
                self.save_file(true, now);
            }
            Ans::Cancel => self.overwrite_ask = None,
        }
    }

    // ------------------------------------------------------------------
    // Transporte y medidores
    // ------------------------------------------------------------------
    fn content_len(&self) -> f64 {
        match self.ctx.mode {
            EditMode::Destructive => self.project.file(self.ctx.active_file).map(|f| f.duration()).unwrap_or(0.0),
            EditMode::NonDestructive => self.project.session_len(),
        }
    }

    fn play_buffer(&mut self) -> Option<PlayBuf> {
        match self.ctx.mode {
            EditMode::Destructive => {
                let f = self.project.file(self.ctx.active_file)?;
                self.last_play_file_version = f.version;
                self.last_play_fx = self.project.fx_slots.clone();
                let gain = dsp::db_to_lin(self.project.out_gain_db as f64) as f32;
                // Un audio muy largo suena sin efectos: procesarlo lo copiaría entero a memoria.
                if f.is_long() || !crate::core::fx::chain_active(&self.project.fx_slots) {
                    self.ctx.fx_report = None;
                    return Some(PlayBuf::whole(f.l.clone(), f.r.clone(), f.sample_rate, gain));
                }
                let (mut l, mut r) = (f.l.to_vec(), f.r.to_vec());
                // La ganancia de salida va dentro del buffer: el limitador actúa después de ella.
                let rep = crate::core::fx::render_master(&self.project.fx_slots, f.sample_rate as f64, &mut l, &mut r, gain);
                self.ctx.fx_report = Some((std::sync::Arc::new(rep), f.sample_rate as f64));
                Some(PlayBuf::whole(crate::core::samples::Samples::from_vec(l), crate::core::samples::Samples::from_vec(r), f.sample_rate, 1.0))
            }
            EditMode::NonDestructive => {
                self.mix_block_req = None;
                if self.long_session() {
                    // Solo unos segundos: el tramo entero lo pide `sync_background_mix`.
                    let block = crate::core::mix_worker::quick_block(&self.project, self.ctx.playhead);
                    self.mix_dirty = false;
                    self.mix_applied = self.mix_seq;
                    return Some(self.use_block(block));
                }
                self.mix_block = None;
                let (l, r, rep) = dsp::mixdown_fx(&self.project);
                self.ctx.fx_report = Some((std::sync::Arc::new(rep), SESSION_RATE as f64));
                self.mix_dirty = false;
                // Lo que el hilo de mezcla tenga en curso ya quedó viejo.
                self.mix_applied = self.mix_seq;
                let (l, r) = (crate::core::samples::Samples::from_vec(l), crate::core::samples::Samples::from_vec(r));
                self.mix_full = Some((l.clone(), r.clone()));
                Some(PlayBuf::whole(l, r, SESSION_RATE, 1.0))
            }
        }
    }

    fn long_session(&self) -> bool {
        dsp::session_samples(&self.project) > crate::core::mix_worker::LONG_MIX
    }

    /// Un tramo de una sesión larga, listo para el motor.
    fn use_block(&mut self, b: crate::core::mix_worker::Block) -> PlayBuf {
        use crate::core::samples::Samples;
        self.mix_block = Some(b.range());
        self.mix_full = None;
        self.ctx.fx_report = Some((std::sync::Arc::new(b.report), SESSION_RATE as f64));
        let head = Some((Samples::from_vec(b.head.0), Samples::from_vec(b.head.1)));
        PlayBuf { l: Samples::from_vec(b.l), r: Samples::from_vec(b.r), sr: SESSION_RATE, gain: 1.0, kernel: None, start: b.start, total: b.total, head }
    }

    fn loop_range(&self) -> (f64, f64) {
        if let Some(r) = self.ctx.rec_loop {
            r
        } else if self.ctx.has_selection() && (self.ctx.mode == EditMode::Destructive || (self.ctx.looping && !(self.ctx.punch && self.ctx.recording))) {
            self.ctx.sel_sorted()
        } else {
            (0.0, self.content_len())
        }
    }

    /// Multipista en reproducción: pide una mezcla nueva si algo cambió y aplica las que llegaron.
    /// La interfaz nunca espera: la ventana del cabezal suena en milisegundos y la mezcla completa
    /// la reemplaza después (las dos con el fundido de `swap_buffer`).
    fn sync_background_mix(&mut self) {
        use crate::core::mix_worker::{MixJob, MixResult};
        use crate::core::samples::Samples;
        let blocks = self.long_session();
        let mut wanted = self.mix_dirty;
        let mut anchor = None;
        if blocks {
            self.mix_full = None;
            use crate::core::mix_worker::{BLOCK, BLOCK_LEAD, BLOCK_MARGIN};
            let pos = self.ctx.playhead;
            let len = self.project.session_len();
            // Un bucle que cabe en un tramo se mezcla desde su inicio, para no quedar en silencio al volver.
            let (ls, le) = self.loop_range();
            anchor = Some(ls).filter(|_| (self.ctx.looping || self.ctx.rec_loop.is_some()) && self.ctx.has_selection() && le - ls <= BLOCK - BLOCK_LEAD - 1.0 && pos >= ls - 2.0 && pos <= le);
            wanted |= match self.mix_block_req {
                Some(req) if anchor.is_some() => req != ls,
                None if anchor.is_some() => self.mix_block.is_none_or(|(a, b)| a > (ls - LOOP_PREROLL).max(0.0) || b < le.min(len)),
                // Con un pedido en camino, solo se pide otro si el cabezal saltó fuera de lo que traerá.
                Some(req) => pos < req - BLOCK_LEAD || pos >= req - BLOCK_LEAD + BLOCK,
                // El cabezal se salió del tramo, o le queda poco.
                None => self.mix_block.is_none_or(|(a, b)| pos < a || (pos > b - BLOCK_MARGIN && b < len)),
            };
        } else {
            self.mix_block = None;
        }
        if wanted {
            self.mix_dirty = false;
            self.mix_seq += 1;
            let at = anchor.unwrap_or(self.ctx.playhead);
            self.mix_block_req = blocks.then_some(at);
            self.mix_worker.request(MixJob { seq: self.mix_seq, project: self.project.clone(), playhead: at, base: self.mix_full.clone(), blocks });
        }
        for res in self.mix_worker.poll() {
            match res {
                // Una ventana solo si es más nueva que lo que ya suena.
                MixResult::Partial { seq, l, r } if seq > self.mix_applied => {
                    self.mix_applied = seq;
                    self.audio.swap_buffer(PlayBuf::whole(Samples::from_vec(l), Samples::from_vec(r), SESSION_RATE, 1.0));
                }
                MixResult::Full { seq, l, r, report } if seq >= self.mix_applied => {
                    self.mix_applied = seq;
                    self.ctx.fx_report = Some((std::sync::Arc::new(report), SESSION_RATE as f64));
                    let (l, r) = (Samples::from_vec(l), Samples::from_vec(r));
                    self.mix_full = Some((l.clone(), r.clone()));
                    self.audio.swap_buffer(PlayBuf::whole(l, r, SESSION_RATE, 1.0));
                }
                MixResult::BlockPartial { seq, block } if seq > self.mix_applied => {
                    self.mix_applied = seq;
                    let buf = self.use_block(block);
                    self.audio.swap_buffer(buf);
                }
                MixResult::Block { seq, block } if seq >= self.mix_applied => {
                    self.mix_applied = seq;
                    if seq == self.mix_seq {
                        self.mix_block_req = None;
                    }
                    let buf = self.use_block(block);
                    self.audio.swap_buffer(buf);
                }
                _ => {}
            }
        }
    }

    fn sync_transport(&mut self, dt: f64, now: f64) {
        let len = self.content_len();
        let use_engine = self.audio.available();
        if self.ctx.playing && !self.was_playing {
            if self.ctx.playhead >= len - 0.01 {
                self.ctx.playhead = 0.0;
            }
            if use_engine {
                if let Some(buf) = self.play_buffer() {
                    self.audio.start(buf, self.ctx.playhead, self.loop_range(), self.ctx.looping);
                    self.last_mix_build = now;
                }
            }
        }
        if !self.ctx.playing && self.was_playing && use_engine {
            self.audio.stop();
        }
        if self.ctx.playing {
            if use_engine {
                if !self.audio.is_playing() {
                    self.ctx.playing = false;
                    self.ctx.playhead = 0.0;
                } else {
                    let pos = self.audio.position();
                    // Si la interfaz movió el cabezal, el motor salta allí.
                    if (self.ctx.playhead - pos).abs() > 0.25 && self.was_playing {
                        self.audio.seek(self.ctx.playhead);
                    } else {
                        self.ctx.playhead = pos;
                    }
                }
                // Grabando en bucle se sigue repitiendo aunque se apague el botón.
                self.audio.set_looping(self.ctx.looping || self.ctx.rec_loop.is_some());
                let range = self.loop_range();
                self.audio.set_loop_range(range);
                if self.ctx.mode == EditMode::NonDestructive {
                    self.sync_background_mix();
                }
                let stale = match self.ctx.mode {
                    // Multipista: lo resuelve el hilo de mezcla (`sync_background_mix`).
                    EditMode::NonDestructive => false,
                    EditMode::Destructive => {
                        self.project.file(self.ctx.active_file).map(|f| f.version != self.last_play_file_version).unwrap_or(false)
                            || (self.project.fx_slots != self.last_play_fx && now - self.last_mix_build > 0.15)
                    }
                };
                if stale {
                    if let Some(b) = self.play_buffer() {
                        self.audio.swap_buffer(b);
                        self.last_mix_build = now;
                    }
                }
            } else {
                self.ctx.playhead += dt;
                let (ls, le) = self.loop_range();
                let looping = self.ctx.looping || self.ctx.rec_loop.is_some();
                let end = if looping { le } else { len };
                if self.ctx.playhead >= end {
                    if looping {
                        self.ctx.playhead = ls;
                    } else {
                        self.ctx.playing = false;
                        self.ctx.playhead = 0.0;
                    }
                }
            }
        }
        self.was_playing = self.ctx.playing;
        self.audio_watch(now);
        self.record_tick(now);

        // Medidores
        let dtf = dt as f32;
        let (mut ml, mut mr) = (0.0, 0.0);
        if self.ctx.playing {
            if use_engine {
                let (l, r) = self.audio.take_peaks();
                ml = l;
                mr = r;
            } else if self.ctx.mode == EditMode::Destructive {
                if let Some(f) = self.project.file(self.ctx.active_file) {
                    let a = f.to_index(self.ctx.playhead);
                    let b = (a + 1024).min(f.len());
                    let g = dsp::db_to_lin(self.project.out_gain_db as f64) as f32;
                    for i in a..b {
                        ml = f32::max(ml, f.l[i].abs() * g);
                        mr = f32::max(mr, f.r[i].abs() * g);
                    }
                }
            }
        }
        if self.ctx.mode == EditMode::NonDestructive {
            let mg = dsp::fader_gain(self.project.master_vol) * dsp::db_to_lin(self.project.out_gain_db as f64) as f32;
            let (mut sl, mut sr) = (0.0f32, 0.0f32);
            let ids: Vec<u32> = self.project.tracks.iter().map(|t| t.id).collect();
            for (i, id) in ids.iter().enumerate() {
                let (l, r) = if self.ctx.playing { dsp::track_level(&self.project, &self.project.tracks[i], self.ctx.playhead) } else { (0.0, 0.0) };
                sl += l;
                sr += r;
                self.meters.update_track(*id, l, r, dtf);
            }
            if self.ctx.playing && !use_engine {
                ml = sl * mg;
                mr = sr * mg;
            }
        }
        self.meters.update_master(ml, mr, dtf);
    }

    // ------------------------------------------------------------------
    // Atajos de teclado
    // ------------------------------------------------------------------
    fn shortcuts(&mut self, ctx: &egui::Context, now: f64) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let files = self.ctx.mode == EditMode::Destructive;
        if ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, egui::Key::S))) {
            self.requests.push(if files { Request::SaveFileAs } else { Request::SaveSessionAs });
        }
        if ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, egui::Key::S))) {
            self.requests.push(if files { Request::SaveFile } else { Request::SaveSession });
        }
        if !files && ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, egui::Key::N))) {
            self.requests.push(Request::NewSession);
        }
        if ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, egui::Key::O))) {
            self.requests.push(if files { Request::Import } else { Request::OpenSession });
        }
        let z = ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, egui::Key::Z)));
        let y = ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, egui::Key::Y)));
        if z || y {
            self.redo(now);
        }
        if ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, egui::Key::Z))) {
            self.undo(now);
        }
        if ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, egui::Key::Space))) {
            if let Some((id, _)) = self.hovered_area.clone() {
                let ws = &mut self.workspaces[self.active_ws];
                ws.maximized = if ws.maximized == Some(id) { None } else { Some(id) };
            }
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.swap_source = None;
        }
        // Teclas numéricas: cambiar de sala (Ctrl+1..9)
        for (k, key) in [egui::Key::Num1, egui::Key::Num2, egui::Key::Num3, egui::Key::Num4, egui::Key::Num5, egui::Key::Num6].iter().enumerate() {
            if ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, *key))) {
                self.set_workspace(k, now);
            }
        }
        // Portapapeles de clips (Multipista): egui entrega Ctrl+C / X / V como eventos, no como teclas.
        if !files {
            let (copy, cut, paste) = ctx.input(|i| (i.events.iter().any(|e| matches!(e, egui::Event::Copy)), i.events.iter().any(|e| matches!(e, egui::Event::Cut)), i.events.iter().any(|e| matches!(e, egui::Event::Paste(_)))));
            for (hit, op) in [(copy, "core.edit.copy"), (cut, "core.edit.cut"), (paste, "core.edit.paste")] {
                if hit {
                    self.requests.push(Request::Invoke(Invocation { op: op.into(), args: json!({}), coalesce: None }));
                }
            }
            // Supr quita los clips seleccionados (en Edición de Onda sigue borrando la selección de tiempo).
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, egui::Key::Delete)) {
                self.requests.push(Request::Invoke(Invocation { op: "core.edit.delete_selection".into(), args: json!({}), coalesce: None }));
            }
        }
        let mut binds = self.registry.keymap.clone();
        binds.sort_by_key(|b| std::cmp::Reverse(b.shortcut.ctrl as u8 + b.shortcut.shift as u8 + b.shortcut.alt as u8));
        for b in binds {
            let sc = KeyboardShortcut::new(b.shortcut.modifiers(), b.shortcut.key);
            let hit = ctx.input_mut(|i| {
                if b.shortcut.modifiers().is_none() && !i.modifiers.is_none() {
                    return false;
                }
                i.consume_shortcut(&sc)
            });
            if hit {
                self.requests.push(Request::Invoke(Invocation { op: b.op.clone(), args: Value::Object(Default::default()), coalesce: None }));
            }
        }
    }

    // ------------------------------------------------------------------
    // Interfaz
    // ------------------------------------------------------------------
    fn op_item(&mut self, ui: &mut egui::Ui, id: &str, label: Option<&str>) {
        let Some(op) = self.registry.op(id) else { return };
        let ok = op.poll.as_ref().map(|p| p(&self.project, &self.ctx).is_ok()).unwrap_or(true);
        let sc = op.shortcut.map(|s| s.label());
        let resp = theme::menu_item(ui, op_icon(&op.id), label.unwrap_or(&op.label), sc.as_deref(), ok, false);
        let resp = if let Owner::Addon(a) = &op.owner { resp.on_hover_text(format!("Aportado por el addon «{a}»")) } else { resp };
        if resp.clicked() {
            self.requests.push(Request::Invoke(Invocation { op: op.id.clone(), args: json!({}), coalesce: None }));
            ui.close_menu();
        }
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui, now: f64) {
        ui.horizontal_centered(|ui| {
            // Identidad
            ui.add(egui::Image::new(&self.logo).fit_to_exact_size(vec2(26.0 * theme::ISOTIPO_ASPECT, 26.0)));
            ui.add_space(2.0);
            ui.spacing_mut().item_spacing.x = 0.0;
            theme::wordmark(ui, 19.0, theme::CREAM, theme::ORANGE);
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.add_space(14.0);
            ui.style_mut().visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
            ui.style_mut().visuals.widgets.inactive.bg_stroke = Stroke::NONE;
            ui.menu_button(RichText::new("Archivo").size(11.5).color(theme::GRAY300), |ui| {
                if self.ctx.mode == EditMode::Destructive {
                    if theme::menu_item(ui, Some(Icon::Plus), "Nuevo audio", None, true, false).on_hover_text("Crea un archivo de audio vacío para grabar sobre él o pegar audio").clicked() {
                        self.requests.push(Request::Invoke(Invocation { op: "core.wave.new_audio".into(), args: json!({}), coalesce: None }));
                        ui.close_menu();
                    }
                    if theme::menu_item(ui, Some(Icon::Save), "Guardar archivo", Some("Ctrl+S"), true, false).on_hover_text("Edición de Onda guarda directo en el archivo abierto").clicked() {
                        self.requests.push(Request::SaveFile);
                        ui.close_menu();
                    }
                    if theme::menu_item(ui, Some(Icon::Save), "Guardar archivo como...", Some("Ctrl+Shift+S"), true, false).clicked() {
                        self.requests.push(Request::SaveFileAs);
                        ui.close_menu();
                    }
                } else {
                    if theme::menu_item(ui, Some(Icon::Plus), "Nueva sesión", Some("Ctrl+N"), true, false).clicked() {
                        self.requests.push(Request::NewSession);
                        ui.close_menu();
                    }
                    if theme::menu_item(ui, Some(Icon::Folder), "Abrir sesión...", Some("Ctrl+O"), true, false).clicked() {
                        self.requests.push(Request::OpenSession);
                        ui.close_menu();
                    }
                    if theme::menu_item(ui, Some(Icon::Save), "Guardar sesión", Some("Ctrl+S"), true, false).clicked() {
                        self.requests.push(Request::SaveSession);
                        ui.close_menu();
                    }
                    if theme::menu_item(ui, Some(Icon::Save), "Guardar sesión como...", Some("Ctrl+Shift+S"), true, false).clicked() {
                        self.requests.push(Request::SaveSessionAs);
                        ui.close_menu();
                    }
                    if theme::menu_item(ui, Some(Icon::Save), "Recoger archivos junto a la sesión", None, true, false).clicked() {
                        self.requests.push(Request::CollectFiles);
                        ui.close_menu();
                    }
                    let missing = self.project.files.iter().any(|f| f.is_missing());
                    if theme::menu_item(ui, Some(Icon::Folder), "Buscar archivos que faltan...", None, missing, false).clicked() {
                        self.requests.push(Request::RelinkFiles);
                        ui.close_menu();
                    }
                }
                ui.separator();
                if theme::menu_item(ui, Some(Icon::Import), "Importar audio...", Some(if self.ctx.mode == EditMode::Destructive { "Ctrl+O" } else { "" }), true, false).clicked() {
                    self.requests.push(Request::Import);
                    ui.close_menu();
                }
                if theme::menu_item(ui, Some(Icon::Export), if self.ctx.mode == EditMode::Destructive { "Exportar archivo activo (WAV, FLAC, MP3)..." } else { "Exportar mezcla de la sesión (WAV, FLAC, MP3)..." }, None, true, false).clicked() {
                    self.requests.push(Request::Export);
                    ui.close_menu();
                }
                ui.separator();
                if theme::menu_item(ui, Some(Icon::Save), "Guardar salas de trabajo", None, true, false).clicked() {
                    self.save_workspaces(now);
                    ui.close_menu();
                }
                if theme::menu_item(ui, Some(Icon::Close), "Salir", None, true, false).clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button(RichText::new("Edición").size(11.5).color(theme::GRAY300), |ui| {
                let ul = self.history.undo.last().map(|e| format!("Deshacer: {}", e.label)).unwrap_or_else(|| "Deshacer".into());
                if theme::menu_item(ui, Some(Icon::Undo), &ul, Some("Ctrl+Z"), !self.history.undo.is_empty(), false).clicked() {
                    self.requests.push(Request::Undo);
                    ui.close_menu();
                }
                let rl = self.history.redo.last().map(|e| format!("Rehacer: {}", e.label)).unwrap_or_else(|| "Rehacer".into());
                if theme::menu_item(ui, Some(Icon::Redo), &rl, Some("Ctrl+Shift+Z"), !self.history.redo.is_empty(), false).clicked() {
                    self.requests.push(Request::Redo);
                    ui.close_menu();
                }
                ui.separator();
                self.op_item(ui, "core.wave.crop", None);
                self.op_item(ui, "core.wave.delete", None);
                self.op_item(ui, "core.wave.add_marker", None);
                if theme::menu_item(ui, Some(Icon::Select), "Seleccionar todo", None, true, false).clicked() {
                    let d = self.content_len();
                    self.ctx.selection = (0.0, d);
                    ui.close_menu();
                }
            });
            ui.menu_button(RichText::new("Multipista").size(11.5).color(theme::GRAY300), |ui| {
                self.op_item(ui, "core.mt.add_track", None);
                self.op_item(ui, "core.mt.add_clip", None);
                self.op_item(ui, "core.mt.split", None);
                self.op_item(ui, "core.mt.delete_clip", None);
            });
            ui.menu_button(RichText::new("Efectos").size(11.5).color(theme::GRAY300), |ui| {
                // Efectos de pila (cualquier sala) y procesos de Edición de Onda, por categorías (Issue #112).
                use crate::core::catalog::{self, Category, Kind};
                ui.set_min_width(240.0);
                ui.menu_button("Agregar efecto al bastidor", |ui| {
                    if let Some(key) = crate::editors::effects::effect_menu(ui) {
                        // A la cadena que muestra el Bastidor (clip, pista o master).
                        let mut args = crate::editors::effects::target_args(self.ctx.fx_target(&self.project));
                        args["kind"] = json!(key);
                        self.requests.push(Request::Invoke(Invocation { op: "core.mt.fx_add".into(), args, coalesce: None }));
                    }
                });
                ui.separator();
                if self.ctx.mode != EditMode::Destructive {
                    ui.label(RichText::new("Los procesos escriben en el archivo: están en Edición de Onda (Ctrl+1).").size(10.0).color(theme::GRAY300));
                    return;
                }
                ui.label(RichText::new("PROCESOS · EDICIÓN DE ONDA").size(9.5).color(theme::GRAY300));
                // Procesos del catálogo y los de addons que se registran con el nombre de una categoría.
                let addon_ops = |c: Category| -> Vec<(String, String)> {
                    self.registry.operators.values().filter(|o| Category::from_label(&o.category) == Some(c) && catalog::entry(&o.id).is_none()).map(|o| (o.id.clone(), o.label.clone())).collect()
                };
                let groups: Vec<(Category, Vec<(String, String)>)> = Category::ALL
                    .into_iter()
                    .map(|c| {
                        let mut v: Vec<(String, String)> = catalog::of(c, Kind::Process).map(|e| (e.key.to_string(), e.name.to_string())).collect();
                        v.extend(addon_ops(c));
                        (c, v)
                    })
                    .filter(|(c, v)| c.has_processes() || !v.is_empty())
                    .collect();
                for (c, items) in groups {
                    if items.is_empty() {
                        ui.add_enabled(false, egui::Button::new(c.label())).on_disabled_hover_text(format!("Próximamente · Issue #{}", c.issue()));
                        continue;
                    }
                    ui.menu_button(c.label(), |ui| {
                        ui.set_min_width(220.0);
                        for (id, name) in &items {
                            self.op_item(ui, id, Some(name));
                        }
                    });
                }
                // Operadores de addons sin categoría del catálogo.
                let others: Vec<String> = self.registry.operators.values().filter(|o| o.category == "Addons").map(|o| o.id.clone()).collect();
                if !others.is_empty() {
                    ui.separator();
                    ui.label(RichText::new("ADDONS").size(9.5).color(theme::GRAY300));
                    for id in others {
                        self.op_item(ui, &id, None);
                    }
                }
            });
            ui.menu_button(RichText::new("Vista").size(11.5).color(theme::GRAY300), |ui| {
                for i in 0..self.workspaces.len() {
                    let name = self.workspaces[i].name.clone();
                    if theme::menu_item(ui, Some(Icon::Maximize), &name, Some(&if i < 6 { format!("Ctrl+{}", i + 1) } else { String::new() }), true, i == self.active_ws).clicked() {
                        self.set_workspace(i, now);
                        ui.close_menu();
                    }
                }
                ui.separator();
                if theme::menu_item(ui, Some(Icon::Plus), "Nueva sala desde la actual", None, true, false).clicked() {
                    self.duplicate_ws(now);
                    ui.close_menu();
                }
                if theme::menu_item(ui, Some(Icon::Swap), "Restablecer salas predefinidas", None, true, false).clicked() {
                    let user: Vec<Workspace> = self.workspaces.iter().filter(|w| !w.builtin).cloned().collect();
                    self.workspaces = workspaces::presets();
                    self.workspaces.extend(user);
                    self.active_ws = 0;
                    self.ctx.mode = self.workspaces[0].mode;
                    ui.close_menu();
                }
            });
            ui.menu_button(RichText::new("Transporte").size(11.5).color(theme::GRAY300), |ui| {
                if theme::menu_item(ui, Some(Icon::Mixer), "Dispositivos de audio…", None, true, false).on_hover_text("Elige la salida y la entrada de audio y el tamaño de buffer").clicked() {
                    self.audio_win = Some((crate::core::audio::list_devices(), self.audio_prefs.clone(), String::new()));
                    ui.close_menu();
                }
                ui.separator();
                for id in ["core.transport.play", "core.transport.stop", "core.transport.to_start", "core.transport.loop", "core.transport.record"] {
                    self.op_item(ui, id, None);
                }
            });
            ui.menu_button(RichText::new("Addons").size(11.5).color(theme::GRAY300), |ui| {
                if theme::menu_item(ui, Some(Icon::Puzzle), "Abrir gestor de addons (sala Pruebas y Scripting)", None, true, false).clicked() {
                    if let Some(i) = self.workspaces.iter().position(|w| w.name.starts_with("Pruebas")) {
                        self.set_workspace(i, now);
                    }
                    ui.close_menu();
                }
                if theme::menu_item(ui, Some(Icon::Swap), "Recargar carpeta de addons", None, true, false).clicked() {
                    self.requests.push(Request::Addon(AddonAction::Reload));
                    ui.close_menu();
                }
                ui.separator();
                let rows: Vec<(String, String, bool)> = self.host.entries.iter().map(|e| (e.manifest.id.clone(), e.manifest.name.clone(), e.is_active())).collect();
                for (id, name, on) in rows {
                    let mut v = on;
                    if ui.checkbox(&mut v, name).changed() {
                        self.requests.push(Request::Addon(if v { AddonAction::Enable(id) } else { AddonAction::Disable(id) }));
                    }
                }
            });
            ui.menu_button(RichText::new("Ayuda").size(11.5).color(theme::GRAY300), |ui| {
                ui.label(RichText::new("ATAJOS").size(9.5).color(theme::GRAY300));
                for (k, v) in [("Ctrl+Z / Ctrl+Shift+Z", "Deshacer / Rehacer"), ("Ctrl+S / Ctrl+Shift+S", "Guardar / Guardar como (archivo en Edición de Onda, sesión en Multipista)"), ("Ctrl+N / Ctrl+O", "Nueva sesión / Abrir (Multipista) o Importar audio (Edición de Onda)"), ("Ctrl+Espacio", "Maximizar el área bajo el mouse"), ("Ctrl+1…6", "Cambiar de sala"), ("Ctrl+rueda", "Zoom en onda y multipista"), ("Esc", "Cancelar intercambio de áreas")] {
                    ui.label(format!("{k}  —  {v}"));
                }
                for b in self.registry.keymap.iter() {
                    let label = self.registry.operators.get(&b.op).map(|o| o.label.clone()).unwrap_or_default();
                    ui.label(format!("{}  —  {}", b.shortcut.label(), label));
                }
            });
            ui.add_space(12.0);

            // Selector de salas de trabajo
            egui::Frame::new().fill(theme::GRAPHITE900).stroke(Stroke::new(1.0, theme::cream_a(0.15))).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(2)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for i in 0..self.workspaces.len() {
                    // Eliminar una sala dentro del bucle acorta la lista: no seguir con índices viejos.
                    if i >= self.workspaces.len() {
                        break;
                    }
                    let w = &self.workspaces[i];
                    let active = i == self.active_ws;
                    let icon = if w.mode == EditMode::Destructive { Icon::Wave } else { Icon::Tracks };
                    let galley = ui.painter().layout_no_wrap(w.name.clone(), FontId::proportional(11.5), if active { theme::CARBON } else { theme::GRAY300 });
                    let size = vec2(galley.size().x + 32.0, 24.0);
                    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
                    let p = ui.painter();
                    if active {
                        p.rect_filled(r, CornerRadius::same(4), theme::ORANGE);
                    } else if resp.hovered() {
                        p.rect_filled(r, CornerRadius::same(4), theme::SURFACE);
                    }
                    let fg = if active { theme::CARBON } else if resp.hovered() { theme::CREAM } else { theme::GRAY300 };
                    theme::paint_icon(p, egui::Rect::from_min_size(pos2(r.min.x + 8.0, r.center().y - 7.0), vec2(14.0, 14.0)), icon, fg);
                    p.galley(pos2(r.min.x + 26.0, r.center().y - galley.size().y / 2.0), galley, fg);
                    let resp = resp.on_hover_text(if w.mode == EditMode::Destructive { "Edición destructiva" } else { "Edición no destructiva" });
                    if resp.clicked() {
                        self.set_workspace(i, now);
                    }
                    resp.context_menu(|ui| {
                        if ui.button("Renombrar...").clicked() {
                            self.rename = Some((i, self.workspaces[i].name.clone()));
                            ui.close_menu();
                        }
                        if ui.button("Duplicar").clicked() {
                            self.set_workspace(i, now);
                            self.duplicate_ws(now);
                            ui.close_menu();
                        }
                        if ui.button("Guardar todas las salas").clicked() {
                            self.save_workspaces(now);
                            ui.close_menu();
                        }
                        let can_delete = !self.workspaces[i].builtin && self.workspaces.len() > 1;
                        if ui.add_enabled(can_delete, egui::Button::new("Eliminar")).clicked() {
                            self.workspaces.remove(i);
                            if self.active_ws >= self.workspaces.len() {
                                self.active_ws = self.workspaces.len() - 1;
                            }
                            self.ctx.mode = self.workspaces[self.active_ws].mode;
                            ui.close_menu();
                        }
                    });
                }
                if theme::mini_icon_button(ui, Icon::Plus, "Nueva sala a partir de la actual", false).clicked() {
                    self.duplicate_ws(now);
                }
            });

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (r, resp) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::click());
                ui.painter().rect_filled(r, CornerRadius::same(4), if resp.hovered() { theme::GRAPHITE700 } else { theme::SURFACE });
                ui.painter().rect_stroke(r, CornerRadius::same(4), Stroke::new(1.0, theme::bronze_a(0.3)), egui::StrokeKind::Inside);
                let ir = egui::Rect::from_center_size(r.center(), vec2(15.0 * theme::ISOTIPO_ASPECT, 15.0));
                ui.painter().image(self.logo.id(), ir, egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                if resp.on_hover_text("Acerca de LeonWave").clicked() {
                    self.requests.push(Request::Toast("LeonWave · editor de audio con áreas, salas y addons".into()));
                }
                egui::Frame::new().fill(theme::GRAPHITE900).stroke(Stroke::new(1.0, theme::cream_a(0.1))).corner_radius(CornerRadius::same(4)).inner_margin(Margin::symmetric(8, 2)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let (d, _) = ui.allocate_exact_size(vec2(6.0, 6.0), Sense::hover());
                        ui.painter().circle_filled(d.center(), 3.0, if self.audio.available() { theme::EMERALD } else { theme::GRAY500 });
                        let rate = self.project.file(self.ctx.active_file).map(|f| f.sample_rate).unwrap_or(SESSION_RATE);
                        ui.label(RichText::new(format!("{:.1} kHz · 24-bit", rate as f32 / 1000.0)).size(10.5).color(theme::GRAY300))
                            .on_hover_text(format!("Salida: {}", self.audio.device_name));
                    });
                });
            });
        });
    }

    fn duplicate_ws(&mut self, now: f64) {
        let mut w = self.ws().clone();
        w.builtin = false;
        w.maximized = None;
        let n = self.workspaces.iter().filter(|w| !w.builtin).count() + 1;
        w.name = format!("Mi sala {n}");
        self.workspaces.push(w);
        let i = self.workspaces.len() - 1;
        self.active_ws = i;
        self.rename = Some((i, self.workspaces[i].name.clone()));
        if self.persist {
            let _ = workspaces::save(&self.workspaces, self.active_ws);
        }
        self.toast("Sala nueva creada: cambia sus áreas y se guarda con «Guardar salas»", now);
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let tools = [(Tool::Select, Icon::Select, "Selección de tiempo (T)", "core.transport.tool_select"), (Tool::Move, Icon::Move, "Mover / desplazar (V)", "core.transport.tool_move"), (Tool::Razor, Icon::Razor, "Cuchilla / dividir clip (R)", "core.transport.tool_razor")];
            for (t, icon, tip, op) in tools {
                let active = self.ctx.tool == t;
                if theme::icon_button(ui, icon, tip, active, if active { theme::ORANGE } else { theme::GRAY300 }).clicked() {
                    self.requests.push(Request::Invoke(Invocation { op: op.into(), args: json!({}), coalesce: Some("tool".into()) }));
                }
            }
            if theme::icon_button(ui, Icon::Undo, "Deshacer (Ctrl+Z)", false, theme::GRAY300).clicked() {
                self.requests.push(Request::Undo);
            }
            if theme::icon_button(ui, Icon::Redo, "Rehacer (Ctrl+Shift+Z)", false, theme::GRAY300).clicked() {
                self.requests.push(Request::Redo);
            }
            let (r, _) = ui.allocate_exact_size(vec2(9.0, 16.0), Sense::hover());
            ui.painter().line_segment([pos2(r.center().x, r.min.y), pos2(r.center().x, r.max.y)], Stroke::new(1.0, theme::cream_a(0.15)));
            // Herramientas contextuales según la sala
            let ctxtools: Vec<(Icon, &str, &str, Color32)> = if self.ctx.mode == EditMode::Destructive {
                vec![(Icon::Crop, "Recortar a la selección", "core.wave.crop", theme::ORANGE), (Icon::Silence, "Silenciar selección (-∞ dB)", "core.wave.silence", theme::BRONZE), (Icon::Normalize, "Normalizar amplitud (-1.0 dBFS)", "core.wave.normalize", theme::ORANGE), (Icon::Reverse, "Invertir audio", "core.wave.reverse", theme::BRONZE)]
            } else {
                vec![(Icon::Split, "Dividir clips en el cabezal (S)", "core.mt.split", theme::ORANGE), (Icon::Crossfade, "Fundidos de 1 s en el clip seleccionado", "crossfade", theme::BRONZE), (Icon::Envelope, "Normalizar clip seleccionado (no destructivo)", "core.mt.clip_normalize", theme::ORANGE)]
            };
            for (icon, tip, op, col) in ctxtools {
                if theme::icon_button(ui, icon, tip, false, col).clicked() {
                    if op == "crossfade" {
                        self.requests.push(Request::Invoke(Invocation { op: "core.mt.clip_fade_in".into(), args: json!({}), coalesce: None }));
                        self.requests.push(Request::Invoke(Invocation { op: "core.mt.clip_fade_out".into(), args: json!({}), coalesce: None }));
                    } else {
                        self.requests.push(Request::Invoke(Invocation { op: op.into(), args: json!({}), coalesce: None }));
                    }
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                // Zoom
                let target = self.last_timeline_area;
                let ws = &mut self.workspaces[self.active_ws];
                let total = match self.ctx.mode {
                    EditMode::Destructive => self.project.file(self.ctx.active_file).map(|f| f.duration()).unwrap_or(1.0),
                    EditMode::NonDestructive => self.project.session_len(),
                };
                let zoom = target.and_then(|id| ws.root.leaf(id)).map(|a| a.view.zoom).unwrap_or(1.0);
                let mut change: Option<f32> = None;
                egui::Frame::new().fill(theme::GRAPHITE900).stroke(Stroke::new(1.0, theme::cream_a(0.1))).corner_radius(CornerRadius::same(4)).inner_margin(Margin::symmetric(2, 0)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        if theme::mini_icon_button(ui, Icon::ZoomIn, "Acercar zoom (Ctrl+rueda)", false).clicked() {
                            change = Some(timeline::ZOOM_STEP);
                        }
                        ui.add_sized(vec2(46.0, 20.0), egui::Label::new(RichText::new(format!("{:.0}%", zoom * 100.0)).size(10.0).color(theme::GRAY300)));
                        if theme::mini_icon_button(ui, Icon::ZoomOut, "Alejar zoom", false).clicked() {
                            change = Some(1.0 / timeline::ZOOM_STEP);
                        }
                    });
                });
                if let (Some(f), Some(id)) = (change, target) {
                    if let Some(a) = ws.root.leaf_mut(id) {
                        let tm = TimeMap { rect: egui::Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 10.0)), start: a.view.scroll, visible: total / a.view.zoom as f64 };
                        let anchor = if self.ctx.playhead >= tm.start && self.ctx.playhead <= tm.start + tm.visible { self.ctx.playhead } else { tm.start + tm.visible / 2.0 };
                        timeline::zoom_at(&mut a.view, f, anchor, &tm, total);
                    }
                }
                let snap = self.ctx.snap;
                if theme::icon_button(ui, Icon::Snap, "Ajuste magnético a cuadrícula / compás (S)", snap, if snap { theme::BRONZE } else { theme::GRAY300 }).clicked() {
                    self.requests.push(Request::Invoke(Invocation { op: "core.transport.snap".into(), args: json!({}), coalesce: None }));
                }
                if self.swap_source.is_some() {
                    ui.label(RichText::new("Intercambio: haz clic en otra área (Esc cancela)").size(11.0).color(theme::ORANGE));
                }
            });
        });
    }

    fn transport_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let mut tbtn = |ui: &mut egui::Ui, icon: Icon, tip: &str, w: f32, primary: bool, active: bool| -> bool {
                let (r, resp) = ui.allocate_exact_size(vec2(w, 36.0), Sense::click());
                let p = ui.painter();
                if primary {
                    p.rect_filled(r, CornerRadius::same(8), if resp.hovered() { Color32::from_rgb(0xFF, 0x7A, 0x3D) } else { theme::ORANGE });
                } else {
                    p.rect_filled(r, CornerRadius::same(8), if resp.hovered() { theme::GRAPHITE700 } else { theme::SURFACE });
                    p.rect_stroke(r, CornerRadius::same(8), Stroke::new(1.0, if active { theme::orange_a(0.5) } else { theme::cream_a(0.1) }), egui::StrokeKind::Inside);
                }
                let c = if primary { theme::CARBON } else if active { theme::ORANGE } else if resp.hovered() { theme::CREAM } else { theme::GRAY300 };
                theme::paint_icon(p, egui::Rect::from_center_size(r.center(), vec2(18.0, 18.0)), icon, c);
                resp.on_hover_text(tip).clicked()
            };
            let mut inv = |op: &str| Request::Invoke(Invocation { op: op.into(), args: json!({}), coalesce: None });
            if tbtn(ui, Icon::Stop, "Detener", 36.0, false, false) {
                self.requests.push(inv("core.transport.stop"));
            }
            if tbtn(ui, if self.ctx.playing { Icon::Pause } else { Icon::Play }, "Reproducir / Pausar (Espacio)", 44.0, true, false) {
                self.requests.push(inv("core.transport.play"));
            }
            if tbtn(ui, Icon::ToStart, "Ir al inicio (Inicio)", 36.0, false, false) {
                self.requests.push(inv("core.transport.to_start"));
            }
            if tbtn(ui, Icon::Loop, "Bucle de reproducción (L)", 36.0, false, self.ctx.looping) {
                self.requests.push(inv("core.transport.loop"));
            }
            for (label, tip, on, op) in [("Metr.", "Metrónomo (Ctrl+Shift+M): clic al tempo de la sesión al reproducir", self.ctx.metronome, "core.transport.metronome"), ("Monitor", "Oír la entrada mientras grabas (usa audífonos para evitar acople)", self.ctx.monitor, "core.transport.monitor")] {
                if theme::button(ui, label, on).on_hover_text(tip).clicked() {
                    self.requests.push(inv(op));
                }
            }
            let ci_label = if self.ctx.count_in == 0 { "Cuenta: no".to_string() } else { format!("Cuenta: {} c.", self.ctx.count_in) };
            if theme::button(ui, "Punch", self.ctx.punch).on_hover_text("Punch in/out: graba solo dentro de la selección de tiempo (marca el rango con el ratón)").clicked() {
                self.requests.push(inv("core.transport.punch"));
            }
            if theme::button(ui, &ci_label, self.ctx.count_in > 0).on_hover_text("Cuenta previa: compases de clic antes de grabar (clic para cambiar 0 / 1 / 2)").clicked() {
                self.requests.push(inv("core.transport.count_in"));
            }
            if tbtn(ui, Icon::Record, "Grabar (Shift+R): graba en la pista armada (R)", 36.0, false, self.ctx.recording) {
                self.requests.push(inv("core.transport.record"));
            }
            if self.ctx.counting > 0 {
                ui.label(RichText::new(format!("Cuenta previa… {}", self.ctx.counting)).size(11.0).color(theme::RED));
            }
            if let Some((secs, pl, pr)) = self.ctx.rec_info {
                let db = |v: f32| if v > 1e-5 { 20.0 * v.log10() } else { -99.0 };
                ui.label(RichText::new(format!("● REC {}  {:.0}/{:.0} dB", crate::core::dsp::fmt_time(secs), db(pl), db(pr))).size(11.0).color(theme::RED));
                if self.rec_clipped {
                    ui.label(RichText::new(" SATURÓ ").size(11.0).strong().background_color(theme::RED).color(egui::Color32::WHITE)).on_hover_text("La entrada llegó al máximo: baja la ganancia y repite la toma");
                }
            }
            ui.add_space(12.0);
            // Código de tiempo
            let len = self.content_len();
            egui::Frame::new().fill(theme::GRAPHITE900).stroke(Stroke::new(1.0, theme::cream_a(0.15))).corner_radius(CornerRadius::same(12)).inner_margin(Margin::symmetric(16, 4)).show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let rate = self.project.frame_rate;
                    // En Edición de Onda el timecode cuenta desde el inicio del archivo; en Multipista, desde el inicio de sesión.
                    let tc0 = if self.ctx.mode == EditMode::Destructive { [0; 4] } else { self.project.tc_start };
                    let tc = self.ctx.show_timecode;
                    let main = if tc { rate.format_at(self.ctx.playhead, tc0) } else { fmt_time(self.ctx.playhead) };
                    let r = ui.add(egui::Label::new(RichText::new(main).size(24.0).strong().monospace().color(theme::ORANGE)).sense(egui::Sense::click())).on_hover_text("Clic: alternar segundos / timecode");
                    if r.clicked() {
                        self.requests.push(inv("core.transport.time_display"));
                    }
                    ui.horizontal(|ui| {
                        let unit = if self.ctx.mode == EditMode::Destructive { "archivo" } else { "sesión" };
                        ui.label(RichText::new(if tc { format!("TC {} fps · {unit}", rate.label()) } else { format!("HMS · {unit}") }).size(10.0).color(theme::GRAY300));
                        ui.add_space(14.0);
                        ui.label(RichText::new(if tc { rate.format_at(len, tc0) } else { fmt_time(len) }).size(10.0).color(theme::GRAY300));
                    });
                });
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                // Medidor master estéreo horizontal
                let w = 280.0f32.min(ui.available_width() * 0.5).max(120.0);
                let (r, _) = ui.allocate_exact_size(vec2(w, 40.0), Sense::hover());
                let p = ui.painter();
                let peak = self.meters.master[0].max(self.meters.master[1]);
                p.text(pos2(r.min.x, r.min.y + 7.0), Align2::LEFT_CENTER, "NIVEL MASTER (dBFS)", FontId::proportional(10.0), theme::GRAY300);
                p.text(pos2(r.max.x, r.min.y + 7.0), Align2::RIGHT_CENTER, if peak > 1e-5 { format!("{:.1} dB", 20.0 * peak.log10()) } else { "-∞ dB".into() }, FontId::proportional(10.0), theme::CREAM);
                let l = egui::Rect::from_min_size(pos2(r.min.x, r.min.y + 17.0), vec2(w, 8.0));
                let rr = egui::Rect::from_min_size(pos2(r.min.x, r.min.y + 29.0), vec2(w, 8.0));
                theme::meter(p, l, Meters::frac(self.meters.master[0]), false, false);
                theme::meter(p, rr, Meters::frac(self.meters.master[1]), false, false);
                p.rect_stroke(l, CornerRadius::same(4), Stroke::new(1.0, theme::cream_a(0.1)), egui::StrokeKind::Outside);
                p.rect_stroke(rr, CornerRadius::same(4), Stroke::new(1.0, theme::cream_a(0.1)), egui::StrokeKind::Outside);
                ui.add_space(14.0);
                let last = self.log.entries.back().map(|e| e.text.clone()).unwrap_or_default();
                ui.add(egui::Label::new(RichText::new(last).size(10.5).color(theme::GRAY500)).truncate());
            });
            let _ = &mut inv;
        });
    }

    fn apply_area_actions(&mut self, actions: Vec<layout::AreaAction>, now: f64) {
        for a in actions {
            let ws = &mut self.workspaces[self.active_ws];
            match a {
                layout::AreaAction::Split(id, dir) => {
                    let nid = ws.root.max_id() + 1;
                    ws.root.split(id, dir, nid);
                }
                layout::AreaAction::Join(id) => {
                    if ws.root.join(id) && ws.maximized == Some(id) {
                        ws.maximized = None;
                    }
                }
                layout::AreaAction::SwapStart(id) => {
                    self.swap_source = if self.swap_source == Some(id) { None } else { Some(id) };
                }
                layout::AreaAction::SwapWith(id) => {
                    if let Some(src) = self.swap_source.take() {
                        ws.swap(src, id);
                    }
                }
                layout::AreaAction::SetEditor(id, ed) => {
                    if let Some(a) = ws.root.leaf_mut(id) {
                        a.editor = ed;
                        a.view = Default::default();
                    }
                }
                layout::AreaAction::Maximize(id) => {
                    ws.maximized = if ws.maximized == Some(id) { None } else { Some(id) };
                }
            }
        }
        let _ = now;
    }
}

impl Project {
    pub fn demo_session_len() -> f64 {
        16.0 * 4.0 * 60.0 / 92.0
    }
}

impl eframe::App for LeonWaveApp {
    /// Cierre normal: lo pendiente ya se guardó o el usuario eligió no guardarlo.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(a) = self.autosave.take() {
            // Cerrar en plena grabación deja la toma para recuperarla al volver a abrir.
            if self.recorder.is_none() {
                let _ = a.close();
            }
        }
    }

    /// Con --screenshot el puntero real no cuenta: sin globos de ayuda ni lecturas de hover en
    /// la captura, aunque el ratón quede encima de la ventana.
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        if self.screenshot.is_some() {
            raw.events.retain(|e| !matches!(e, egui::Event::PointerMoved(_) | egui::Event::MouseMoved(_) | egui::Event::PointerButton { .. } | egui::Event::MouseWheel { .. }));
            raw.events.push(egui::Event::PointerGone);
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.frame += 1;
        let now = ctx.input(|i| i.time);
        let dt = ctx.input(|i| i.stable_dt).min(0.1) as f64;

        if self.splash.is_none() {
            self.shortcuts(ctx, now);
        }

        // Pantalla completa de video: Esc sale; las barras se ocultan y la ventana ocupa todo el monitor.
        if self.ctx.video_fullscreen.is_some() && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.ctx.video_fullscreen = None;
        }
        let fs = self.ctx.video_fullscreen.is_some();
        if fs != self.fs_applied {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(fs));
            self.fs_applied = fs;
        }
        if !fs {
        egui::TopBottomPanel::top("menubar").exact_height(40.0).frame(egui::Frame::new().fill(theme::CARBON).inner_margin(Margin::symmetric(12, 0)).stroke(Stroke::new(1.0, theme::cream_a(0.1)))).show(ctx, |ui| {
            self.menu_bar(ui, now);
        });
        egui::TopBottomPanel::top("toolbar").exact_height(36.0).frame(egui::Frame::new().fill(theme::SURFACE).inner_margin(Margin::symmetric(12, 0))).show(ctx, |ui| {
            self.toolbar(ui);
        });
        egui::TopBottomPanel::bottom("transport").exact_height(64.0).frame(egui::Frame::new().fill(theme::CARBON).inner_margin(Margin::symmetric(16, 0)).stroke(Stroke::new(1.0, theme::cream_a(0.15)))).show(ctx, |ui| {
            self.transport_bar(ui);
        });
        }

        self.video_import_tick(ctx, now);
        self.kratos_tick(ctx, now);
        self.rename_window(ctx);
        self.audio_window(ctx);

        let mut actions = vec![];
        let mut faults = vec![];
        egui::CentralPanel::default().frame(egui::Frame::new().fill(theme::DEEP)).show(ctx, |ui| {
            let ws = &mut self.workspaces[self.active_ws];
            let mut env = layout::Env {
                project: &self.project,
                ctx: &mut self.ctx,
                registry: &self.registry,
                host: &self.host,
                log: &self.log,
                history: &self.history,
                caches: &mut self.caches,
                meters: &self.meters,
                requests: &mut self.requests,
                actions: vec![],
                faults: vec![],
                swap_source: self.swap_source,
                hovered_area: None,
                can_join: false,
            };
            layout::draw(ui, ws, &mut env);
            actions = std::mem::take(&mut env.actions);
            faults = std::mem::take(&mut env.faults);
            if let Some(h) = env.hovered_area.take() {
                if h.1.ends_with(".waveform") || h.1.ends_with(".multitrack") {
                    self.last_timeline_area = Some(h.0);
                }
                self.hovered_area = Some(h);
            }
        });
        if self.last_timeline_area.is_none() {
            let mut areas = vec![];
            self.ws().root.areas(&mut areas);
            self.last_timeline_area = areas.iter().find(|a| a.editor.ends_with(".waveform") || a.editor.ends_with(".multitrack")).map(|a| a.id);
        }
        self.apply_area_actions(actions, now);
        for (owner, msg) in faults {
            match owner {
                Owner::Addon(a) => {
                    self.host.fault(&a, msg.clone(), &mut self.registry, &mut self.log);
                    self.emit(Event::AddonFault { id: a, error: msg.clone() });
                    self.toast(format!("Fallo aislado: {msg}"), now);
                }
                Owner::Core(_) => {
                    self.log.push(LogKind::Error, msg.clone());
                    self.toast(msg, now);
                }
            }
        }

        self.process_requests(ctx, now);
        self.sync_transport(dt, now);

        // Renombrar sala
        if let Some((i, mut name)) = self.rename.take() {
            let mut open = true;
            let mut done = false;
            egui::Window::new("Nombre de la sala").collapsible(false).resizable(false).anchor(Align2::CENTER_TOP, vec2(0.0, 90.0)).open(&mut open).show(ctx, |ui| {
                let r = ui.text_edit_singleline(&mut name);
                r.request_focus();
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    done = true;
                }
                if ui.button("Aceptar").clicked() {
                    done = true;
                }
            });
            if done {
                if let Some(w) = self.workspaces.get_mut(i) {
                    if !name.trim().is_empty() {
                        w.name = name.trim().to_string();
                    }
                }
                if self.persist {
                    let _ = workspaces::save(&self.workspaces, self.active_ws);
                }
            } else if open {
                self.rename = Some((i, name));
            }
        }

        // Aviso flotante
        if let Some((msg, until)) = self.toast.clone() {
            if now > until {
                self.toast = None;
            } else {
                let screen = ctx.screen_rect();
                let (t0, t_txt) = self.toast_t;
                let ease = |x: f64| {
                    let x = x.clamp(0.0, 1.0);
                    1.0 - (1.0 - x).powi(3)
                };
                // Entra deslizando desde abajo, sale desvaneciéndose; al cambiar el texto se reacomoda el ancho.
                let appear = ease((now - t0) / 0.22) as f32;
                let leave = ease((until - now) / 0.25) as f32;
                let alpha = appear.min(leave);
                let text_a = ease((now - t_txt) / 0.18) as f32 * alpha;
                let rise = (1.0 - appear) * 14.0;
                egui::Area::new(egui::Id::new("toast")).fixed_pos(pos2(screen.center().x, screen.max.y - 84.0 + rise)).pivot(Align2::CENTER_BOTTOM).interactable(false).order(egui::Order::Tooltip).show(ctx, |ui| {
                    let font = FontId::proportional(12.0);
                    let galley = ui.painter().layout_no_wrap(msg.clone(), font, theme::CARBON.gamma_multiply(text_a));
                    let max_w = (screen.width() - 64.0).max(120.0);
                    let want = (galley.size().x + 32.0).min(max_w);
                    let w = ctx.animate_value_with_time(egui::Id::new("toast-w"), want, 0.18);
                    let (r, _) = ui.allocate_exact_size(vec2(w, 32.0), Sense::hover());
                    ui.painter().rect_filled(r, CornerRadius::same(255), theme::CREAM.gamma_multiply(alpha));
                    let clip = r.shrink2(vec2(14.0, 0.0));
                    let p = ui.painter().with_clip_rect(clip);
                    p.galley(pos2(r.min.x + 16.0, r.center().y - galley.size().y / 2.0), galley, theme::CARBON);
                });
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }

        if self.ctx.playing || self.meters.master[0] > 1e-4 || self.meters.master[1] > 1e-4 {
            ctx.request_repaint();
        }
        // Grabando: la onda y el tiempo se redibujan ~30 veces por segundo aunque no haya movimiento del ratón.
        if self.recorder.is_some() {
            ctx.request_repaint();
        }

        if ctx.input(|i| i.viewport().close_requested()) {
            self.end_take(now);
        }
        // Con cambios sin guardar, cerrar la ventana nunca cierra directo: solo la respuesta del aviso.
        if ctx.input(|i| i.viewport().close_requested()) && !self.force_close && self.unsaved() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if !matches!(self.pending, Some(Pending::Close)) {
                self.pending = Some(Pending::Close);
            }
        }
        self.handle_leftover_drops(ctx, now);
        self.pending_dialog(ctx, now);
        self.recovery_dialog(ctx, now);
        self.missing_dialog(ctx);
        self.autosave_tick(ctx, now);
        self.overwrite_dialog(ctx, now);
        self.drop_dialog(ctx, now);
        let (label, dirty) = if self.ctx.mode == EditMode::Destructive {
            match self.project.file(self.ctx.active_file) {
                Some(f) => (f.name.clone(), self.ctx.file_dirty(f)),
                None => ("LeonWave".to_string(), false),
            }
        } else {
            (self.project.session_name.clone(), self.is_dirty())
        };
        let title = format!("{}{} — LeonWave", label, if dirty { " •" } else { "" });
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
        self.draw_splash(ctx);
        self.screenshot_step(ctx);
    }
}

impl LeonWaveApp {
    /// Pantalla de inicio sobre la aplicación: se queda hasta que el usuario hace clic (o pulsa Esc).
    fn draw_splash(&mut self, ctx: &egui::Context) {
        let logo = self.logo.id();
        let Some(sp) = self.splash.as_mut() else { return };
        let screen = ctx.screen_rect();
        let mut dismiss = false;
        egui::Area::new(egui::Id::new("splash")).fixed_pos(screen.min).order(egui::Order::Foreground).show(ctx, |ui| {
            let (_, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
            dismiss = resp.clicked();
            let p = ui.painter();
            p.rect_filled(screen, CornerRadius::ZERO, theme::with_a(theme::GRAPHITE900, 0.82));
            // Imagen 3:2 centrada, hasta 768×512 y como máximo el 86 % de la ventana.
            let (mw, mh) = theme::SPLASH_SIZE;
            let k = (screen.width() * 0.86 / mw).min(screen.height() * 0.86 / mh).min(1.0);
            let r = egui::Rect::from_center_size(screen.center(), vec2(mw * k, mh * k));
            p.image(sp.tex.id(), r, egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            // La barra crema de la imagen (x 6–94 %, y 80–94 %) lleva la firma de la marca.
            let bar = egui::Rect::from_min_max(pos2(r.min.x + r.width() * 0.059, r.min.y + r.height() * 0.799), pos2(r.min.x + r.width() * 0.943, r.min.y + r.height() * 0.942));
            let ink = Color32::from_rgb(0x2A, 0x24, 0x20);
            let ih = bar.height() * 0.62;
            let ir = egui::Rect::from_min_size(pos2(bar.min.x + 18.0 * k, bar.center().y - ih / 2.0), vec2(ih * theme::ISOTIPO_ASPECT, ih));
            p.image(logo, ir, egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            let mut job = egui::text::LayoutJob::default();
            job.append("Leon", 0.0, egui::TextFormat { font_id: theme::brand(36.0 * k), color: ink, ..Default::default() });
            job.append("Wave", 0.0, egui::TextFormat { font_id: theme::brand(36.0 * k), color: theme::BRONZE_DEEP, ..Default::default() });
            let g = p.layout_job(job);
            p.galley(pos2(ir.max.x + 12.0 * k, bar.center().y - g.size().y / 2.0), g, ink);
            p.text(pos2(bar.max.x - 18.0 * k, bar.center().y - 10.0 * k), Align2::RIGHT_CENTER, "Estación de trabajo de audio", FontId::proportional(13.0 * k), theme::GRAY500);
            p.text(pos2(bar.max.x - 18.0 * k, bar.center().y + 8.0 * k), Align2::RIGHT_CENTER, format!("v{} · clic para continuar", env!("CARGO_PKG_VERSION")), FontId::proportional(11.0 * k), theme::GRAY500);
        });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            dismiss = true;
        }
        if dismiss && !sp.hold {
            self.splash = None;
        }
    }

    fn screenshot_step(&mut self, ctx: &egui::Context) {
        // --screenshot: ~120 fotogramas, captura y salida
        if let Some(path) = self.screenshot.clone() {
            ctx.request_repaint();
            if self.frame >= SCREENSHOT_FRAMES && !self.shot_requested {
                self.shot_requested = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
            }
            let img = ctx.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Screenshot { image, .. } => Some(image.clone()),
                    _ => None,
                })
            });
            if let Some(img) = img {
                let [w, h] = img.size;
                let bytes: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                match image::RgbaImage::from_raw(w as u32, h as u32, bytes) {
                    Some(buf) => {
                        if let Err(e) = buf.save(&path) {
                            eprintln!("no se pudo guardar la captura: {e}");
                        }
                    }
                    None => eprintln!("captura con tamaño inválido"),
                }
                // Lo que hicieron las opciones --op no se guarda: salir sin preguntar.
                self.force_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            if self.frame > SCREENSHOT_FRAMES + 600 {
                eprintln!("la captura no llegó a tiempo");
                self.force_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }
}

/// Diálogo de guardado de audio: WAV, FLAC o MP3 según la extensión elegida.
fn save_dialog(name: &str) -> Option<PathBuf> {
    rfd::FileDialog::new().add_filter("WAV 24 bits", &["wav"]).add_filter("FLAC 24 bits", &["flac"]).add_filter("MP3 256 kbps", &["mp3"]).set_file_name(name).save_file()
}
