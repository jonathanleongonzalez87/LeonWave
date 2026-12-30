//! Video de referencia. Decisión de arquitectura (Issue #9): la decodificación se hace con
//! `ffmpeg`/`ffprobe` como PROCESOS EXTERNOS, nunca enlazados. Así LeonWave no hereda la licencia
//! LGPL/GPL de libav, el instalador no cambia de tamaño y un archivo malformado solo puede tumbar
//! el proceso hijo, no la aplicación. Los cuadros llegan como RGBA crudo por una tubería y se
//! muestran en una textura; el reloj maestro es el audio (el cabezal), no el video.

use super::samples::{SampleWriter, Samples};
use std::collections::VecDeque;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{sync_channel, Receiver};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Extensiones de contenedor aceptadas.
pub const VIDEO_EXTS: [&str; 8] = ["mp4", "mov", "m4v", "mkv", "mxf", "avi", "webm", "mpg"];
/// Ancho máximo de los cuadros que se decodifican para mostrar (la vista no necesita más).
pub const MAX_FRAME_W: u32 = 960;
/// Límites de cordura sobre lo que dice el archivo.
const MAX_DIM: u32 = 8_192;
/// Tope del cuadro decodificado: alto y total de píxeles.
const MAX_FRAME_H: u32 = 2_048;
const MAX_FRAME_PIXELS: u64 = 960 * 540 * 2;
/// Cuadros que el reproductor guarda por adelantado durante la reproducción.
const MAX_QUEUE: usize = 12;
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_PROBE_BYTES: u64 = 1024 * 1024;

pub fn is_video(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).map(|e| VIDEO_EXTS.contains(&e.to_ascii_lowercase().as_str())).unwrap_or(false)
}

#[derive(Clone, Debug)]
pub struct Tools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

fn exe_name(n: &str) -> String {
    if cfg!(windows) {
        format!("{n}.exe")
    } else {
        n.to_string()
    }
}

fn find_one(name: &str) -> Option<PathBuf> {
    let file = exe_name(name);
    // 1) Junto al ejecutable (versión distribuida con LeonWave)  2) en el PATH.
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())) {
        let c = dir.join(&file);
        if c.is_file() {
            return Some(c);
        }
    }
    std::env::var_os("PATH").and_then(|paths| std::env::split_paths(&paths).filter(|d| d.is_absolute()).map(|d| d.join(&file)).find(|c| c.is_file()))
}

pub fn find_tools() -> Result<Tools, String> {
    match (find_one("ffmpeg"), find_one("ffprobe")) {
        (Some(ffmpeg), Some(ffprobe)) => Ok(Tools { ffmpeg, ffprobe }),
        _ => Err("No encuentro ffmpeg y ffprobe. Instálalos (winget install Gyan.FFmpeg) o ponlos junto a leonwave.exe.".into()),
    }
}

fn command(exe: &Path) -> Command {
    let mut c = Command::new(exe);
    c.stdin(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: sin ventana de consola
    }
    c
}

/// Valida una ruta que llega de afuera: archivo real, extensión de video, nada de red (UNC).
pub fn validate_path(p: &Path) -> Result<PathBuf, String> {
    // Antes de tocar el disco: abrir una ruta de red haría que Windows envíe credenciales (NTLM) al servidor.
    let raw = p.to_string_lossy();
    if raw.starts_with(r"\\") || raw.starts_with("//") {
        return Err("no se admiten rutas de red (UNC) ni de dispositivo".into());
    }
    let canon = std::fs::canonicalize(p).map_err(|e| format!("no se pudo abrir el video: {e}"))?;
    let s = canon.to_string_lossy().to_string();
    if s.starts_with(r"\\?\UNC\") || s.starts_with(r"\\.\") {
        return Err("no se admiten rutas de red (UNC)".into());
    }
    // `canonicalize` antepone `\\?\` a las rutas con letra de unidad: se quita solo en ese caso.
    let s = match s.strip_prefix(r"\\?\") {
        Some(rest) if rest.len() >= 2 && rest.as_bytes()[1] == b':' => rest.to_string(),
        _ => s,
    };
    let path = PathBuf::from(&s);
    if !path.is_file() {
        return Err("la ruta no es un archivo".into());
    }
    if !is_video(&path) {
        return Err(format!("formato no admitido (usa {})", VIDEO_EXTS.join(", ")));
    }
    Ok(path)
}

#[derive(Clone, Debug, PartialEq)]
pub struct VideoInfo {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub duration: f64,
    pub codec: String,
    pub has_audio: bool,
}

impl VideoInfo {
    /// Cuadros que lo hacen pesado de decodificar para scrub fluido: conviene un proxy.
    pub fn needs_proxy(&self) -> bool {
        self.width > 1280 || matches!(self.codec.as_str(), "prores" | "dnxhd" | "hevc" | "h265" | "vc1" | "mpeg2video")
    }
}

