//! Abrir y guardar audio en varios formatos.
//!
//! Abre: WAV, MP3, FLAC, OGG Vorbis, AAC/M4A y AIFF (decodificador `symphonia`, Rust puro).
//! Guarda: WAV 24 bits, FLAC 24 bits y MP3 (LAME, 256 kbps constantes).
//! Lo que se abre viene de afuera y no es confiable: hay topes de tamaño y de duración, y un
//! archivo dañado devuelve un error en vez de caer el programa.
//! Guardar siempre es atómico: se escribe a un temporal y se renombra, así un fallo a medias
//! nunca deja un archivo del usuario cortado.

use std::io::Write;
use std::path::{Path, PathBuf};

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use super::samples::{Origin, SampleWriter, Samples};
use super::wav;

/// Tope de tamaño del archivo a abrir (el máximo de un WAV).
pub const MAX_INPUT_BYTES: u64 = 4 * 1024 * 1024 * 1024;
/// Tope de duración al decodificar (4 h a 48 kHz). Lo largo va a una copia de trabajo en disco.
pub const MAX_FRAMES: usize = 691_200_000;
/// Tope de audio en total en la sesión (8 h a 48 kHz).
pub const PROJECT_FRAMES_BUDGET: usize = 2 * MAX_FRAMES;
/// Más largo que esto (≈ 41 min a 48 kHz) un archivo se puede reproducir y montar, pero todavía no
/// editar, procesar ni exportar: esas operaciones lo copiarían entero a memoria.
pub const LONG_FRAMES: usize = 120_000_000;
pub const LONG_MSG: &str = "Este audio pasa de 41 minutos: por ahora solo se puede reproducir y montar en la Multipista";
pub const MISSING_MSG: &str = "Falta el archivo de este audio: búscalo con «Archivo > Buscar archivos que faltan»";
/// Tope del audio que se produce o queda en memoria (grabaciones, Kratos, ediciones): ≈ 2,4 GB.
pub const MEMORY_FRAMES_BUDGET: usize = 300_000_000;
/// Hasta este tamaño un WAV se lee entero con el lector propio; más grande, por partes.
const WAV_IN_MEMORY_BYTES: u64 = 256 * 1024 * 1024;
/// Bitrate del MP3 que guarda el programa (kbps, constante).
pub const MP3_KBPS: u32 = 256;
/// Frecuencias de muestreo que admite el MP3.
const MP3_RATES: [u32; 9] = [8000, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000];

/// Extensiones que el programa abre.
pub const OPEN_EXTS: &[&str] = &["wav", "mp3", "flac", "ogg", "m4a", "aac", "aif", "aiff"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Wav,
    Flac,
    Mp3,
}

impl Format {
    pub fn from_path(p: &Path) -> Option<Format> {
        match p.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "wav" => Some(Format::Wav),
            "flac" => Some(Format::Flac),
            "mp3" => Some(Format::Mp3),
            _ => None,
        }
    }
    pub fn label(self) -> String {
        match self {
            Format::Wav => "WAV 24 bits".into(),
            Format::Flac => "FLAC 24 bits".into(),
            Format::Mp3 => format!("MP3 {MP3_KBPS} kbps"),
        }
    }
}

pub struct Decoded {
    pub sample_rate: u32,
    /// Canales del archivo original y, si guardarlo de nuevo pierde algo, el aviso.
    pub channels: usize,
    pub note: Option<String>,
    pub l: Samples,
    pub r: Option<Samples>,
}

pub fn is_openable(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).map(|e| OPEN_EXTS.contains(&e.to_ascii_lowercase().as_str())).unwrap_or(false)
}

/// Abre un archivo de audio. Más de 2 canales: se usan los dos primeros.
/// Las muestras recuerdan de qué archivo salieron.
pub fn read(path: &Path) -> Result<Decoded, String> {
    // Se anota antes de leer: si cambia a mitad de camino, se detecta.
    let origin = Origin::of(path);
    let mut d = read_file(path)?;
    if let Some(mut o) = origin {
        o.stereo = d.r.is_some();
        d.l.set_origin(o.clone());
        if let Some(r) = &mut d.r {
            o.channel = 1;
            r.set_origin(o);
        }
    }
    Ok(d)
}

