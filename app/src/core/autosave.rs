//! Autoguardado y recuperación tras un cierre inesperado (Issue #152).
//!
//! Cada ejecución escribe solo sus propios archivos en `%APPDATA%/LeonWave/autosave`:
//! `<id>.lock` (bloqueado mientras el programa vive), `<id>.lwx` (copia de la sesión) y
//! `<id>.<n>.toma` (la grabación en curso). Si al arrancar hay un juego cuyo candado está libre,
//! el programa que lo escribió terminó sin recogerlo: se ofrece recuperarlo.
//!
//! Los archivos del usuario no se tocan. Nada se borra de una: lo que deja de hacer falta va a
//! `autosave/_papelera`, con registro, y de ahí se elimina más tarde y con topes.

use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::audio_io::MAX_FRAMES;
use super::project::Project;
use super::samples::{SampleWriter, Samples};
use super::session;

/// Cada cuánto se guarda una copia si hubo cambios.
pub const INTERVAL_SECS: f64 = 60.0;

/// Copia del audio de una toma (versiones anteriores).
const TAKE_MAGIC: &[u8; 4] = b"LWT1";
/// Anotación de dónde está el WAV de una toma: el audio no se duplica.
const TAKE_REF: &[u8; 4] = b"LWT2";
const TRASH: &str = "_papelera";
const REGISTRY: &str = "registro.txt";
/// La papelera conserva a lo sumo estas entradas y estos bytes (la más nueva queda aunque los pase),
/// y nada por más de estos días.
const TRASH_KEEP: usize = 5;
const TRASH_DAYS: u64 = 7;
const TRASH_BYTES: u64 = 4 * 1024 * 1024 * 1024;
/// Freno: si de golpe hay más candidatos que esto, no se elimina nada.
const PURGE_BRAKE: usize = 20;

pub fn default_dir() -> PathBuf {
    crate::workspaces::config_dir().join("autosave")
}

fn epoch() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Id de una ejecución: solo dígitos y guiones (se valida antes de tocar nada con ese nombre).
fn valid_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_digit() || b == b'-')
}

/// ¿Es un archivo que este módulo crea?
fn own_file(name: &str) -> bool {
    let mut parts = name.split('.');
    let id = parts.next().unwrap_or("");
    let rest: Vec<&str> = parts.collect();
    valid_id(id)
        && match rest.as_slice() {
            ["lwx"] | ["lock"] | ["lwx", "tmp"] => true,
            [n, "toma"] => valid_id(n),
            _ => false,
        }
}

fn is_plain_file(p: &Path) -> bool {
    std::fs::symlink_metadata(p).map(|m| m.file_type().is_file()).unwrap_or(false)
}

/// Mueve a la papelera y aplica los topes enseguida: con el programa abierto no puede crecer sin fin.
fn to_trash(dir: &Path, id: &str, files: &[PathBuf]) -> Result<(), String> {
    move_to_trash(dir, id, files)?;
    purge(dir, epoch(), false);
    Ok(())
}

/// Mueve archivos propios a una entrada nueva de la papelera y la anota en el registro.
fn move_to_trash(dir: &Path, id: &str, files: &[PathBuf]) -> Result<(), String> {
    let files: Vec<&PathBuf> = files.iter().filter(|f| f.parent() == Some(dir) && f.file_name().and_then(|n| n.to_str()).map(own_file).unwrap_or(false) && is_plain_file(f)).collect();
    if files.is_empty() {
        return Ok(());
    }
    let io = |e: std::io::Error| format!("no se pudo mover a la papelera: {e}");
    let trash = dir.join(TRASH);
    std::fs::create_dir_all(&trash).map_err(io)?;
    let now = epoch();
    let name = (0..).map(|n| format!("{now}-{id}-{n}")).find(|n| !trash.join(n).exists()).unwrap_or_default();
    let entry = trash.join(&name);
    std::fs::create_dir(&entry).map_err(io)?;
    let mut reg = OpenOptions::new().create(true).append(true).open(trash.join(REGISTRY)).map_err(io)?;
    writeln!(reg, "{name}").map_err(io)?;
    for f in files {
        if let Some(n) = f.file_name() {
            std::fs::rename(f, entry.join(n)).map_err(io)?;
        }
    }
    Ok(())
}

