//! Mezcla en segundo plano para la reproducción en Multipista: un cambio en plena reproducción
//! (mover una fuente de Odeón, un fader, un efecto) se oye en unos milisegundos y la interfaz no se
//! traba mientras se vuelve a mezclar la sesión.
//!
//! Cada pedido se resuelve en dos pasos:
//! 1. **Ventana:** se mezclan unos segundos alrededor del cabezal (con pre-roll para que efectos y
//!    reverberación lleguen en marcha) y se empalman en la última mezcla completa. Es lo que se oye
//!    de inmediato.
//! 2. **Completa:** la sesión entera, igual a la exportación. Reemplaza a la ventana en cuanto está.
//!
//! Si llega un pedido nuevo mientras tanto, gana el último: un arrastre no encola mezclas viejas.
//!
//! En una sesión larga (más de `LONG_MIX`) no se mezcla entera: solo un tramo de `BLOCK` segundos
//! alrededor del cabezal (Issue #1), y se pide el siguiente antes de que se acabe. Tras un cambio,
//! primero se empalma una ventana corta en el tramo que ya suena.

use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};

use super::dsp::{mixdown_fx, mixdown_window, session_samples};
use super::fx::FxReport;
use super::project::{Project, SESSION_RATE};
use super::samples::Samples;

/// Segundos que se mezclan por delante del cabezal en la ventana.
pub const AHEAD: f64 = 2.0;
/// Fundido (s) al final de la ventana, hacia la mezcla anterior.
const SPLICE_FADE: f64 = 0.02;

/// Desde este largo (muestras a 48 kHz, 10 min) se reproduce por tramos.
pub const LONG_MIX: usize = 10 * 60 * SESSION_RATE as usize;
/// Largo de cada tramo (s).
pub const BLOCK: f64 = 40.0;
/// Cuánto empieza antes del cabezal: retroceder unos segundos no corta el audio (s).
pub const BLOCK_LEAD: f64 = 8.0;
/// Tramo corto que se mezcla al dar a Play, para no hacer esperar a la interfaz (s).
const QUICK: f64 = 6.0;
/// Cuánto antes del final del tramo se pide el siguiente (s).
pub const BLOCK_MARGIN: f64 = 15.0;
/// Comienzo de la sesión que acompaña a cada tramo, para el bucle (s).
const HEAD: f64 = 5.0;
/// Pre-roll mínimo de un tramo (s): compresores, retardos y reverberación llegan en marcha.
const BLOCK_PREROLL: f64 = 5.0;

/// Un tramo de la mezcla listo para reproducir.
pub struct Block {
    pub l: Vec<f32>,
    pub r: Vec<f32>,
    /// Muestra de la sesión donde empieza.
    pub start: usize,
    /// Muestras de la sesión completa.
    pub total: usize,
    pub head: (Vec<f32>, Vec<f32>),
    pub report: FxReport,
}

impl Block {
    /// Instantes (s) que cubre.
    pub fn range(&self) -> (f64, f64) {
        let sr = SESSION_RATE as f64;
        (self.start as f64 / sr, (self.start + self.l.len()) as f64 / sr)
    }
}

/// El tramo alrededor de `playhead`.
pub fn block(p: &Project, playhead: f64) -> Block {
    block_from(p, (playhead - BLOCK_LEAD).max(0.0), BLOCK)
}

/// Unos segundos desde `playhead`, para empezar a sonar mientras llega el tramo entero.
pub fn quick_block(p: &Project, playhead: f64) -> Block {
    block_from(p, playhead.max(0.0), QUICK)
}

fn block_from(p: &Project, from: f64, dur: f64) -> Block {
    let sr = SESSION_RATE as f64;
    let total = session_samples(p);
    let t0 = (from - preroll(p).max(BLOCK_PREROLL)).max(0.0);
    let (mut l, mut r, report) = mixdown_window(p, t0, from - t0 + dur);
    let w0 = ((t0 * sr) as usize / 32 * 32).min(total);
    let start = ((from * sr) as usize).clamp(w0, w0 + l.len());
    l.drain(..start - w0);
    r.drain(..start - w0);
    let (hl, hr, _) = mixdown_window(p, 0.0, HEAD);
    Block { l, r, start, total, head: (hl, hr), report }
}