fn read_file(path: &Path) -> Result<Decoded, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("no se pudo leer: {e}"))?;
    if !meta.is_file() {
        return Err("no es un archivo".into());
    }
    if meta.len() > MAX_INPUT_BYTES {
        return Err("el archivo es demasiado grande".into());
    }
    if !is_openable(path) {
        return Err("formato no soportado (abre WAV, MP3, FLAC, OGG, M4A/AAC y AIFF)".into());
    }
    if meta.len() <= WAV_IN_MEMORY_BYTES && path.extension().map(|e| e.eq_ignore_ascii_case("wav")).unwrap_or(false) {
        // WAV con el lector propio (PCM 8/16/24/32 y float); si no lo entiende, prueba el general.
        if let Ok(bytes) = std::fs::read(path) {
            if let Ok(w) = wav::read(&bytes) {
                let note = if w.float {
                    Some("El original es WAV de coma flotante: al guardar pasa a PCM de 24 bits y los picos sobre 0 dBFS se recortan.".to_string())
                } else if w.bits != 24 {
                    Some(format!("El original es WAV de {} bits: al guardar pasa a PCM de 24 bits.", w.bits))
                } else {
                    None
                };
                return finish(w.sample_rate, w.channels, note, w.l.into(), w.r.map(Samples::from));
            }
        }
    }
    decode(path, None)
}

/// Como `read`, pero decodifica solo los primeros `max_secs` segundos (para archivos largos como ambientes).
/// Devuelve también si el archivo se cortó.
pub fn read_prefix(path: &Path, max_secs: f64) -> Result<(Decoded, bool), String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("no se pudo leer: {e}"))?;
    if !meta.is_file() || meta.len() > MAX_INPUT_BYTES {
        return Err("archivo no válido o demasiado grande".into());
    }
    if !is_openable(path) {
        return Err("formato no soportado".into());
    }
    let d = decode(path, Some(max_secs))?;
    let cut = d.l.len() as f64 >= max_secs * d.sample_rate as f64 - 1.0;
    Ok((d, cut))
}

fn finish(sample_rate: u32, channels: usize, mut note: Option<String>, l: Samples, r: Option<Samples>) -> Result<Decoded, String> {
    if channels > 2 {
        note = Some(format!("Tiene {channels} canales y solo se usan los dos primeros: no se puede reemplazar el original."));
    }
    if l.is_empty() {
        return Err("el archivo no contiene audio".into());
    }
    if l.len() > MAX_FRAMES {
        return Err("el audio es demasiado largo para abrirlo".into());
    }
    Ok(Decoded { sample_rate, channels, note, l, r })
}

