//! Pruebas del núcleo: operadores, deshacer, permisos, colisiones, promoción y alias.

use serde_json::json;

use crate::addons::host::AddonHost;
use crate::api::{OpCx, Owner, Stage};
use crate::core::context::AppContext;
use crate::core::dsp;
use crate::core::events::EventLog;
use crate::core::history::History;
use crate::core::project::Project;
use crate::core::registry::Registry;

fn setup() -> (Registry, AddonHost, EventLog) {
    let mut reg = Registry::default();
    let mut log = EventLog::default();
    let host = AddonHost::new(&mut reg, &mut log, false);
    (reg, host, log)
}

fn call(reg: &Registry, p: &mut Project, c: &mut AppContext, id: &str, args: serde_json::Value) -> Result<String, String> {
    let mut cx = OpCx { project: p, ctx: c, reg, depth: 0 };
    cx.call(id, &args)
}

#[test]
fn normalize_hits_target_and_undo_restores() {
    let (reg, _h, _l) = setup();
    let mut p = Project::demo();
    let mut c = AppContext::default();
    c.selection = (0.0, 0.0);
    let mut hist = History::default();
    let before = p.clone();
    call(&reg, &mut p, &mut c, "core.wave.normalize", json!({"target_db": -1.0})).unwrap();
    hist.push("Normalizar".into(), before, None);
    let f = p.file(1).unwrap();
    let pk = dsp::peak(f, 0, f.len());
    assert!((dsp::lin_to_db(pk) + 1.0).abs() < 0.01, "pico {pk}");
    hist.undo(&mut p);
    let f = p.file(1).unwrap();
    assert!((dsp::lin_to_db(dsp::peak(f, 0, f.len())) + 1.0).abs() > 0.5);
}

#[test]
fn amplify_3db_matches_original_preset() {
    // Amplify.xfm: "3dB Boost" = 141.254 %
    assert!((dsp::db_to_lin(3.0) * 100.0 - 141.254).abs() < 0.01);
    assert!((dsp::db_to_lin(-10.0) * 100.0 - 31.6228).abs() < 0.001);
}

#[test]
fn coalesced_history_is_one_step() {
    let mut h = History::default();
    let p = Project::demo();
    h.push("Fader".into(), p.clone(), Some("k".into()));
    h.push("Fader".into(), p.clone(), Some("k".into()));
    h.push("Fader".into(), p, Some("k".into()));
    assert_eq!(h.undo.len(), 1);
}

#[test]
fn split_and_move_clip() {
    let (reg, _h, _l) = setup();
    let mut p = Project::demo();
    let mut c = AppContext::default();
    let t = p.tracks[0].id;
    let clip = p.tracks[0].clips[0].clone();
    let mid = clip.start + clip.len / 2.0;
    call(&reg, &mut p, &mut c, "core.mt.split", json!({"track": t, "clip": clip.id, "time": mid})).unwrap();
    assert_eq!(p.tracks[0].clips.len(), 3);
    let t2 = p.tracks[1].id;
    call(&reg, &mut p, &mut c, "core.mt.move_clip", json!({"track": t, "clip": clip.id, "start": 2.0, "to_track": t2, "free": true})).unwrap();
    assert!(p.tracks[1].clips.iter().any(|x| x.id == clip.id && (x.start - 2.0).abs() < 1e-9));
}

#[test]
fn shortcut_collision_is_detected_and_core_wins() {
    let (mut reg, mut host, mut log) = setup();
    host.grant("crash_lab", crate::api::Permission::ReadProject, true);
    host.grant("crash_lab", crate::api::Permission::WriteProject, true);
    host.grant("crash_lab", crate::api::Permission::Shortcuts, true);
    host.grant("crash_lab", crate::api::Permission::Events, true);
    host.enable("crash_lab", &mut reg, &mut log).unwrap();
    assert!(reg.conflicts.iter().any(|c| c.owner == Owner::Addon("crash_lab".into())));
    let sp = crate::core::registry::Shortcut::parse("Space").unwrap();
    assert_eq!(reg.binding_for(&sp).unwrap().op, "core.transport.play");
}

#[test]
fn missing_permission_blocks_registration_atomically() {
    let (mut reg, mut host, mut log) = setup();
    assert!(host.enable("crash_lab", &mut reg, &mut log).is_err());
    assert!(reg.items_of(&Owner::Addon("crash_lab".into())).is_empty());
}

