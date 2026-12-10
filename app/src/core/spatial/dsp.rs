//! Procesamiento espacial: filtro de aire, lectura con retardo fraccional y la reverberación
//! tardía FDN (Feedback Delay Network) de la escena.
//!
//! Todo es offline (como el resto de la mezcla): se procesan búferes completos, sin asignar
//! memoria por muestra y sin estado compartido entre hilos.

use std::f32::consts::PI;

use super::env::Environment;

/// Coeficiente de un filtro de un polo (y += a·(x − y)) para la frecuencia de corte `fc`.
pub fn one_pole_coef(fc: f32, sr: f32) -> f32 {
    1.0 - (-2.0 * PI * fc.clamp(1.0, sr * 0.49) / sr).exp()
}

/// Muestra en una posición fraccional con interpolación lineal; fuera del búfer, silencio.
#[inline]
pub fn read_frac(buf: &[f32], pos: f64) -> f32 {
    if pos < 0.0 {
        return 0.0;
    }
    let i = pos as usize;
    let fr = (pos - i as f64) as f32;
    let a = buf.get(i).copied().unwrap_or(0.0);
    if fr == 0.0 {
        return a;
    }
    let b = buf.get(i + 1).copied().unwrap_or(0.0);
    a + (b - a) * fr
}

/// Ganancias de paneo de potencia constante para un azimut (grados). Delante y detrás se
/// confunden en estéreo: el paneo sigue al seno del azimut.
pub fn azimuth_gains(azimuth_deg: f32) -> (f32, f32) {
    let pan = azimuth_deg.to_radians().sin().clamp(-1.0, 1.0);
    let th = (pan + 1.0) * 0.25 * PI;
    (th.cos(), th.sin())
}

const N: usize = 8;
/// Largos base de las líneas (ms), mutuamente primos al pasar a muestras, para una sala mediana.
const BASE_MS: [f32; N] = [29.7, 37.1, 41.1, 43.7, 47.9, 53.3, 59.9, 67.1];
/// Retardos de los difusores de entrada (ms).
const DIFF_MS: [f32; 4] = [4.77, 3.59, 12.73, 9.30];
/// Líneas moduladas: solo dos. La lectura fraccional pierde algo de agudos en cada vuelta; en dos
/// de ocho líneas basta para romper las resonancias metálicas sin acortar la cola (RT60 ± 10 %).
const MOD_LINES: usize = 2;
/// Muestras entre evaluaciones del LFO de modulación.
const MOD_BLOCK: usize = 32;
/// Profundidad máxima de la modulación (muestras a 48 kHz).
const MOD_DEPTH: f32 = 8.0;
/// Signos de las dos salidas: vectores ortogonales, así L y R quedan decorrelacionados.
const SIGN_L: [f32; N] = [1.0, -1.0, 1.0, -1.0, 1.0, -1.0, 1.0, -1.0];
const SIGN_R: [f32; N] = [1.0, 1.0, -1.0, -1.0, 1.0, 1.0, -1.0, -1.0];
/// Nivel de salida: con energía de entrada E, la cola entrega ≈ E/4 (−6 dB).
const OUT_LEVEL: f32 = 0.5;

/// Allpass de Schroeder: w[n] = x + g·w[n−M]; y = −g·w + w[n−M].
struct Allpass {
    buf: Vec<f32>,
    pos: usize,
    g: f32,
}

impl Allpass {
    fn new(len: usize, g: f32) -> Self {
        Allpass { buf: vec![0.0; len.max(1)], pos: 0, g }
    }
    #[inline]
    fn tick(&mut self, x: f32) -> f32 {
        let d = self.buf[self.pos];
        let w = x + self.g * d;
        self.buf[self.pos] = w;
        self.pos += 1;
        if self.pos == self.buf.len() {
            self.pos = 0;
        }
        -self.g * w + d
    }
}

/// Reverberación tardía: 8 líneas, matriz de Householder (ortogonal, sin pérdidas), y en cada
/// línea un banco de 3 bandas (graves < 250 Hz, agudos > 4 kHz) con la ganancia que da el RT60 de
/// cada banda. Pre-delay, difusores de entrada, modulación lenta de los largos y ancho estéreo.
pub struct Fdn {
    lines: Vec<Vec<f32>>,
    len: [f32; N],
    w: usize,
    gains: [[f32; 3]; N],
    lp: [[f32; 2]; N],
    a_lo: f32,
    a_hi: f32,
    diff: [Vec<Allpass>; 2],
    mod_rate: [f32; N],
    mod_phase: [f32; N],
    mod_d: [f32; N],
    mod_step: [f32; N],
    mod_depth: f32,
    in_gain: f32,
    width: f32,
    predelay: usize,
}

