//! La toma que se está grabando, escrita directo a un WAV estéreo de 32 bits flotante. La cabecera
//! se pone al día cada segundo: si el programa se cierra mal, el archivo se puede abrir igual.
//! Nunca pisa un archivo: cada toma es uno nuevo.

use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::samples::{Origin, SampleWriter, Samples};

/// Carpeta de las tomas: junto a la sesión; si aún no se guardó, en Documentos.
pub fn folder(session: Option<&Path>) -> Result<PathBuf, String> {
    match session.and_then(|s| Some((s.parent()?, s.file_stem()?.to_str()?))) {
        Some((dir, stem)) => Ok(dir.join(format!("{stem} - Grabaciones"))),
        None => documents().map(|d| d.join("LeonWave").join("Grabaciones")).ok_or_else(|| "no se encontró la carpeta Documentos: guarda la sesión antes de grabar".into()),
    }
}

/// La carpeta Documentos real (puede estar redirigida, por ejemplo a una carpeta sincronizada).
#[cfg(windows)]
fn documents() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_Documents, SHGetKnownFolderPath};
    let mut ptr: windows_sys::core::PWSTR = std::ptr::null_mut();
    // SAFETY: la función escribe un puntero a una cadena terminada en cero que hay que liberar.
    unsafe {
        let ok = SHGetKnownFolderPath(&FOLDERID_Documents, 0, std::ptr::null_mut(), &mut ptr) >= 0;
        let path = (ok && !ptr.is_null()).then(|| {
            let len = (0..).take_while(|&i| *ptr.add(i) != 0).count();
            PathBuf::from(std::ffi::OsString::from_wide(std::slice::from_raw_parts(ptr, len)))
        });
        CoTaskMemFree(ptr.cast());
        path
    }
}

#[cfg(not(windows))]
fn documents() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Documents"))
}

pub struct TakeFile {
    file: BufWriter<File>,
    pub path: PathBuf,
    rate: u32,
    frames: usize,
    patched: Instant,
    l: SampleWriter,
    r: SampleWriter,
}

fn header(rate: u32, frames: usize) -> [u8; 44] {
    let data = (frames * 8) as u32;
    let mut h = [0u8; 44];
    h[..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(36 + data).to_le_bytes());
    h[8..16].copy_from_slice(b"WAVEfmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&3u16.to_le_bytes()); // coma flotante
    h[22..24].copy_from_slice(&2u16.to_le_bytes());
    h[24..28].copy_from_slice(&rate.to_le_bytes());
    h[28..32].copy_from_slice(&(rate * 8).to_le_bytes());
    h[32..34].copy_from_slice(&8u16.to_le_bytes());
    h[34..36].copy_from_slice(&32u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..].copy_from_slice(&data.to_le_bytes());
    h
}

impl TakeFile {
    pub fn create(dir: &Path, rate: u32) -> Result<Self, String> {
        let io = |e: std::io::Error| format!("no se pudo crear el archivo de la toma en {}: {e}", dir.display());
        std::fs::create_dir_all(dir).map_err(io)?;
        for n in 1..10_000 {
            let path = dir.join(format!("Toma {n}.wav"));
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(f) => {
                    let mut file = BufWriter::with_capacity(1 << 16, f);
                    file.write_all(&header(rate, 0)).map_err(io)?;
                    return Ok(Self { file, path, rate, frames: 0, patched: Instant::now(), l: SampleWriter::default(), r: SampleWriter::default() });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(io(e)),
            }
        }
        Err("hay demasiadas tomas en la carpeta".into())
    }

    fn patch(&mut self) -> std::io::Result<()> {
        self.file.seek(SeekFrom::Start(0))?;
        self.file.write_all(&header(self.rate, self.frames))?;
        self.file.seek(SeekFrom::End(0))?;
        self.file.flush()
    }

    pub fn push(&mut self, l: &[f32], r: &[f32]) -> Result<(), String> {
        let io = |e: std::io::Error| format!("no se pudo escribir la toma: {e}");
        for (&a, &b) in l.iter().zip(r) {
            let fin = |v: f32| if v.is_finite() { v } else { 0.0 };
            let (a, b) = (fin(a), fin(b));
            let mut frame = [0u8; 8];
            frame[..4].copy_from_slice(&a.to_le_bytes());
            frame[4..].copy_from_slice(&b.to_le_bytes());
            self.file.write_all(&frame).map_err(io)?;
            self.frames += 1;
            self.l.push(a);
            self.r.push(b);
        }
        if self.patched.elapsed() >= Duration::from_secs(1) {
            self.patched = Instant::now();
            self.patch().map_err(io)?;
        }
        self.l.check()?;
        self.r.check()
    }

    /// Cierra el archivo y entrega sus muestras, enlazadas a él (la sesión lo referencia).
    pub fn finish(mut self) -> Result<(Samples, Samples, PathBuf), String> {
        let path = self.path.clone();
        let saved = |e: String| format!("{e}. Lo grabado está en {}", path.display());
        self.patch().map_err(|e| saved(format!("no se pudo cerrar la toma: {e}")))?;
        drop(self.file);
        let mut l = self.l.finish(usize::MAX).map_err(saved)?;
        let mut r = self.r.finish(usize::MAX).map_err(saved)?;
        if let Some(mut o) = Origin::of(&path) {
            o.stereo = true;
            l.set_origin(o.clone());
            o.channel = 1;
            r.set_origin(o);
        }
        Ok((l, r, path))
    }
}
