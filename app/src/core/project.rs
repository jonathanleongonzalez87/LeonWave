//! Datos del proyecto (equivalente a `bpy.data`): archivos de audio, pistas, clips y mezcla.
//! Todo lo que cambia aquí pasa por un operador, así el deshacer/rehacer lo cubre.
//! Los buffers de audio viven en `Arc`: copiar el proyecto para deshacer es barato
//! y solo se duplica un canal cuando un operador lo modifica (copy-on-write).

use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::samples::Samples;
use super::synth;

static VERSION: AtomicU64 = AtomicU64::new(1);

/// Versión global única: sirve de llave para cachés (picos, espectro, mezcla).
pub fn next_version() -> u64 {
    VERSION.fetch_add(1, Ordering::Relaxed)
}

pub const SESSION_RATE: u32 = 48_000;

#[derive(Clone, Debug)]
pub struct Marker {
    pub name: String,
    pub time: f64,
}

#[derive(Clone)]
pub struct AudioFile {
    pub id: u32,
    pub name: String,
    pub color: [u8; 3],
    pub sample_rate: u32,
    pub stereo: bool,
    pub l: Samples,
    pub r: Samples,
    pub version: u64,
    pub dirty: bool,
    pub markers: Vec<Marker>,
    /// Si el archivo solo creció al final desde `(versión, largo)`, los picos se pueden completar sin recalcular todo.
    pub grow: Option<(u64, usize)>,
}

impl AudioFile {
    pub fn new<S: Into<Samples>>(id: u32, name: &str, color: [u8; 3], sample_rate: u32, l: S, r: Option<S>) -> Self {
        let stereo = r.is_some();
        let l: Samples = l.into();
        let r = match r {
            Some(r) => r.into(),
            None => l.clone(),
        };
        Self { id, name: name.to_string(), color, sample_rate, stereo, l, r, version: next_version(), dirty: false, markers: vec![], grow: None }
    }
    pub fn len(&self) -> usize {
        self.l.len()
    }
    pub fn is_long(&self) -> bool {
        self.len() > super::audio_io::LONG_FRAMES
    }
    /// El archivo de audio del que salió tal cual está (sin ediciones), si lo hay.
    pub fn source(&self) -> Option<&super::samples::Origin> {
        let l = self.l.origin().filter(|o| o.channel == 0 && o.stereo == self.stereo)?;
        if self.stereo {
            self.r.origin().filter(|o| o.channel == 1 && o.path == l.path)?;
        }
        Some(l)
    }
    /// ¿Falta su archivo y suena como silencio?
    pub fn is_missing(&self) -> bool {
        self.source().is_some_and(|o| o.missing)
    }
    /// Por qué no se puede editar, procesar ni exportar (si no se puede).
    pub fn locked(&self) -> Option<&'static str> {
        if self.is_missing() {
            Some(super::audio_io::MISSING_MSG)
        } else {
            self.is_long().then_some(super::audio_io::LONG_MSG)
        }
    }
    pub fn duration(&self) -> f64 {
        self.len() as f64 / self.sample_rate as f64
    }
    pub fn to_index(&self, t: f64) -> usize {
        ((t.max(0.0) * self.sample_rate as f64) as usize).min(self.len())
    }
    /// Añade audio al final (grabación en vivo). Conserva el origen del crecimiento para completar los picos.
    pub fn append(&mut self, l: &[f32], r: &[f32]) {
        let from = self.grow.unwrap_or((self.version, self.len()));
        let (fl, fr) = self.channels_mut();
        fl.extend_from_slice(l);
        fr.extend_from_slice(r);
        self.grow = Some(from);
    }
    /// Cambia el audio por el de una toma recién cerrada, enlazado a su archivo.
    pub fn set_take(&mut self, l: Samples, r: Samples) {
        self.l = l;
        self.r = r;
        self.stereo = true;
        self.grow = None;
        self.dirty = false;
        self.version = next_version();
    }
    /// Acceso mutable a los dos canales; marca la versión nueva y "modificado".
    pub fn channels_mut(&mut self) -> (&mut Vec<f32>, &mut Vec<f32>) {
        self.grow = None;
        self.version = next_version();
        self.dirty = true;
        if !self.stereo {
            // En mono ambos canales comparten datos: se editan juntos y se vuelven a unir.
            let l = self.l.make_mut();
            let r = self.r.make_mut();
            return (l, r);
        }
        (self.l.make_mut(), self.r.make_mut())
    }
    /// Tras editar un archivo mono, ambos canales vuelven a apuntar al mismo buffer.
    pub fn relink_mono(&mut self) {
        if !self.stereo {
            self.r = self.l.clone();
        }
    }
    pub fn color32(&self) -> eframe::egui::Color32 {
        eframe::egui::Color32::from_rgb(self.color[0], self.color[1], self.color[2])
    }
}

