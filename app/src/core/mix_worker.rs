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

use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};

use super::dsp::{mixdown_fx, mixdown_window, session_samples};
use super::fx::FxReport;
use super::project::{Project, SESSION_RATE};
use super::samples::Samples;

/// Segundos que se mezclan por delante del cabezal en la ventana.
pub const AHEAD: f64 = 2.0;
/// Fundido (s) al final de la ventana, hacia la mezcla anterior.
const SPLICE_FADE: f64 = 0.02;

/// Pre-roll de la ventana: lo que tardan en asentarse la reverberación de la escena y los efectos.
pub fn preroll(p: &Project) -> f64 {
    let rt = if p.spatial.enabled { p.spatial.env.rt60.iter().copied().fold(0.0f32, f32::max) as f64 } else { 0.0 };
    rt.clamp(0.5, 4.0)
}

pub struct MixJob {
    pub seq: u64,
    pub project: Project,
    pub playhead: f64,
    /// Última mezcla completa (para empalmar la ventana).
    pub base: Option<(Samples, Samples)>,
}

pub enum MixResult {
    /// La mezcla anterior con la ventana del cabezal ya actualizada.
    Partial { seq: u64, l: Vec<f32>, r: Vec<f32> },
    /// La sesión completa.
    Full { seq: u64, l: Vec<f32>, r: Vec<f32>, report: FxReport },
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
    loop {
        let first = match pending.take() {
            Some(j) => j,
            None => match jobs.recv() {
                Ok(j) => j,
                Err(_) => return,
            },
        };
        let Ok(job) = latest(first, &jobs) else { return };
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
    let sr = SESSION_RATE as f64;
    let pre = preroll(&job.project);
    let t0 = (job.playhead - pre).max(0.0);
    let (wl, wr, _) = mixdown_window(&job.project, t0, job.playhead - t0 + AHEAD);
    // Mismo inicio que `mixdown_window` (alineado a 32 muestras).
    let w0 = (t0 * sr) as usize / 32 * 32;
    let from = ((job.playhead * sr) as usize).max(w0).min(n);
    let end = (w0 + wl.len()).min(n);
    let (mut l, mut r) = (bl.to_vec(), br.to_vec());
    let fade = ((SPLICE_FADE * sr) as usize).min(end.saturating_sub(from));
    for o in from..end {
        // Al final de la ventana, fundido hacia la mezcla anterior (sin clic).
        let k = if o + fade >= end && fade > 0 { (end - o) as f32 / fade as f32 } else { 1.0 };
        l[o] = wl[o - w0] * k + l[o] * (1.0 - k);
        r[o] = wr[o - w0] * k + r[o] * (1.0 - k);
    }
    Some((l, r))
}