impl Fdn {
    pub fn new(env: &Environment, sr: f32) -> Self {
        let scale = env.room_scale();
        let mut len = [0.0f32; N];
        for i in 0..N {
            len[i] = (BASE_MS[i] * scale * sr / 1000.0).round().max(8.0);
        }
        let mod_depth = MOD_DEPTH * env.modulation.clamp(0.0, 1.0) * sr / 48_000.0;
        // Capacidad en potencia de dos: el índice circular es una máscara, no una división.
        let cap = |l: f32| ((l + mod_depth + 6.0) as usize + 1).next_power_of_two();
        let lines = len.iter().map(|l| vec![0.0f32; cap(*l)]).collect();
        let rt = env.rt60.map(|t| t.clamp(0.05, 30.0));
        let mut gains = [[0.0f32; 3]; N];
        for i in 0..N {
            for b in 0..3 {
                gains[i][b] = 10f32.powf(-3.0 * len[i] / (sr * rt[b]));
            }
        }
        let (a_lo, a_hi) = (one_pole_coef(250.0, sr), one_pole_coef(4_000.0, sr));
        // El banco de bandas no debe amplificar ninguna frecuencia por encima de la ganancia
        // mayor (con realimentación eso sería inestable): se comprueba y, si hace falta, se escala.
        for g in gains.iter_mut() {
            let k = bank_peak(*g, a_lo, a_hi);
            let gmax = g.iter().cloned().fold(0.0, f32::max);
            if k > gmax {
                let s = gmax / k;
                for x in g.iter_mut() {
                    *x *= s;
                }
            }
        }
        let gd = 0.75 * env.diffusion.clamp(0.0, 1.0);
        let mk = |ch: usize| DIFF_MS.iter().map(|ms| Allpass::new((ms * (1.0 + 0.07 * ch as f32) * sr / 1000.0) as usize, gd)).collect::<Vec<_>>();
        // Entrada normalizada: la energía en estado estable no crece con el RT60 (los espacios
        // grandes se distinguen por la duración, no por el volumen de la cola).
        let gm = gains.iter().map(|g| g[1]).sum::<f32>() / N as f32;
        let in_gain = (1.0 - gm * gm).max(1e-4).sqrt();
        let mut mod_rate = [0.0f32; N];
        for (i, r) in mod_rate.iter_mut().enumerate() {
            *r = 2.0 * PI * (0.13 + 0.071 * i as f32) / sr;
        }
        Fdn {
            lines,
            len,
            w: 0,
            gains,
            lp: [[0.0; 2]; N],
            a_lo,
            a_hi,
            diff: [mk(0), mk(1)],
            mod_rate,
            mod_phase: std::array::from_fn(|i| i as f32),
            mod_d: len,
            mod_step: [0.0; N],
            mod_depth,
            in_gain,
            width: env.width.clamp(0.0, 1.5),
            predelay: (env.predelay_ms.clamp(0.0, 500.0) * sr / 1000.0) as usize,
        }
    }

    /// La muestra 0 que se va a procesar es la muestra `start` de la sesión (múltiplo de
    /// `MOD_BLOCK`): la modulación queda en la misma fase que en la mezcla completa, así una
    /// ventana de la mezcla suena como ese tramo de la completa.
    pub fn seek(&mut self, start: usize) {
        let blocks = (start / MOD_BLOCK) as f64;
        for (i, ph) in self.mod_phase.iter_mut().enumerate() {
            *ph = ((i as f64 + self.mod_rate[i] as f64 * MOD_BLOCK as f64 * blocks) % (2.0 * std::f64::consts::PI)) as f32;
        }
    }

