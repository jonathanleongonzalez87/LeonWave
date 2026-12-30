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

/// Espacio libre que se exige para empezar a grabar y con el que se detiene la toma.
const START_FREE: u64 = 1 << 30;
const STOP_FREE: u64 = 1 << 29;

/// Bytes libres en el disco de `dir` (`None` si no se puede saber).
#[cfg(windows)]
fn free_space(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    // SAFETY: cadena terminada en cero y un solo dato de salida; los demás no se piden.
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(free)
}

#[cfg(not(windows))]
fn free_space(_: &Path) -> Option<u64> {
    None
}

/// ¿Queda menos de `min` en el disco de la toma o en el de la copia de trabajo?
fn short_of_space(dir: &Path, min: u64) -> bool {
    [dir, &std::env::temp_dir()].iter().any(|d| free_space(d).is_some_and(|f| f < min))
}

pub struct TakeFile {
    file: BufWriter<File>,
    pub path: PathBuf,
    rate: u32,
    channels: u16,
    frames: usize,
    patched: Instant,
    l: SampleWriter,
    r: SampleWriter,
}

/// Número de una toma a partir de su nombre: «Toma 3 - ….wav» o «Toma 3.wav».
fn take_number(name: &str) -> Option<u32> {
    let rest = name.strip_prefix("Toma ")?;
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    rest[..digits].parse().ok()
}

/// Fecha y hora locales para el nombre de la toma: «2026-12-30 14-05».
#[cfg(windows)]
fn stamp() -> String {
    // SAFETY: GetLocalTime solo escribe en la estructura que se le pasa.
    let t = unsafe {
        let mut t = std::mem::zeroed();
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t);
        t
    };
    format!("{:04}-{:02}-{:02} {:02}-{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute)
}

#[cfg(not(windows))]
fn stamp() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    format!("{secs}")
}

/// Archivos de toma que un paso de deshacer sacó de la sesión. No se borran: siguen en su carpeta.
pub fn removed_takes(before: &super::project::Project, after: &super::project::Project) -> Vec<PathBuf> {
    before
        .files
        .iter()
        .filter(|f| !after.files.iter().any(|a| a.id == f.id))
        .filter_map(|f| f.l.origin().map(|o| o.path.clone()))
        .filter(|p| p.parent().and_then(|d| d.file_name()).is_some_and(|n| n.to_string_lossy().ends_with("Grabaciones")))
        .collect()
}

