//! Tartarus (Kratos): procesado de voz a criatura, fuera de línea. DSP puro y determinista (sin hilos ni audio),
//! para poder probarlo sin dispositivo. No genera sonidos propios: todo sale de la voz y de la muestra del usuario.
//! Cadena: ganancia → Abyss Pitch → Cerberus Ring → Chaos Granular → seco/húmedo → Titan Trigger (capa) → límite.

use std::f32::consts::TAU;

#[derive(Clone, Debug)]
pub struct Sig {
    pub rate: u32,
    pub l: Vec<f32>,
    pub r: Vec<f32>,
}

impl Sig {
    pub fn secs(&self) -> f64 {
        self.l.len() as f64 / self.rate.max(1) as f64
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TarParams {
    pub in_gain_db: f32,
    pub pitch_on: bool,
    pub pitch_st: f32,
    pub ring_on: bool,
    pub ring_hz: f32,
    pub ring_mix: f32,
    pub gran_on: bool,
    pub grain_ms: f32,
    pub chaos: f32,
    pub trig_on: bool,
    pub trig_thr_db: f32,
    pub trig_level: f32,
    pub dry_wet: f32,
}

impl Default for TarParams {
    fn default() -> Self {
        Self { in_gain_db: 0.0, pitch_on: true, pitch_st: -7.5, ring_on: false, ring_hz: 180.0, ring_mix: 0.5, gran_on: false, grain_ms: 42.0, chaos: 0.5, trig_on: false, trig_thr_db: -24.0, trig_level: 0.68, dry_wet: 0.85 }
    }
}

impl TarParams {
    pub fn clamped(mut self) -> Self {
        self.in_gain_db = self.in_gain_db.clamp(-24.0, 12.0);
        self.pitch_st = self.pitch_st.clamp(-24.0, 12.0);
        self.ring_hz = self.ring_hz.clamp(20.0, 2000.0);
        self.ring_mix = self.ring_mix.clamp(0.0, 1.0);
        self.grain_ms = self.grain_ms.clamp(10.0, 200.0);
        self.chaos = self.chaos.clamp(0.0, 1.0);
        self.trig_thr_db = self.trig_thr_db.clamp(-60.0, 0.0);
        self.trig_level = self.trig_level.clamp(0.0, 1.0);
        self.dry_wet = self.dry_wet.clamp(0.0, 1.0);
        self
    }
}

/// Cambia el tono sin cambiar la duración: dos cabezales de lectura sobre una línea de retardo, con ventana Hann.
pub fn pitch_shift(x: &[f32], rate: u32, st: f32, grain_ms: f32) -> Vec<f32> {
    let ratio = 2f32.powf(st / 12.0);
    let n_grain = ((grain_ms / 1000.0) * rate as f32).max(32.0);
    let mut out = vec![0.0f32; x.len()];
    let mut phase = 0.0f32;
    let step = (1.0 - ratio) / n_grain;
    let read = |pos: f32| -> f32 {
        if pos < 0.0 {
            return 0.0;
        }
        let i = pos as usize;
        if i + 1 >= x.len() {
            return 0.0;
        }
        let f = pos - i as f32;
        x[i] + (x[i + 1] - x[i]) * f
    };
    for n in 0..x.len() {
        let p2 = (phase + 0.5).fract();
        let (d1, d2) = (phase * n_grain, p2 * n_grain);
        let (w1, w2) = (0.5 - 0.5 * (TAU * phase).cos(), 0.5 - 0.5 * (TAU * p2).cos());
        out[n] = w1 * read(n as f32 - d1) + w2 * read(n as f32 - d2);
        phase = (phase + step).rem_euclid(1.0);
    }
    out
}

pub fn ring_mod(x: &[f32], rate: u32, hz: f32, mix: f32) -> Vec<f32> {
    x.iter().enumerate().map(|(n, v)| {
        let c = (TAU * hz * n as f32 / rate as f32).sin();
        v * (1.0 - mix) + v * c * mix
    }).collect()
}

/// Granos de `grain_ms` con solape del 50 %; `chaos` desordena la posición de lectura y el tono de cada grano.
pub fn granular(x: &[f32], rate: u32, grain_ms: f32, chaos: f32, seed: u64) -> Vec<f32> {
    let g = (((grain_ms / 1000.0) * rate as f32) as usize).max(32);
    let hop = g / 2;
    let mut out = vec![0.0f32; x.len()];
    let mut s = seed | 1;
    let mut rnd = || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        (s % 20_001) as f32 / 10_000.0 - 1.0
    };
    let mut k = 0usize;
    while k * hop < x.len() {
        let start = k * hop;
        let jitter = rnd() * chaos * g as f32 * 2.0;
        let rate_g = 2f32.powf(rnd() * chaos * 3.0 / 12.0);
        for i in 0..g {
            let o = start + i;
            if o >= out.len() {
                break;
            }
            let pos = start as f32 + jitter + i as f32 * rate_g;
            if pos < 0.0 || pos as usize + 1 >= x.len() {
                continue;
            }
            let (j, f) = (pos as usize, pos - pos as usize as f32);
            let v = x[j] + (x[j + 1] - x[j]) * f;
            let w = 0.5 - 0.5 * (TAU * i as f32 / g as f32).cos();
            out[o] += v * w;
        }
        k += 1;
    }
    out
}

/// Instantes (segundos) en que la voz supera el umbral viniendo de abajo, separados al menos `min_gap`.
pub fn onsets(l: &[f32], r: &[f32], rate: u32, thr_db: f32, min_gap: f32) -> Vec<f64> {
    let thr = 10f32.powf(thr_db / 20.0);
    let (a_att, a_rel) = (1.0 - (-1.0 / (0.005 * rate as f32)).exp(), 1.0 - (-1.0 / (0.08 * rate as f32)).exp());
    let mut env = 0.0f32;
    let mut above = false;
    let mut last = f64::MIN;
    let mut out = vec![];
    for n in 0..l.len().min(r.len()) {
        let v = 0.5 * (l[n].abs() + r[n].abs());
        env += (v - env) * if v > env { a_att } else { a_rel };
        if env > thr && !above {
            let t = n as f64 / rate as f64;
            if t - last >= min_gap as f64 {
                out.push(t);
                last = t;
            }
        }
        above = env > thr;
    }
    out
}

fn resample(a: &Sig, rate: u32) -> Sig {
    if a.rate == rate {
        return a.clone();
    }
    let step = a.rate as f64 / rate as f64;
    let n = (a.l.len() as f64 / step) as usize;
    let rd = |v: &[f32], pos: f64| -> f32 {
        let i = pos as usize;
        if i + 1 >= v.len() {
            return 0.0;
        }
        let f = (pos - i as f64) as f32;
        v[i] + (v[i + 1] - v[i]) * f
    };
    Sig { rate, l: (0..n).map(|i| rd(&a.l, i as f64 * step)).collect(), r: (0..n).map(|i| rd(&a.r, i as f64 * step)).collect() }
}

pub const TRIGGER_MAX_SECS: f64 = 4.0;

/// Procesa la voz con la cadena y, si hay muestra y el nodo está activo, la dispara en cada ataque de la voz.
pub fn process(src: &Sig, p: &TarParams, trigger: Option<&Sig>) -> Sig {
    let p = p.clamped();
    let rate = src.rate;
    let g = 10f32.powf(p.in_gain_db / 20.0);
    let dry_l: Vec<f32> = src.l.iter().map(|v| v * g).collect();
    let dry_r: Vec<f32> = src.r.iter().map(|v| v * g).collect();
    let chain = |x: &[f32], seed: u64| -> Vec<f32> {
        let mut y = x.to_vec();
        if p.pitch_on {
            y = pitch_shift(&y, rate, p.pitch_st, p.grain_ms.max(30.0));
        }
        if p.ring_on {
            y = ring_mod(&y, rate, p.ring_hz, p.ring_mix);
        }
        if p.gran_on {
            y = granular(&y, rate, p.grain_ms, p.chaos, seed);
        }
        y
    };
    let (wet_l, wet_r) = (chain(&dry_l, 0x9E37_79B9), chain(&dry_r, 0x85EB_CA6B));
    let mut out_l: Vec<f32> = dry_l.iter().zip(&wet_l).map(|(d, w)| d * (1.0 - p.dry_wet) + w * p.dry_wet).collect();
    let mut out_r: Vec<f32> = dry_r.iter().zip(&wet_r).map(|(d, w)| d * (1.0 - p.dry_wet) + w * p.dry_wet).collect();
    if let (true, Some(t)) = (p.trig_on, trigger) {
        let t = resample(t, rate);
        let max = ((TRIGGER_MAX_SECS * rate as f64) as usize).min(t.l.len()).min(t.r.len());
        let ons = onsets(&dry_l, &dry_r, rate, p.trig_thr_db, 0.3);
        let fade = (rate as usize / 25).min(max / 2);
        for on in ons {
            let s = (on * rate as f64) as usize;
            if s + max > out_l.len() {
                out_l.resize(s + max, 0.0);
                out_r.resize(s + max, 0.0);
            }
            for i in 0..max {
                let f = if i + fade > max { (max - i) as f32 / fade as f32 } else { 1.0 };
                out_l[s + i] += t.l[i] * p.trig_level * f;
                out_r[s + i] += t.r[i] * p.trig_level * f;
            }
        }
    }
    let peak = out_l.iter().chain(out_r.iter()).fold(0.0f32, |m, x| m.max(x.abs()));
    if peak > 0.966 {
        let k = 0.966 / peak;
        out_l.iter_mut().for_each(|x| *x *= k);
        out_r.iter_mut().for_each(|x| *x *= k);
    }
    Sig { rate, l: out_l, r: out_r }
}
