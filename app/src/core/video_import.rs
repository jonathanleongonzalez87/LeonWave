//! Importación de video en segundo plano (Issue #46): ffprobe + extracción de audio corren en un
//! hilo y la interfaz nunca se bloquea. Los videos se encolan y se procesan de a uno; el resultado
//! se aplica al proyecto en el hilo de la interfaz, en un solo paso deshacible (`core.video.apply`).
//! Cancelar (o soltar el importador) mata el ffmpeg en curso.

use super::video::{self, VideoInfo};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};

/// Máximo de videos esperando en la cola.
pub const MAX_QUEUE: usize = 32;

/// Lo que el hilo entrega: el video ya analizado y su audio ya extraído.
pub struct Done {
    pub info: VideoInfo,
    pub audio: Option<(super::samples::Samples, super::samples::Samples)>,
    /// Por qué no hay audio (sin pista, error de ffmpeg…); vacío si todo salió bien.
    pub audio_note: String,
    /// Inicio pedido por quien importó; `None` = según el cabezal.
    pub start: Option<f64>,
    pub playhead: f64,
}

struct Pending {
    path: PathBuf,
    start: Option<f64>,
    playhead: f64,
}

struct Running {
    label: String,
    cancel: Arc<AtomicBool>,
    progress: Arc<AtomicUsize>,
    /// Cuadros de audio esperados (duración × tasa); 0 mientras se analiza el archivo.
    expected: Arc<AtomicUsize>,
    rx: Receiver<Result<Done, String>>,
}

#[derive(Default)]
struct Inner {
    queue: VecDeque<Pending>,
    running: Option<Running>,
    ready: VecDeque<Done>,
    /// Errores y cancelaciones por mostrar al usuario.
    errors: Vec<String>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(r) = &self.running {
            r.cancel.store(true, Ordering::Relaxed);
        }
    }
}

/// Estado visible para la interfaz.
pub struct Status {
    pub label: String,
    /// 0..1 mientras se extrae el audio; `None` mientras se analiza el archivo.
    pub fraction: Option<f32>,
    pub queued: usize,
}

#[derive(Clone, Default)]
pub struct VideoImport(Arc<Mutex<Inner>>);

impl std::fmt::Debug for VideoImport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "VideoImport")
    }
}

impl VideoImport {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Encola un video (ruta ya validada por quien llama). `Err` si la cola está llena.
    pub fn enqueue(&self, path: &Path, start: Option<f64>, playhead: f64) -> Result<usize, String> {
        let mut g = self.lock();
        if g.queue.len() >= MAX_QUEUE {
            return Err("hay demasiados videos en la cola de importación".into());
        }
        g.queue.push_back(Pending { path: path.to_path_buf(), start, playhead });
        Ok(g.queue.len() + g.running.is_some() as usize)
    }

    pub fn is_busy(&self) -> bool {
        let g = self.lock();
        g.running.is_some() || !g.queue.is_empty() || !g.ready.is_empty()
    }

    pub fn status(&self) -> Option<Status> {
        let g = self.lock();
        let r = g.running.as_ref()?;
        let exp = r.expected.load(Ordering::Relaxed);
        let fraction = (exp > 0).then(|| (r.progress.load(Ordering::Relaxed) as f32 / exp as f32).clamp(0.0, 1.0));
        Some(Status { label: r.label.clone(), fraction, queued: g.queue.len() })
    }

    /// Cancela el video en curso (mata ffmpeg) y vacía la cola.
    pub fn cancel_all(&self) {
        let mut g = self.lock();
        if let Some(r) = g.running.take() {
            r.cancel.store(true, Ordering::Relaxed);
            g.errors.push("Importación de video cancelada".into());
        }
        g.queue.clear();
    }

    /// Recoge el resultado del hilo si ya terminó. Llamar una vez por cuadro de la interfaz.
    pub fn poll(&self) {
        let mut g = self.lock();
        let res = match &g.running {
            Some(r) => match r.rx.try_recv() {
                Ok(v) => v,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Err("la importación terminó de forma inesperada".into()),
            },
            None => return,
        };
        let r = g.running.take().unwrap();
        match res {
            Ok(d) => g.ready.push_back(d),
            Err(e) => g.errors.push(format!("{}: {e}", r.label)),
        }
    }

    pub fn pop_ready(&self) -> Option<Done> {
        self.lock().ready.pop_front()
    }

    pub fn has_ready(&self) -> bool {
        !self.lock().ready.is_empty()
    }

    pub fn take_errors(&self) -> Vec<String> {
        std::mem::take(&mut self.lock().errors)
    }

    /// Lanza el siguiente video de la cola si no hay uno en curso. `budget_frames` es la memoria
    /// que le queda al proyecto para audio: se fija aquí, con los resultados anteriores ya aplicados.
    pub fn start_next(&self, budget_frames: usize) {
        let mut g = self.lock();
        if g.running.is_some() {
            return;
        }
        let Some(p) = g.queue.pop_front() else { return };
        let label = p.path.file_name().and_then(|n| n.to_str()).unwrap_or("video").to_string();
        let tools = match video::find_tools() {
            Ok(t) => t,
            Err(e) => {
                g.errors.push(e);
                g.queue.clear();
                return;
            }
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(AtomicUsize::new(0));
        let expected = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = channel();
        let (c, pr, ex) = (cancel.clone(), progress.clone(), expected.clone());
        std::thread::spawn(move || {
            let _ = tx.send(work(&tools, p, budget_frames, &c, &pr, &ex));
        });
        g.running = Some(Running { label, cancel, progress, expected, rx });
    }
}

fn work(tools: &video::Tools, p: Pending, budget: usize, cancel: &AtomicBool, progress: &Arc<AtomicUsize>, expected: &AtomicUsize) -> Result<Done, String> {
    let info = video::probe(tools, &p.path)?;
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelado".into());
    }
    let (mut audio, mut audio_note) = (None, String::new());
    if info.has_audio {
        let rate = super::project::SESSION_RATE;
        expected.store(((info.duration * rate as f64) as usize).max(1), Ordering::Relaxed);
        match video::extract_audio_ex(tools, &info.path, info.duration, rate, budget, cancel, progress) {
            Ok(a) => audio = Some(a),
            Err(_) if cancel.load(Ordering::Relaxed) => return Err("cancelado".into()),
            Err(e) => audio_note = format!(" · sin audio: {e}"),
        }
    } else {
        audio_note = " · el video no tiene audio".into();
    }
    Ok(Done { info, audio, audio_note, start: p.start, playhead: p.playhead })
}
