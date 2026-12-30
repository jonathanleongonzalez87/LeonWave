//! Operadores de Kratos (Issue #70). La preescucha y la biblioteca no tocan el proyecto (`ui_only`);
//! «añadir a la sesión» crea el medio y el clip en un solo paso deshacible.

use super::{f, u};
use crate::api::{op, Addon, AddonManifest, Registrar, Stage, API_VERSION};
use crate::core::project::{AudioFile, Clip, Track, PALETTE};

pub struct KratosModule;

impl Addon for KratosModule {
    fn manifest(&self) -> AddonManifest {
        AddonManifest { id: "kratos".into(), name: "Kratos".into(), version: "1.0.0".into(), api_version: API_VERSION, author: "LeonWave".into(), description: "Diseño sonoro rápido: biblioteca de sonidos reales, corte de golpes y preescucha.".into(), permissions: vec![], stage: Stage::Core }
    }
    fn register(&self, r: &mut Registrar) -> Result<(), String> {
        r.operator(op("set_root", "Elegir carpeta de la biblioteca", |cx, a| {
            let p = super::s(a, "path").ok_or("falta la carpeta")?;
            cx.ctx.kratos.set_root(std::path::Path::new(p), true)?;
            Ok(String::new())
        }).ui_only().category("Kratos"))?;
        r.operator(op("rescan", "Reescanear la biblioteca", |cx, _| {
            cx.ctx.kratos.rescan();
            Ok("Reescaneando la biblioteca…".into())
        }).ui_only().category("Kratos"))?;
        r.operator(op("select", "Elegir sonido", |cx, a| {
            cx.ctx.kratos.select(u(a, "index").ok_or("falta el sonido")? as usize);
            Ok(String::new())
        }).ui_only().category("Kratos"))?;
        r.operator(op("preview", "Preescuchar", |cx, a| {
            let loaded = cx.ctx.kratos.loaded().ok_or("El sonido todavía se está cargando")?;
            let dur = loaded.l.len() as f64 / loaded.rate as f64;
            cx.ctx.kratos.preview(f(a, "start").unwrap_or(0.0), f(a, "end").unwrap_or(dur))?;
            Ok(String::new())
        }).ui_only().category("Kratos"))?;
        r.operator(op("stop", "Detener preescucha", |cx, _| {
            cx.ctx.kratos.stop();
            Ok(String::new())
        }).ui_only().category("Kratos"))?;

        // Crea un medio nuevo con el trozo elegido y un clip en el cabezal (pista seleccionada o pista nueva).
        r.operator(op("add_to_session", "Añadir sonido a la sesión", |cx, a| {
            let loaded = cx.ctx.kratos.loaded().ok_or("El sonido todavía se está cargando")?;
            let asset = cx.ctx.kratos.selected_asset().ok_or("Elige un sonido de la biblioteca")?;
            let dur = loaded.l.len() as f64 / loaded.rate as f64;
            let (s, e) = (f(a, "start").unwrap_or(0.0).clamp(0.0, dur), f(a, "end").unwrap_or(dur).clamp(0.0, dur));
            let hit = u(a, "hit");
            let (l, r) = crate::core::kratos::prepare_slice(&loaded, s, e);
            if l.len() < loaded.rate as usize / 100 {
                return Err("El trozo es demasiado corto".into());
            }
            let title: String = match hit {
                Some(h) => format!("{} {:02}", asset.name, h + 1),
                None => asset.name.clone(),
            }.chars().take(60).collect();
            insert_clip(cx, &title, loaded.rate, l, r)
        }).category("Kratos"))?;
        // La interpretación capturada del pad entra como un clip nuevo.
        r.operator(op("add_capture", "Añadir captura del pad a la sesión", |cx, _| {
            let (rate, l, r) = cx.ctx.kratos.take_captured().ok_or("No hay captura: pulsa «Capturar», toca el pad y vuelve a pulsarlo")?;
            let n = cx.project.files.len() + 1;
            insert_clip(cx, &format!("Olympus {n}"), rate, l, r)
        }).category("Kratos"))?;
        // Tartarus: la voz puede ser el archivo activo de la sesión (o su selección); el resultado entra como clip.
        r.operator(op("tartarus_use_active", "Tartarus: usar el archivo activo como voz", |cx, _| {
            let f = cx.project.files.iter().find(|f| f.id == cx.ctx.active_file).ok_or("No hay archivo activo en la sesión")?;
            let n = f.l.len().min(f.r.len());
            let rate = f.sample_rate.max(1) as f64;
            let (s, e) = cx.ctx.selection;
            let (a, b) = if e > s + 0.01 { (((s * rate) as usize).min(n), ((e * rate) as usize).min(n)) } else { (0, n) };
            let b = b.min(a + (crate::core::kratos::TAR_MAX_SECS * rate) as usize);
            if b <= a + 64 {
                return Err("La selección está vacía".into());
            }
            let name = f.name.clone();
            cx.ctx.kratos.set_tar_source_from(name.clone(), f.sample_rate, f.l[a..b].to_vec(), f.r[a..b].to_vec());
            Ok(format!("Voz de Tartarus: {name} ({:.1} s)", (b - a) as f64 / rate))
        }).ui_only().category("Kratos"))?;
        r.operator(op("add_tartarus", "Añadir resultado de Tartarus a la sesión", |cx, _| {
            let (rate, l, r) = cx.ctx.kratos.take_tar_out().ok_or("Todavía no hay resultado: pulsa UNLEASH")?;
            let n = cx.project.files.len() + 1;
            insert_clip(cx, &format!("Tartarus {n}"), rate, l, r)
        }).category("Kratos"))?;
        // La mezcla de las capas de Ares entra como un clip nuevo.
        r.operator(op("add_arsenal", "Añadir arsenal de Ares a la sesión", |cx, _| {
            let (rate, l, r) = cx.ctx.kratos.render_arsenal().ok_or("Asigna al menos un sonido a una capa de Ares")?;
            let n = cx.project.files.len() + 1;
            insert_clip(cx, &format!("Ares {n}"), rate, l, r)
        }).category("Kratos"))?;
        Ok(())
    }
}