/// Pre-roll de la ventana: lo que tardan en asentarse la reverberación de la escena y los efectos.
pub fn preroll(p: &Project) -> f64 {
    let rt = if p.spatial.enabled { p.spatial.env.rt60.iter().copied().fold(0.0f32, f32::max) as f64 } else { 0.0 };
    // La reducción adaptativa necesita oír un rato antes para saber qué es ruido.
    let chains = p.tracks.iter().flat_map(|t| std::iter::once(&t.fx_slots).chain(t.clips.iter().map(|c| &c.fx_slots)));
    let adapts = std::iter::once(&p.fx_slots).chain(chains).flatten().any(|s| s.enabled && matches!(s.params, super::fx::FxParams::Adaptive(_)));
    // Y las repeticiones de lo que sonó antes tienen que estar ya en el aire.
    let chains = p.tracks.iter().flat_map(|t| std::iter::once(&t.fx_slots).chain(t.clips.iter().map(|c| &c.fx_slots)));
    let tail = std::iter::once(&p.fx_slots).chain(chains).map(|c| super::fx::tail_secs(c)).fold(0.0, f64::max);
    rt.clamp(0.5, 4.0).max(if adapts { super::denoise::ADAPT_WINDOW_S + 0.5 } else { 0.0 }).max(tail)
}

pub struct MixJob {
    pub seq: u64,
    pub project: Project,
    pub playhead: f64,
    /// Última mezcla completa (para empalmar la ventana).
    pub base: Option<(Samples, Samples)>,
    /// Sesión larga: solo el tramo del cabezal.
    pub blocks: bool,
}

pub enum MixResult {
    /// La mezcla anterior con la ventana del cabezal ya actualizada.
    Partial { seq: u64, l: Vec<f32>, r: Vec<f32> },
    /// La sesión completa.
    Full { seq: u64, l: Vec<f32>, r: Vec<f32>, report: FxReport },
    /// El tramo anterior de una sesión larga con la ventana del cabezal ya actualizada.
    BlockPartial { seq: u64, block: Block },
    /// Un tramo nuevo de una sesión larga.
    Block { seq: u64, block: Block },
}

pub struct MixWorker {
    tx: Sender<MixJob>,
    rx: Receiver<MixResult>,
}

impl MixWorker {
    pub fn spawn() -> Self {
        let (tx, jobs) = channel::<MixJob>();
        let (out, rx) = channel::<MixResult>();
        std::thread::Builder::new()
            .name("leonwave-mix".into())
            .spawn(move || run(jobs, out))
            .expect("hilo de mezcla");
        MixWorker { tx, rx }
    }
    pub fn request(&self, job: MixJob) {
        let _ = self.tx.send(job);
    }
    /// Resultados listos (sin esperar).
    pub fn poll(&self) -> Vec<MixResult> {
        self.rx.try_iter().collect()
    }
}

fn latest(first: MixJob, jobs: &Receiver<MixJob>) -> Result<MixJob, ()> {
    let mut job = first;
    loop {
        match jobs.try_recv() {
            Ok(j) => job = j,
            Err(TryRecvError::Empty) => return Ok(job),
            Err(TryRecvError::Disconnected) => return Err(()),
        }
    }
}