#[derive(Clone, Debug)]
pub struct Clip {
    pub id: u32,
    pub title: String,
    pub file: u32,
    /// Inicio en la sesión (segundos).
    pub start: f64,
    /// Desde qué punto del archivo fuente se lee (segundos).
    pub offset: f64,
    pub len: f64,
    /// Ganancia lineal del clip (1.0 = 0 dB).
    pub gain: f32,
    pub fade_in: f64,
    pub fade_out: f64,
    /// Grupo (G / U): los clips del mismo grupo se seleccionan, mueven, copian y dividen juntos.
    pub group: Option<u32>,
    /// Envolventes del clip (tiempos relativos al inicio del clip): ganancia lineal 0..2 y paneo -100..100.
    pub vol_env: Env,
    pub pan_env: Env,
    /// Cadena de efectos del clip (Issue #110): sobre su audio, antes de su ganancia y fundidos.
    pub fx_slots: Vec<FxSlot>,
    /// Grabado en bucle: las demás tomas están en el mismo archivo.
    pub takes: Option<Takes>,
}

impl Clip {
    pub fn end(&self) -> f64 {
        self.start + self.len
    }
    /// Toma que suena (desde 0) y cuántas hay, para un clip grabado en bucle.
    pub fn take_index(&self, file_secs: f64) -> Option<(usize, usize)> {
        let t = self.takes?;
        let n = t.count(file_secs);
        Some((((self.offset - t.first + 1e-6) / t.len).floor().max(0.0).min((n - 1) as f64) as usize, n))
    }
}

/// Tomas de una grabación en bucle: todas van seguidas en el mismo archivo, una por vuelta.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Takes {
    /// Punto del archivo donde la primera vuelta pasa por el inicio del bucle (s).
    pub first: f64,
    /// Duración de una vuelta (s).
    pub len: f64,
}

/// Una última vuelta incompleta más corta que esto no cuenta como toma.
const MIN_PARTIAL_TAKE: f64 = 0.5;

impl Takes {
    pub fn count(&self, file_secs: f64) -> usize {
        1 + ((file_secs - self.first - MIN_PARTIAL_TAKE) / self.len).floor().clamp(0.0, 100_000.0) as usize
    }
}

/// Clip de la pista de video: un trozo de un video del disco colocado en la línea de tiempo.
/// Los datos del video (tasa, tamaño, duración) se guardan para no tener que volver a leerlo al abrir.
#[derive(Clone, Debug)]
pub struct VideoClip {
    pub id: u32,
    pub title: String,
    /// Ruta del video original (nunca se modifica).
    pub path: String,
    /// Inicio en la sesión (segundos).
    pub start: f64,
    /// Desde qué punto del video se muestra (segundos).
    pub offset: f64,
    pub len: f64,
    /// Duración total del video fuente.
    pub src_len: f64,
    pub fps: f64,
    pub width: u32,
    pub height: u32,
    pub codec: String,
    /// Clip de audio (id) extraído de este video: se mueve junto con él.
    pub audio_clip: Option<u32>,
    /// Pista (carril) de video, desde 0 (V1). En reproducción manda la más alta.
    pub lane: u32,
    /// Grupo al que pertenece (un video importado queda agrupado con su audio).
    pub group: Option<u32>,
}

