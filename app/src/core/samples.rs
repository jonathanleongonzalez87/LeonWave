//! Muestras de un canal de audio: en memoria, o en una copia de trabajo en disco (mapeada) cuando
//! el audio es largo. El resto del programa las ve siempre como `&[f32]`.
//!
//! La copia de trabajo vive en la carpeta temporal del sistema y se borra sola al soltar el audio
//! (en Windows, también si el programa se cierra mal).

use std::fs::File;
use std::io::{BufWriter, Write};
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::SystemTime;

/// Archivo del que salió un canal, mientras las muestras sigan siendo las que se leyeron de él: la
/// sesión puede apuntar al archivo en vez de guardar el audio dentro.
#[derive(Clone, Debug)]
pub struct Origin {
    pub path: PathBuf,
    /// 0 = izquierdo (o mono), 1 = derecho.
    pub channel: u8,
    pub stereo: bool,
    /// Tamaño y fecha al leerlo, para saber si después cambió.
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// No se encontró al abrir la sesión: las muestras son silencio de relleno.
    pub missing: bool,
    /// Huella de las muestras de este canal (se calcula al guardar la primera vez).
    pub hash: std::sync::OnceLock<u64>,
}

impl Origin {
    pub fn of(path: &Path) -> Option<Self> {
        let path = std::path::absolute(path).ok()?;
        let m = std::fs::metadata(&path).ok()?;
        Some(Self { path, channel: 0, stereo: false, size: m.len(), modified: m.modified().ok(), missing: false, hash: Default::default() })
    }
    /// ¿El archivo sigue igual que cuando se leyó?
    pub fn unchanged(&self) -> bool {
        std::fs::metadata(&self.path).is_ok_and(|m| m.is_file() && m.len() == self.size && m.modified().ok() == self.modified)
    }
}

/// Desde cuántas muestras por canal el audio va al disco (10 min a 48 kHz ≈ 110 MB en memoria).
pub const SPILL_FRAMES: usize = 28_800_000;

/// El orden importa: primero se suelta el mapa y después el archivo (que entonces se borra).
struct Disk {
    map: memmap2::Mmap,
    _file: File,
}

enum Data {
    Mem(Vec<f32>),
    Disk(Disk),
    /// Silencio de relleno: páginas en cero que casi no ocupan memoria.
    Silent(memmap2::Mmap),
}

impl Data {
    fn slice(&self) -> &[f32] {
        match self {
            Data::Mem(v) => v,
            // SAFETY: mapa anónimo de solo lectura, alineado a página y lleno de ceros.
            Data::Silent(m) => unsafe { std::slice::from_raw_parts(m.as_ptr().cast::<f32>(), m.len() / 4) },
            // SAFETY: el mapa empieza alineado a página, el archivo lo escribió `SampleWriter` con
            // f32 del mismo equipo y nadie más lo abre (es propio y se borra al cerrarse).
            Data::Disk(d) => unsafe { std::slice::from_raw_parts(d.map.as_ptr().cast::<f32>(), d.map.len() / 4) },
        }
    }
}

impl Clone for Data {
    /// Copiar (para editar) siempre deja el resultado en memoria.
    fn clone(&self) -> Self {
        Data::Mem(self.slice().to_vec())
    }
}

#[derive(Clone)]
pub struct Samples(Arc<Data>, Option<Arc<Origin>>);

impl Samples {
    pub fn from_vec(v: Vec<f32>) -> Self {
        Self(Arc::new(Data::Mem(v)), None)
    }
    /// `n` muestras en cero, para un archivo que falta.
    pub fn silent(n: usize) -> Result<Self, String> {
        if n == 0 {
            return Ok(Self::default());
        }
        let io = |e: std::io::Error| format!("no hay memoria para el audio que falta: {e}");
        let map = memmap2::MmapOptions::new().len(n * 4).map_anon().and_then(|m| m.make_read_only()).map_err(io)?;
        Ok(Self(Arc::new(Data::Silent(map)), None))
    }
    pub fn origin(&self) -> Option<&Origin> {
        self.1.as_deref()
    }
    /// Huella del contenido (estable entre versiones): dos audios distintos del mismo largo difieren.
    pub fn fingerprint(&self) -> u64 {
        const K: u64 = 0x9E37_79B9_7F4A_7C15;
        self.chunks(2).fold(self.len() as u64, |h, c| {
            let word = c[0].to_bits() as u64 | (c.get(1).map_or(0, |v| v.to_bits() as u64) << 32);
            (h.rotate_left(23) ^ word).wrapping_mul(K)
        })
    }
    /// La huella del canal según su origen: la anotada o, la primera vez, la de estas muestras.
    pub fn origin_hash(&self) -> Option<u64> {
        self.origin().map(|o| *o.hash.get_or_init(|| self.fingerprint()))
    }
    pub fn set_origin(&mut self, origin: Origin) {
        self.1 = Some(Arc::new(origin));
    }
    /// ¿Ambos apuntan al mismo buffer? (canales mono enlazados)
    pub fn ptr_eq(a: &Self, b: &Self) -> bool {
        Arc::ptr_eq(&a.0, &b.0)
    }
    /// ¿Vive fuera de la memoria del programa? (copia de trabajo o relleno)
    pub fn on_disk(&self) -> bool {
        !matches!(*self.0, Data::Mem(_))
    }
    /// Acceso mutable: si los datos se comparten (deshacer, reproducción) o están en disco, se copian
    /// antes a memoria.
    pub fn make_mut(&mut self) -> &mut Vec<f32> {
        // Lo que se edita deja de ser el contenido de su archivo de origen.
        self.1 = None;
        if self.on_disk() {
            self.0 = Arc::new(Data::clone(&self.0));
        }
        match Arc::make_mut(&mut self.0) {
            Data::Mem(v) => v,
            _ => unreachable!("se acaba de pasar a memoria"),
        }
    }
}