/// «24000/1001» o «25» -> 23.976… / 25.
pub fn parse_rate(s: &str) -> Option<f64> {
    let (n, d) = match s.split_once('/') {
        Some((n, d)) => (n.trim().parse::<f64>().ok()?, d.trim().parse::<f64>().ok()?),
        None => (s.trim().parse::<f64>().ok()?, 1.0),
    };
    if d == 0.0 || n <= 0.0 {
        return None;
    }
    let r = n / d;
    (r.is_finite() && (1.0..=240.0).contains(&r)).then_some(r)
}

/// Interpreta la salida JSON de `ffprobe -show_streams -show_format`.
pub fn parse_probe(path: &Path, json: &str) -> Result<VideoInfo, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|_| "ffprobe devolvió datos ilegibles".to_string())?;
    let st = v["streams"].as_array().and_then(|a| a.iter().find(|s| s["codec_type"] == "video")).ok_or("el archivo no tiene pista de video")?;
    let w = st["width"].as_u64().unwrap_or(0) as u32;
    let h = st["height"].as_u64().unwrap_or(0) as u32;
    if w == 0 || h == 0 || w > MAX_DIM || h > MAX_DIM {
        return Err("dimensiones de video inválidas".into());
    }
    let fps = st["avg_frame_rate"].as_str().and_then(parse_rate).or_else(|| st["r_frame_rate"].as_str().and_then(parse_rate)).ok_or("no se pudo leer la tasa de cuadros")?;
    let dur = st["duration"].as_str().or_else(|| v["format"]["duration"].as_str()).and_then(|d| d.parse::<f64>().ok()).filter(|d| d.is_finite() && *d > 0.0).ok_or("no se pudo leer la duración")?;
    Ok(VideoInfo { path: path.to_path_buf(), width: w, height: h, fps, duration: dur, codec: st["codec_name"].as_str().unwrap_or("?").to_string(), has_audio: v["streams"].as_array().map(|a| a.iter().any(|s| s["codec_type"] == "audio")).unwrap_or(false) })
}

/// Ejecuta un proceso y devuelve su salida, con tope de tamaño y de tiempo.
fn run_capture(mut cmd: Command, timeout: Duration) -> Result<Vec<u8>, String> {
    let mut child = cmd.stdout(Stdio::piped()).spawn().map_err(|e| format!("no se pudo lanzar ffprobe: {e}"))?;
    let mut out = child.stdout.take().ok_or("sin salida")?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = (&mut out).take(MAX_PROBE_BYTES).read_to_end(&mut buf);
        buf
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                let buf = reader.join().unwrap_or_default();
                return if st.success() { Ok(buf) } else { Err("ffprobe no pudo leer el archivo (¿está dañado?)".into()) };
            }
            Ok(None) if start.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("ffprobe tardó demasiado y se canceló".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => return Err(e.to_string()),
        }
    }
}

pub fn probe(tools: &Tools, path: &Path) -> Result<VideoInfo, String> {
    let path = validate_path(path)?;
    let mut c = command(&tools.ffprobe);
    c.args(["-v", "error", "-protocol_whitelist", "file", "-print_format", "json", "-show_streams", "-show_format", "-i"]).arg(&path);
    let out = run_capture(c, PROBE_TIMEOUT)?;
    parse_probe(&path, &String::from_utf8_lossy(&out))
}

/// Tamaño de cuadro a decodificar: el del video, reducido a `MAX_FRAME_W` y con dimensiones pares.
pub fn frame_size(w: u32, h: u32) -> (u32, u32) {
    let (w, h) = (w.max(2) as u64, h.max(2) as u64);
    let mut ow = w.min(MAX_FRAME_W as u64);
    let mut oh = h * ow / w;
    // Un video muy alto y angosto no debe pasarse de alto ni de píxeles (memoria y textura de la GPU).
    if oh > MAX_FRAME_H as u64 {
        ow = ow * MAX_FRAME_H as u64 / oh;
        oh = MAX_FRAME_H as u64;
    }
    if ow * oh > MAX_FRAME_PIXELS {
        let k = (MAX_FRAME_PIXELS as f64 / (ow * oh) as f64).sqrt();
        ow = (ow as f64 * k) as u64;
        oh = (oh as f64 * k) as u64;
    }
    ((ow as u32).max(2) & !1, (oh as u32).max(2) & !1)
}

pub struct Frame {
    /// Posición en segundos dentro del video.
    pub pts: f64,
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}

/// Extrae el audio de un video como estéreo f32 a `rate` Hz, con ffmpeg externo.
/// Límites: tamaño según la duración declarada (más un margen) y tiempo máximo proporcional.
pub fn extract_audio(tools: &Tools, path: &Path, duration: f64, rate: u32, budget_frames: usize) -> Result<(Samples, Samples), String> {
    extract_audio_ex(tools, path, duration, rate, budget_frames, &AtomicBool::new(false), &Arc::new(AtomicUsize::new(0)))
}