/// Máximo de pistas de video.
pub const MAX_VIDEO_LANES: u32 = 8;

impl VideoClip {
    pub fn end(&self) -> f64 {
        self.start + self.len
    }
}

#[derive(Clone, Debug)]
pub struct Track {
    pub id: u32,
    pub name: String,
    pub color: [u8; 3],
    pub mute: bool,
    pub solo: bool,
    pub arm: bool,
    pub fx: bool,
    pub phase: bool,
    /// Canal de entrada al grabar: 0 = automático (canales 1 y 2), n = el canal n como mono.
    pub input: u8,
    /// -100 (izquierda) .. 100 (derecha)
    pub pan: f32,
    /// Posición del fader 0..1 (0.8 = 0 dB).
    pub vol: f32,
    pub clips: Vec<Clip>,
    /// Envolventes de la pista (tiempos de la sesión): posición del fader 0..1 y paneo -100..100.
    /// Con nodos, mandan sobre `vol` / `pan`, y el fader los sigue en el cabezal.
    pub vol_env: Env,
    pub pan_env: Env,
    /// Cadena de efectos de la pista (Issue #110): antes de su volumen y paneo. Suena solo con el
    /// botón FX (`fx`) encendido.
    pub fx_slots: Vec<FxSlot>,
    /// Fuente de la escena acústica (Issue #125). `None` = la pista no es fuente y suena como siempre.
    pub spatial: Option<super::spatial::Source>,
    /// Ruteo: bus, salida y envíos (Issue #5).
    pub route: Route,
}

/// Envíos máximos por pista.
pub const MAX_SENDS: usize = 8;

/// Envío de una pista a un bus: `level` es la posición de un fader (0..1, 0,8 = 0 dB).
/// Pre-fader toma la señal después de la cadena de efectos y antes de volumen y fase; post-fader,
/// después de ellos (con su envolvente de volumen).
#[derive(Clone, Debug, PartialEq)]
pub struct Send {
    pub bus: u32,
    pub level: f32,
    pub pre: bool,
}

/// Ruteo de una pista: si es un bus (sin clips: suma lo que le llega y lo procesa con su propia
/// cadena, volumen y paneo), a dónde sale (`None` = master) y sus envíos.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Route {
    pub bus: bool,
    pub output: Option<u32>,
    pub sends: Vec<Send>,
}

impl Route {
    /// Ids a los que esta pista manda señal (salida y envíos).
    pub fn targets(&self) -> impl Iterator<Item = u32> + '_ {
        self.output.into_iter().chain(self.sends.iter().map(|s| s.bus))
    }
}

/// ¿Llega señal de `from` hasta `to` siguiendo salidas y envíos? (Para no crear ciclos.)
pub fn route_reaches(tracks: &[Track], from: u32, to: u32) -> bool {
    let mut stack = vec![from];
    let mut seen: Vec<u32> = vec![];
    while let Some(id) = stack.pop() {
        if id == to {
            return true;
        }
        if seen.contains(&id) {
            continue;
        }
        seen.push(id);
        if let Some(t) = tracks.iter().find(|t| t.id == id) {
            stack.extend(t.route.targets());
        }
    }
    false
}

/// Deja los ruteos de las pistas válidos: solo hacia buses que existen, sin ir a sí mismas, sin
/// ciclos, sin envíos repetidos al mismo bus y con niveles finitos. Lo usa la carga de sesiones.
pub fn sanitize_routes(tracks: &mut [Track]) {
    let bus_ids: Vec<u32> = tracks.iter().filter(|t| t.route.bus).map(|t| t.id).collect();
    let wanted: Vec<(Option<u32>, Vec<Send>)> = tracks.iter_mut().map(|t| (t.route.output.take(), std::mem::take(&mut t.route.sends))).collect();
    for (i, (out, sends)) in wanted.into_iter().enumerate() {
        let id = tracks[i].id;
        let ok = |tracks: &[Track], to: u32| to != id && bus_ids.contains(&to) && !route_reaches(tracks, to, id);
        if let Some(o) = out.filter(|o| ok(tracks, *o)) {
            tracks[i].route.output = Some(o);
        }
        for s in sends {
            if tracks[i].route.sends.len() >= MAX_SENDS || tracks[i].route.sends.iter().any(|x| x.bus == s.bus) || !ok(tracks, s.bus) || !s.level.is_finite() {
                continue;
            }
            tracks[i].route.sends.push(Send { bus: s.bus, level: s.level.clamp(0.0, 1.0), pre: s.pre });
        }
    }
}