#[test]
fn promotion_keeps_old_ids_working() {
    let (mut reg, mut host, mut log) = setup();
    assert_eq!(host.find("spectrum").unwrap().stage, Stage::Approved);
    let m = host.promote("spectrum", &mut reg, &mut log).unwrap();
    assert_eq!(m.to_ns, "core.spectrum");
    assert!(reg.editor("addon.spectrum.view").is_some(), "alias del editor");
    assert_eq!(reg.editor("addon.spectrum.view").unwrap().owner, Owner::Core("spectrum".into()));
    assert!(reg.op("addon.spectrum.set_fft").is_some(), "alias del operador");
    // Volver atrás también funciona
    host.demote("spectrum", &mut reg, &mut log).unwrap();
    assert!(reg.editor("core.spectrum.view").is_some());
    assert_eq!(reg.editor("addon.spectrum.view").unwrap().owner, Owner::Addon("spectrum".into()));
}

#[test]
fn disabling_addon_removes_everything_it_registered() {
    let (mut reg, mut host, mut log) = setup();
    assert!(reg.editor("addon.spectrum.view").is_some());
    host.disable("spectrum", &mut reg, &mut log);
    assert!(reg.items_of(&Owner::Addon("spectrum".into())).is_empty());
    host.enable("spectrum", &mut reg, &mut log).unwrap();
    assert!(reg.editor("addon.spectrum.view").is_some());
}

#[test]
fn panicking_operator_is_contained() {
    let (mut reg, mut host, mut log) = setup();
    for p in [crate::api::Permission::ReadProject, crate::api::Permission::WriteProject, crate::api::Permission::Shortcuts, crate::api::Permission::Events] {
        host.grant("crash_lab", p, true);
    }
    host.enable("crash_lab", &mut reg, &mut log).unwrap();
    let mut p = Project::demo();
    let mut c = AppContext::default();
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| call(&reg, &mut p, &mut c, "addon.crash_lab.boom", json!({}))));
    assert!(r.is_err());
}

#[test]
fn split_tree_and_join() {
    let mut ws = crate::workspaces::presets().remove(0);
    let n = ws.root.max_id() + 1;
    assert!(ws.root.split(2, crate::workspaces::Dir::Vertical, n));
    assert!(ws.root.leaf(n).is_some());
    assert!(ws.root.join(n));
    assert!(ws.root.leaf(n).is_none());
    assert!(ws.root.leaf(2).is_some());
}

#[test]
fn wav_roundtrip_24bit() {
    let dir = std::env::temp_dir().join("leonwave_test.wav");
    let l = vec![0.0, 0.5, -0.5, 0.25];
    crate::core::wav::write(&dir, 48000, &l, &l).unwrap();
    let w = crate::core::wav::read(&std::fs::read(&dir).unwrap()).unwrap();
    assert_eq!(w.sample_rate, 48000);
    assert!((w.l[1] - 0.5).abs() < 1e-5);
}

// ---------------------------------------------------------------------------
// Sesiones .lwx
// ---------------------------------------------------------------------------