fn run(jobs: Receiver<MixJob>, out: Sender<MixResult>) {
    let mut pending: Option<MixJob> = None;
    // Último tramo entregado de una sesión larga.
    let mut last: Option<Block> = None;
    loop {
        let first = match pending.take() {
            Some(j) => j,
            None => match jobs.recv() {
                Ok(j) => j,
                Err(_) => return,
            },
        };
        let Ok(job) = latest(first, &jobs) else { return };
        if job.blocks {
            let partial = last.as_ref().filter(|b| b.total == session_samples(&job.project)).and_then(|b| {
                let (l, r, report) = splice(&job.project, job.playhead, &b.l, &b.r, b.start)?;
                Some(Block { l, r, start: b.start, total: b.total, head: b.head.clone(), report })
            });
            if let Some(block) = partial {
                if out.send(MixResult::BlockPartial { seq: job.seq, block }).is_err() {
                    return;
                }
                // Si ya hay otro pedido, el tramo entero de este quedaría viejo: se salta.
                match jobs.try_recv() {
                    Ok(j) => {
                        pending = Some(j);
                        continue;
                    }
                    Err(TryRecvError::Disconnected) => return,
                    Err(TryRecvError::Empty) => {}
                }
            }
            let b = block(&job.project, job.playhead);
            last = Some(Block { l: b.l.clone(), r: b.r.clone(), start: b.start, total: b.total, head: b.head.clone(), report: FxReport::default() });
            if out.send(MixResult::Block { seq: job.seq, block: b }).is_err() {
                return;
            }
            continue;
        }
        last = None;
        if let Some((l, r)) = window(&job) {
            if out.send(MixResult::Partial { seq: job.seq, l, r }).is_err() {
                return;
            }
        }
        // Si ya hay otro pedido, la mezcla completa de este quedaría vieja: se salta.
        match jobs.try_recv() {
            Ok(j) => {
                pending = Some(j);
                continue;
            }
            Err(TryRecvError::Disconnected) => return,
            Err(TryRecvError::Empty) => {}
        }
        let (l, r, report) = mixdown_fx(&job.project);
        if out.send(MixResult::Full { seq: job.seq, l, r, report }).is_err() {
            return;
        }
    }
}

/// La mezcla base con `[cabezal, cabezal + AHEAD]` vuelto a mezclar. `None` si no hay base o la
/// sesión cambió de largo (entonces solo sirve la mezcla completa).
pub fn window(job: &MixJob) -> Option<(Vec<f32>, Vec<f32>)> {
    let (bl, br) = job.base.as_ref()?;
    let n = session_samples(&job.project);
    if bl.len() != n || br.len() != n {
        return None;
    }
    let (l, r, _) = splice(&job.project, job.playhead, bl, br, 0)?;
    Some((l, r))
}

/// Vuelve a mezclar `[playhead, playhead + AHEAD]` y lo empalma en `bl`/`br`, que empiezan en la
/// muestra `start` de la sesión. `None` si el cabezal no cae ahí.
fn splice(p: &Project, playhead: f64, bl: &[f32], br: &[f32], start: usize) -> Option<(Vec<f32>, Vec<f32>, FxReport)> {
    let sr = SESSION_RATE as f64;
    let at = (playhead * sr) as usize;
    if at < start || at >= start + bl.len() {
        return None;
    }
    let t0 = (playhead - preroll(p)).max(0.0);
    let (wl, wr, report) = mixdown_window(p, t0, playhead - t0 + AHEAD);
    // Mismo inicio que `mixdown_window` (alineado a 32 muestras).
    let w0 = (t0 * sr) as usize / 32 * 32;
    let from = at.max(w0);
    let end = (w0 + wl.len()).min(start + bl.len());
    let (mut l, mut r) = (bl.to_vec(), br.to_vec());
    let fade = ((SPLICE_FADE * sr) as usize).min(end.saturating_sub(from));
    for o in from..end {
        // Al final de la ventana, fundido hacia la mezcla anterior (sin clic).
        let k = if o + fade >= end && fade > 0 { (end - o) as f32 / fade as f32 } else { 1.0 };
        let i = o - start;
        l[i] = wl[o - w0] * k + l[i] * (1.0 - k);
        r[i] = wr[o - w0] * k + r[i] * (1.0 - k);
    }
    Some((l, r, report))
}