/// Nodos máximos por envolvente.
pub const MAX_ENV_NODES: usize = 2048;

/// Línea con nodos (tiempo, valor), ordenada por tiempo, con interpolación lineal y valores fijos fuera de los extremos.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Env {
    pub nodes: Vec<(f64, f32)>,
}

impl Env {
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
    pub fn value_at(&self, t: f64) -> Option<f32> {
        let n = &self.nodes;
        let first = n.first()?;
        let last = n.last()?;
        if t <= first.0 {
            return Some(first.1);
        }
        if t >= last.0 {
            return Some(last.1);
        }
        let i = n.partition_point(|x| x.0 <= t);
        let (a, b) = (n[i - 1], n[i]);
        let k = ((t - a.0) / (b.0 - a.0).max(1e-12)) as f32;
        Some(a.1 + (b.1 - a.1) * k)
    }
    /// Pone un nodo en `t`: si hay uno a menos de `tol` segundos lo cambia, si no lo inserta. Devuelve su posición.
    pub fn set_node(&mut self, t: f64, v: f32, tol: f64) -> Option<usize> {
        let t = t.max(0.0);
        if let Some(i) = self.nodes.iter().position(|n| (n.0 - t).abs() < tol) {
            self.nodes[i].1 = v;
            return Some(i);
        }
        if self.nodes.len() >= MAX_ENV_NODES {
            return None;
        }
        let i = self.nodes.partition_point(|x| x.0 < t);
        self.nodes.insert(i, (t, v));
        Some(i)
    }
    /// Mueve el nodo `i` sin cruzar a sus vecinos.
    pub fn move_node(&mut self, i: usize, t: f64, v: f32) -> bool {
        if i >= self.nodes.len() {
            return false;
        }
        let lo = if i > 0 { self.nodes[i - 1].0 + 1e-4 } else { 0.0 };
        let hi = if i + 1 < self.nodes.len() { self.nodes[i + 1].0 - 1e-4 } else { f64::MAX };
        self.nodes[i] = (t.clamp(lo, hi.max(lo)), v);
        true
    }
    /// Parte la envolvente en `at`: (izquierda, derecha con tiempos desde 0).
    pub fn split(&self, at: f64) -> (Env, Env) {
        if self.nodes.is_empty() {
            return (Env::default(), Env::default());
        }
        let v = self.value_at(at).unwrap_or(0.0);
        let mut l: Vec<(f64, f32)> = self.nodes.iter().copied().filter(|n| n.0 < at).collect();
        l.push((at, v));
        let mut r: Vec<(f64, f32)> = vec![(0.0, v)];
        r.extend(self.nodes.iter().filter(|n| n.0 > at).map(|n| (n.0 - at, n.1)));
        (Env { nodes: l }, Env { nodes: r })
    }
    /// El origen se corre `d` segundos hacia adelante (recorte del inicio): los tiempos bajan `d`.
    pub fn shift_origin(&mut self, d: f64) {
        if self.nodes.is_empty() || d == 0.0 {
            return;
        }
        if d > 0.0 {
            let v = self.value_at(d).unwrap_or(0.0);
            self.nodes.retain(|n| n.0 > d);
            self.nodes.insert(0, (d, v));
        }
        for n in self.nodes.iter_mut() {
            n.0 = (n.0 - d).max(0.0);
        }
    }
    /// Limpia datos externos: finitos, acotados, ordenados y sin exceso de nodos.
    pub fn sanitize(nodes: &[(f64, f32)], lo: f32, hi: f32) -> Env {
        let mut v: Vec<(f64, f32)> = nodes.iter().filter(|n| n.0.is_finite() && n.1.is_finite()).take(MAX_ENV_NODES).map(|n| (n.0.clamp(0.0, 86_400.0), n.1.clamp(lo, hi))).collect();
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        Env { nodes: v }
    }
}

