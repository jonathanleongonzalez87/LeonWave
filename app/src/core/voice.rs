//! Voz de rendimiento de Kratos (Issue #72): reproduce una muestra real con pitch y nivel en vivo,
//! bucle con fundido cruzado y estilos (filtros y saturación sobre la propia muestra). No genera tonos.
//! Es DSP puro (sin audio ni hilos) para poder probarlo sin dispositivo.

use std::sync::Arc;

#[derive(Clone)]
pub struct VoiceSrc {
    pub l: Arc<Vec<f32>>,
    pub r: Arc<Vec<f32>>,
    pub rate: u32,
}

// Pad de textura: esquinas Regular (arriba-izq), Noisy (arriba-der), Windy (abajo-izq), Soft (abajo-der).

#[derive(Clone, Copy, Debug)]
pub struct VoiceParams {
    /// Mientras es verdadero la muestra suena; al soltar se apaga con un fundido.
    pub gate: bool,
    /// Transposición en semitonos (−24..+24).
    pub pitch_st: f32,
    /// Nivel lineal 0..1.
    pub level: f32,
    /// Pad de textura: tex_x 0=Regular/Windy … 1=Noisy/Soft; tex_y 0=arriba (Regular/Noisy) … 1=abajo (Windy/Soft).
    pub tex_x: f32,
    pub tex_y: f32,
    /// Repite la muestra con fundido cruzado mientras se mantiene; si no, suena una vez.
    pub looping: bool,
}

impl Default for VoiceParams {
    fn default() -> Self {
        Self { gate: false, pitch_st: 0.0, level: 1.0, tex_x: 0.0, tex_y: 0.0, looping: true }
    }
}

#[derive(Default)]
pub struct Voice {
    src: Option<VoiceSrc>,
    pos: f64,
    env: f32,
    was_gate: bool,
    pitch_s: f32,
    done: bool,
    lp_n: [f32; 2],
    lp_a: [f32; 2],
    lp_b: [f32; 2],
    lp_c: [f32; 2],
    lp_d: [f32; 2],
}

fn one_pole(cut: f32, rate: f32) -> f32 {
    1.0 - (-std::f32::consts::TAU * cut / rate).exp()
}

impl Voice {
    pub fn set_source(&mut self, src: VoiceSrc) {
        self.src = Some(src);
        self.pos = 0.0;
        self.done = false;
    }
    pub fn has_source(&self) -> bool {
        self.src.is_some()
    }
    /// Suena (o se está apagando).
    pub fn is_active(&self) -> bool {
        self.env > 1e-4
    }

    fn sample(src: &VoiceSrc, pos: f64) -> (f32, f32) {
        let n = src.l.len().min(src.r.len());
        let i = pos as usize;
        if i + 1 >= n {
            return (src.l.get(n.wrapping_sub(1)).copied().unwrap_or(0.0), src.r.get(n.wrapping_sub(1)).copied().unwrap_or(0.0));
        }
        let f = (pos - i as f64) as f32;
        (src.l[i] + (src.l[i + 1] - src.l[i]) * f, src.r[i] + (src.r[i + 1] - src.r[i]) * f)
    }

    /// Siguiente cuadro (L, R) a la frecuencia de salida `out_rate`.
    pub fn next(&mut self, p: &VoiceParams, out_rate: u32) -> (f32, f32) {
        let rate = out_rate.max(1) as f32;
        if p.gate && !self.was_gate {
            // Cada pulsación empieza la muestra desde el principio.
            self.pos = 0.0;
            self.done = false;
            self.pitch_s = p.pitch_st;
        }
        self.was_gate = p.gate;
        // El pitch viaja suavizado (30 ms): un motor que acelera no hace escalones.
        self.pitch_s += (p.pitch_st - self.pitch_s) * (1.0 - (-1.0 / (0.03 * rate)).exp());
        let target = if p.gate && !self.done { p.level.clamp(0.0, 1.0) } else { 0.0 };
        // Ataque de 8 ms, cambios de nivel de 25 ms (sin chasquidos) y liberación de 120 ms.
        let tc = if target > self.env { 0.008 } else if p.gate { 0.025 } else { 0.12 };
        self.env += (target - self.env) * (1.0 - (-1.0 / (tc * rate)).exp());
        // Bajo −60 dB sin pulsar, la voz se apaga del todo (deja de gastar CPU).
        if !p.gate && self.env < 1e-3 {
            self.env = 0.0;
        }
        let Some(src) = &self.src else { return (0.0, 0.0) };
        if self.env < 1e-5 && !p.gate {
            return (0.0, 0.0);
        }
        let len = src.l.len().min(src.r.len());
        if len < 4 {
            return (0.0, 0.0);
        }
        let xf = ((src.rate as f64 * 0.05) as usize).min(len / 4).max(1) as f64;
        let lenf = len as f64;
        // Lectura con fundido cruzado entre el final y el principio para repetir sin salto.
        let (mut l, mut r) = Self::sample(src, self.pos);
        if p.looping && self.pos >= lenf - xf {
            let t = ((self.pos - (lenf - xf)) / xf).clamp(0.0, 1.0) as f32;
            let (l2, r2) = Self::sample(src, self.pos - (lenf - xf));
            l = l * (1.0 - t) + l2 * t;
            r = r * (1.0 - t) + r2 * t;
        }
        let ratio = 2f64.powf(self.pitch_s.clamp(-24.0, 24.0) as f64 / 12.0) * src.rate as f64 / out_rate.max(1) as f64;
        self.pos += ratio;
        if self.pos >= lenf {
            if p.looping {
                self.pos -= lenf - xf;
            } else {
                self.done = true;
                self.pos = lenf - 1.0;
            }
        }
        // Textura: mezcla de cuatro versiones procesadas de la propia muestra (no añade sonido nuevo).
        let (tx, ty) = (p.tex_x.clamp(0.0, 1.0), p.tex_y.clamp(0.0, 1.0));
        let (w_reg, w_noisy, w_windy, w_soft) = ((1.0 - tx) * (1.0 - ty), tx * (1.0 - ty), (1.0 - tx) * ty, tx * ty);
        let ch = [l, r];
        let mut out = [0.0f32; 2];
        for c in 0..2 {
            let x = ch[c];
            // Noisy: realza agudos y satura (más rasgado).
            self.lp_n[c] += one_pole(900.0, rate) * (x - self.lp_n[c]);
            let noisy = ((x + 0.9 * (x - self.lp_n[c])) * 2.2).tanh() / 2.2f32.tanh();
            // Windy: pasa-bajos de dos etapas (aire, sin filo).
            self.lp_a[c] += one_pole(1600.0, rate) * (x - self.lp_a[c]);
            self.lp_b[c] += one_pole(1600.0, rate) * (self.lp_a[c] - self.lp_b[c]);
            let windy = self.lp_b[c] * 1.25;
            // Soft: pasa-bajos más cerrado (suave, sin ataque duro).
            self.lp_c[c] += one_pole(550.0, rate) * (x - self.lp_c[c]);
            self.lp_d[c] += one_pole(550.0, rate) * (self.lp_c[c] - self.lp_d[c]);
            let soft = self.lp_d[c] * 1.5;
            out[c] = x * w_reg + noisy * w_noisy + windy * w_windy + soft * w_soft;
        }
        // Limitador suave para que ninguna combinación pase de 0 dBFS.
        ((out[0] * self.env).tanh(), (out[1] * self.env).tanh())
    }
}
