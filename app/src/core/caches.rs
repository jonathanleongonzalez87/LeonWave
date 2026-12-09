//! Cachés derivados de los datos (picos para dibujar, análisis de addons).
//! Se invalidan solos por versión: nunca se calcula dos veces lo mismo.

use std::any::Any;
use std::collections::HashMap;
use std::sync::Arc;

use super::dsp::Peaks;
use super::project::AudioFile;

#[derive(Default)]
pub struct Caches {
    peaks: HashMap<u32, Peaks>,
    any: HashMap<String, (u64, Arc<dyn Any + Send + Sync>)>,
}

impl Caches {
    pub fn peaks(&mut self, f: &AudioFile) -> &Peaks {
        let e = self.peaks.entry(f.id).or_default();
        if e.version != f.version || e.min_l.is_empty() && f.len() > 0 {
            if e.version == f.version || e.min_l.is_empty() || !e.extend(f) {
                *e = Peaks::build(f);
            }
        }
        e
    }

    /// Caché genérico para addons: `key` + `version` -> valor.
    pub fn get_or<T: Any + Send + Sync>(&mut self, key: &str, version: u64, build: impl FnOnce() -> T) -> Arc<T> {
        if let Some((v, val)) = self.any.get(key) {
            if *v == version {
                if let Ok(t) = val.clone().downcast::<T>() {
                    return t;
                }
            }
        }
        let val = Arc::new(build());
        self.any.insert(key.to_string(), (version, val.clone()));
        val
    }
}