impl Track {
    /// Fader en el instante `t` de la sesión: el valor de la envolvente si la hay, si no el fijo.
    pub fn vol_at(&self, t: f64) -> f32 {
        self.vol_env.value_at(t).unwrap_or(self.vol)
    }
    pub fn pan_at(&self, t: f64) -> f32 {
        self.pan_env.value_at(t).unwrap_or(self.pan)
    }
    pub fn color32(&self) -> eframe::egui::Color32 {
        eframe::egui::Color32::from_rgb(self.color[0], self.color[1], self.color[2])
    }
}

/// Un efecto del Bastidor (cadena del bus master). `params` dice qué es y cómo suena.
#[derive(Clone, Debug, PartialEq)]
pub struct FxSlot {
    pub name: String,
    pub enabled: bool,
    pub params: super::fx::FxParams,
}

impl FxSlot {
    pub fn detail(&self) -> String {
        self.params.summary()
    }
}

/// Efectos máximos en la pila del bastidor.
pub const MAX_FX_SLOTS: usize = 16;

/// Bastidor de la sesión de demostración: EQ (realce vocal) y compresor, encendidos.
pub fn demo_fx_slots() -> Vec<FxSlot> {
    use super::fx::{CompParams, EqParams, FxParams};
    vec![
        FxSlot { name: "EQ Paramétrico".into(), enabled: true, params: FxParams::Eq(EqParams::vocal_lift()) },
        FxSlot { name: "Compresor".into(), enabled: true, params: FxParams::Comp(CompParams::default()) },
    ]
}

/// Nombre para un efecto nuevo: el del tipo y, si ya hay uno igual, «Compresor 2», «Compresor 3»…
pub fn fx_unique_name(slots: &[FxSlot], base: &str) -> String {
    if !slots.iter().any(|s| s.name == base) {
        return base.to_string();
    }
    (2..).map(|n| format!("{base} {n}")).find(|c| !slots.iter().any(|s| &s.name == c)).unwrap_or_else(|| base.to_string())
}

#[derive(Clone)]
pub struct Project {
    pub session_name: String,
    pub files: Vec<AudioFile>,
    pub tracks: Vec<Track>,
    /// Fader master 0..1 (0.8 = 0 dB).
    pub master_vol: f32,
    pub out_gain_db: f32,
    pub fx_slots: Vec<FxSlot>,
    pub tempo: f32,
    pub bars: u32,
    /// Pista de video de la sesión (clips de video colocados en el tiempo).
    pub video_clips: Vec<VideoClip>,
    /// Pistas de video creadas (mínimo; las ocupadas siempre cuentan).
    pub video_lanes: u32,
    /// Tasa de cuadros de la sesión y timecode de su inicio (01:00:00:00 por defecto).
    pub frame_rate: super::timecode::FrameRate,
    pub tc_start: [u32; 4],
    /// Datos de addons/módulos por espacio de nombres ("addon.spectrum", "core.spectrum").
    pub ext: BTreeMap<String, Value>,
    pub next_id: u32,
    /// Escena acústica de la sesión (Issue #125): entorno y oyente compartidos por las fuentes.
    pub spatial: super::spatial::Scene,
}

pub const PALETTE: [[u8; 3]; 6] = [
    [0xFD, 0x67, 0x24],
    [0xC5, 0x8F, 0x5E],
    [0x10, 0xB9, 0x81],
    [0xF5, 0x9E, 0x0B],
    [0x38, 0xBD, 0xF8],
    [0xA7, 0x8B, 0xFA],
];