fn decode(path: &Path, max_secs: Option<f64>) -> Result<Decoded, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("no se pudo abrir: {e}"))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let probed = symphonia::default::get_probe().format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default()).map_err(|_| "no se reconoce el formato o el archivo está dañado".to_string())?;
    let mut format = probed.format;
    let track = format.tracks().iter().find(|t| t.codec_params.codec != CODEC_TYPE_NULL).ok_or("el archivo no tiene pistas de audio")?;
    let track_id = track.id;
    let mut rate = track.codec_params.sample_rate;
    let is_flac = track.codec_params.codec == symphonia::core::codecs::CODEC_TYPE_FLAC;
    let total_frames = track.codec_params.n_frames;
    // Un WAV grande llega acá: se avisa igual que con el lector propio si al guardar cambia el formato.
    let lossy_wav = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav")) && track.codec_params.codec != symphonia::core::codecs::CODEC_TYPE_PCM_S24LE;
    let note = lossy_wav.then(|| "El original no es WAV de 24 bits: al guardar pasa a PCM de 24 bits y los picos sobre 0 dBFS se recortan.".to_string());
    let mut decoder = symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default()).map_err(|_| "este códec no está soportado".to_string())?;

    let mut l = SampleWriter::default();
    let mut r = SampleWriter::default();
    // Si la cabecera dice el largo, se rechaza antes de decodificar y se reserva de una vez.
    if let Some(nf) = total_frames {
        if nf as usize > MAX_FRAMES {
            return Err("el audio es demasiado largo para abrirlo".into());
        }
        l.expect(nf as usize);
    }
    let mut channels = 0usize;
    let mut buf: Option<SampleBuffer<f32>> = None;
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(SymError::ResetRequired) => break,
            Err(e) => {
                if l.len() == 0 {
                    return Err(format!("no se pudo leer el audio: {e}"));
                }
                break;
            }
        };
        // Disco lleno: se corta ya, sin seguir decodificando.
        l.check()?;
        r.check()?;
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            // Un paquete dañado se salta; el resto del archivo se conserva.
            Err(SymError::DecodeError(_)) => continue,
            Err(_) => break,
        };
        let spec = *decoded.spec();
        rate.get_or_insert(spec.rate);
        let n = spec.channels.count();
        if n == 0 {
            continue;
        }
        if channels == 0 {
            channels = n;
        } else if channels != n {
            return Err("el archivo cambia de cantidad de canales a mitad de audio".into());
        }
        let needed = decoded.capacity() * n;
        if buf.as_ref().map(|b| b.capacity() < needed).unwrap_or(true) {
            buf = Some(SampleBuffer::new(decoded.capacity() as u64, spec));
        }
        let sb = buf.as_mut().expect("buffer creado");
        sb.copy_interleaved_ref(decoded);
        for frame in sb.samples().chunks_exact(n) {
            l.push(frame[0]);
            if n >= 2 {
                r.push(frame[1]);
            }
        }
        if l.len() > MAX_FRAMES {
            return Err("el audio es demasiado largo para abrirlo".into());
        }
        if let (Some(ms), Some(sr)) = (max_secs, rate) {
            if l.len() as f64 >= ms * sr as f64 {
                break;
            }
        }
    }
    // El último bloque de un FLAC puede venir rellenado: el largo real está en la cabecera.
    let keep = match total_frames {
        Some(nf) if is_flac && nf > 0 => nf as usize,
        _ => usize::MAX,
    };
    let sr = rate.ok_or("no se pudo saber la frecuencia de muestreo")?;
    if !(8_000..=384_000).contains(&sr) {
        return Err("frecuencia de muestreo fuera de rango".into());
    }
    let r = if channels >= 2 { Some(r.finish(keep)?) } else { None };
    finish(sr, channels, note, l.finish(keep)?, r)
}

/// Guarda audio según la extensión de `path` (.wav, .flac o .mp3). Devuelve el formato usado.
/// `stereo = false` guarda un solo canal (el izquierdo).
pub fn write(path: &Path, sr: u32, l: &[f32], r: &[f32], stereo: bool) -> Result<Format, String> {
    let fmt = Format::from_path(path).ok_or("elige una extensión .wav, .flac o .mp3")?;
    if l.is_empty() {
        return Err("no hay audio para guardar".into());
    }
    // Un pánico del codificador no debe tumbar el programa con trabajo sin guardar.
    let bytes = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match fmt {
        Format::Wav => Ok(wav::encode(sr, l, r, stereo)),
        Format::Flac => encode_flac(sr, l, r, stereo),
        Format::Mp3 => encode_mp3(sr, l, r, stereo),
    }))
    .map_err(|_| "falló el codificador de audio".to_string())??;
    atomic_write(path, &bytes)?;
    Ok(fmt)
}

fn to_i24(v: f32) -> i32 {
    (v.clamp(-1.0, 1.0) * 8_388_607.0) as i32
}