impl Default for Samples {
    fn default() -> Self {
        Self::from_vec(vec![])
    }
}

impl From<Vec<f32>> for Samples {
    fn from(v: Vec<f32>) -> Self {
        Self::from_vec(v)
    }
}

impl std::fmt::Debug for Samples {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Samples({})", self.len())
    }
}

impl Deref for Samples {
    type Target = [f32];
    fn deref(&self) -> &[f32] {
        self.0.slice()
    }
}

/// Archivo propio que desaparece al cerrarse.
fn scratch_file() -> std::io::Result<File> {
    static N: AtomicU32 = AtomicU32::new(0);
    let path = std::env::temp_dir().join(format!("leonwave-{}-{}.pcm", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let mut o = std::fs::OpenOptions::new();
    o.read(true).write(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_ATTRIBUTE_TEMPORARY y FILE_FLAG_DELETE_ON_CLOSE.
        o.custom_flags(0x0000_0100 | 0x0400_0000);
    }
    let file = o.open(&path)?;
    #[cfg(not(windows))]
    std::fs::remove_file(&path)?;
    Ok(file)
}

/// Junta muestras sin saber de antemano cuántas son: pasadas `limit`, siguen en disco.
pub struct SampleWriter {
    limit: usize,
    mem: Vec<f32>,
    disk: Option<BufWriter<File>>,
    len: usize,
    error: Option<std::io::Error>,
}

impl Default for SampleWriter {
    fn default() -> Self {
        Self::with_limit(SPILL_FRAMES)
    }
}

impl SampleWriter {
    pub fn with_limit(limit: usize) -> Self {
        Self { limit, mem: vec![], disk: None, len: 0, error: None }
    }

    /// Se esperan `n` muestras: se reserva en memoria, o el espacio en disco de una vez para que la
    /// falta de lugar se sepa al empezar.
    pub fn expect(&mut self, n: usize) {
        if n <= self.limit {
            self.mem.reserve_exact(n);
        } else if self.len == 0 && self.disk.is_none() {
            self.spill();
            if let Some(Err(e)) = self.disk.as_ref().map(|w| w.get_ref().set_len(n as u64 * 4)) {
                self.fail(e);
            }
        }
    }

    fn fail(&mut self, e: std::io::Error) {
        self.error.get_or_insert(e);
    }

    /// Error de disco pendiente: quien escribe mucho lo consulta por bloques para cortar pronto.
    pub fn check(&self) -> Result<(), String> {
        match &self.error {
            Some(e) => Err(format!("no se pudo guardar la copia de trabajo en disco: {e}")),
            None => Ok(()),
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub fn push(&mut self, v: f32) {
        self.len += 1;
        if self.error.is_some() {
            return;
        }
        match &mut self.disk {
            None => {
                self.mem.push(v);
                if self.mem.len() > self.limit {
                    self.spill();
                }
            }
            Some(w) => {
                if let Err(e) = w.write_all(&v.to_ne_bytes()) {
                    self.fail(e);
                }
            }
        }
    }

    #[cold]
    fn spill(&mut self) {
        let res = scratch_file().and_then(|f| {
            let mut w = BufWriter::with_capacity(1 << 20, f);
            for v in &self.mem {
                w.write_all(&v.to_ne_bytes())?;
            }
            Ok(w)
        });
        match res {
            Ok(w) => {
                self.disk = Some(w);
                self.mem = vec![];
            }
            Err(e) => {
                // Sin disco no se sigue en memoria: podría agotarla y cerrar el programa.
                self.mem = vec![];
                self.fail(e);
            }
        }
    }

    /// Entrega las primeras `keep` muestras (o todas si hay menos).
    pub fn finish(self, keep: usize) -> Result<Samples, String> {
        self.check()?;
        let io = |e: std::io::Error| format!("no se pudo guardar la copia de trabajo en disco: {e}");
        let keep = keep.min(self.len);
        match self.disk {
            None => {
                let mut v = self.mem;
                v.truncate(keep);
                Ok(Samples::from_vec(v))
            }
            Some(w) => {
                let file = w.into_inner().map_err(|e| io(e.into_error()))?;
                file.set_len(keep as u64 * 4).map_err(io)?;
                // SAFETY: archivo propio recién escrito, que nadie más modifica.
                let map = unsafe { memmap2::Mmap::map(&file) }.map_err(io)?;
                Ok(Samples(Arc::new(Data::Disk(Disk { map, _file: file })), None))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lo_largo_va_a_disco_y_se_lee_igual() {
        let mut w = SampleWriter::with_limit(1000);
        (0..5000).for_each(|i| w.push(i as f32));
        let mut s = w.finish(4000).unwrap();
        assert!(s.on_disk() && s.len() == 4000 && s[3999] == 3999.0);
        let other = s.clone();
        s.make_mut()[0] = 7.0;
        assert!(!s.on_disk() && s[0] == 7.0 && other[0] == 0.0 && other.on_disk());
    }

    #[test]
    fn el_espacio_reservado_se_recorta_al_largo_real() {
        let mut w = SampleWriter::with_limit(10);
        w.expect(10_000);
        (0..50).for_each(|i| w.push(i as f32));
        let s = w.finish(usize::MAX).unwrap();
        assert!(s.on_disk() && s.len() == 50 && s[49] == 49.0);
    }

    #[test]
    fn lo_corto_queda_en_memoria() {
        let mut w = SampleWriter::with_limit(1000);
        (0..1000).for_each(|i| w.push(i as f32));
        let s = w.finish(usize::MAX).unwrap();
        assert!(!s.on_disk() && s.len() == 1000);
    }
}