/// Como `extract_audio`, con cancelación (mata ffmpeg) y progreso (cuadros de audio leídos).
pub fn extract_audio_ex(tools: &Tools, path: &Path, duration: f64, rate: u32, budget_frames: usize, cancel: &AtomicBool, progress: &Arc<AtomicUsize>) -> Result<(Samples, Samples), String> {
    let path = validate_path(path)?;
    // Tope por duración declarada y por la memoria que le queda al proyecto: se aplica mientras se lee.
    let max_frames = ((((duration + 2.0) * rate as f64) as u64) as usize).min(budget_frames);
    if max_frames == 0 {
        return Err("no hay memoria suficiente para el audio".into());
    }
    let mut c = command(&tools.ffmpeg);
    c.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-protocol_whitelist", "file", "-i"]).arg(&path);
    c.args(["-vn", "-sn", "-dn", "-ac", "2", "-ar"]).arg(rate.to_string()).args(["-f", "f32le", "-"]);
    let mut child = c.stdout(Stdio::piped()).spawn().map_err(|e| format!("no se pudo lanzar ffmpeg: {e}"))?;
    let mut out = child.stdout.take().ok_or("sin salida")?;
    // Se lee en bloques y se deentrelaza directo a L/R: no hay búfer intermedio del tamaño total.
    let prog = progress.clone();
    let reader = std::thread::spawn(move || {
        let (mut l, mut r) = (SampleWriter::default(), SampleWriter::default());
        let mut chunk = vec![0u8; 64 * 1024];
        let mut carry = 0usize;
        while l.len() < max_frames {
            let n = match out.read(&mut chunk[carry..]) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            let total = carry + n;
            let whole = total / 8 * 8;
            if l.check().is_err() || r.check().is_err() {
                break;
            }
            for f in chunk[..whole].chunks_exact(8) {
                if l.len() >= max_frames {
                    break;
                }
                let a = f32::from_le_bytes([f[0], f[1], f[2], f[3]]);
                let b = f32::from_le_bytes([f[4], f[5], f[6], f[7]]);
                l.push(if a.is_finite() { a } else { 0.0 });
                r.push(if b.is_finite() { b } else { 0.0 });
            }
            chunk.copy_within(whole..total, 0);
            carry = total - whole;
            prog.store(l.len(), Ordering::Relaxed);
        }
        Ok::<_, String>((l.finish(usize::MAX)?, r.finish(usize::MAX)?))
    });
    let limit = Duration::from_secs_f64((duration * 1.5 + 30.0).clamp(30.0, 600.0));
    let start = Instant::now();
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            return Err("importación cancelada".into());
        }
        match child.try_wait() {
            Ok(Some(st)) => {
                let (l, r) = reader.join().map_err(|_| "falló la lectura del audio del video".to_string())??;
                if !st.success() && l.is_empty() {
                    return Err("ffmpeg no pudo extraer el audio".into());
                }
                if l.is_empty() {
                    return Err("el video no tiene audio".into());
                }
                return Ok((l, r));
            }
            Ok(None) if start.elapsed() > limit => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("la extracción de audio tardó demasiado y se canceló".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e.to_string());
            }
        }
    }
}

