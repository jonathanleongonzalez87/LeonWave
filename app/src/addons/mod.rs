//! Addons de la comunidad. Cada uno vive aislado en su archivo y solo usa `crate::api`.
//! Para graduarlo en el código fuente: mover el archivo a `core/modules/`, agregarlo a
//! `core_modules()` y declarar sus ids viejos como alias (ver ARCHITECTURE.md).

pub mod crash_lab;
pub mod disk;
pub mod host;
pub mod spectrum;
pub mod tones;

use std::sync::Arc;

use crate::api::Addon;

/// Addons activados la primera vez (con los permisos que declaran).
pub const DEFAULT_ENABLED: &[&str] = &["spectrum", "tones", "limpieza_voz"];

pub fn builtin() -> Vec<Arc<dyn Addon>> {
    vec![Arc::new(spectrum::Spectrum), Arc::new(tones::Tones), Arc::new(crash_lab::CrashLab)]
}