/// Paleta ampliada para colorear pistas (4 filas × 8): cálidos vivos, fríos, tierras y neutros.
pub const TRACK_COLORS: [[u8; 3]; 32] = [
    [0xFD, 0x67, 0x24], [0xFF, 0x8A, 0x4C], [0xF5, 0x9E, 0x0B], [0xFB, 0xBF, 0x24], [0xEF, 0x44, 0x44], [0xFB, 0x71, 0x85], [0xF4, 0x72, 0xB6], [0xE8, 0x79, 0xF9],
    [0xA7, 0x8B, 0xFA], [0x81, 0x8C, 0xF8], [0x38, 0xBD, 0xF8], [0x22, 0xD3, 0xEE], [0x2D, 0xD4, 0xBF], [0x10, 0xB9, 0x81], [0x34, 0xD3, 0x99], [0x84, 0xCC, 0x16],
    [0xC5, 0x8F, 0x5E], [0x86, 0x56, 0x32], [0xD4, 0xA3, 0x73], [0xE9, 0xC4, 0x6A], [0xB4, 0x53, 0x09], [0x9A, 0x34, 0x12], [0x7C, 0x2D, 0x12], [0xA1, 0x62, 0x07],
    [0xF2, 0xE8, 0xDA], [0xB5, 0xA8, 0x98], [0x6B, 0x62, 0x5A], [0x94, 0xA3, 0xB8], [0x64, 0x74, 0x8B], [0x0E, 0x74, 0x90], [0x04, 0x78, 0x57], [0x6D, 0x28, 0xD9],
];

/// Compases máximos de la sesión: a 400 BPM son 5 horas y media; a 120 BPM, 18 horas.
pub const MAX_BARS: u32 = 32_768;