fn header(rate: u32, channels: u16, frames: usize) -> [u8; 44] {
    let align = channels * 4;
    let data = (frames * align as usize) as u32;
    let mut h = [0u8; 44];
    h[..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(36 + data).to_le_bytes());
    h[8..16].copy_from_slice(b"WAVEfmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&3u16.to_le_bytes()); // coma flotante
    h[22..24].copy_from_slice(&channels.to_le_bytes());
    h[24..28].copy_from_slice(&rate.to_le_bytes());
    h[28..32].copy_from_slice(&(rate * align as u32).to_le_bytes());
    h[32..34].copy_from_slice(&align.to_le_bytes());
    h[34..36].copy_from_slice(&32u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..].copy_from_slice(&data.to_le_bytes());
    h
}

impl TakeFile {
    pub fn create(dir: &Path, rate: u32, stereo: bool) -> Result<Self, String> {
        let channels = if stereo { 2 } else { 1 };
        let io = |e: std::io::Error| format!("no se pudo crear el archivo de la toma en {}: {e}", dir.display());
        std::fs::create_dir_all(dir).map_err(io)?;
        if short_of_space(dir, START_FREE) {
            return Err("hay menos de 1 GB libre en el disco: libera espacio antes de grabar".into());
        }
        let date = stamp();
        // La numeración sigue a la mayor de la carpeta, sea de la fecha que sea.
        let first = std::fs::read_dir(dir).map_err(io)?.flatten().filter_map(|e| take_number(&e.file_name().to_string_lossy())).max().unwrap_or(0).saturating_add(1);
        for n in first..first.saturating_add(10_000) {
            let path = dir.join(format!("Toma {n} - {date}.wav"));
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(f) => {
                    let mut file = BufWriter::with_capacity(1 << 16, f);
                    file.write_all(&header(rate, channels, 0)).map_err(io)?;
                    return Ok(Self { file, path, rate, channels, frames: 0, patched: Instant::now(), l: SampleWriter::default(), r: SampleWriter::default() });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(io(e)),
            }
        }
        Err("hay demasiadas tomas en la carpeta".into())
    }

    fn patch(&mut self) -> std::io::Result<()> {
        self.file.seek(SeekFrom::Start(0))?;
        self.file.write_all(&header(self.rate, self.channels, self.frames))?;
        self.file.seek(SeekFrom::End(0))?;
        self.file.flush()
    }

    /// Con varias tomas a la vez, cada una se queda con menos audio en memoria antes de pasar al disco.
    pub fn share_memory(&mut self, parts: usize) {
        let limit = super::samples::SPILL_FRAMES / parts.max(1);
        self.l = SampleWriter::with_limit(limit);
        self.r = SampleWriter::with_limit(limit);
    }

    pub fn push(&mut self, l: &[f32], r: &[f32]) -> Result<(), String> {
        let io = |e: std::io::Error| format!("no se pudo escribir la toma: {e}");
        let fin = |v: f32| if v.is_finite() { v } else { 0.0 };
        let stereo = self.channels == 2;
        // En una toma mono `r` no se usa.
        let n = if stereo { l.len().min(r.len()) } else { l.len() };
        for i in 0..n {
            let a = fin(l[i]);
            self.file.write_all(&a.to_le_bytes()).map_err(io)?;
            self.l.push(a);
            if stereo {
                let b = fin(r[i]);
                self.file.write_all(&b.to_le_bytes()).map_err(io)?;
                self.r.push(b);
            }
            self.frames += 1;
        }
        if self.patched.elapsed() >= Duration::from_secs(1) {
            self.patched = Instant::now();
            self.patch().map_err(io)?;
            if self.path.parent().is_some_and(|d| short_of_space(d, STOP_FREE)) {
                return Err("queda poco espacio en el disco: se detiene la grabación".into());
            }
        }
        self.l.check()?;
        self.r.check()
    }

    /// Cierra el archivo y entrega sus muestras, enlazadas a él (la sesión lo referencia). Si algo
    /// falla pero el audio sigue disponible, se entrega igual con un aviso: la toma no se pierde.
    pub fn finish(mut self) -> Result<Finished, String> {
        let path = self.path.clone();
        let closed = self.patch();
        drop(self.file);
        let stereo = self.channels == 2;
        let copy = self.l.finish(usize::MAX).and_then(|l| if stereo { self.r.finish(usize::MAX).map(|r| (l, r)) } else { Ok((l.clone(), l)) });
        match (copy, closed) {
            (Ok((mut l, mut r)), Ok(())) => {
                if let Some(mut o) = Origin::of(&path) {
                    o.stereo = stereo;
                    l.set_origin(o.clone());
                    if stereo {
                        o.channel = 1;
                        r.set_origin(o);
                    } else {
                        r = l.clone();
                    }
                }
                Ok(Finished { l, r, path, warning: None })
            }
            // Sin enlace: la sesión llevará el audio dentro.
            (Ok((l, r)), Err(e)) => {
                let warning = Some(format!("No se pudo cerrar {}: {e}. La toma queda dentro de la sesión: guárdala.", path.display()));
                Ok(Finished { l, r, path, warning })
            }
            // Falló la copia de trabajo, pero el WAV está completo: se lee de él.
            (Err(e), Ok(())) => {
                let saved = |x: String| format!("{e}; {x}. Lo grabado está en {}", path.display());
                let d = super::audio_io::read(&path).map_err(saved)?;
                let r = d.r.unwrap_or_else(|| d.l.clone());
                Ok(Finished { l: d.l, r, path, warning: None })
            }
            (Err(e), Err(x)) => Err(format!("{e}; {x}. Lo grabado está en {}", path.display())),
        }
    }
}

/// Una toma cerrada.
pub struct Finished {
    pub l: Samples,
    pub r: Samples,
    pub path: PathBuf,
    pub warning: Option<String>,
}