/// Elimina de la papelera lo que pasó los topes. Solo entradas anotadas en el registro y, dentro,
/// solo archivos con nombre propio. Con `dry_run` dice qué haría. Devuelve el registro de lo hecho.
pub fn purge(dir: &Path, now: u64, dry_run: bool) -> Vec<String> {
    let trash = dir.join(TRASH);
    let Ok(text) = std::fs::read_to_string(trash.join(REGISTRY)) else { return vec![] };
    // (momento, nombre, bytes) de las entradas anotadas que siguen ahí.
    let mut entries: Vec<(u64, String, u64)> = text
        .lines()
        .filter(|n| valid_id(n))
        .filter_map(|n| {
            let p = trash.join(n);
            if !std::fs::symlink_metadata(&p).map(|m| m.file_type().is_dir()).unwrap_or(false) {
                return None;
            }
            let at = n.split('-').next()?.parse().ok()?;
            let bytes = std::fs::read_dir(&p).ok()?.flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum();
            Some((at, n.to_string(), bytes))
        })
        .collect();
    entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    entries.dedup_by(|a, b| a.1 == b.1);
    let mut kept: Vec<&str> = vec![];
    let mut total = 0u64;
    let mut doomed: Vec<String> = vec![];
    for (i, (at, name, bytes)) in entries.iter().enumerate() {
        total = total.saturating_add(*bytes);
        let old = now.saturating_sub(*at) > TRASH_DAYS * 86_400;
        if old || i >= TRASH_KEEP || (i > 0 && total > TRASH_BYTES) {
            doomed.push(name.clone());
        } else {
            kept.push(name);
        }
    }
    if doomed.len() > PURGE_BRAKE {
        return vec![format!("Papelera de autoguardado: {} entradas por eliminar, demasiadas; no se elimina nada ({})", doomed.len(), trash.display())];
    }
    let mut log = vec![];
    for name in &doomed {
        let entry = trash.join(name);
        if dry_run {
            log.push(format!("Se eliminaría {}", entry.display()));
            continue;
        }
        for f in std::fs::read_dir(&entry).into_iter().flatten().flatten() {
            let p = f.path();
            if p.file_name().and_then(|n| n.to_str()).map(own_file).unwrap_or(false) && is_plain_file(&p) {
                let _ = std::fs::remove_file(&p);
            }
        }
        // Solo se quita si quedó vacía: algo que el usuario haya puesto dentro se respeta.
        match std::fs::remove_dir(&entry) {
            Ok(()) => log.push(format!("Eliminado de la papelera de autoguardado: {name}")),
            Err(e) => {
                log.push(format!("No se eliminó {name}: {e}"));
                kept.push(name);
            }
        }
    }
    if !dry_run && !doomed.is_empty() {
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(trash.join("log.txt")) {
            for line in &log {
                let _ = writeln!(f, "{now} {line}");
            }
        }
        let text: String = kept.iter().map(|n| format!("{n}\n")).collect();
        let _ = std::fs::write(trash.join(REGISTRY), text);
    }
    log
}

fn lock_file(path: &Path) -> Option<File> {
    let f = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path).ok()?;
    f.try_lock().ok()?;
    Some(f)
}

pub struct Autosave {
    dir: PathBuf,
    id: String,
    lock: Option<File>,
    job: Option<JoinHandle<Result<(), String>>>,
    live: Vec<PathBuf>,
    takes: u32,
    /// Tomas terminadas que todavía no están en ninguna copia de la sesión.
    done: Vec<PathBuf>,
    /// Las que quedarán cubiertas cuando termine la copia en curso.
    covering: Vec<PathBuf>,
}