/// Crea el medio y un clip en el cabezal (pista seleccionada o pista nueva).
fn insert_clip(cx: &mut crate::api::OpCx, title: &str, rate: u32, l: Vec<f32>, r: Vec<f32>) -> Result<String, String> {
    if l.len() > crate::core::audio_io::MEMORY_FRAMES_BUDGET.saturating_sub(cx.project.memory_frames()) {
        return Err("No hay memoria suficiente en la sesión".into());
    }
    if cx.project.files.len() >= 4096 || cx.project.tracks.len() >= 1024 {
        return Err("demasiados archivos o pistas en la sesión".into());
    }
    let fid = cx.project.alloc_id();
    let color = PALETTE[cx.project.files.len() % PALETTE.len()];
    let file = AudioFile::new(fid, &format!("{title}.wav"), color, rate, l, Some(r));
    let len = file.duration();
    cx.project.files.push(file);
    let tid = match cx.ctx.selected_track.filter(|id| cx.project.tracks.iter().any(|t| t.id == *id)) {
        Some(t) => t,
        None => {
            let id = cx.project.alloc_id();
            cx.project.tracks.push(Track { id, name: title.chars().take(24).collect(), color, mute: false, solo: false, arm: false, fx: false, phase: false, input: 0, pan: 0.0, vol: 0.8, vol_env: Default::default(), pan_env: Default::default(), fx_slots: vec![], spatial: None, route: Default::default(), clips: vec![] });
            id
        }
    };
    let start = cx.ctx.playhead.max(0.0);
    let need = ((start + len) / cx.project.bar_len()).ceil() as u32;
    cx.project.bars = cx.project.bars.max(need.min(crate::core::project::MAX_BARS));
    let cid = cx.project.alloc_id();
    let tr = cx.project.track_mut(tid).ok_or("pista inexistente")?;
    tr.clips.push(Clip { id: cid, title: title.to_string(), file: fid, start, offset: 0.0, len, gain: 1.0, fade_in: 0.0, fade_out: 0.0, group: None, vol_env: Default::default(), pan_env: Default::default(), fx_slots: vec![], takes: None });
    cx.ctx.selected_track = Some(tid);
    cx.ctx.selected_clip = Some((tid, cid));
    Ok(format!("«{title}» añadido en {:.1} s", start))
}
