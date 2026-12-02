//! Audio de demostración generado (no se copian sonidos de nadie): voz sintética,
//! colchón de sintetizador, beat lo-fi a 92 BPM y un efecto de transición.

use std::f32::consts::TAU;

pub struct Rng(u64);
impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0
    }
}

/// Locución: frases con sílabas, pausas naturales y armónicos de una voz grave.
pub fn voice(sr: u32, secs: f64, seed: f32) -> (Vec<f32>, Vec<f32>) {
    let n = (secs * sr as f64) as usize;
    let mut l = Vec::with_capacity(n);
    let mut r = Vec::with_capacity(n);
    let mut rng = Rng::new((seed * 1000.0) as u64);
    let mut ph = 0.0f32;
    let mut lp = 0.0f32;
    let dt = 1.0 / sr as f32;
    for i in 0..n {
        let t = i as f32 * dt;
        // Frases de ~3.4 s con 0.6 s de pausa
        let phrase_t = t % 4.0;
        let phrase = if phrase_t < 3.4 { (phrase_t * 2.0).min(1.0) * ((3.4 - phrase_t) * 3.0).min(1.0) } else { 0.0 };
        let syll = ((t * TAU * (2.1 + 0.4 * (t * 0.7 + seed).sin())).sin()).abs().powf(0.7);
        let env = phrase * (0.25 + 0.75 * syll) * (0.75 + 0.25 * (t * 0.31 + seed).sin());
        let f0 = 135.0 + 18.0 * (t * 1.7 + seed).sin() + 6.0 * (t * 5.3).sin();
        ph = (ph + TAU * f0 * dt) % TAU;
        let tone = ph.sin() + 0.55 * (2.0 * ph).sin() + 0.38 * (3.0 * ph).sin() + 0.22 * (5.0 * ph).sin() + 0.12 * (7.0 * ph).sin();
        let noise = rng.next();
        lp += 0.35 * (noise - lp);
        let v = (tone * 0.32 + lp * 0.18) * env * 0.85 + noise * 0.002;
        l.push(v.clamp(-0.98, 0.98));
        r.push((v * (0.93 + 0.05 * (t * 0.9).sin())).clamp(-0.98, 0.98));
    }
    (l, r)
}

/// Colchón: acorde Cmaj7 con ataque lento, trémolo suave y ligera apertura estéreo.
pub fn pad(sr: u32, secs: f64) -> (Vec<f32>, Vec<f32>) {
    let n = (secs * sr as f64) as usize;
    let freqs = [130.81f32, 164.81, 196.0, 246.94];
    let mut ph = [0.0f32; 8];
    let mut l = Vec::with_capacity(n);
    let mut r = Vec::with_capacity(n);
    let dt = 1.0 / sr as f32;
    let total = secs as f32;
    for i in 0..n {
        let t = i as f32 * dt;
        let env = (t / 2.0).min(1.0) * ((total - t) / 3.0).clamp(0.0, 1.0);
        let trem = 0.85 + 0.15 * (t * TAU * 0.25).sin();
        let mut a = 0.0;
        let mut b = 0.0;
        for (k, f) in freqs.iter().enumerate() {
            ph[k] = (ph[k] + TAU * f * 1.003 * dt) % TAU;
            ph[k + 4] = (ph[k + 4] + TAU * f * 0.997 * dt) % TAU;
            let s1 = ph[k].sin() + 0.3 * (2.0 * ph[k]).sin();
            let s2 = ph[k + 4].sin() + 0.3 * (2.0 * ph[k + 4]).sin();
            a += s1;
            b += s2;
        }
        l.push(a * 0.1 * env * trem);
        r.push(b * 0.1 * env * trem);
    }
    (l, r)
}

/// Beat lo-fi: bombo, caja, hi-hats y bajo, con el tempo dado.
pub fn beat(sr: u32, secs: f64, bpm: f32) -> (Vec<f32>, Vec<f32>) {
    let n = (secs * sr as f64) as usize;
    let beat = 60.0 / bpm;
    let mut rng = Rng::new(77);
    let mut l = Vec::with_capacity(n);
    let mut r = Vec::with_capacity(n);
    let dt = 1.0 / sr as f32;
    let mut prev_noise = 0.0;
    let bass_notes = [55.0f32, 55.0, 65.41, 49.0];
    let mut bass_ph = 0.0f32;
    for i in 0..n {
        let t = i as f32 * dt;
        let pos = t / beat;
        let bi = pos.floor() as usize;
        let tb = (pos - pos.floor()) * beat;
        let mut kick = 0.0;
        if bi % 2 == 0 {
            let f = 48.0 + 90.0 * (-tb * 30.0).exp();
            kick = (TAU * f * tb).sin() * (-tb * 9.0).exp() * 0.8;
        }
        let noise = rng.next();
        let mut snare = 0.0;
        if bi % 2 == 1 {
            snare = (noise * 0.5 + (TAU * 185.0 * tb).sin() * 0.3) * (-tb * 18.0).exp() * 0.6;
        }
        let th = (pos * 2.0 - (pos * 2.0).floor()) * beat * 0.5;
        let hp = noise - prev_noise;
        prev_noise = noise;
        let hat = hp * (-th * 70.0).exp() * 0.12;
        let bar = (pos / 4.0).floor() as usize;
        let bf = bass_notes[bar % 4];
        bass_ph = (bass_ph + TAU * bf * dt) % TAU;
        let bass = (bass_ph.sin() + 0.25 * (2.0 * bass_ph).sin()) * 0.22 * (0.6 + 0.4 * (-tb * 2.0).exp());
        let crackle = if rng.next() > 0.9993 { rng.next() * 0.15 } else { 0.0 };
        let mid = kick + snare + bass + crackle;
        l.push((mid + hat * 1.2).clamp(-0.98, 0.98) * 0.9);
        r.push((mid + hat * 0.7).clamp(-0.98, 0.98) * 0.9);
    }
    (l, r)
}

/// Transición: ráfaga de ruido con filtro que se abre y golpe grave final (mono).
pub fn whoosh(sr: u32, secs: f64) -> Vec<f32> {
    let n = (secs * sr as f64) as usize;
    let mut rng = Rng::new(5);
    let mut out = Vec::with_capacity(n);
    let mut lp = 0.0f32;
    let dt = 1.0 / sr as f32;
    for i in 0..n {
        let t = i as f32 * dt;
        let sweep = (t / 2.0).min(1.0);
        let k = 0.02 + 0.5 * sweep * sweep;
        lp += k * (rng.next() - lp);
        let env = if t < 2.0 { sweep * sweep } else { (-(t - 2.0) * 4.0).exp() };
        let hit_t = t - 2.0;
        let hit = if hit_t >= 0.0 { (TAU * (45.0 + 60.0 * (-hit_t * 20.0).exp()) * hit_t).sin() * (-hit_t * 3.0).exp() } else { 0.0 };
        out.push((lp * env * 0.8 + hit * 0.85).clamp(-0.98, 0.98));
    }
    out
}

/// Tono puro para el addon Generador de Tonos.
pub fn sine(sr: u32, secs: f64, freq: f32, amp: f32) -> Vec<f32> {
    let n = (secs * sr as f64) as usize;
    let dt = 1.0 / sr as f32;
    (0..n).map(|i| (TAU * freq * i as f32 * dt).sin() * amp).collect()
}