impl Autosave {
    pub fn start(dir: PathBuf) -> Result<Self, String> {
        std::fs::create_dir_all(&dir).map_err(|e| format!("no se pudo crear la carpeta de autoguardado: {e}"))?;
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let id = format!("{}-{}-{}", epoch(), std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        let lock = lock_file(&dir.join(format!("{id}.lock"))).ok_or("no se pudo bloquear el autoguardado")?;
        Ok(Self { dir, id, lock: Some(lock), job: None, live: vec![], takes: 0, done: vec![], covering: vec![] })
    }

    fn session_path(&self) -> PathBuf {
        self.dir.join(format!("{}.lwx", self.id))
    }

    /// ¿Hay una copia de la sesión escrita o escribiéndose?
    pub fn has_copy(&self) -> bool {
        self.job.is_some() || self.session_path().is_file()
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    /// Guarda una copia en otro hilo (el audio va compartido: copiar el proyecto es barato).
    pub fn request(&mut self, project: Project) -> bool {
        if self.job.is_some() {
            return false;
        }
        let path = self.session_path();
        self.covering = self.done.clone();
        self.job = std::thread::Builder::new().name("leonwave-autosave".into()).spawn(move || session::save(&path, &project)).ok();
        self.job.is_some()
    }

    /// Resultado de la copia, cuando terminó (sin esperar).
    pub fn poll(&mut self) -> Option<Result<(), String>> {
        if !self.job.as_ref()?.is_finished() {
            return None;
        }
        self.join()
    }

    fn join(&mut self) -> Option<Result<(), String>> {
        let res = self.job.take()?.join().unwrap_or_else(|_| Err("pánico al autoguardar".into()));
        let covered = std::mem::take(&mut self.covering);
        if res.is_ok() {
            self.done.retain(|p| !covered.contains(p));
            if let Err(e) = to_trash(&self.dir, &self.id, &covered) {
                return Some(Err(e));
            }
        }
        Some(res)
    }

    /// Anota los WAV de las tomas que se empiezan a grabar, para ofrecerlos si el programa se cierra mal.
    pub fn take_start(&mut self, wavs: &[PathBuf]) -> Result<(), String> {
        self.take_end();
        for wav in wavs {
            self.takes += 1;
            let path = self.dir.join(format!("{}.{}.toma", self.id, self.takes));
            let mut data = TAKE_REF.to_vec();
            data.extend(wav.to_str().ok_or("la ruta de la toma no se puede anotar")?.as_bytes());
            std::fs::write(&path, data).map_err(|e| e.to_string())?;
            self.live.push(path);
        }
        Ok(())
    }

    pub fn take_end(&mut self) {
        self.done.append(&mut self.live);
    }

    /// El trabajo quedó guardado (o el usuario lo descartó): la copia va a la papelera.
    pub fn retire(&mut self) -> Result<(), String> {
        self.join();
        // La toma que se está grabando no se toca.
        let mut files = std::mem::take(&mut self.done);
        files.push(self.session_path());
        to_trash(&self.dir, &self.id, &files)
    }

    /// Cierre normal del programa.
    pub fn close(mut self) -> Result<(), String> {
        self.take_end();
        self.retire()?;
        // El candado está vacío y lo creó esta ejecución.
        self.lock = None;
        let _ = std::fs::remove_file(self.dir.join(format!("{}.lock", self.id)));
        Ok(())
    }
}

/// Trabajo que dejó una ejecución que no terminó bien.
#[derive(Debug, Clone)]
pub struct Orphan {
    pub id: String,
    pub session: Option<PathBuf>,
    pub takes: Vec<PathBuf>,
    pub modified: SystemTime,
}

impl Orphan {
    fn files(&self, dir: &Path) -> Vec<PathBuf> {
        let mut v = self.takes.clone();
        v.extend(self.session.clone());
        v.push(dir.join(format!("{}.lwx.tmp", self.id)));
        v.push(dir.join(format!("{}.lock", self.id)));
        v
    }
}

/// Juegos sin dueño vivo que tengan algo que recuperar, el más reciente primero.
pub fn orphans(dir: &Path) -> Vec<Orphan> {
    let names: Vec<String> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| own_file(n)).collect();
    let mut out = vec![];
    for id in names.iter().filter_map(|n| n.strip_suffix(".lock")) {
        // Si no se puede bloquear, hay un LeonWave abierto usándolo.
        let Some(lock) = lock_file(&dir.join(format!("{id}.lock"))) else { continue };
        drop(lock);
        let session = Some(dir.join(format!("{id}.lwx"))).filter(|p| is_plain_file(p));
        let prefix = format!("{id}.");
        let mut takes: Vec<PathBuf> = names.iter().filter(|n| n.starts_with(&prefix) && n.ends_with(".toma")).map(|n| dir.join(n)).filter(|p| std::fs::metadata(p).map(|m| m.len() > 8).unwrap_or(false)).collect();
        takes.sort();
        if session.is_none() && takes.is_empty() {
            continue;
        }
        let modified = session.iter().chain(&takes).filter_map(|p| std::fs::metadata(p).ok()?.modified().ok()).max().unwrap_or(UNIX_EPOCH);
        out.push(Orphan { id: id.to_string(), session, takes, modified });
    }
    out.sort_by(|a, b| b.modified.cmp(&a.modified));
    out
}

fn read_take(path: &Path) -> Result<(u32, Samples, Option<Samples>), String> {
    let io = |e: std::io::Error| format!("no se pudo leer la toma: {e}");
    let f = File::open(path).map_err(io)?;
    let mut r = std::io::BufReader::new(f).take(8 + MAX_FRAMES as u64 * 8);
    let mut magic = [0u8; 4];
    r.read_exact(&mut magic).map_err(io)?;
    if &magic == TAKE_REF {
        let mut name = String::new();
        r.take(4096).read_to_string(&mut name).map_err(io)?;
        let wav = Path::new(&name);
        if !session::safe_source(wav) {
            return Err("toma dañada: ruta no permitida".into());
        }
        let d = super::audio_io::read(wav)?;
        return Ok((d.sample_rate, d.l, d.r));
    }
    let mut head = [0u8; 8];
    head[..4].copy_from_slice(&magic);
    r.read_exact(&mut head[4..]).map_err(io)?;
    let rate = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
    if &head[..4] != TAKE_MAGIC || !(8_000..=384_000).contains(&rate) {
        return Err("toma dañada".into());
    }
    // Una toma larga va a la copia de trabajo en disco, no a memoria.
    let (mut l, mut rr) = (SampleWriter::default(), SampleWriter::default());
    let mut frame = [0u8; 8];
    // Un cuadro a medias al final (corte en plena escritura) se ignora.
    while r.read_exact(&mut frame).is_ok() {
        let v = |b: &[u8]| Some(f32::from_le_bytes([b[0], b[1], b[2], b[3]])).filter(|x| x.is_finite()).unwrap_or(0.0);
        l.push(v(&frame[..4]));
        rr.push(v(&frame[4..]));
    }
    Ok((rate, l.finish(usize::MAX)?, Some(rr.finish(usize::MAX)?)))
}

/// Reconstruye el proyecto: la copia de la sesión más las tomas como medios nuevos.
pub fn load_orphan(o: &Orphan) -> Result<Project, String> {
    let mut p = match &o.session {
        Some(s) => session::load(s)?,
        None => Project::empty(),
    };
    let mut failed = None;
    for (n, take) in o.takes.iter().enumerate() {
        // Una toma ilegible no impide recuperar las demás.
        let (rate, l, r) = match read_take(take) {
            Ok(t) => t,
            Err(e) => {
                failed = Some(e);
                continue;
            }
        };
        if l.is_empty() {
            continue;
        }
        let id = p.alloc_id();
        let color = super::project::PALETTE[p.files.len() % super::project::PALETTE.len()];
        let mut f = super::project::AudioFile::new(id, &format!("Toma recuperada {}.wav", n + 1), color, rate, l, r);
        f.dirty = true;
        p.files.push(f);
    }
    if let Some(e) = failed.filter(|_| p.files.is_empty() && o.session.is_none()) {
        return Err(e);
    }
    Ok(p)
}

/// Manda un juego huérfano a la papelera (tras recuperarlo o si el usuario lo descarta).
pub fn discard(dir: &Path, o: &Orphan) -> Result<(), String> {
    if !valid_id(&o.id) {
        return Err("autoguardado inválido".into());
    }
    // Re-chequeo: que nadie lo haya tomado entretanto.
    let lock = lock_file(&dir.join(format!("{}.lock", o.id))).ok_or("lo está usando otro LeonWave")?;
    drop(lock);
    to_trash(dir, &o.id, &o.files(dir))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::project::AudioFile;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("leonwave-autosave-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn project() -> Project {
        let mut p = Project::empty();
        p.files.push(AudioFile::new(1, "voz", [1, 2, 3], 48_000, vec![0.5; 100], None));
        p
    }

    fn wait(a: &mut Autosave) {
        while a.busy() {
            if let Some(r) = a.poll() {
                r.unwrap();
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Simula un cierre forzado: se suelta el candado sin recoger nada.
    fn crash(mut a: Autosave) {
        a.join();
        a.live.clear();
    }

    /// Un WAV de toma con esas muestras, como el que deja la grabación.
    fn wav(d: &Path, rate: u32, l: &[f32], r: &[f32]) -> PathBuf {
        let mut t = crate::core::take_file::TakeFile::create(&d.join("tomas"), rate, true).unwrap();
        t.push(l, r).unwrap();
        t.finish().unwrap().path
    }

    #[test]
    fn tras_un_cierre_forzado_se_recuperan_sesion_y_toma() {
        let d = dir("crash");
        let mut a = Autosave::start(d.clone()).unwrap();
        assert!(a.request(project()));
        wait(&mut a);
        a.take_start(&[wav(&d, 44_100, &[0.1, 0.2, 0.3], &[-0.1, -0.2, -0.3])]).unwrap();
        // Con el programa vivo no se ofrece recuperar.
        assert!(orphans(&d).is_empty());
        crash(a);
        let o = orphans(&d);
        assert_eq!(o.len(), 1);
        let p = load_orphan(&o[0]).unwrap();
        assert_eq!(p.files.len(), 2);
        assert_eq!(p.files[1].sample_rate, 44_100);
        assert_eq!(*p.files[1].l, [0.1, 0.2, 0.3]);
        assert_eq!(*p.files[1].r, [-0.1, -0.2, -0.3]);
        discard(&d, &o[0]).unwrap();
        assert!(orphans(&d).is_empty());
        // Sigue en la papelera: nada se borró.
        assert_eq!(std::fs::read_dir(d.join(TRASH)).unwrap().flatten().filter(|e| e.path().is_dir()).count(), 1);
    }

    #[test]
    fn una_toma_cortada_a_media_escritura_se_recupera() {
        let d = dir("corte");
        let mut a = Autosave::start(d.clone()).unwrap();
        let path = wav(&d, 48_000, &[0.5], &[0.5]);
        a.take_start(std::slice::from_ref(&path)).unwrap();
        crash(a);
        OpenOptions::new().append(true).open(path).unwrap().write_all(&[1, 2, 3]).unwrap();
        let p = load_orphan(&orphans(&d)[0]).unwrap();
        assert_eq!(p.files[0].len(), 1);
    }

    #[test]
    fn el_cierre_normal_no_deja_nada_que_recuperar() {
        let d = dir("normal");
        let mut a = Autosave::start(d.clone()).unwrap();
        a.request(project());
        a.close().unwrap();
        assert!(orphans(&d).is_empty());
    }

    #[test]
    fn la_toma_se_retira_cuando_la_copia_de_la_sesion_la_cubre() {
        let d = dir("cubre");
        let mut a = Autosave::start(d.clone()).unwrap();
        a.take_start(&[wav(&d, 48_000, &[0.5], &[0.5])]).unwrap();
        a.take_end();
        a.request(project());
        wait(&mut a);
        crash(a);
        assert!(orphans(&d)[0].takes.is_empty());
    }

    #[test]
    fn la_papelera_solo_elimina_lo_anotado_y_respeta_los_topes() {
        let d = dir("papelera");
        let trash = d.join(TRASH);
        for i in 0..8 {
            let id = format!("{i}-1-0");
            std::fs::write(d.join(format!("{id}.lwx")), b"x").unwrap();
            move_to_trash(&d, &id, &[d.join(format!("{id}.lwx"))]).unwrap();
        }
        // Una carpeta que no está en el registro no se toca.
        std::fs::create_dir(trash.join("1-9-9")).unwrap();
        let dirs = || std::fs::read_dir(&trash).unwrap().flatten().filter(|e| e.path().is_dir()).count();
        assert_eq!(purge(&d, epoch(), true).len(), 3);
        assert_eq!(dirs(), 9, "el simulacro no borra");
        purge(&d, epoch(), false);
        assert_eq!(dirs(), TRASH_KEEP + 1);
        purge(&d, epoch() + 8 * 86_400, false);
        assert_eq!(dirs(), 1);
        assert!(trash.join("1-9-9").exists());
    }

    #[test]
    fn la_papelera_se_frena_si_hay_demasiados_candidatos() {
        let d = dir("freno");
        for i in 0..PURGE_BRAKE + TRASH_KEEP + 1 {
            let id = format!("{i}-1-0");
            std::fs::write(d.join(format!("{id}.lwx")), b"x").unwrap();
            move_to_trash(&d, &id, &[d.join(format!("{id}.lwx"))]).unwrap();
        }
        let log = purge(&d, epoch(), false);
        assert!(log[0].contains("no se elimina nada"), "{log:?}");
        assert_eq!(std::fs::read_dir(d.join(TRASH)).unwrap().flatten().filter(|e| e.path().is_dir()).count(), PURGE_BRAKE + TRASH_KEEP + 1);
    }

    #[test]
    fn la_papelera_no_crece_con_el_programa_abierto() {
        let d = dir("crece");
        let mut a = Autosave::start(d.clone()).unwrap();
        for _ in 0..PURGE_BRAKE + 10 {
            a.request(project());
            wait(&mut a);
            a.retire().unwrap();
        }
        assert_eq!(std::fs::read_dir(d.join(TRASH)).unwrap().flatten().filter(|e| e.path().is_dir()).count(), TRASH_KEEP);
    }

    #[test]
    fn no_mueve_archivos_ajenos() {
        let d = dir("ajenos");
        let mine = d.join("mi_cancion.lwx");
        std::fs::write(&mine, b"x").unwrap();
        to_trash(&d, "1-1-0", std::slice::from_ref(&mine)).unwrap();
        assert!(mine.exists());
    }
}
