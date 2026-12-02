//! Deshacer/rehacer por "memento": cada entrada guarda el proyecto anterior completo.
//! Es barato porque el audio está en `Arc` y solo se copia lo que un operador modificó.

use super::project::Project;

/// Pasos de deshacer guardados. El original no deja ver este número (ejecutable comprimido):
/// valor estimado; el prototipo HTML guardaba 15.
pub const UNDO_LIMIT: usize = 100;

pub struct Entry {
    pub label: String,
    pub before: Project,
    pub coalesce: Option<String>,
}

#[derive(Default)]
pub struct History {
    pub undo: Vec<Entry>,
    pub redo: Vec<Entry>,
}

impl History {
    /// Registra un cambio. Con la misma llave de "coalesce" (un arrastre de fader, por ejemplo)
    /// se conserva el estado de antes del primer movimiento: un solo paso de deshacer.
    pub fn push(&mut self, label: String, before: Project, coalesce: Option<String>) {
        self.redo.clear();
        if let (Some(k), Some(last)) = (&coalesce, self.undo.last()) {
            if last.coalesce.as_ref() == Some(k) {
                return;
            }
        }
        self.undo.push(Entry { label, before, coalesce });
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
    }

    pub fn undo(&mut self, current: &mut Project) -> Option<String> {
        let e = self.undo.pop()?;
        let now = std::mem::replace(current, e.before);
        self.redo.push(Entry { label: e.label.clone(), before: now, coalesce: None });
        Some(e.label)
    }

    pub fn redo(&mut self, current: &mut Project) -> Option<String> {
        let e = self.redo.pop()?;
        let now = std::mem::replace(current, e.before);
        self.undo.push(Entry { label: e.label.clone(), before: now, coalesce: None });
        Some(e.label)
    }
}
