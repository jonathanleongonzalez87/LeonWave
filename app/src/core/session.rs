//! Sesiones `.lwx`: un solo archivo con el proyecto completo (pistas, clips, mezcla, marcadores,
//! datos de addons) y el audio dentro. Los WAV originales del usuario nunca se tocan.
//!
//! Formato: `LWX1` · u32 LE = tamaño de la cabecera · cabecera JSON · audio en f32 LE
//! (por cada archivo, en el orden de la cabecera: canal L y, si es estéreo, canal R).
//! Al abrir, todo valor que venga del archivo se valida: es un dato externo, no confiable.

use std::collections::{BTreeMap, HashSet};
use std::io::{Read, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::samples::{SampleWriter, Samples};
use super::project::{AudioFile, Clip, FxSlot, Marker, Project, Env, Track, VideoClip, MAX_FX_SLOTS, MAX_VIDEO_LANES};

const MAGIC: &[u8; 4] = b"LWX1";
const VERSION: u32 = 1;
/// Límites al abrir (un archivo corrupto o malicioso no puede pedir memoria sin tope).
const MAX_HEADER: usize = 8 * 1024 * 1024;
/// Cubre todo el audio que el programa deja cargar (estéreo, f32): lo que cabe en la sesión se puede abrir (Issue #148).
pub const MAX_FILE_BYTES: u64 = 8 + MAX_HEADER as u64 + super::audio_io::PROJECT_FRAMES_BUDGET as u64 * 8;
const MAX_FILES: usize = 4096;
const MAX_TRACKS: usize = 1024;
const MAX_CLIPS: usize = 100_000;
const MAX_VIDEO_CLIPS: usize = 4096;
const MAX_NAME: usize = 256;

#[derive(Serialize, Deserialize)]
struct Header {
    version: u32,
    session_name: String,
    tempo: f32,
    bars: u32,
    master_vol: f32,
    out_gain_db: f32,
    next_id: u32,
    /// Opcionales: las sesiones guardadas antes del timecode no los tienen.
    #[serde(default)]
    frame_rate: super::timecode::FrameRate,
    #[serde(default = "default_tc_start")]
    tc_start: [u32; 4],
    fx_slots: Vec<FxDto>,
    files: Vec<FileDto>,
    tracks: Vec<TrackDto>,
    /// Opcional: las sesiones guardadas antes de la pista de video no lo tienen.
    #[serde(default)]
    video_clips: Vec<VideoClipDto>,
    #[serde(default)]
    video_lanes: u32,
    ext: BTreeMap<String, Value>,
    /// Escena acústica (Issue #125); las sesiones anteriores no la tienen.
    #[serde(default)]
    spatial: Option<super::spatial::persist::SceneDto>,
}

fn default_tc_start() -> [u32; 4] {
    super::timecode::DEFAULT_START
}

/// Un inicio dañado vuelve al valor por defecto en vez de rechazar la sesión.
fn valid_tc_start(r: super::timecode::FrameRate, tc: [u32; 4]) -> [u32; 4] {
    if tc[0] < 24 && tc[1] < 60 && tc[2] < 60 && (tc[3] as i64) < r.timebase() {
        tc
    } else {
        super::timecode::DEFAULT_START
    }
}

#[derive(Serialize, Deserialize)]
struct FxDto {
    name: String,
    /// Texto de la versión anterior al Issue #4; se escribe por compatibilidad y se ignora al abrir.
    #[serde(default)]
    detail: String,
    enabled: bool,
    /// Opcional: las sesiones anteriores al Issue #4 no lo tienen (se deduce del nombre). Se lee como
    /// JSON suelto para que un efecto desconocido se omita en vez de rechazar la sesión.
    #[serde(default)]
    params: Option<Value>,
}

#[derive(Serialize, Deserialize)]
struct FileDto {
    id: u32,
    name: String,
    color: [u8; 3],
    sample_rate: u32,
    stereo: bool,
    frames: u64,
    dirty: bool,
    markers: Vec<MarkerDto>,
}

#[derive(Serialize, Deserialize)]
struct MarkerDto {
    name: String,
    time: f64,
}

#[derive(Serialize, Deserialize)]
struct TrackDto {
    id: u32,
    name: String,
    color: [u8; 3],
    mute: bool,
    solo: bool,
    arm: bool,
    fx: bool,
    phase: bool,
    #[serde(default)]
    input: u8,
    pan: f32,
    vol: f32,
    clips: Vec<ClipDto>,
    #[serde(default)]
    vol_env: Vec<(f64, f32)>,
    #[serde(default)]
    pan_env: Vec<(f64, f32)>,
    /// Cadena de efectos de la pista (Issue #110); las sesiones anteriores no la tienen.
    #[serde(default)]
    fx_slots: Vec<FxDto>,
    /// Fuente de la escena acústica (Issue #125).
    #[serde(default)]
    spatial: Option<super::spatial::persist::SourceDto>,
    /// Ruteo (Issue #5): bus, salida y envíos. Las sesiones anteriores no lo tienen.
    #[serde(default)]
    bus: bool,
    #[serde(default)]
    output: Option<u32>,
    #[serde(default)]
    sends: Vec<SendDto>,
}

#[derive(Serialize, Deserialize)]
struct SendDto {
    bus: u32,
    level: f32,
    pre: bool,
}

#[derive(Serialize, Deserialize)]
struct VideoClipDto {
    id: u32,
    title: String,
    path: String,
    start: f64,
    offset: f64,
    len: f64,
    src_len: f64,
    fps: f64,
    width: u32,
    height: u32,
    codec: String,
    audio_clip: Option<u32>,
    #[serde(default)]
    lane: u32,
    #[serde(default)]
    group: Option<u32>,
}

#[derive(Serialize, Deserialize)]
struct ClipDto {
    id: u32,
    title: String,
    file: u32,
    start: f64,
    offset: f64,
    len: f64,
    gain: f32,
    fade_in: f64,
    fade_out: f64,
    #[serde(default)]
    group: Option<u32>,
    #[serde(default)]
    vol_env: Vec<(f64, f32)>,
    #[serde(default)]
    pan_env: Vec<(f64, f32)>,
    /// Cadena de efectos del clip (Issue #110); las sesiones anteriores no la tienen.
    #[serde(default)]
    fx_slots: Vec<FxDto>,
}

/// Cadena de efectos para guardar.
fn fx_to_dto(slots: &[FxSlot]) -> Vec<FxDto> {
    slots.iter().map(|f| FxDto { name: f.name.clone(), detail: f.detail(), enabled: f.enabled, params: serde_json::to_value(&f.params).ok() }).collect()
}

/// Cadena de efectos leída de una sesión. Si faltan los parámetros (sesiones anteriores al Issue #4)
/// se deducen del nombre; un efecto que ya no existe (la reducción de ruido sin procesar) o
/// desconocido se omite. A lo sumo `MAX_FX_SLOTS`.
fn fx_from_dto(list: &[FxDto]) -> Result<Vec<FxSlot>, String> {
    let mut v = vec![];
    for f in list {
        let name = text(&f.name);
        let params = f.params.clone().and_then(|p| serde_json::from_value::<super::fx::FxParams>(p).ok()).or_else(|| super::fx::FxParams::from_name(&name));
        if let Some(mut params) = params {
            params.sanitize();
            v.push(FxSlot { name, enabled: f.enabled, params });
        }
        if v.len() >= MAX_FX_SLOTS {
            break;
        }
    }
    Ok(v)
}

/// Guarda la sesión. Escribe a un archivo temporal junto al destino y lo renombra al final:
/// si algo falla a medias, la sesión anterior queda intacta.
pub fn save(path: &Path, p: &Project) -> Result<(), String> {
    let header = Header {
        version: VERSION,
        session_name: p.session_name.clone(),
        tempo: p.tempo,
        bars: p.bars,
        master_vol: p.master_vol,
        out_gain_db: p.out_gain_db,
        next_id: p.next_id,
        frame_rate: p.frame_rate,
        tc_start: p.tc_start,
        fx_slots: fx_to_dto(&p.fx_slots),
        files: p
            .files
            .iter()
            .map(|f| FileDto {
                id: f.id,
                name: f.name.clone(),
                color: f.color,
                sample_rate: f.sample_rate,
                stereo: f.stereo,
                frames: f.len() as u64,
                dirty: f.dirty,
                markers: f.markers.iter().map(|m| MarkerDto { name: m.name.clone(), time: m.time }).collect(),
            })
            .collect(),
        tracks: p
            .tracks
            .iter()
            .map(|t| TrackDto {
                id: t.id,
                name: t.name.clone(),
                color: t.color,
                mute: t.mute,
                solo: t.solo,
                arm: t.arm,
                fx: t.fx,
                phase: t.phase,
                input: t.input,
                pan: t.pan,
                vol: t.vol,
                vol_env: t.vol_env.nodes.clone(),
                pan_env: t.pan_env.nodes.clone(),
                fx_slots: fx_to_dto(&t.fx_slots),
                spatial: t.spatial.as_ref().map(super::spatial::persist::source_to_dto),
                bus: t.route.bus,
                output: t.route.output,
                sends: t.route.sends.iter().map(|s| SendDto { bus: s.bus, level: s.level, pre: s.pre }).collect(),
                clips: t
                    .clips
                    .iter()
                    .map(|c| ClipDto { id: c.id, title: c.title.clone(), file: c.file, start: c.start, offset: c.offset, len: c.len, gain: c.gain, fade_in: c.fade_in, fade_out: c.fade_out, group: c.group, vol_env: c.vol_env.nodes.clone(), pan_env: c.pan_env.nodes.clone(), fx_slots: fx_to_dto(&c.fx_slots) })
                    .collect(),
            })
            .collect(),
        video_clips: p.video_clips.iter().map(|v| VideoClipDto { id: v.id, title: v.title.clone(), path: v.path.clone(), start: v.start, offset: v.offset, len: v.len, src_len: v.src_len, fps: v.fps, width: v.width, height: v.height, codec: v.codec.clone(), audio_clip: v.audio_clip, lane: v.lane, group: v.group }).collect(),
        video_lanes: p.video_lanes,
        ext: p.ext.clone(),
        spatial: Some(super::spatial::persist::scene_to_dto(&p.spatial)),
    };
    let json = serde_json::to_vec(&header).map_err(|e| format!("no se pudo preparar la sesión: {e}"))?;
    // Los mismos topes que al abrir: nunca se escribe una sesión que después no abra.
    if json.len() > MAX_HEADER {
        return Err("la sesión tiene demasiados datos (clips, envolventes o datos de addons)".into());
    }
    check_counts(&header)?;
    if 8 + json.len() as u64 + audio_bytes(&header)? > MAX_FILE_BYTES {
        return Err("la sesión tiene más audio del que se puede volver a abrir; quita archivos que no uses".into());
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp);
    let res = (|| -> std::io::Result<()> {
        let mut w = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        w.write_all(MAGIC)?;
        w.write_all(&(json.len() as u32).to_le_bytes())?;
        w.write_all(&json)?;
        for f in &p.files {
            write_samples(&mut w, &f.l)?;
            if f.stereo {
                write_samples(&mut w, &f.r)?;
            }
        }
        w.flush()?;
        w.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if let Err(e) = res {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("no se pudo guardar: {e}"));
    }
    Ok(())
}

fn write_samples(w: &mut impl Write, data: &[f32]) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(64 * 1024);
    for chunk in data.chunks(16 * 1024) {
        buf.clear();
        for v in chunk {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        w.write_all(&buf)?;
    }
    Ok(())
}

/// Un nombre muy largo se recorta: no es motivo para no abrir el trabajo del usuario.
fn text(s: &str) -> String {
    s.chars().take(MAX_NAME).collect()
}

fn check_counts(h: &Header) -> Result<(), String> {
    if h.files.len() > MAX_FILES || h.tracks.len() > MAX_TRACKS || h.video_clips.len() > MAX_VIDEO_CLIPS || h.tracks.iter().map(|t| t.clips.len()).sum::<usize>() > MAX_CLIPS {
        return Err("demasiados archivos, pistas o clips".into());
    }
    Ok(())
}

/// Bytes de audio que declara la cabecera.
fn audio_bytes(h: &Header) -> Result<u64, String> {
    h.files.iter().try_fold(0u64, |n, f| f.frames.checked_mul(if f.stereo { 8 } else { 4 })?.checked_add(n)).ok_or_else(|| "tamaño de audio inválido".into())
}

fn fin(v: f64, what: &str) -> Result<f64, String> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err(format!("{what} no es un número válido"))
    }
}

