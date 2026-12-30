//! Sesiones `.lwx`: el proyecto completo (pistas, clips, mezcla, marcadores, datos de addons). El
//! audio abierto desde un archivo y no editado queda como referencia a ese archivo; las grabaciones
//! y lo editado van dentro de la sesión. Los archivos originales del usuario nunca se tocan.
//!
//! Formato: `LWX1` · u32 LE = tamaño de la cabecera · cabecera JSON · audio en f32 LE
//! (por cada archivo incrustado, en el orden de la cabecera: canal L y, si es estéreo, canal R).
//! Al abrir, todo valor que venga del archivo se valida: es un dato externo, no confiable.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf, Prefix};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::samples::{Origin, SampleWriter, Samples};
use super::project::{AudioFile, Clip, FxSlot, Marker, Project, Env, Track, VideoClip, MAX_FX_SLOTS, MAX_VIDEO_LANES};

const MAGIC: &[u8; 4] = b"LWX1";
const VERSION: u32 = 1;
/// Con audio referenciado: las versiones anteriores avisan que no la entienden.
const VERSION_REFS: u32 = 2;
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
    /// Si está, el audio no va dentro de la sesión.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<SourceRef>,
}

#[derive(Serialize, Deserialize)]
struct SourceRef {
    path: String,
    /// Respecto de la carpeta de la sesión, para poder mover ambas juntas.
    #[serde(default)]
    rel: Option<String>,
    /// Huella de cada canal: un archivo que cambió no se toma por el original.
    hash: Vec<u64>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    takes: Option<(f64, f64)>,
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
    let dir = std::path::absolute(path).ok().and_then(|p| p.parent().map(Path::to_path_buf));
    let refs: Vec<Option<SourceRef>> = p.files.iter().map(|f| reference(f, dir.as_deref())).collect();
    let header = Header {
        version: if refs.iter().any(Option::is_some) { VERSION_REFS } else { VERSION },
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
            .zip(refs)
            .map(|(f, source)| FileDto {
                source,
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
                    .map(|c| ClipDto { id: c.id, title: c.title.clone(), file: c.file, start: c.start, offset: c.offset, len: c.len, gain: c.gain, fade_in: c.fade_in, fade_out: c.fade_out, group: c.group, takes: c.takes.map(|t| (t.first, t.len)), vol_env: c.vol_env.nodes.clone(), pan_env: c.pan_env.nodes.clone(), fx_slots: fx_to_dto(&c.fx_slots) })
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
    if header.files.iter().map(|f| f.frames).sum::<u64>() > super::audio_io::PROJECT_FRAMES_BUDGET as u64 {
        return Err("la sesión tiene más audio del que se puede volver a abrir; quita archivos que no uses".into());
    }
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
        for (f, _) in p.files.iter().zip(&header.files).filter(|(_, d)| d.source.is_none()) {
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
    h.files.iter().filter(|f| f.source.is_none()).try_fold(0u64, |n, f| f.frames.checked_mul(if f.stereo { 8 } else { 4 })?.checked_add(n)).ok_or_else(|| "tamaño de audio inválido".into())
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
    let dir = std::path::absolute(path).ok().and_then(|p| p.parent().map(Path::to_path_buf));
    read_from(&mut std::io::BufReader::new(file), meta.len(), dir.as_deref())
}

#[cfg(test)]
pub fn parse(bytes: &[u8]) -> Result<Project, String> {
    read_from(&mut &bytes[..], bytes.len() as u64, None)
}

/// Lee la sesión por partes: el audio va directo a su destino, sin tener además el archivo entero en
/// memoria. `total` = tamaño del archivo; se compara con lo que declara la cabecera antes de reservar.
fn read_from(src: &mut impl Read, total: u64, dir: Option<&Path>) -> Result<Project, String> {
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
    if h.version != VERSION && h.version != VERSION_REFS {
        return Err(format!("versión de sesión {} no compatible con esta versión de LeonWave", h.version));
    }
    check_counts(&h).map_err(|e| format!("sesión dañada: {e}"))?;
    if !(20.0..=400.0).contains(&h.tempo) || !(1..=crate::core::project::MAX_BARS).contains(&h.bars) {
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
    // Lo referenciado no lo limita el tamaño de la sesión: se le pone tope aparte.
    let declared = h.files.iter().try_fold(0u64, |n, f| n.checked_add(f.frames));
    if h.files.iter().any(|f| f.source.is_some() && f.frames > super::audio_io::MAX_FRAMES as u64) || declared.is_none_or(|n| n > super::audio_io::PROJECT_FRAMES_BUDGET as u64) {
        return Err("sesión dañada: demasiado audio".into());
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
        let (l, r) = match &f.source {
            Some(s) => resolve(s, dir, n, f.sample_rate, f.stereo)?,
            None => (read_samples(src, n)?, if f.stereo { Some(read_samples(src, n)?) } else { None }),
        };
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
            let takes = c.takes.filter(|t| t.0.is_finite() && t.0.abs() <= 86_400.0 && (0.05..=86_400.0).contains(&t.1)).map(|t| crate::core::project::Takes { first: t.0, len: t.1 });
            clips.push(Clip { takes, id: c.id, title: text(&c.title), file: c.file, start, offset, len, gain: c.gain.min(16.0), fade_in: fi, fade_out: fo, group: c.group, vol_env: Env::sanitize(&c.vol_env, 0.0, 2.0), pan_env: Env::sanitize(&c.pan_env, -100.0, 100.0), fx_slots: fx_from_dto(&c.fx_slots)? });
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

/// Ruta de disco local, absoluta y de un formato de audio que se abre. Una sesión ajena no puede
/// hacer que el programa vaya a buscar a la red (UNC) ni a un dispositivo.
pub(super) fn safe_source(p: &Path) -> bool {
    let local = match p.components().next() {
        Some(Component::Prefix(x)) => matches!(x.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)),
        Some(Component::RootDir) => cfg!(not(windows)),
        _ => false,
    };
    local && p.is_absolute() && super::audio_io::is_openable(p)
}

/// ¿Se puede guardar la sesión apuntando al archivo de `f` en vez de llevar el audio dentro?
/// No, si el archivo cambió, ya no está o vive en la carpeta temporal (se va a borrar).
fn reference(f: &AudioFile, dir: Option<&Path>) -> Option<SourceRef> {
    let o = f.source()?;
    let temp = std::env::temp_dir();
    if !safe_source(&o.path) || (!o.missing && (!o.unchanged() || o.path.starts_with(&temp))) {
        return None;
    }
    let hash = [&f.l, &f.r].iter().take(if f.stereo { 2 } else { 1 }).map(|s| s.origin_hash()).collect::<Option<Vec<_>>>()?;
    Some(SourceRef { path: o.path.to_str()?.to_string(), rel: dir.and_then(|d| relative(d, &o.path)), hash })
}

/// Ruta de `file` respecto de `dir`, si están en el mismo disco.
fn relative(dir: &Path, file: &Path) -> Option<String> {
    let a: Vec<Component> = dir.components().collect();
    let b: Vec<Component> = file.components().collect();
    let common = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    // Al menos el disco y su raíz.
    if common < 2 {
        return None;
    }
    let mut parts = vec![".."; a.len() - common];
    for c in &b[common..] {
        parts.push(c.as_os_str().to_str()?);
    }
    Some(parts.join("/"))
}

/// Carpeta, junto a un audio, donde queda como estaba antes de que el programa lo reemplace.
const ORIGINALS: &str = "_originales";

/// Antes de reemplazar un audio existente: lo copia a `_originales`, sin pisar copias anteriores.
/// Las sesiones que apuntaban a él lo encuentran ahí.
pub fn keep_original(path: &Path) -> Result<(), String> {
    if !path.is_file() || !super::audio_io::is_openable(path) {
        return Ok(());
    }
    let Some(parent) = path.parent() else { return Ok(()) };
    let dir = parent.join(ORIGINALS);
    std::fs::create_dir_all(&dir).and_then(|_| copy_new(path, &dir)).map(|_| ()).map_err(|e| format!("no se pudo conservar el original antes de reemplazarlo: {e}"))
}

/// El archivo y sus versiones conservadas.
fn versions(path: &Path) -> Vec<PathBuf> {
    let mut v = vec![path.to_path_buf()];
    if let (Some(parent), Some(stem), Some(ext)) = (path.parent(), path.file_stem(), path.extension()) {
        let (stem, ext) = (stem.to_string_lossy(), ext.to_string_lossy());
        let dir = parent.join(ORIGINALS);
        v.extend((1..100).map(|i| dir.join(if i == 1 { format!("{stem}.{ext}") } else { format!("{stem} ({i}).{ext}") })).take_while(|p| p.is_file()));
    }
    v
}

/// Canales de un archivo si es el que la sesión espera (largo, frecuencia, canales y contenido).
fn read_match(path: &Path, frames: usize, rate: u32, stereo: bool, hash: &[u64]) -> Option<(Samples, Option<Samples>)> {
    if !safe_source(path) {
        return None;
    }
    let d = super::audio_io::read(path).ok()?;
    let same = d.l.len() == frames && d.sample_rate == rate && d.r.is_some() == stereo && d.l.origin_hash() == hash.first().copied() && d.r.as_ref().is_none_or(|r| r.origin_hash() == hash.get(1).copied());
    same.then_some((d.l, d.r))
}

/// Busca el audio referenciado: primero junto a la sesión y después donde estaba. Si no aparece (o
/// cambió), queda silencio del mismo largo que recuerda la ruta, para no perder el montaje.
fn resolve(s: &SourceRef, dir: Option<&Path>, frames: usize, rate: u32, stereo: bool) -> Result<(Samples, Option<Samples>), String> {
    let path = PathBuf::from(&s.path);
    if s.path.len() > 4096 || !safe_source(&path) {
        return Err("sesión dañada: ruta de audio no permitida".into());
    }
    let near = dir.zip(s.rel.as_ref().filter(|r| r.len() <= 4096)).and_then(|(d, r)| std::path::absolute(d.join(r)).ok());
    if let Some(found) = near.iter().chain([&path]).flat_map(|p| versions(p)).find_map(|p| read_match(&p, frames, rate, stereo, &s.hash)) {
        return Ok(found);
    }
    let silent = |channel: u8| -> Result<Samples, String> {
        let mut x = Samples::silent(frames)?;
        let hash = std::sync::OnceLock::new();
        if let Some(h) = s.hash.get(channel as usize) {
            let _ = hash.set(*h);
        }
        x.set_origin(Origin { path: path.clone(), channel, stereo, size: 0, modified: None, missing: true, hash });
        Ok(x)
    };
    Ok((silent(0)?, if stereo { Some(silent(1)?) } else { None }))
}

/// Cuántos archivos de la sesión no se encontraron.
pub fn missing(p: &Project) -> Vec<PathBuf> {
    p.files.iter().filter_map(|f| f.source().filter(|o| o.missing).map(|o| o.path.clone())).collect()
}

/// Tope de la búsqueda de archivos que faltan.
const SEARCH_DEPTH: u32 = 4;
const SEARCH_ENTRIES: usize = 20_000;

/// Busca los archivos que faltan, por nombre, en `folder` y sus subcarpetas. Devuelve cuántos encontró.
pub fn relink(p: &mut Project, folder: &Path) -> usize {
    let mut names: HashMap<String, Vec<PathBuf>> = HashMap::new();
    let mut dirs = vec![(folder.to_path_buf(), 0)];
    let mut seen = 0;
    while let Some((d, depth)) = dirs.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten().take(SEARCH_ENTRIES.saturating_sub(seen)) {
            seen += 1;
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() && depth < SEARCH_DEPTH {
                dirs.push((e.path(), depth + 1));
            } else if kind.is_file() {
                names.entry(e.file_name().to_string_lossy().to_lowercase()).or_default().push(e.path());
            }
        }
    }
    let mut found = 0;
    for f in &mut p.files {
        let Some(o) = f.source().filter(|o| o.missing) else { continue };
        let Some(name) = o.path.file_name() else { continue };
        let Some(list) = names.get(&name.to_string_lossy().to_lowercase()) else { continue };
        let hash: Vec<u64> = [&f.l, &f.r].iter().filter_map(|s| s.origin_hash()).collect();
        let Some((l, r)) = list.iter().find_map(|c| read_match(c, f.len(), f.sample_rate, f.stereo, &hash)) else { continue };
        f.r = r.unwrap_or_else(|| l.clone());
        f.l = l;
        f.version = super::project::next_version();
        found += 1;
    }
    found
}

/// «Recoger archivos»: copia junto a la sesión, en `<nombre>_archivos`, el audio referenciado que está
/// en otra parte, y lo apunta ahí. Nunca pisa un archivo. Devuelve cuántos copió; falta guardar.
pub fn collect(p: &mut Project, session: &Path) -> Result<usize, String> {
    let session = std::path::absolute(session).map_err(|e| e.to_string())?;
    let (Some(parent), Some(stem)) = (session.parent(), session.file_stem()) else { return Err("ruta de sesión inválida".into()) };
    let mut name = stem.to_os_string();
    name.push("_archivos");
    let dir = parent.join(name);
    let mut copied: HashMap<PathBuf, Origin> = HashMap::new();
    let mut n = 0;
    for f in &mut p.files {
        let Some(o) = f.source().filter(|o| !o.missing && o.unchanged() && !o.path.starts_with(&dir)).cloned() else { continue };
        let new = match copied.get(&o.path) {
            Some(x) => x.clone(),
            None => {
                std::fs::create_dir_all(&dir).map_err(|e| format!("no se pudo crear la carpeta de archivos: {e}"))?;
                let dest = copy_new(&o.path, &dir).map_err(|e| format!("no se pudo copiar {}: {e}", o.path.display()))?;
                let x = Origin::of(&dest).ok_or("no se pudo leer la copia")?;
                copied.insert(o.path.clone(), x.clone());
                n += 1;
                x
            }
        };
        for (channel, s) in [&mut f.l, &mut f.r].into_iter().enumerate().take(if f.stereo { 2 } else { 1 }) {
            s.set_origin(Origin { channel: channel as u8, stereo: o.stereo, hash: Default::default(), ..new.clone() });
        }
        if !f.stereo {
            f.r = f.l.clone();
        }
    }
    Ok(n)
}

/// Copia `from` dentro de `dir` con su nombre o, si ya existe, con un número: nunca sobrescribe.
fn copy_new(from: &Path, dir: &Path) -> std::io::Result<PathBuf> {
    let stem = from.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let ext = from.extension().unwrap_or_default().to_string_lossy().into_owned();
    let mut src = std::fs::File::open(from)?;
    for i in 1..1000 {
        let dest = dir.join(if i == 1 { format!("{stem}.{ext}") } else { format!("{stem} ({i}).{ext}") });
        let mut out = match std::fs::File::create_new(&dest) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        if let Err(e) = std::io::copy(&mut src, &mut out).and_then(|_| out.sync_all()) {
            drop(out);
            // La copia a medias la acaba de crear esta función.
            let _ = std::fs::remove_file(&dest);
            return Err(e);
        }
        return Ok(dest);
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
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
