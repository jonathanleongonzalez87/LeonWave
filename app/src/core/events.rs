//! Bus de eventos y registro (consola). Los addons pueden suscribirse con `Registrar::on_event`.

use std::collections::VecDeque;
use std::time::Instant;

#[derive(Clone, Debug)]
pub enum Event {
    OpDone { id: String, label: String },
    OpFailed { id: String, error: String },
    AddonEnabled(String),
    AddonDisabled(String),
    AddonFault { id: String, error: String },
    AddonPromoted { id: String, to: String },
    Workspace(String),
    Undo(String),
    Redo(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LogKind {
    Info,
    Op,
    Warn,
    Error,
    Addon,
}

#[derive(Clone, Debug)]
pub struct LogEntry {
    pub t: f64,
    pub kind: LogKind,
    pub text: String,
}

pub struct EventLog {
    pub entries: VecDeque<LogEntry>,
    start: Instant,
}

pub const LOG_CAP: usize = 500;

impl Default for EventLog {
    fn default() -> Self {
        Self { entries: VecDeque::new(), start: Instant::now() }
    }
}

impl EventLog {
    pub fn push(&mut self, kind: LogKind, text: impl Into<String>) {
        let t = self.start.elapsed().as_secs_f64();
        self.entries.push_back(LogEntry { t, kind, text: text.into() });
        while self.entries.len() > LOG_CAP {
            self.entries.pop_front();
        }
    }
}
