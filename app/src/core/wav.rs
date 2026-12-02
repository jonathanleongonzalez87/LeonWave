//! Lectura y escritura de WAV (PCM 8/16/24/32 bits y float 32), sin dependencias.

pub struct Wav {
    pub sample_rate: u32,
    /// Canales y formato del archivo original (para avisar de pérdidas al volver a guardarlo).
    pub channels: usize,
    pub bits: u16,
    pub float: bool,
    pub l: Vec<f32>,
    pub r: Option<Vec<f32>>,
}

fn u16le(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}
fn u32le(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

pub fn read(bytes: &[u8]) -> Result<Wav, String> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("no es un archivo WAV".into());
    }
    let mut i = 12;
    let (mut fmt, mut ch, mut sr, mut bits) = (0u16, 0u16, 0u32, 0u16);
    let mut data: Option<&[u8]> = None;
    while i + 8 <= bytes.len() {
        let id = &bytes[i..i + 4];
        let size = u32le(bytes, i + 4) as usize;
        let body = i + 8;
        let end = (body + size).min(bytes.len());
        if id == b"fmt " && size >= 16 {
            fmt = u16le(bytes, body);
            ch = u16le(bytes, body + 2);
            sr = u32le(bytes, body + 4);
            bits = u16le(bytes, body + 14);
            if fmt == 0xFFFE && size >= 26 {
                fmt = u16le(bytes, body + 24);
            }
        } else if id == b"data" {
            data = Some(&bytes[body..end]);
        }
        i = body + size + (size & 1);
    }
    let data = data.ok_or("el WAV no tiene datos")?;
    if ch == 0 || sr == 0 {
        return Err("formato WAV inválido".into());
    }
    let bps = (bits as usize).div_ceil(8);
    let frame = bps * ch as usize;
    if frame == 0 {
        return Err("formato WAV inválido".into());
    }
    let frames = data.len() / frame;
    // Se comprueba antes de reservar memoria: un archivo hostil no puede pedir gigas.
    if frames > super::audio_io::MAX_FRAMES {
        return Err("el audio es demasiado largo para abrirlo".into());
    }
    let mut chans = vec![Vec::with_capacity(frames); ch.min(2) as usize];
    for f in 0..frames {
        for (c, out) in chans.iter_mut().enumerate() {
            let o = f * frame + c * bps;
            let s = &data[o..o + bps];
            let v = match (fmt, bits) {
                (1, 8) => (s[0] as f32 - 128.0) / 128.0,
                (1, 16) => i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.0,
                (1, 24) => (i32::from_le_bytes([0, s[0], s[1], s[2]]) >> 8) as f32 / 8_388_608.0,
                (1, 32) => i32::from_le_bytes([s[0], s[1], s[2], s[3]]) as f32 / 2_147_483_648.0,
                (3, 32) => f32::from_le_bytes([s[0], s[1], s[2], s[3]]),
                _ => return Err(format!("formato no soportado ({fmt}, {bits} bits)")),
            };
            out.push(v);
        }
    }
    let mut it = chans.into_iter();
    let l = it.next().unwrap_or_default();
    Ok(Wav { sample_rate: sr, channels: ch as usize, bits, float: fmt == 3, l, r: it.next() })
}

/// Codifica PCM de 24 bits, estéreo o mono (resolución del diseño: "48.0 kHz · 24-bit").
pub fn encode(sr: u32, l: &[f32], r: &[f32], stereo: bool) -> Vec<u8> {
    let ch: usize = if stereo { 2 } else { 1 };
    let n = if stereo { l.len().min(r.len()) } else { l.len() };
    let data_len = (n * 3 * ch) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(ch as u16).to_le_bytes());
    out.extend_from_slice(&sr.to_le_bytes());
    out.extend_from_slice(&(sr * 3 * ch as u32).to_le_bytes());
    out.extend_from_slice(&((3 * ch) as u16).to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for i in 0..n {
        let frame = [l[i], if stereo { r[i] } else { 0.0 }];
        for v in &frame[..ch] {
            let s = (v.clamp(-1.0, 1.0) * 8_388_607.0) as i32;
            out.extend_from_slice(&s.to_le_bytes()[0..3]);
        }
    }
    out
}

/// Escribe PCM de 24 bits (de forma atómica).
pub fn write(path: &std::path::Path, sr: u32, l: &[f32], r: &[f32]) -> Result<(), String> {
    super::audio_io::atomic_write(path, &encode(sr, l, r, true))
}
