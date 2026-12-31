//! Eliminación de clics y chasquidos (Issue #114).
//!
//! Cada tramo se describe con un modelo autorregresivo (cada muestra, predicha por las anteriores).
//! Un clic es donde fallan a la vez la predicción hacia adelante y hacia atrás; esas muestras se
//! reconstruyen con las que mejor cumplen el modelo (interpolación por mínimos cuadrados, Godsill y
//! Rayner). Lo demás no se toca.

/// Orden del modelo.
const ORDER: usize = 32;
const BLOCK: usize = 2_048;
/// Lo más largo que se repara (5 ms a 48 kHz): algo más largo no es un clic.
const MAX_GAP: usize = 240;
/// Cuántas veces el error típico debe superar la predicción (con la sensibilidad en 1).
const THRESHOLD: f64 = 10.0;

/// Coeficientes a[0..=ORDER] (a[0] = 1) por autocorrelación y Levinson-Durbin.
fn model(x: &[f64]) -> Option<[f64; ORDER + 1]> {
    let n = x.len();
    let w: Vec<f64> = x.iter().enumerate().map(|(i, v)| v * (0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / n as f64).cos())).collect();
    let mut r = [0.0; ORDER + 1];
    for (lag, r) in r.iter_mut().enumerate() {
        *r = w.iter().zip(w.iter().skip(lag)).map(|(a, b)| a * b).sum();
    }
    if r[0] <= 1e-12 {
        return None;
    }
    // Un ruido blanco mínimo mantiene estable el cálculo con señales muy puras.
    r[0] *= 1.0 + 1e-9;
    let mut a = [0.0; ORDER + 1];
    a[0] = 1.0;
    let mut err = r[0];
    for i in 1..=ORDER {
        let k = -(0..i).map(|j| a[j] * r[i - j]).sum::<f64>() / err;
        let prev = a;
        for j in 1..=i {
            a[j] = prev[j] + k * prev[i - j];
        }
        err *= 1.0 - k * k;
        if err <= 0.0 {
            return None;
        }
    }
    Some(a)
}

/// Resuelve M·x = b (M simétrica definida positiva, por filas) con Cholesky.
fn solve(m: &mut [f64], b: &mut [f64]) -> bool {
    let n = b.len();
    for j in 0..n {
        let d = m[j * n + j] - (0..j).map(|k| m[j * n + k] * m[j * n + k]).sum::<f64>();
        if d <= 0.0 {
            return false;
        }
        m[j * n + j] = d.sqrt();
        for i in j + 1..n {
            m[i * n + j] = (m[i * n + j] - (0..j).map(|k| m[i * n + k] * m[j * n + k]).sum::<f64>()) / m[j * n + j];
        }
    }
    for i in 0..n {
        b[i] = (b[i] - (0..i).map(|k| m[i * n + k] * b[k]).sum::<f64>()) / m[i * n + i];
    }
    for i in (0..n).rev() {
        b[i] = (b[i] - (i + 1..n).map(|k| m[k * n + i] * b[k]).sum::<f64>()) / m[i * n + i];
    }
    true
}

/// Reconstruye x[s..t] a partir de las ORDER muestras de cada lado.
fn interpolate(x: &mut [f64], a: &[f64; ORDER + 1], s: usize, t: usize) {
    let m = t - s;
    let mut mat = vec![0.0; m * m];
    let mut rhs = vec![0.0; m];
    // Cada error de predicción que toca el hueco, e[n] = Σ a[k]·x[n−k], es una ecuación.
    for n in s..t + ORDER {
        let known: f64 = (0..=ORDER).filter(|&k| !(s..t).contains(&(n - k))).map(|k| a[k] * x[n - k]).sum();
        let unknown: Vec<(usize, f64)> = (0..=ORDER).filter(|&k| (s..t).contains(&(n - k))).map(|k| (n - k - s, a[k])).collect();
        for &(i, ai) in &unknown {
            rhs[i] -= ai * known;
            for &(j, aj) in &unknown {
                mat[i * m + j] += ai * aj;
            }
        }
    }
    if solve(&mut mat, &mut rhs) {
        x[s..t].copy_from_slice(&rhs);
    }
}

/// Quita los clics de un canal; devuelve cuántos reparó. `sensitivity` (0,5–2): más alto, más clics
/// (y más riesgo de suavizar golpes que sí son parte del sonido).
pub fn process(x: &mut [f32], sensitivity: f64) -> usize {
    let len = x.len();
    let mut s: Vec<f64> = x.iter().map(|&v| v as f64).collect();
    let limit = THRESHOLD / sensitivity.clamp(0.5, 2.0);
    let mut count = 0;
    let mut start = 0;
    while start < len {
        let end = (start + BLOCK).min(len);
        // El último tramo, corto, se modela con audio anterior.
        let from = start.min(len.saturating_sub(BLOCK));
        if let Some(a) = model(&s[from..end]) {
            let (lo, hi) = (start.max(ORDER), end.min(len.saturating_sub(ORDER)));
            let errors: Vec<(f64, f64)> = (lo..hi)
                .map(|n| {
                    let f: f64 = (0..=ORDER).map(|k| a[k] * s[n - k]).sum();
                    let b: f64 = (0..=ORDER).map(|k| a[k] * s[n + k]).sum();
                    (f.abs(), b.abs())
                })
                .collect();
            let mut typical: Vec<f64> = errors.iter().map(|e| e.0).collect();
            if !typical.is_empty() {
                let mid = typical.len() / 2;
                let sigma = 1.4826 * *typical.select_nth_unstable_by(mid, f64::total_cmp).1;
                // El piso evita marcar el redondeo de una señal perfectamente predecible.
                let thr = (limit * sigma).max(2e-3);
                let mut gaps: Vec<(usize, usize)> = Vec::new();
                for (i, _) in errors.iter().enumerate().filter(|(_, e)| e.0 > thr && e.1 > thr) {
                    let (g0, g1) = ((lo + i).saturating_sub(2).max(ORDER), (lo + i + 3).min(len - ORDER));
                    match gaps.last_mut() {
                        Some(g) if g0 <= g.1 + 8 => g.1 = g1.max(g.1),
                        _ => gaps.push((g0, g1)),
                    }
                }
                for (g0, g1) in gaps {
                    if g1 > g0 && g1 - g0 <= MAX_GAP && g1 + ORDER <= len {
                        interpolate(&mut s, &a, g0, g1);
                        for i in g0..g1 {
                            x[i] = s[i] as f32;
                        }
                        count += 1;
                    }
                }
            }
        }
        start = end;
    }
    count
}
