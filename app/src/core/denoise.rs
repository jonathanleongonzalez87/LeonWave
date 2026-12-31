//! Reducción de ruido con huella (Issue #114): se mide el espectro de un trozo que solo tiene ruido
//! y se atenúa, banda por banda, lo que no sobresale de él.
//!
//! Transformada por ventanas (Hann, 75 % de solape). La ganancia de cada banda es la de Wiener con la
//! relación señal/ruido «guiada por la decisión» (Ephraim y Malah), que suaviza en el tiempo y evita
//! el «ruido musical» de la resta espectral simple. Los dos canales comparten ganancia.

use std::f64::consts::PI;

use super::fftfilter::{fft, twiddles};

/// Largo de la ventana (muestras).
pub const FRAME: usize = 2_048;
const HOP: usize = FRAME / 4;
const BINS: usize = FRAME / 2 + 1;

/// Huella: potencia media del ruido por banda, y la frecuencia de muestreo a la que se midió.
#[derive(Clone, Debug, PartialEq)]
pub struct NoisePrint {
    pub sample_rate: u32,
    pub power: Vec<f64>,
}

fn window() -> Vec<f64> {
    (0..FRAME).map(|i| 0.5 - 0.5 * (2.0 * PI * i as f64 / FRAME as f64).cos()).collect()
}

/// Carga la ventana que empieza en `at` (puede caer fuera: ceros) con L en la parte real y R en la
/// imaginaria, y la transforma.
fn frame(x: &mut [(f64, f64)], w: &[f64], tw: &[(f64, f64)], l: &[f32], r: &[f32], at: isize) {
    for (i, (d, w)) in x.iter_mut().zip(w).enumerate() {
        let k = at + i as isize;
        *d = if k >= 0 && (k as usize) < l.len() { (l[k as usize] as f64 * w, r[k as usize] as f64 * w) } else { (0.0, 0.0) };
    }
    fft(x, tw);
}

/// Potencia de la banda `k`, promedio de los dos canales.
fn power(x: &[(f64, f64)], k: usize) -> f64 {
    let (a, b) = (x[k], x[(FRAME - k) % FRAME]);
    (a.0 * a.0 + a.1 * a.1 + b.0 * b.0 + b.1 * b.1) / 4.0
}

/// Mide la huella. Pide al menos 4 ventanas (unos 75 ms a 48 kHz).
pub fn capture(l: &[f32], r: &[f32], sample_rate: u32) -> Result<NoisePrint, String> {
    let n = l.len().min(r.len());
    if n < FRAME + 3 * HOP {
        return Err(format!("la muestra de ruido es muy corta: selecciona al menos {:.2} s", (FRAME + 3 * HOP) as f64 / sample_rate as f64));
    }
    let (w, tw) = (window(), twiddles(FRAME));
    let mut x = vec![(0.0, 0.0); FRAME];
    let mut sum = vec![0.0; BINS];
    let mut count = 0usize;
    for at in (0..=n - FRAME).step_by(HOP) {
        frame(&mut x, &w, &tw, &l[..n], &r[..n], at as isize);
        for (k, s) in sum.iter_mut().enumerate() {
            *s += power(&x, k);
        }
        count += 1;
    }
    sum.iter_mut().for_each(|s| *s /= count as f64);
    Ok(NoisePrint { sample_rate, power: sum })
}

/// Baja el ruido hasta `reduction_db`. `sensitivity` (1–4) multiplica la huella: más alto quita más
/// ruido y arriesga más señal débil.
pub fn reduce(print: &NoisePrint, reduction_db: f64, sensitivity: f64, l: &mut [f32], r: &mut [f32]) {
    let n = l.len().min(r.len());
    let (w, tw) = (window(), twiddles(FRAME));
    let floor = 10f64.powf(-reduction_db.clamp(0.0, 60.0) / 20.0);
    let sens = sensitivity.clamp(1.0, 4.0);
    let mut x = vec![(0.0, 0.0); FRAME];
    let mut prev = vec![0.0f64; BINS];
    let mut gain = vec![0.0f64; BINS];
    // Suma de la ventana al cuadrado con este solape.
    let norm = 1.5;
    let (mut ol, mut or) = (vec![0.0f32; n], vec![0.0f32; n]);
    let mut at = HOP as isize - FRAME as isize;
    while at < n as isize {
        frame(&mut x, &w, &tw, &l[..n], &r[..n], at);
        for k in 0..BINS {
            let snr = power(&x, k) / (print.power[k] * sens).max(1e-30);
            let prior = 0.98 * prev[k] + 0.02 * (snr - 1.0).max(0.0);
            let g = prior / (1.0 + prior);
            prev[k] = g * g * snr;
            gain[k] = g.max(floor);
        }
        // Producto conjugado: la misma transformada directa sirve de inversa.
        for (k, v) in x.iter_mut().enumerate() {
            let g = gain[k.min(FRAME - k)];
            *v = (v.0 * g, -v.1 * g);
        }
        fft(&mut x, &tw);
        for (i, (v, w)) in x.iter().zip(&w).enumerate() {
            let k = at + i as isize;
            if k >= 0 && (k as usize) < n {
                ol[k as usize] += (v.0 * w / (FRAME as f64 * norm)) as f32;
                or[k as usize] += (-v.1 * w / (FRAME as f64 * norm)) as f32;
            }
        }
        at += HOP as isize;
    }
    l[..n].copy_from_slice(&ol);
    r[..n].copy_from_slice(&or);
}