fn tmp_path(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("leonwave-test-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d.join(name)
}

fn small_project() -> Project {
    let mut p = Project::demo();
    // Audio corto para que las pruebas sean rápidas.
    p.files.truncate(2);
    for f in p.files.iter_mut() {
        let (l, r) = (f.l[..4800].to_vec(), f.r[..4800].to_vec());
        *f = crate::core::project::AudioFile::new(f.id, &f.name.clone(), f.color, f.sample_rate, l, Some(r));
    }
    let keep: Vec<u32> = p.files.iter().map(|f| f.id).collect();
    for t in p.tracks.iter_mut() {
        t.clips.retain(|c| keep.contains(&c.file));
    }
    p.ext.insert("addon.demo".into(), json!({"valor": 7}));
    p
}

#[test]
fn sesion_ida_y_vuelta_conserva_todo() {
    let mut p = small_project();
    p.tempo = 120.0;
    p.tracks[0].pan = -35.0;
    p.files[0].markers.push(crate::core::project::Marker { name: "M".into(), time: 0.5 });
    let path = tmp_path("ida_vuelta.lwx");
    crate::core::session::save(&path, &p).unwrap();
    let q = crate::core::session::load(&path).unwrap();
    assert_eq!(q.tempo, 120.0);
    assert_eq!(q.bars, p.bars);
    assert_eq!(q.tracks.len(), p.tracks.len());
    assert_eq!(q.tracks[0].pan, -35.0);
    assert_eq!(q.tracks[0].clips.len(), p.tracks[0].clips.len());
    assert_eq!(q.files.len(), p.files.len());
    assert_eq!(*q.files[0].l, *p.files[0].l);
    assert_eq!(*q.files[1].r, *p.files[1].r);
    assert_eq!(q.files[0].markers[0].name, "M");
    assert_eq!(q.ext["addon.demo"]["valor"], 7);
    assert!(q.next_id >= p.next_id);
    // Al guardar de nuevo no queda archivo temporal.
    crate::core::session::save(&path, &q).unwrap();
    assert!(!path.with_extension("lwx.tmp").exists());
}

#[test]
fn sesion_mono_se_guarda_una_vez() {
    let p = Project::demo();
    let mono = p.files.iter().find(|f| !f.stereo).unwrap().id;
    let path = tmp_path("mono.lwx");
    let mut small = small_project();
    small.files.push(crate::core::project::AudioFile::new(mono, "mono", [1, 2, 3], 48_000, vec![0.25; 100], None));
    crate::core::session::save(&path, &small).unwrap();
    let q = crate::core::session::load(&path).unwrap();
    let m = q.files.last().unwrap();
    assert!(!m.stereo);
    assert_eq!(m.len(), 100);
    assert!(std::sync::Arc::ptr_eq(&m.l, &m.r));
}

#[test]
fn sesion_rechaza_archivos_malos() {
    let p = small_project();
    let path = tmp_path("malo.lwx");
    crate::core::session::save(&path, &p).unwrap();
    let good = std::fs::read(&path).unwrap();
    // No es una sesión.
    assert!(crate::core::session::parse(b"hola").is_err());
    assert!(crate::core::session::parse(b"XXXX\0\0\0\0").is_err());
    // Truncado: falta audio.
    assert!(crate::core::session::parse(&good[..good.len() - 10]).is_err());
    // Sobran bytes.
    let mut extra = good.clone();
    extra.extend_from_slice(&[0, 0, 0, 0]);
    assert!(crate::core::session::parse(&extra).is_err());
    // Cabecera que dice ser enorme.
    let mut big = good.clone();
    big[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(crate::core::session::parse(&big).is_err());
    // Cabecera que no es JSON.
    let mut junk = b"LWX1".to_vec();
    junk.extend_from_slice(&3u32.to_le_bytes());
    junk.extend_from_slice(b"{{{");
    assert!(crate::core::session::parse(&junk).is_err());
}

#[test]
fn sesion_valida_los_valores_de_la_cabecera() {
    let p = small_project();
    let path = tmp_path("valores.lwx");
    crate::core::session::save(&path, &p).unwrap();
    let good = std::fs::read(&path).unwrap();
    let hlen = u32::from_le_bytes([good[4], good[5], good[6], good[7]]) as usize;
    let header = String::from_utf8(good[8..8 + hlen].to_vec()).unwrap();
    let rebuild = |h: &str| {
        let mut v = b"LWX1".to_vec();
        v.extend_from_slice(&(h.len() as u32).to_le_bytes());
        v.extend_from_slice(h.as_bytes());
        v.extend_from_slice(&good[8 + hlen..]);
        v
    };
    // Tempo fuera de rango.
    assert!(crate::core::session::parse(&rebuild(&header.replace("\"tempo\":92.0", "\"tempo\":0.0"))).is_err());
    // Frecuencia de muestreo imposible.
    assert!(crate::core::session::parse(&rebuild(&header.replace("\"sample_rate\":48000", "\"sample_rate\":5"))).is_err());
    // Más audio del que hay.
    assert!(crate::core::session::parse(&rebuild(&header.replace("\"frames\":4800", "\"frames\":18446744073709551615"))).is_err());
    // Clip que apunta a un archivo inexistente.
    assert!(crate::core::session::parse(&rebuild(&header.replace("\"file\":1,", "\"file\":999,"))).is_err());
    // Con la cabecera sin tocar todo sigue funcionando.
    assert!(crate::core::session::parse(&rebuild(&header)).is_ok());
}

#[test]
fn sesion_muestras_no_finitas_se_vuelven_silencio() {
    let p = small_project();
    let path = tmp_path("nan.lwx");
    crate::core::session::save(&path, &p).unwrap();
    let mut b = std::fs::read(&path).unwrap();
    let hlen = u32::from_le_bytes([b[4], b[5], b[6], b[7]]) as usize;
    let at = 8 + hlen;
    b[at..at + 4].copy_from_slice(&f32::NAN.to_le_bytes());
    let q = crate::core::session::parse(&b).unwrap();
    assert_eq!(q.files[0].l[0], 0.0);
}

#[test]
fn sesion_limita_ganancias_absurdas() {
    let mut p = small_project();
    p.out_gain_db = 300.0;
    p.tracks[0].clips[0].gain = 1e9;
    let path = tmp_path("ganancias.lwx");
    crate::core::session::save(&path, &p).unwrap();
    let q = crate::core::session::load(&path).unwrap();
    assert_eq!(q.out_gain_db, 12.0);
    assert_eq!(q.tracks[0].clips[0].gain, 16.0);
}