/// Miniaturas repartidas a lo largo de todo el video, para dibujar el clip en la línea de tiempo.
/// Cada una salta directo a su instante: decodificar una película entera no termina a tiempo.
pub fn thumbnails(tools: &Tools, path: &Path, info: &VideoInfo, count: u32, height: u32) -> Result<Vec<Frame>, String> {
    let path = validate_path(path)?;
    let count = count.clamp(1, 64);
    let h = height.clamp(16, 128) & !1;
    let w = ((h as u64 * info.width as u64 / info.height.max(1) as u64) as u32).clamp(16, 512) & !1;
    let frame_bytes = w as usize * h as usize * 4;
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut got: Vec<Option<Vec<u8>>> = vec![];
    for i in 0..count {
        let at = info.duration.max(0.0) * i as f64 / count as f64;
        let mut c = command(&tools.ffmpeg);
        c.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-protocol_whitelist", "file", "-ss"]).arg(format!("{at:.3}")).arg("-i").arg(&path);
        c.args(["-an", "-sn", "-dn", "-frames:v", "1", "-vf"]).arg(format!("scale={w}:{h}:flags=fast_bilinear"));
        c.args(["-f", "rawvideo", "-pix_fmt", "rgba", "-"]);
        let mut child = c.stdout(Stdio::piped()).spawn().map_err(|e| format!("no se pudo lanzar ffmpeg: {e}"))?;
        let mut out = child.stdout.take().ok_or("sin salida")?;
        let reader = std::thread::spawn(move || {
            let mut buf = vec![0u8; frame_bytes];
            out.read_exact(&mut buf).ok().map(|_| buf)
        });
        while let Ok(None) = child.try_wait() {
            if Instant::now() > deadline {
                let _ = child.kill();
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = child.wait();
        got.push(reader.join().unwrap_or(None));
        if Instant::now() > deadline {
            break;
        }
    }
    // Cada hueco repite la anterior, para que las demás no se corran de su sitio.
    let Some(mut last) = got.iter().flatten().next().cloned() else {
        return Err("no se pudieron generar las miniaturas".into());
    };
    got.resize(count as usize, None);
    Ok(got
        .into_iter()
        .enumerate()
        .map(|(i, f)| {
            if let Some(f) = f {
                last = f;
            }
            Frame { pts: i as f64, w: w as usize, h: h as usize, rgba: last.clone() }
        })
        .collect())
}

/// Una ejecución de ffmpeg que entrega cuadros RGBA a la tasa del video desde `start`.
/// Al soltarla se mata el proceso: nunca queda un ffmpeg huérfano.
pub struct FrameStream {
    child: Child,
    pub rx: Receiver<Frame>,
    pub start: f64,
    pub w: u32,
    pub h: u32,
}

impl FrameStream {
    /// `count = Some(1)` pide un solo cuadro (scrub); `None`, un flujo continuo (reproducción).
    pub fn start(tools: &Tools, path: &Path, from: f64, fps: f64, size: (u32, u32), count: Option<u32>) -> Result<Self, String> {
        let (w, h) = size;
        let mut c = command(&tools.ffmpeg);
        c.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-protocol_whitelist", "file", "-ss"]).arg(format!("{:.4}", from.max(0.0))).arg("-i").arg(path);
        c.args(["-an", "-sn", "-dn", "-vf"]).arg(format!("scale={w}:{h}:flags=fast_bilinear")).arg("-r").arg(format!("{fps:.5}"));
        if let Some(n) = count {
            c.arg("-frames:v").arg(n.to_string());
        }
        c.args(["-f", "rawvideo", "-pix_fmt", "rgba", "-"]);
        let mut child = c.stdout(Stdio::piped()).spawn().map_err(|e| format!("no se pudo lanzar ffmpeg: {e}"))?;
        let mut out = child.stdout.take().ok_or("sin salida")?;
        let (tx, rx) = sync_channel::<Frame>(6);
        let frame_bytes = w as usize * h as usize * 4;
        std::thread::spawn(move || {
            let mut n = 0u64;
            loop {
                let mut buf = vec![0u8; frame_bytes];
                if out.read_exact(&mut buf).is_err() {
                    break;
                }
                let f = Frame { pts: from.max(0.0) + n as f64 / fps, w: w as usize, h: h as usize, rgba: buf };
                n += 1;
                if tx.send(f).is_err() {
                    break;
                }
            }
        });
        Ok(Self { child, rx, start: from, w, h })
    }
}

impl Drop for FrameStream {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// ---------------------------------------------------------------------------------------------
// Proxy ligero para videos pesados
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum ProxyState {
    Idle,
    Building,
    Ready(PathBuf),
    Failed(String),
}

fn fnv1a(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3))
}

fn cache_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).or_else(|| std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from)).unwrap_or_else(std::env::temp_dir);
    base.join("LeonWave").join("proxies")
}

/// Ruta del proxy de un video: depende de su ruta, tamaño y fecha, así que cambia si el archivo cambia.
pub fn proxy_path(path: &Path) -> PathBuf {
    let meta = std::fs::metadata(path).ok();
    let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
    let mtime = meta.and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
    let key = format!("{}|{size}|{mtime}", path.to_string_lossy());
    cache_dir().join(format!("{:016x}.mp4", fnv1a(key.as_bytes())))
}

/// Proxies que se están generando en este proceso: evita dos ffmpeg escribiendo el mismo archivo.
static BUILDING: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Al soltarlo (cerrar el video, cambiar de sesión, salir) cancela la generación del proxy.
pub struct CancelOnDrop(Arc<std::sync::atomic::AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

fn build_proxy(tools: &Tools, info: &VideoInfo, out: &Path, cancel: &std::sync::atomic::AtomicBool) -> Result<PathBuf, String> {
    let dir = out.parent().ok_or("sin carpeta de caché")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("no se pudo crear la caché: {e}"))?;
    // Temporal propio de este proceso: nunca se pisa con otro.
    let tmp = out.with_extension(format!("{}.tmp.mp4", std::process::id()));
    let mut c = command(&tools.ffmpeg);
    c.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-protocol_whitelist", "file", "-i"]).arg(&info.path);
    c.args(["-an", "-sn", "-dn", "-vf", "scale=-2:540", "-c:v", "libx264", "-threads", "2", "-preset", "veryfast", "-crf", "28", "-g", "12", "-keyint_min", "12", "-pix_fmt", "yuv420p", "-movflags", "+faststart"]).arg(&tmp);
    let mut child = c.spawn().map_err(|e| format!("no se pudo lanzar ffmpeg: {e}"))?;
    // Tope de tiempo proporcional a la duración (entre 1 min y 2 h).
    let limit = Duration::from_secs_f64((info.duration * 6.0).clamp(60.0, 7200.0));
    let start = Instant::now();
    let fail = |child: &mut Child, msg: &str| -> Result<PathBuf, String> {
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_file(&tmp);
        Err(msg.to_string())
    };
    loop {
        match child.try_wait() {
            Ok(Some(st)) if st.success() => break,
            Ok(Some(_)) => return fail(&mut child, "ffmpeg no pudo crear el proxy"),
            Ok(None) if cancel.load(Ordering::Relaxed) => return fail(&mut child, "proxy cancelado"),
            Ok(None) if start.elapsed() > limit => return fail(&mut child, "el proxy tardó demasiado y se canceló"),
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return fail(&mut child, &e.to_string()),
        }
    }
    std::fs::rename(&tmp, out).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })?;
    Ok(out.to_path_buf())
}