    /// Procesa la entrada (bus de envíos) y SUMA la cola × `level` a la salida.
    pub fn process_add(&mut self, inl: &[f32], inr: &[f32], outl: &mut [f32], outr: &mut [f32], level: f32) {
        let n = outl.len().min(outr.len());
        let g_out = OUT_LEVEL * level / (N as f32).sqrt();
        for o in 0..n {
            let src = o.checked_sub(self.predelay);
            let fin = |v: Option<&f32>| v.copied().filter(|x| x.is_finite()).unwrap_or(0.0);
            let (mut xl, mut xr) = match src {
                Some(s) => (fin(inl.get(s)), fin(inr.get(s))),
                None => (0.0, 0.0),
            };
            for ap in self.diff[0].iter_mut() {
                xl = ap.tick(xl);
            }
            for ap in self.diff[1].iter_mut() {
                xr = ap.tick(xr);
            }
            // Leer las líneas (con su modulación) y filtrar por bandas.
            let mut y = [0.0f32; N];
            for i in 0..N {
                let buf = &self.lines[i];
                let mask = buf.len() - 1;
                let x = if self.mod_depth > 0.0 && i < MOD_LINES {
                    // El LFO (< 1 Hz) se evalúa cada MOD_BLOCK muestras; en medio, rampa lineal.
                    if o % MOD_BLOCK == 0 {
                        let ph = &mut self.mod_phase[i];
                        *ph += self.mod_rate[i] * MOD_BLOCK as f32;
                        if *ph > 2.0 * PI {
                            *ph -= 2.0 * PI;
                        }
                        let next = self.len[i] + self.mod_depth * (0.5 + 0.5 * ph.sin());
                        if o == 0 {
                            self.mod_d[i] = next;
                        }
                        self.mod_step[i] = (next - self.mod_d[i]) / MOD_BLOCK as f32;
                    }
                    self.mod_d[i] += self.mod_step[i];
                    let d = self.mod_d[i];
                    // Lectura en w − d: entre las muestras base y base+1 (índices enteros, sin
                    // perder precisión en sesiones largas). Hermite cúbica: la lineal filtra
                    // agudos en cada vuelta y acorta la cola.
                    let di = d.floor();
                    let fr = 1.0 - (d - di);
                    let base = self.w.wrapping_sub(di as usize + 1);
                    let at = |k: usize| buf[k & mask];
                    let (xm, x0, x1, x2) = (at(base.wrapping_sub(1)), at(base), at(base.wrapping_add(1)), at(base.wrapping_add(2)));
                    let c1 = 0.5 * (x1 - xm);
                    let c2 = xm - 2.5 * x0 + 2.0 * x1 - 0.5 * x2;
                    let c3 = 0.5 * (x2 - xm) + 1.5 * (x0 - x1);
                    ((c3 * fr + c2) * fr + c1) * fr + x0
                } else {
                    buf[self.w.wrapping_sub(self.len[i] as usize) & mask]
                };
                let st = &mut self.lp[i];
                st[0] += self.a_lo * (x - st[0]);
                st[1] += self.a_hi * (x - st[1]);
                let (lo, hi) = (st[0], x - st[1]);
                let mid = st[1] - st[0];
                let g = &self.gains[i];
                y[i] = g[0] * lo + g[1] * mid + g[2] * hi;
            }
            // Salidas: dos combinaciones con signos distintos (decorrelación L/R).
            let mut l = 0.0;
            let mut r = 0.0;
            for (i, v) in y.iter().enumerate() {
                l += *v * SIGN_L[i];
                r += *v * SIGN_R[i];
            }
            let m = 0.5 * (l + r);
            let s = 0.5 * (l - r) * self.width;
            outl[o] += (m + s) * g_out;
            outr[o] += (m - s) * g_out;
            // Householder: y − (2/N)·Σy, más la entrada (L en las pares, R en las impares).
            let k = 2.0 / N as f32 * y.iter().sum::<f32>();
            for (i, yi) in y.iter().enumerate() {
                let mut v = yi - k + self.in_gain * if i % 2 == 0 { xl } else { xr };
                if !v.is_finite() || v.abs() < 1e-25 {
                    v = 0.0;
                }
                let mask = self.lines[i].len() - 1;
                self.lines[i][self.w & mask] = v;
            }
            self.w += 1;
        }
    }
}

/// Ganancia máxima en frecuencia del banco de 3 bandas con ganancias `g` (se evalúa en una rejilla).
fn bank_peak(g: [f32; 3], a_lo: f32, a_hi: f32) -> f32 {
    // Un polo: H(z) = a / (1 − (1−a) z⁻¹).
    let h = |a: f32, w: f32| {
        let (re, im) = (1.0 - (1.0 - a) * w.cos(), (1.0 - a) * w.sin());
        let d = re * re + im * im;
        (a * re / d, -a * im / d)
    };
    let mut peak = 0.0f32;
    for k in 0..256 {
        let w = PI * (k as f32 + 0.5) / 256.0;
        let (l1r, l1i) = h(a_lo, w);
        let (l2r, l2i) = h(a_hi, w);
        let re = g[0] * l1r + g[1] * (l2r - l1r) + g[2] * (1.0 - l2r);
        let im = g[0] * l1i + g[1] * (l2i - l1i) + g[2] * (-l2i);
        peak = peak.max((re * re + im * im).sqrt());
    }
    peak
}