fn encode_flac(sr: u32, l: &[f32], r: &[f32], stereo: bool) -> Result<Vec<u8>, String> {
    use flacenc::component::BitRepr;
    use flacenc::error::Verify;
    let n = if stereo { l.len().min(r.len()) } else { l.len() };
    let channels = if stereo { 2 } else { 1 };
    let mut samples: Vec<i32> = Vec::with_capacity(n * channels);
    for i in 0..n {
        samples.push(to_i24(l[i]));
        if stereo {
            samples.push(to_i24(r[i]));
        }
    }
    // FLAC rellena con ceros el último bloque: se elige el tamaño de bloque que deja menos relleno
    // (menos de 256 muestras), así otros reproductores no oyen silencio de más al final.
    let block = [4096usize, 3072, 2048, 1536, 1024, 768, 512, 384, 256].into_iter().min_by_key(|b| (b - n % b) % b).unwrap_or(4096);
    let mut config = flacenc::config::Encoder::default();
    config.block_size = block;
    let config = config.into_verified().map_err(|_| "configuración FLAC inválida".to_string())?;
    let source = flacenc::source::MemSource::from_samples(&samples, channels, 24, sr as usize);
    let stream = flacenc::encode_with_fixed_block_size(&config, source, config.block_size).map_err(|e| format!("no se pudo codificar FLAC: {e:?}"))?;
    let mut sink = flacenc::bitsink::ByteSink::new();
    stream.write(&mut sink).map_err(|e| format!("no se pudo codificar FLAC: {e:?}"))?;
    Ok(sink.as_slice().to_vec())
}

fn encode_mp3(sr: u32, l: &[f32], r: &[f32], stereo: bool) -> Result<Vec<u8>, String> {
    use mp3lame_encoder::{Bitrate, Builder, DualPcm, FlushNoGap, MonoPcm, Quality};
    if !MP3_RATES.contains(&sr) {
        return Err(format!("el MP3 no admite {} Hz; guarda en WAV o FLAC", sr));
    }
    let err = |what: &str| format!("no se pudo preparar el MP3 ({what})");
    let mut b = Builder::new().ok_or("no se pudo iniciar el codificador MP3")?;
    b.set_num_channels(if stereo { 2 } else { 1 }).map_err(|_| err("canales"))?;
    b.set_sample_rate(sr).map_err(|_| err("frecuencia"))?;
    b.set_brate(Bitrate::Kbps256).map_err(|_| err("bitrate"))?;
    b.set_quality(Quality::Best).map_err(|_| err("calidad"))?;
    let mut enc = b.build().map_err(|_| err("inicio"))?;
    let mut out: Vec<u8> = vec![];
    let n = if stereo { l.len().min(r.len()) } else { l.len() };
    for start in (0..n).step_by(48_000) {
        let end = (start + 48_000).min(n);
        // LAME escribe directo en el espacio libre del vector: hay que reservarlo antes.
        out.reserve(mp3lame_encoder::max_required_buffer_size(end - start));
        let lc: Vec<f32> = l[start..end].iter().map(|v| v.clamp(-1.0, 1.0)).collect();
        if stereo {
            let rc: Vec<f32> = r[start..end].iter().map(|v| v.clamp(-1.0, 1.0)).collect();
            enc.encode_to_vec(DualPcm { left: &lc, right: &rc }, &mut out).map_err(|e| format!("no se pudo codificar MP3: {e:?}"))?;
        } else {
            enc.encode_to_vec(MonoPcm(&lc), &mut out).map_err(|e| format!("no se pudo codificar MP3: {e:?}"))?;
        }
    }
    out.reserve(8192);
    enc.flush_to_vec::<FlushNoGap>(&mut out).map_err(|e| format!("no se pudo cerrar el MP3: {e:?}"))?;
    Ok(out)
}

/// Escribe a un temporal único junto al destino y lo renombra: el archivo anterior solo se
/// reemplaza cuando el nuevo está completo. Nunca pisa un temporal ajeno.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}-{}.tmp", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let tmp = PathBuf::from(tmp);
    let mut created = false;
    let res = (|| -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        created = true;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if let Err(e) = res {
        if created {
            let _ = std::fs::remove_file(&tmp);
        }
        return Err(format!("no se pudo guardar: {e}"));
    }
    Ok(())
}