/// Genera (o reutiliza) el proxy en segundo plano: 540p, GOP corto, sin audio. El original nunca se toca.
pub fn ensure_proxy(tools: Tools, info: VideoInfo) -> (Arc<Mutex<ProxyState>>, CancelOnDrop) {
    use std::sync::atomic::{AtomicBool, Ordering};
    let state = Arc::new(Mutex::new(ProxyState::Idle));
    let cancel = Arc::new(AtomicBool::new(false));
    let guard = CancelOnDrop(cancel.clone());
    if !info.needs_proxy() {
        return (state, guard);
    }
    let out = proxy_path(&info.path);
    if out.is_file() {
        *state.lock().unwrap() = ProxyState::Ready(out);
        return (state, guard);
    }
    *state.lock().unwrap() = ProxyState::Building;
    let st = state.clone();
    std::thread::spawn(move || {
        let first = {
            let mut b = BUILDING.lock().unwrap();
            if b.contains(&out) {
                false
            } else {
                b.push(out.clone());
                true
            }
        };
        let result = if first {
            let r = build_proxy(&tools, &info, &out, &cancel);
            BUILDING.lock().unwrap().retain(|p| p != &out);
            r
        } else {
            // Otro reproductor ya lo está generando: se espera su resultado.
            loop {
                if out.is_file() {
                    break Ok(out.clone());
                }
                if cancel.load(Ordering::Relaxed) {
                    break Err("proxy cancelado".to_string());
                }
                if !BUILDING.lock().unwrap().contains(&out) {
                    break if out.is_file() { Ok(out.clone()) } else { Err("no se pudo crear el proxy".to_string()) };
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        };
        *st.lock().unwrap() = match result {
            Ok(p) => ProxyState::Ready(p),
            Err(e) => ProxyState::Failed(e),
        };
    });
    (state, guard)
}

// ---------------------------------------------------------------------------------------------
// Reproductor: elige qué cuadro mostrar según el cabezal
// ---------------------------------------------------------------------------------------------

pub struct Player {
    pub info: VideoInfo,
    tools: Tools,
    pub proxy: Arc<Mutex<ProxyState>>,
    _proxy_job: CancelOnDrop,
    stream: Option<FrameStream>,
    /// Cuadros ya recibidos que aún no les toca (pts > cabezal), en orden. Nunca se descartan por llegar antes.
    queue: VecDeque<Frame>,
    /// Inicio del flujo actual y pts más nuevo recibido (para detectar saltos, no retrasos de arranque).
    stream_from: f64,
    newest: f64,
    pub current: Option<Frame>,
    last_spawn: Instant,
    /// Cuadro pedido por el último arranque (evita relanzar ffmpeg por el mismo cuadro).
    requested: i64,
    requested_playing: bool,
    pub error: Option<String>,
}

impl Player {
    pub fn new(tools: Tools, info: VideoInfo) -> Self {
        let (proxy, _proxy_job) = ensure_proxy(tools.clone(), info.clone());
        Self { info, tools, proxy, _proxy_job, stream: None, queue: VecDeque::new(), stream_from: 0.0, newest: 0.0, current: None, last_spawn: Instant::now() - Duration::from_secs(1), requested: i64::MIN, requested_playing: false, error: None }
    }

    fn source(&self) -> PathBuf {
        match &*self.proxy.lock().unwrap() {
            ProxyState::Ready(p) => p.clone(),
            _ => self.info.path.clone(),
        }
    }

    pub fn frame_index(&self, t: f64) -> i64 {
        (t.max(0.0) * self.info.fps + 1e-6).floor() as i64
    }

    fn spawn(&mut self, from: f64, playing: bool) {
        let size = frame_size(self.info.width, self.info.height);
        self.queue.clear();
        self.stream_from = from;
        self.newest = from;
        self.stream = None; // mata el proceso anterior
        match FrameStream::start(&self.tools, &self.source(), from, self.info.fps, size, if playing { None } else { Some(1) }) {
            Ok(s) => self.stream = Some(s),
            Err(e) => self.error = Some(e),
        }
        self.last_spawn = Instant::now();
        self.requested = self.frame_index(from);
        self.requested_playing = playing;
    }

    /// Se llama cada cuadro de interfaz con el cabezal (segundos del video). Devuelve true si hay un cuadro nuevo.
    /// Nunca bloquea: ffmpeg trabaja en otro proceso y aquí solo se recogen los cuadros ya listos.
    pub fn update(&mut self, t: f64, playing: bool) -> bool {
        let t = t.clamp(0.0, self.info.duration);
        let want = self.frame_index(t);
        let mut changed = false;
        if playing {
            // Recoger lo que haya llegado sin perder ninguno: lo que aún no toca espera en la cola
            // (la tubería acotada frena a ffmpeg, así que nunca crece sin límite).
            if let Some(s) = &self.stream {
                while self.queue.len() < MAX_QUEUE {
                    match s.rx.try_recv() {
                        Ok(f) => {
                            self.newest = self.newest.max(f.pts);
                            self.queue.push_back(f);
                        }
                        Err(_) => break,
                    }
                }
            }
            // Mostrar el último cuadro cuyo instante ya pasó; si vamos tarde, se saltan los viejos.
            let limit = t + 0.5 / self.info.fps;
            while self.queue.front().is_some_and(|f| f.pts <= limit) {
                self.current = self.queue.pop_front();
                changed = true;
            }
            // Reiniciar solo ante un salto del cabezal (atrás, o muy por delante de lo recibido) o sin flujo.
            // Que el arranque de ffmpeg tarde un poco NO cuenta como salto.
            let cur = self.current.as_ref().map(|f| f.pts).unwrap_or(self.stream_from);
            let stale = self.stream.is_none() || t < self.stream_from - 0.1 || t < cur - 0.1 || t > self.newest + 1.5;
            if (stale || !self.requested_playing) && self.last_spawn.elapsed() > Duration::from_millis(80) {
                self.spawn(t, true);
            }
        } else {
            let mut last = None;
            if let Some(s) = &self.stream {
                while let Ok(f) = s.rx.try_recv() {
                    last = Some(f);
                }
            }
            if let Some(f) = last {
                self.current = Some(f);
                changed = true;
            }
            let have = self.current.as_ref().map(|f| self.frame_index(f.pts + 1e-6)) == Some(want);
            if !have && (self.requested != want || self.requested_playing) && self.last_spawn.elapsed() > Duration::from_millis(40) {
                self.spawn(self.info.fps.recip() * want as f64, false);
            }
        }
        changed
    }

    /// ¿Sigue esperando un cuadro (para seguir repintando)?
    pub fn busy(&self) -> bool {
        self.stream.is_some() || matches!(*self.proxy.lock().unwrap(), ProxyState::Building)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tasas_de_cuadros() {
        assert!((parse_rate("24000/1001").unwrap() - 23.976).abs() < 0.001);
        assert_eq!(parse_rate("25"), Some(25.0));
        assert_eq!(parse_rate("30/1"), Some(30.0));
        assert_eq!(parse_rate("0/0"), None);
        assert_eq!(parse_rate("1000000/1"), None);
        assert_eq!(parse_rate("hola"), None);
    }

    #[test]
    fn lee_la_salida_de_ffprobe() {
        let json = r#"{"streams":[{"codec_type":"audio"},{"codec_type":"video","codec_name":"h264","width":1920,"height":1080,"avg_frame_rate":"24000/1001","duration":"12.5"}],"format":{"duration":"12.6"}}"#;
        let i = parse_probe(Path::new("a.mp4"), json).unwrap();
        assert_eq!((i.width, i.height, i.codec.as_str()), (1920, 1080, "h264"));
        assert!((i.fps - 23.976).abs() < 0.001 && (i.duration - 12.5).abs() < 1e-9);
        assert!(i.needs_proxy());
        // Duración desde el contenedor cuando la pista no la trae.
        let json = r#"{"streams":[{"codec_type":"video","codec_name":"h264","width":640,"height":360,"r_frame_rate":"25/1"}],"format":{"duration":"3.0"}}"#;
        let i = parse_probe(Path::new("a.mp4"), json).unwrap();
        assert_eq!(i.duration, 3.0);
        assert!(!i.needs_proxy());
    }

    #[test]
    fn rechaza_probe_invalido() {
        let p = Path::new("a.mp4");
        assert!(parse_probe(p, "no es json").is_err());
        assert!(parse_probe(p, r#"{"streams":[{"codec_type":"audio"}]}"#).is_err());
        assert!(parse_probe(p, r#"{"streams":[{"codec_type":"video","width":99999,"height":10,"avg_frame_rate":"25/1","duration":"1"}]}"#).is_err());
        assert!(parse_probe(p, r#"{"streams":[{"codec_type":"video","width":100,"height":10,"avg_frame_rate":"25/1"}]}"#).is_err());
    }

    #[test]
    fn tamano_de_cuadro_par_y_acotado() {
        assert_eq!(frame_size(1920, 1080), (960, 540));
        assert_eq!(frame_size(641, 361), (640, 360));
        let (w, h) = frame_size(100, 100);
        assert!(w % 2 == 0 && h % 2 == 0);
    }

    #[test]
    fn cuadros_extremos_quedan_acotados() {
        for (w, h) in [(960u32, 8192u32), (8192, 8192), (8192, 100), (2, 8192), (3840, 2160)] {
            let (ow, oh) = frame_size(w, h);
            assert!(ow >= 2 && oh >= 2 && ow % 2 == 0 && oh % 2 == 0, "{w}x{h} -> {ow}x{oh}");
            assert!(oh <= MAX_FRAME_H && ow <= MAX_FRAME_W && ow as u64 * oh as u64 <= MAX_FRAME_PIXELS, "{w}x{h} -> {ow}x{oh}");
        }
    }

    #[test]
    fn rechaza_rutas_de_red_antes_de_tocar_el_disco() {
        for p in [r"\\srv\share\a.mp4", "//srv/share/a.mp4", r"\\?\UNC\srv\share\a.mp4", r"\\.\pipe\x.mp4"] {
            let e = validate_path(Path::new(p)).unwrap_err();
            assert!(e.contains("red") || e.contains("dispositivo"), "{p}: {e}");
        }
    }

    // Soltar el reproductor cancela el proxy: no queda ffmpeg huérfano ni archivo temporal.
    #[test]
    fn soltar_el_reproductor_cancela_el_proxy() {
        let Ok(tools) = find_tools() else { return };
        let d = std::env::temp_dir().join("lw_video_cancel");
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("pesado.mp4");
        let ok = Command::new(&tools.ffmpeg).args(["-y", "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=1920x1080:rate=30:duration=60", "-pix_fmt", "yuv420p", "-preset", "ultrafast"]).arg(&f).status().map(|s| s.success()).unwrap_or(false);
        assert!(ok);
        let info = probe(&tools, &f).unwrap();
        let out = proxy_path(&info.path);
        let _ = std::fs::remove_file(&out);
        let p = Player::new(tools.clone(), info);
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!(*p.proxy.lock().unwrap(), ProxyState::Building);
        drop(p);
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(5) && BUILDING.lock().unwrap().contains(&out) {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!BUILDING.lock().unwrap().contains(&out), "el proxy siguió generándose");
        assert!(!out.is_file());
        let left: Vec<_> = std::fs::read_dir(out.parent().unwrap()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains(".tmp.")).collect();
        assert!(left.is_empty(), "quedaron temporales: {left:?}");
    }

    #[test]
    fn valida_rutas() {
        assert!(validate_path(Path::new("no_existe.mp4")).is_err());
        let d = std::env::temp_dir().join("lw_video_test");
        std::fs::create_dir_all(&d).unwrap();
        let txt = d.join("a.txt");
        std::fs::write(&txt, b"x").unwrap();
        assert!(validate_path(&txt).is_err());
        let mp4 = d.join("a.mp4");
        std::fs::write(&mp4, b"x").unwrap();
        assert!(validate_path(&mp4).is_ok());
        assert!(validate_path(&d).is_err());
    }

    #[test]
    fn ruta_del_proxy_es_estable() {
        let d = std::env::temp_dir().join("lw_video_test");
        std::fs::create_dir_all(&d).unwrap();
        let a = d.join("p.mp4");
        std::fs::write(&a, b"x").unwrap();
        assert_eq!(proxy_path(&a), proxy_path(&a));
        assert!(proxy_path(&a).to_string_lossy().ends_with(".mp4"));
    }

    /// Mide la reproducción: simula la interfaz a ~60 Hz con el reloj de pared como cabezal.
    /// Las pruebas que lanzan ffmpeg de verdad no corren a la vez entre sí.
    static FFMPEG_SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn medir_reproduccion(name: &str, size: &str, codec: &[&str]) -> Option<(usize, f64, f64)> {
        let tools = find_tools().ok()?;
        let d = std::env::temp_dir().join("lw_video_real");
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join(name);
        if !f.is_file() {
            let ok = Command::new(&tools.ffmpeg).args(["-y", "-v", "error", "-f", "lavfi", "-i"]).arg(format!("testsrc2=size={size}:rate=30:duration=12")).args(codec).args(["-pix_fmt", "yuv420p"]).arg(&f).status().map(|s| s.success()).unwrap_or(false);
            assert!(ok);
        }
        let info = probe(&tools, &f).unwrap();
        let mut p = Player::new(tools, info);
        let t0 = Instant::now();
        let start = 2.0;
        let (mut shown, mut last_pts, mut max_lag, mut first_frame_at) = (0usize, -1.0f64, 0.0f64, None);
        let mut ref_t0 = None;
        while t0.elapsed() < Duration::from_secs(6) {
            // El cabezal solo corre cuando ya hay primer cuadro (como en la app el audio arranca aparte, así que corre desde ya).
            let t = start + t0.elapsed().as_secs_f64();
            if p.update(t, true) {
                if let Some(c) = &p.current {
                    if c.pts != last_pts {
                        shown += 1;
                        last_pts = c.pts;
                    }
                }
            }
            if let Some(c) = &p.current {
                first_frame_at.get_or_insert(t0.elapsed().as_secs_f64());
                ref_t0.get_or_insert(());
                // El arranque de ffmpeg (con la máquina cargada puede pasar de 1 s) no cuenta como retraso.
                if t0.elapsed().as_secs_f64() > first_frame_at.unwrap_or(0.0) + 0.5 {
                    max_lag = max_lag.max(t - c.pts);
                }
            }
            std::thread::sleep(Duration::from_millis(16));
        }
        let secs = 6.0 - first_frame_at.unwrap_or(6.0);
        println!("{name} {size}: {shown} cuadros distintos en {secs:.1} s (esperados {:.0}); retraso máx {max_lag:.2} s; primer cuadro a {:.2} s", secs * 30.0, first_frame_at.unwrap_or(-1.0));
        Some((shown, secs * 30.0, max_lag))
    }

    /// Regresión (Issue #48): la reproducción sigue el cabezal sin perder cuadros ni quedarse atrás.
    #[test]
    fn reproduccion_en_tiempo_real_sin_perder_cuadros() {
        // Mide rendimiento real: con la suite en paralelo la CPU se satura y una pasada puede quedar corta.
        // Se serializa con las demás pruebas de ffmpeg y se reintenta; una regresión real falla en todos los intentos.
        let _g = FFMPEG_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut last = String::new();
        for intento in 1..=3 {
            let Some((shown, expected, lag)) = medir_reproduccion("m720.mp4", "1280x720", &["-c:v", "libx264", "-preset", "ultrafast"]) else { return };
            if shown as f64 >= expected * 0.8 && lag < 0.6 {
                return;
            }
            last = format!("intento {intento}: {shown} de {expected:.0} cuadros, retraso {lag:.2} s");
        }
        panic!("la reproducción no llegó al mínimo en 3 intentos ({last})");
    }

    /// Medición manual con 1080p y 4K: `cargo test --release medir_reproduccion_real -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn medir_reproduccion_real() {
        medir_reproduccion("m720.mp4", "1280x720", &["-c:v", "libx264", "-preset", "ultrafast"]);
        medir_reproduccion("m1080.mp4", "1920x1080", &["-c:v", "libx264", "-preset", "ultrafast"]);
        medir_reproduccion("m4k.mp4", "3840x2160", &["-c:v", "libx264", "-preset", "ultrafast"]);
    }

    // Prueba con ffmpeg real: se salta sola si no está instalado.
    #[test]
    fn video_real_probe_y_cuadros() {
        let _g = FFMPEG_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(tools) = find_tools() else { return };
        let d = std::env::temp_dir().join("lw_video_real");
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("prueba.mp4");
        let ok = Command::new(&tools.ffmpeg).args(["-y", "-v", "error", "-f", "lavfi", "-i", "testsrc=size=640x360:rate=25:duration=3", "-pix_fmt", "yuv420p"]).arg(&f).status().map(|s| s.success()).unwrap_or(false);
        assert!(ok, "no se pudo generar el video de prueba");
        let info = probe(&tools, &f).unwrap();
        assert_eq!((info.width, info.height), (640, 360));
        assert!((info.fps - 25.0).abs() < 0.01 && (info.duration - 3.0).abs() < 0.1, "{info:?}");
        // Un cuadro suelto en el segundo 1.
        let s = FrameStream::start(&tools, &info.path, 1.0, info.fps, frame_size(640, 360), Some(1)).unwrap();
        let fr = s.rx.recv_timeout(Duration::from_secs(10)).expect("cuadro");
        assert_eq!((fr.w, fr.h, fr.rgba.len()), (640, 360, 640 * 360 * 4));
        // El reproductor parado en t=1,5 s entrega un cuadro sin bloquear.
        let mut p = Player::new(tools.clone(), info.clone());
        let t0 = Instant::now();
        let mut got = false;
        while t0.elapsed() < Duration::from_secs(10) && !got {
            p.update(1.5, false);
            got = p.current.is_some();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(got, "el reproductor no entregó cuadro");
        // Reproducción: los cuadros avanzan con el cabezal.
        let mut t = 0.5;
        let t0 = Instant::now();
        let mut last = -1.0;
        while t < 1.5 && t0.elapsed() < Duration::from_secs(15) {
            p.update(t, true);
            if let Some(c) = &p.current {
                last = c.pts;
            }
            t += 0.02;
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(last >= 1.0, "último cuadro mostrado: {last}");
        // Un archivo que no es video se rechaza sin colgarse.
        let bad = d.join("malo.mp4");
        std::fs::write(&bad, b"esto no es un video").unwrap();
        assert!(probe(&tools, &bad).is_err());
    }
}
