//! Cachés derivados de los datos (picos para dibujar, análisis de addons).
//! Se invalidan solos por versión: nunca se calcula dos veces lo mismo.

use std::any::Any;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::dsp::{Peaks, PEAK_BLOCK};
use super::project::AudioFile;

const PEAK_MAGIC: &[u8; 4] = b"LWP1";

/// Carpeta donde se guardan los picos de los audios largos, para no recalcularlos al reabrirlos.
pub fn default_peak_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").or_else(|| std::env::var_os("XDG_CACHE_HOME")).map(|b| PathBuf::from(b).join("LeonWave").join("peaks"))
}

/// Nombre y cabecera de los picos de un audio largo que sigue siendo el de su archivo de origen.
/// Hay un archivo por origen: si el audio cambia, la cabecera no coincide y se sobrescribe.
fn peak_key(f: &AudioFile) -> Option<(String, Vec<u8>)> {
    let (l, r) = (f.l.origin()?, f.r.origin()?);
    if !f.l.on_disk() || l.missing || r.missing {
        return None;
    }
    let name = format!("{}|{}|{}", l.path.to_string_lossy(), l.channel, r.channel);
    let hash = name.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    let mtime = l.modified.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos() as u64).unwrap_or(0);
    let mut head = PEAK_MAGIC.to_vec();
    for v in [l.size, mtime, f.len() as u64] {
        head.extend(v.to_le_bytes());
    }
    Some((format!("{hash:016x}.pk"), head))
}

fn read_peaks(path: &Path, head: &[u8], f: &AudioFile) -> Option<Peaks> {
    let blocks = f.len().div_ceil(PEAK_BLOCK);
    let want = head.len() + blocks * 16;
    let file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() != want as u64 {
        return None;
    }
    let mut data = Vec::with_capacity(want);
    file.take(want as u64).read_to_end(&mut data).ok()?;
    if data.len() != want || !data.starts_with(head) {
        return None;
    }
    let mut vals = data[head.len()..].chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let mut take = || vals.by_ref().take(blocks).collect::<Vec<f32>>();
    let mut p = Peaks { version: f.version, len: f.len(), min_l: take(), max_l: take(), min_r: take(), max_r: take(), peak: 0.0 };
    p.peak = p.top();
    Some(p)
}

/// Se escribe aparte y se renombra: un cierre a medias no deja unos picos cortados.
fn write_peaks(path: &Path, head: &[u8], p: &Peaks) -> std::io::Result<()> {
    std::fs::create_dir_all(path.parent().unwrap_or(path))?;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut w = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
    w.write_all(head)?;
    for v in [&p.min_l, &p.max_l, &p.min_r, &p.max_r] {
        for x in v {
            w.write_all(&x.to_le_bytes())?;
        }
    }
    w.into_inner().map_err(|e| e.into_error())?;
    std::fs::rename(&tmp, path)
}

/// Picos desde el disco o calculados (y guardados si se puede: la caché nunca es obligatoria).
fn load_or_build(dir: Option<&Path>, f: &AudioFile) -> Peaks {
    let Some((path, head)) = dir.zip(peak_key(f)).map(|(d, (name, head))| (d.join(name), head)) else { return Peaks::build(f) };
    if let Some(p) = read_peaks(&path, &head, f) {
        return p;
    }
    let p = Peaks::build(f);
    let _ = write_peaks(&path, &head, &p);
    p
}

#[derive(Default)]
pub struct Caches {
    peaks: HashMap<u32, Peaks>,
    /// Carpeta de picos en disco; `None` = solo en memoria.
    pub peak_dir: Option<PathBuf>,
    any: HashMap<String, (u64, Arc<dyn Any + Send + Sync>)>,
}

impl Caches {
    /// Cachés de la aplicación: los picos de los audios largos también van a disco.
    pub fn with_disk() -> Self {
        Self { peak_dir: default_peak_dir(), ..Default::default() }
    }

    pub fn peaks(&mut self, f: &AudioFile) -> &Peaks {
        let e = self.peaks.entry(f.id).or_default();
        if e.version != f.version || e.min_l.is_empty() && f.len() > 0 {
            if e.version == f.version || e.min_l.is_empty() || !e.extend(f) {
                *e = load_or_build(self.peak_dir.as_deref(), f);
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
