//! Remuestreo de banda limitada (sinc con ventana de Kaiser) para mezclar y reproducir audio cuya
//! frecuencia no coincide con la de destino (Issue #156).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// Muestras de origen a cada lado del punto pedido al subir de frecuencia (al bajar se ensancha).
/// Con 32 y β = 8 la banda de paso llega a ≈ 0,84 de Nyquist (18,5 kHz a 44,1 kHz) y el resto de
/// error queda por debajo de −70 dB.
const HALF: f64 = 32.0;
const CUTOFF: f64 = 0.92;
const BETA: f64 = 8.0;
/// Fracciones de muestra tabuladas; entre dos se interpola.
const PHASES: usize = 1024;
const LANES: usize = 8;
/// Por debajo de esto no compensa lanzar hilos (≈ 1 s a 48 kHz).
const PARALLEL_MIN: usize = 48_000;

pub struct Kernel {
    half: usize,
    /// `PHASES + 1` filas de `2 * half` coeficientes, cada una con ganancia 1 en continua.
    table: Vec<f32>,
}

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term) = (1.0, 1.0);
    for k in 1..40 {
        term *= (x / (2.0 * k as f64)).powi(2);
        sum += term;
    }
    sum
}

impl Kernel {
    fn new(from: u32, to: u32) -> Kernel {
        // Al bajar de frecuencia el corte baja con ella (antialias).
        let scale = (to as f64 / from as f64).min(1.0);
        let half = (HALF / scale).ceil().min(512.0) as usize;
        let fc = CUTOFF * scale;
        let norm = bessel_i0(BETA);
        let mut table = Vec::with_capacity((PHASES + 1) * 2 * half);
        for p in 0..=PHASES {
            let frac = p as f64 / PHASES as f64;
            let row: Vec<f64> = (0..2 * half)
                .map(|k| {
                    let t = k as f64 - (half as f64 - 1.0) - frac;
                    let w = bessel_i0(BETA * (1.0 - (t / half as f64).powi(2)).max(0.0).sqrt()) / norm;
                    let a = std::f64::consts::PI * fc * t;
                    w * if a.abs() < 1e-12 { 1.0 } else { a.sin() / a }
                })
                .collect();
            let sum: f64 = row.iter().sum();
            table.extend(row.iter().map(|v| (v / sum) as f32));
        }
        Kernel { half, table }
    }

    /// Las dos señales en la posición `pos` (en muestras de origen). Fuera de ellas hay silencio.
    #[inline]
    pub fn stereo(&self, l: &[f32], r: &[f32], pos: f64) -> (f32, f32) {
        let n = 2 * self.half;
        let i = pos.floor();
        let ph = (pos - i) * PHASES as f64;
        let p = (ph as usize).min(PHASES - 1);
        let t = (ph - p as f64) as f32;
        let (a, b) = self.table[p * n..(p + 2) * n].split_at(n);
        let first = i as isize - (self.half as isize - 1);
        let len = l.len().min(r.len());
        let (mut sl, mut sr) = (0.0f32, 0.0f32);
        if first >= 0 && first as usize + n <= len {
            let f = first as usize;
            // En carriles de 8 para que el compilador lo vectorice (una suma corrida no puede).
            let (x, y, a, b) = (&l[f..f + n], &r[f..f + n], &a[..n], &b[..n]);
            let (mut vl, mut vr) = ([0.0f32; LANES], [0.0f32; LANES]);
            let tail = n - n % LANES;
            for (((x, y), a), b) in x.chunks_exact(LANES).zip(y.chunks_exact(LANES)).zip(a.chunks_exact(LANES)).zip(b.chunks_exact(LANES)) {
                for k in 0..LANES {
                    let c = a[k] + (b[k] - a[k]) * t;
                    vl[k] += x[k] * c;
                    vr[k] += y[k] * c;
                }
            }
            (sl, sr) = (vl.iter().sum(), vr.iter().sum());
            for k in tail..n {
                let c = a[k] + (b[k] - a[k]) * t;
                sl += x[k] * c;
                sr += y[k] * c;
            }
        } else {
            for k in 0..n {
                let j = first + k as isize;
                if j >= 0 && (j as usize) < len {
                    let c = a[k] + (b[k] - a[k]) * t;
                    sl += l[j as usize] * c;
                    sr += r[j as usize] * c;
                }
            }
        }
        (sl, sr)
    }

    /// Las muestras de salida `range`: la `i` está en `origin + i * step` del origen. Los tramos largos
    /// se reparten entre núcleos.
    pub fn block(&self, l: &[f32], r: &[f32], origin: f64, step: f64, range: std::ops::Range<usize>) -> (Vec<f32>, Vec<f32>) {
        let n = range.end.saturating_sub(range.start);
        let (mut outl, mut outr) = (vec![0.0f32; n], vec![0.0f32; n]);
        let fill = |from: usize, ol: &mut [f32], or: &mut [f32]| {
            for (k, (a, b)) in ol.iter_mut().zip(or).enumerate() {
                (*a, *b) = self.stereo(l, r, origin + (from + k) as f64 * step);
            }
        };
        let threads = std::thread::available_parallelism().map(|c| c.get()).unwrap_or(1).min(8);
        if threads < 2 || n < PARALLEL_MIN {
            fill(range.start, &mut outl, &mut outr);
        } else {
            let size = n.div_ceil(threads);
            std::thread::scope(|s| {
                for (t, (ol, or)) in outl.chunks_mut(size).zip(outr.chunks_mut(size)).enumerate() {
                    let fill = &fill;
                    s.spawn(move || fill(range.start + t * size, ol, or));
                }
            });
        }
        (outl, outr)
    }
}

/// Tabla para convertir de `from` a `to` Hz (se calcula una vez). No llamar desde el hilo de audio.
pub fn kernel(from: u32, to: u32) -> Arc<Kernel> {
    static CACHE: OnceLock<Mutex<HashMap<(u32, u32), Arc<Kernel>>>> = OnceLock::new();
    let mut map = CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    map.entry((from, to)).or_insert_with(|| Arc::new(Kernel::new(from, to))).clone()
}