impl Project {
    pub fn session_len(&self) -> f64 {
        self.bars as f64 * 4.0 * 60.0 / self.tempo as f64
    }
    pub fn bar_len(&self) -> f64 {
        4.0 * 60.0 / self.tempo as f64
    }
    /// Muestras por canal cargadas en memoria (para el tope de memoria al abrir audio).
    pub fn loaded_frames(&self) -> usize {
        self.files.iter().map(|f| f.len()).sum()
    }
    /// Muestras por canal que ocupan memoria (sin contar las copias de trabajo en disco).
    pub fn memory_frames(&self) -> usize {
        self.files.iter().filter(|f| !f.l.on_disk()).map(|f| f.len()).sum()
    }
    /// Clip de video que se ve en el instante `t` de la sesión (el de arriba si se solapan).
    pub fn video_clip_at(&self, t: f64) -> Option<&VideoClip> {
        self.video_clips.iter().filter(|c| t >= c.start && t < c.end()).max_by_key(|c| c.lane)
    }
    /// Cuántas pistas de video se muestran: las creadas o las que tengan clips.
    pub fn lane_count(&self) -> u32 {
        if self.video_clips.is_empty() && self.video_lanes == 0 {
            return 0;
        }
        self.video_lanes.max(self.video_clips.iter().map(|c| c.lane + 1).max().unwrap_or(1)).clamp(1, MAX_VIDEO_LANES)
    }
    /// Grupo de un clip (de audio o de video).
    pub fn group_of(&self, id: u32) -> Option<u32> {
        self.tracks.iter().flat_map(|t| t.clips.iter()).find(|c| c.id == id).and_then(|c| c.group).or_else(|| self.video_clips.iter().find(|v| v.id == id).and_then(|v| v.group))
    }
    /// Amplía una selección con todos los clips de sus grupos.
    pub fn expand_groups(&self, ids: &std::collections::BTreeSet<u32>) -> std::collections::BTreeSet<u32> {
        let groups: std::collections::BTreeSet<u32> = ids.iter().filter_map(|i| self.group_of(*i)).collect();
        let mut out = ids.clone();
        if groups.is_empty() {
            return out;
        }
        out.extend(self.tracks.iter().flat_map(|t| t.clips.iter()).filter(|c| c.group.is_some_and(|g| groups.contains(&g))).map(|c| c.id));
        out.extend(self.video_clips.iter().filter(|v| v.group.is_some_and(|g| groups.contains(&g))).map(|v| v.id));
        out
    }
    /// Audio enlazado de un video: solo si siguen en el mismo grupo (U los separa).
    pub fn linked_audio(&self, v: &VideoClip) -> Option<u32> {
        let ac = v.audio_clip?;
        let g = v.group?;
        self.tracks.iter().flat_map(|t| t.clips.iter()).find(|c| c.id == ac).filter(|c| c.group == Some(g)).map(|c| c.id)
    }
    pub fn alloc_id(&mut self) -> u32 {
        self.next_id += 1;
        self.next_id
    }
    pub fn file(&self, id: u32) -> Option<&AudioFile> {
        self.files.iter().find(|f| f.id == id)
    }
    pub fn file_mut(&mut self, id: u32) -> Option<&mut AudioFile> {
        self.files.iter_mut().find(|f| f.id == id)
    }
    pub fn track(&self, id: u32) -> Option<&Track> {
        self.tracks.iter().find(|t| t.id == id)
    }
    pub fn track_mut(&mut self, id: u32) -> Option<&mut Track> {
        self.tracks.iter_mut().find(|t| t.id == id)
    }
    pub fn clip(&self, track: u32, clip: u32) -> Option<&Clip> {
        self.track(track)?.clips.iter().find(|c| c.id == clip)
    }
    pub fn clip_mut(&mut self, track: u32, clip: u32) -> Option<&mut Clip> {
        self.track_mut(track)?.clips.iter_mut().find(|c| c.id == clip)
    }
    /// Cadena de efectos de `t`, si existe (la pista o el clip pueden haberse borrado).
    pub fn chain(&self, t: super::fx::FxTarget) -> Option<&Vec<FxSlot>> {
        use super::fx::FxTarget;
        match t {
            FxTarget::Master => Some(&self.fx_slots),
            FxTarget::Track(tid) => self.track(tid).map(|t| &t.fx_slots),
            FxTarget::Clip(tid, cid) => self.clip(tid, cid).map(|c| &c.fx_slots),
        }
    }
    pub fn chain_mut(&mut self, t: super::fx::FxTarget) -> Option<&mut Vec<FxSlot>> {
        use super::fx::FxTarget;
        match t {
            FxTarget::Master => Some(&mut self.fx_slots),
            FxTarget::Track(tid) => self.track_mut(tid).map(|t| &mut t.fx_slots),
            FxTarget::Clip(tid, cid) => self.clip_mut(tid, cid).map(|c| &mut c.fx_slots),
        }
    }
    /// Nombre de la cadena para la interfaz: «Master», «Pista: Voz», «Clip: Locución 1».
    pub fn chain_label(&self, t: super::fx::FxTarget) -> String {
        use super::fx::FxTarget;
        match t {
            FxTarget::Master => "Master".into(),
            FxTarget::Track(tid) => self.track(tid).map_or("Pista".into(), |t| format!("Pista: {}", t.name)),
            FxTarget::Clip(tid, cid) => self.clip(tid, cid).map_or("Clip".into(), |c| format!("Clip: {}", c.title)),
        }
    }
    pub fn any_solo(&self) -> bool {
        self.tracks.iter().any(|t| t.solo)
    }
    /// ¿Mandar señal de `from` a `to` crearía un ciclo (o es la misma pista)?
    pub fn route_would_cycle(&self, from: u32, to: u32) -> bool {
        from == to || route_reaches(&self.tracks, to, from)
    }

    /// Sesión en blanco: sin archivos ni pistas, a 120 BPM.
    pub fn empty() -> Project {
        Project {
            session_name: "Sin_título.lwx".into(),
            files: vec![],
            tracks: vec![],
            master_vol: 0.8,
            out_gain_db: 0.0,
            fx_slots: vec![],
            tempo: 120.0,
            bars: 16,
            video_clips: vec![],
            video_lanes: 0,
            frame_rate: Default::default(),
            tc_start: super::timecode::DEFAULT_START,
            ext: BTreeMap::new(),
            next_id: 100,
            spatial: Default::default(),
        }
    }