/// Abre una sesión. Cualquier problema devuelve un mensaje claro y no toca nada.
pub fn load(path: &Path) -> Result<Project, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("no se pudo abrir: {e}"))?;
    if !meta.is_file() {
        return Err("no es un archivo".into());
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err("el archivo es demasiado grande para una sesión".into());
    }
    let file = std::fs::File::open(path).map_err(|e| format!("no se pudo abrir: {e}"))?;
    read_from(&mut std::io::BufReader::new(file), meta.len())
}

#[cfg(test)]
pub fn parse(bytes: &[u8]) -> Result<Project, String> {
    read_from(&mut &bytes[..], bytes.len() as u64)
}

/// Lee la sesión por partes: el audio va directo a su destino, sin tener además el archivo entero en
/// memoria. `total` = tamaño del archivo; se compara con lo que declara la cabecera antes de reservar.
fn read_from(src: &mut impl Read, total: u64) -> Result<Project, String> {
    let io = |e: std::io::Error| format!("no se pudo leer: {e}");
    let mut head = [0u8; 8];
    if total < 8 {
        return Err("no es una sesión de LeonWave (.lwx)".into());
    }
    src.read_exact(&mut head).map_err(io)?;
    if &head[..4] != MAGIC {
        return Err("no es una sesión de LeonWave (.lwx)".into());
    }
    let hlen = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
    if hlen > MAX_HEADER || hlen as u64 > total - 8 {
        return Err("sesión dañada: cabecera inválida".into());
    }
    let mut json = vec![0u8; hlen];
    src.read_exact(&mut json).map_err(io)?;
    let h: Header = serde_json::from_slice(&json).map_err(|e| format!("sesión dañada: {e}"))?;
    if h.version != VERSION {
        return Err(format!("versión de sesión {} no compatible con esta versión de LeonWave", h.version));
    }
    check_counts(&h).map_err(|e| format!("sesión dañada: {e}"))?;
    if !(20.0..=400.0).contains(&h.tempo) || !(1..=1024).contains(&h.bars) {
        return Err("sesión dañada: tempo o compases fuera de rango".into());
    }
    for (v, w) in [(h.master_vol, "volumen master"), (h.out_gain_db, "ganancia de salida")] {
        fin(v as f64, w)?;
    }
    if h.next_id > 1_000_000_000 {
        return Err("sesión dañada: contador de ids inválido".into());
    }

    // El audio debe ocupar exactamente lo que dice la cabecera: ni más ni menos.
    for f in &h.files {
        if !(8_000..=384_000).contains(&f.sample_rate) {
            return Err("sesión dañada: frecuencia de muestreo inválida".into());
        }
    }
    if audio_bytes(&h).map_err(|e| format!("sesión dañada: {e}"))? != total - 8 - hlen as u64 {
        return Err("sesión dañada: el audio está incompleto o sobra".into());
    }

    let mut files: Vec<AudioFile> = vec![];
    let mut ids = HashSet::new();
    for f in &h.files {
        if !ids.insert(f.id) {
            return Err("sesión dañada: archivos con el mismo id".into());
        }
        let n = f.frames as usize;
        let l = read_samples(src, n)?;
        let r = if f.stereo { Some(read_samples(src, n)?) } else { None };
        let mut af = AudioFile::new(f.id, &text(&f.name), f.color, f.sample_rate, l, r);
        af.dirty = f.dirty;
        for m in &f.markers {
            af.markers.push(Marker { name: text(&m.name), time: fin(m.time, "tiempo de marcador")?.max(0.0) });
        }
        files.push(af);
    }

    let mut tracks = vec![];
    let mut tids = HashSet::new();
    let mut max_id = files.iter().map(|f| f.id).max().unwrap_or(0);
    for t in &h.tracks {
        if !tids.insert(t.id) {
            return Err("sesión dañada: pistas con el mismo id".into());
        }
        max_id = max_id.max(t.id);
        let mut clips = vec![];
        let mut cids = HashSet::new();
        for c in &t.clips {
            if !cids.insert(c.id) {
                return Err("sesión dañada: clips con el mismo id".into());
            }
            if !ids.contains(&c.file) {
                return Err(format!("sesión dañada: el clip «{}» usa un archivo que no existe", c.title));
            }
            max_id = max_id.max(c.id);
            let (start, offset, len, fi, fo) = (fin(c.start, "inicio de clip")?, fin(c.offset, "desfase de clip")?, fin(c.len, "duración de clip")?, fin(c.fade_in, "fundido")?, fin(c.fade_out, "fundido")?);
            if start < 0.0 || offset < 0.0 || len <= 0.0 || fi < 0.0 || fo < 0.0 || !c.gain.is_finite() || c.gain < 0.0 {
                return Err(format!("sesión dañada: el clip «{}» tiene valores inválidos", c.title));
            }
            clips.push(Clip { id: c.id, title: text(&c.title), file: c.file, start, offset, len, gain: c.gain.min(16.0), fade_in: fi, fade_out: fo, group: c.group, vol_env: Env::sanitize(&c.vol_env, 0.0, 2.0), pan_env: Env::sanitize(&c.pan_env, -100.0, 100.0), fx_slots: fx_from_dto(&c.fx_slots)? });
        }
        if !t.pan.is_finite() || !t.vol.is_finite() {
            return Err("sesión dañada: pista con valores inválidos".into());
        }
        tracks.push(Track { id: t.id, name: text(&t.name), color: t.color, mute: t.mute, solo: t.solo, arm: t.arm, fx: t.fx, phase: t.phase, input: t.input.min(32), pan: t.pan.clamp(-100.0, 100.0), vol: t.vol.clamp(0.0, 1.0), clips, vol_env: Env::sanitize(&t.vol_env, 0.0, 1.0), pan_env: Env::sanitize(&t.pan_env, -100.0, 100.0), fx_slots: fx_from_dto(&t.fx_slots)?, spatial: t.spatial.as_ref().map(super::spatial::persist::source_from_dto), route: super::project::Route { bus: t.bus, output: t.output, sends: t.sends.iter().map(|s| super::project::Send { bus: s.bus, level: s.level, pre: s.pre }).collect() } });
    }
    // Ruteos de una sesión ajena: solo hacia buses reales y sin ciclos.
    super::project::sanitize_routes(&mut tracks);

    // Clips de video: datos externos, se validan igual que los de audio.
    let mut video_clips = vec![];
    let mut vids = HashSet::new();
    for v in &h.video_clips {
        if !vids.insert(v.id) {
            return Err("sesión dañada: clips de video con el mismo id".into());
        }
        max_id = max_id.max(v.id);
        let (start, offset, len, src_len, fps) = (fin(v.start, "inicio de video")?, fin(v.offset, "desfase de video")?, fin(v.len, "duración de video")?, fin(v.src_len, "duración del video fuente")?, fin(v.fps, "tasa del video")?);
        if start < 0.0 || offset < 0.0 || len <= 0.0 || src_len <= 0.0 || start > 86_400.0 || offset > 86_400.0 || len > src_len || src_len > 86_400.0 || !(1.0..=240.0).contains(&fps) || v.width == 0 || v.height == 0 || v.width > 8192 || v.height > 8192 || v.path.len() > 1024 {
            return Err(format!("sesión dañada: el clip de video «{}» tiene valores inválidos", v.title));
        }
        video_clips.push(VideoClip { id: v.id, title: text(&v.title), path: v.path.clone(), start, offset, len, src_len, fps, width: v.width, height: v.height, codec: text(&v.codec), audio_clip: v.audio_clip, lane: v.lane.min(MAX_VIDEO_LANES - 1), group: v.group });
    }

    // Sesiones anteriores a los grupos: el video y su audio enlazado quedan agrupados.
    for v in video_clips.iter_mut() {
        if let (None, Some(ac)) = (v.group, v.audio_clip) {
            let found = tracks.iter_mut().flat_map(|t| t.clips.iter_mut()).find(|c| c.id == ac && c.group.is_none());
            if let Some(c) = found {
                c.group = Some(v.id);
                v.group = Some(v.id);
            }
        }
    }

    Ok(Project {
        session_name: text(&h.session_name),
        files,
        tracks,
        master_vol: h.master_vol.clamp(0.0, 1.0),
        out_gain_db: h.out_gain_db.clamp(-24.0, 12.0),
        fx_slots: fx_from_dto(&h.fx_slots)?,
        tempo: h.tempo,
        bars: h.bars,
        video_clips,
        video_lanes: h.video_lanes.min(MAX_VIDEO_LANES),
        frame_rate: h.frame_rate,
        tc_start: valid_tc_start(h.frame_rate, h.tc_start),
        ext: h.ext,
        next_id: h.next_id.max(max_id),
        spatial: match &h.spatial {
            Some(d) => super::spatial::persist::scene_from_dto(d)?,
            None => Default::default(),
        },
    })
}

/// Muestras f32 LE; un valor no finito (archivo corrupto) se vuelve silencio.
fn read_samples(src: &mut impl Read, n: usize) -> Result<Samples, String> {
    let io = |e: std::io::Error| format!("no se pudo leer: {e}");
    let mut out = SampleWriter::default();
    out.expect(n);
    let mut buf = vec![0u8; 64 * 1024];
    while out.len() < n {
        let part = &mut buf[..((n - out.len()) * 4).min(64 * 1024)];
        src.read_exact(part).map_err(io)?;
        out.check()?;
        for c in part.chunks_exact(4) {
            let v = f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
            out.push(if v.is_finite() { v } else { 0.0 });
        }
    }
    out.finish(n)
}