    /// Proyecto de demostración con los medios y la sesión del diseño de LeonWave.
    pub fn demo() -> Project {
        let sr = SESSION_RATE;
        let mut files = vec![];
        let (l, r) = synth::voice(sr, 32.4, 1.1);
        let mut f1 = AudioFile::new(1, "Locución_Principal_LeonRadio.wav", PALETTE[0], sr, l, Some(r));
        f1.markers = vec![
            Marker { name: "M01 · Entrada Voz".into(), time: 3.84 },
            Marker { name: "M02 · Pico Dinámico".into(), time: 14.40 },
            Marker { name: "M03 · Cierre Sello".into(), time: 24.96 },
        ];
        files.push(f1);
        let (l, r) = synth::pad(sr, 18.0);
        files.push(AudioFile::new(2, "Cortina_Intro_Synth.wav", PALETTE[1], sr, l, Some(r)));
        let (l, r) = synth::beat(sr, 45.0, 92.0);
        files.push(AudioFile::new(3, "Beat_LoFi_Cálido_92bpm.wav", PALETTE[2], sr, l, Some(r)));
        let m = synth::whoosh(sr, 4.2);
        files.push(AudioFile::new(4, "SFX_Transición_Puma.wav", PALETTE[3], sr, m, None));

        let mut p = Project {
            session_name: "Episodio_04_LeonRadio_Mix.lwx".into(),
            files,
            tracks: vec![],
            master_vol: 0.8,
            out_gain_db: 0.0,
            fx_slots: demo_fx_slots(),
            tempo: 92.0,
            bars: 16,
            video_clips: vec![],
            video_lanes: 0,
            frame_rate: Default::default(),
            tc_start: super::timecode::DEFAULT_START,
            ext: BTreeMap::new(),
            next_id: 100,
            spatial: Default::default(),
        };
        let s = p.session_len();
        // (nombre, color, pan, vol, fx, arm, clips: (título, archivo, inicio%, ancho%, offset s, ganancia))
        type C = (&'static str, u32, f64, f64, f64, f32);
        let layout: Vec<(&str, [u8; 3], f32, f32, bool, bool, Vec<C>)> = vec![
            ("Locución", PALETTE[0], 0.0, 0.80, true, true, vec![("Intro_Voz_Toma1", 1, 0.04, 0.34, 0.0, 1.0), ("Desarrollo_BloqueA", 1, 0.44, 0.42, 14.2, 1.0)]),
            ("Cortina Synth", PALETTE[1], -15.0, 0.65, true, false, vec![("Cortina_Intro_Synth", 2, 0.01, 0.48, 0.0, 0.75), ("Outro_Ambiente", 2, 0.72, 0.25, 6.0, 0.85)]),
            ("Beat LoFi", PALETTE[2], 10.0, 0.74, false, false, vec![("Beat_LoFi_92bpm_Loop", 3, 0.12, 0.76, 0.0, 0.9)]),
            ("SFX Puma", PALETTE[3], 0.0, 0.85, true, false, vec![("Impacto_LeonWave", 4, 0.38, 0.08, 0.0, 1.0), ("Sello_Final_Puma", 4, 0.88, 0.09, 0.0, 1.0)]),
        ];
        for (name, color, pan, vol, fx, arm, clips) in layout {
            let id = p.alloc_id();
            let mut t = Track { id, name: name.into(), color, mute: false, solo: false, arm, fx, phase: false, input: 0, pan, vol, vol_env: Default::default(), pan_env: Default::default(), fx_slots: vec![], spatial: None, route: Default::default(), clips: vec![] };
            for (title, file, st, w, off, gain) in clips {
                let fdur = p.file(file).map(|f| f.duration()).unwrap_or(1.0);
                let len = (w * s).min(fdur - off).max(0.1);
                let cid = p.alloc_id();
                t.clips.push(Clip { id: cid, title: title.into(), file, start: st * s, offset: off, len, gain, fade_in: 0.0, fade_out: 0.0, group: None, vol_env: Default::default(), pan_env: Default::default(), fx_slots: vec![], takes: None });
            }
            p.tracks.push(t);
        }
        p
    }
}
