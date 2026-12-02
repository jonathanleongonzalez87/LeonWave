//! Medición de loudness según ITU-R BS.1770-4 / EBU R128 (EBU Tech 3341 y 3342):
//! LUFS momentáneo, a corto plazo e integrado, rango de loudness (LRA) y true peak.
//! Análisis offline sobre un par estéreo (L, R); un archivo mono llega con ambos canales iguales.

/// Objetivos de entrega: (nombre, LUFS integrado, techo de true peak en dBTP).
pub const PRESETS: [Preset; 4] = [
    Preset { name: "EBU R128 (TV Europa)", lufs: -23.0, tp_max: -1.0 },
    Preset { name: "ATSC A/85 (TV EE. UU.)", lufs: -24.0, tp_max: -2.0 },
    Preset { name: "Streaming (música/video)", lufs: -14.0, tp_max: -1.0 },
    Preset { name: "Móvil / juegos", lufs: -16.0, tp_max: -1.0 },
];

#[derive(Clone, Copy, Debug)]
pub struct Preset {
    pub name: &'static str,
    pub lufs: f64,
    pub tp_max: f64,
}

#[derive(Clone, Debug, Default)]
pub struct Loudness {
    /// Duración analizada, en segundos.
    pub seconds: f64,
    /// Integrado con doble compuerta (−70 LUFS absoluta y −10 LU relativa). `None` si todo es silencio.
    pub integrated: Option<f64>,
    /// Máximo momentáneo (400 ms) y máximo a corto plazo (3 s).
    pub momentary_max: Option<f64>,
    pub short_term_max: Option<f64>,
    /// Rango de loudness en LU (Tech 3342).
    pub lra: Option<f64>,
    /// Pico real (dBTP) del máximo entre canales.
    pub true_peak_db: f64,
    /// Pico de muestra (dBFS).
    pub sample_peak_db: f64,
}

/// Coeficientes de un biquad normalizado (a0 = 1).
#[derive(Clone, Copy)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
}

impl Biquad {
    fn run(&self, x: &[f64]) -> Vec<f64> {
        let (mut z1, mut z2) = (0.0f64, 0.0f64);
        x.iter()
            .map(|&v| {
                let y = self.b[0] * v + z1;
                z1 = self.b[1] * v - self.a[0] * y + z2;
                z2 = self.b[2] * v - self.a[1] * y;
                y
            })
            .collect()
    }
}

/// Filtro K de BS.1770-4: estante alto (+4 dB) y pasa-altos de 38 Hz, para cualquier tasa.
fn k_weighting(sr: f64) -> [Biquad; 2] {
    let (f0, g, q) = (1681.974450955533, 3.999843853973347, 0.7071752369554196);
    let k = (std::f64::consts::PI * f0 / sr).tan();
    let vh = 10f64.powf(g / 20.0);
    let vb = vh.powf(0.4996667741545416);
    let a0 = 1.0 + k / q + k * k;
    let shelf = Biquad {
        b: [(vh + vb * k / q + k * k) / a0, 2.0 * (k * k - vh) / a0, (vh - vb * k / q + k * k) / a0],
        a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
    };
    let (f1, q1) = (38.13547087602444, 0.5003270373238773);
    let k = (std::f64::consts::PI * f1 / sr).tan();
    let a0 = 1.0 + k / q1 + k * k;
    let hp = Biquad { b: [1.0, -2.0, 1.0], a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q1 + k * k) / a0] };
    [shelf, hp]
}

fn lufs(power: f64) -> f64 {
    -0.691 + 10.0 * power.log10()
}

/// Potencia media de un conjunto de bloques (suma de L y R, ganancias 1,0 cada una).
fn mean_power(blocks: &[f64]) -> f64 {
    blocks.iter().sum::<f64>() / blocks.len() as f64
}

/// Máximo entre valores en LUFS ya filtrados por la compuerta absoluta.
fn max_lufs(blocks: &[f64]) -> Option<f64> {
    blocks.iter().cloned().fold(None, |m: Option<f64>, p| Some(m.map_or(p, |m| m.max(p)))).filter(|p| *p > 0.0).map(lufs)
}

/// Ventanas de `n` trozos de 100 ms con paso de un trozo (solapamiento 75 % para 400 ms).
fn windows(chunks: &[f64], n: usize, norm: f64) -> Vec<f64> {
    if chunks.len() < n {
        return vec![];
    }
    let mut out = Vec::with_capacity(chunks.len() - n + 1);
    let mut sum: f64 = chunks[..n].iter().sum();
    out.push(sum / norm);
    for i in n..chunks.len() {
        sum += chunks[i] - chunks[i - n];
        out.push(sum / norm);
    }
    out
}

pub fn analyze(l: &[f32], r: &[f32], sr: u32) -> Loudness {
    let n = l.len().min(r.len());
    let mut out = Loudness { seconds: n as f64 / sr.max(1) as f64, true_peak_db: f64::NEG_INFINITY, sample_peak_db: f64::NEG_INFINITY, ..Default::default() };
    if n == 0 || sr < 8000 {
        return out;
    }
    out.sample_peak_db = to_db(l[..n].iter().chain(r[..n].iter()).fold(0.0f32, |m, v| m.max(v.abs())) as f64);
    out.true_peak_db = to_db(true_peak(&l[..n], sr).max(true_peak(&r[..n], sr)));

    // Energía por trozos de 100 ms de cada canal, ya con el filtro K.
    let fs = sr as f64;
    let chunk = (sr / 10) as usize;
    let filters = k_weighting(fs);
    let mut energy: Vec<Vec<f64>> = vec![];
    for ch in [&l[..n], &r[..n]] {
        let x: Vec<f64> = ch.iter().map(|v| *v as f64).collect();
        let y = filters[1].run(&filters[0].run(&x));
        energy.push(y.chunks(chunk).map(|c| c.iter().map(|v| v * v).sum::<f64>()).collect());
    }
    let chunk_pow: Vec<f64> = energy[0].iter().zip(&energy[1]).map(|(a, b)| (a + b) / chunk as f64).collect();

    // Bloques de 400 ms (4 trozos): promedio de la potencia de cada trozo.
    let blocks: Vec<f64> = windows(&chunk_pow, 4, 4.0);
    let gate_abs = 10f64.powf((-70.0 + 0.691) / 10.0);
    let above: Vec<f64> = blocks.iter().cloned().filter(|p| *p > gate_abs).collect();
    out.momentary_max = max_lufs(&above);
    if !above.is_empty() {
        let rel = lufs(mean_power(&above)) - 10.0;
        let gate_rel = 10f64.powf((rel + 0.691) / 10.0);
        let kept: Vec<f64> = above.iter().cloned().filter(|p| *p > gate_rel).collect();
        if !kept.is_empty() {
            out.integrated = Some(lufs(mean_power(&kept)));
        }
    }

    // Corto plazo: ventanas de 3 s (30 trozos), cada 100 ms.
    let short: Vec<f64> = windows(&chunk_pow, 30, 30.0);
    let short_above: Vec<f64> = short.iter().cloned().filter(|p| *p > gate_abs).collect();
    out.short_term_max = max_lufs(&short_above);
    // LRA: compuerta relativa de −20 LU y percentiles 10–95.
    if !short_above.is_empty() {
        let rel = lufs(mean_power(&short_above)) - 20.0;
        let gate_rel = 10f64.powf((rel + 0.691) / 10.0);
        let mut v: Vec<f64> = short_above.iter().cloned().filter(|p| *p > gate_rel).map(lufs).collect();
        if v.len() >= 2 {
            v.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
            out.lra = Some(at(0.95) - at(0.10));
        }
    }
    out
}

fn to_db(lin: f64) -> f64 {
    if lin <= 1e-9 {
        f64::NEG_INFINITY
    } else {
        20.0 * lin.log10()
    }
}

/// Pico real: sobremuestreo ×4 (×2 desde 96 kHz, ×1 desde 192 kHz) con sinc ventaneada de 24 puntos.
pub fn true_peak(x: &[f32], sr: u32) -> f64 {
    const T: i64 = 12;
    let factor: usize = if sr >= 192_000 { 1 } else if sr >= 96_000 { 2 } else { 4 };
    let mut peak = x.iter().fold(0.0f32, |m, v| m.max(v.abs())) as f64;
    if factor == 1 || x.len() < 2 {
        return peak;
    }
    let pi = std::f64::consts::PI;
    // Núcleo por fase: h[p][k] para la posición p/factor entre dos muestras.
    let kernels: Vec<Vec<f64>> = (1..factor)
        .map(|p| {
            let frac = p as f64 / factor as f64;
            (-T + 1..=T)
                .map(|k| {
                    let t = k as f64 - frac;
                    let s = if t.abs() < 1e-12 { 1.0 } else { (pi * t).sin() / (pi * t) };
                    let w = 0.5 * (1.0 + (pi * t / T as f64).cos());
                    s * w
                })
                .collect()
        })
        .collect();
    let len = x.len() as i64;
    for i in 0..len - 1 {
        for h in &kernels {
            let mut acc = 0.0;
            for (j, c) in h.iter().enumerate() {
                let idx = i + j as i64 - T + 1;
                if idx >= 0 && idx < len {
                    acc += x[idx as usize] as f64 * c;
                }
            }
            peak = peak.max(acc.abs());
        }
    }
    peak
}

/// Ganancia en dB para llevar el integrado al objetivo; `None` si no hay nada que medir.
pub fn gain_to_target(m: &Loudness, target_lufs: f64) -> Option<f64> {
    m.integrated.map(|i| target_lufs - i)
}

/// Informe en texto plano con el resultado y la comparación contra un objetivo.
pub fn report(name: &str, m: &Loudness, preset: &Preset) -> String {
    let f = |v: Option<f64>, unit: &str| v.map_or("—".to_string(), |v| format!("{v:.1} {unit}"));
    let db = |v: f64| if v.is_finite() { format!("{v:.1} dB") } else { "—".to_string() };
    let mut s = String::new();
    s.push_str("Informe de loudness — LeonWave\n");
    s.push_str(&format!("Material: {name}\nDuración: {:.1} s\nNorma: ITU-R BS.1770-4 / EBU R128\n\n", m.seconds));
    s.push_str(&format!("Integrado:        {}\n", f(m.integrated, "LUFS")));
    s.push_str(&format!("Momentáneo máx.:  {}\n", f(m.momentary_max, "LUFS")));
    s.push_str(&format!("Corto plazo máx.: {}\n", f(m.short_term_max, "LUFS")));
    s.push_str(&format!("Rango (LRA):      {}\n", f(m.lra, "LU")));
    s.push_str(&format!("True peak:        {}TP\n", db(m.true_peak_db)));
    s.push_str(&format!("Pico de muestra:  {}FS\n\n", db(m.sample_peak_db)));
    s.push_str(&format!("Objetivo: {} → {:.0} LUFS, techo {:.0} dBTP\n", preset.name, preset.lufs, preset.tp_max));
    match m.integrated {
        Some(i) => {
            let ok_l = (i - preset.lufs).abs() <= 1.0;
            let ok_tp = m.true_peak_db <= preset.tp_max;
            s.push_str(&format!("Loudness: {} ({:+.1} LU respecto al objetivo)\n", if ok_l { "CUMPLE" } else { "NO CUMPLE" }, i - preset.lufs));
            s.push_str(&format!("True peak: {}\n", if ok_tp { "CUMPLE" } else { "NO CUMPLE" }));
        }
        None => s.push_str("Sin señal por encima de −70 LUFS: no hay nada que evaluar.\n"),
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(sr: u32, secs: f64, freq: f64, db: f64, phase: f64) -> Vec<f32> {
        let a = 10f64.powf(db / 20.0);
        (0..(sr as f64 * secs) as usize).map(|i| (a * (2.0 * std::f64::consts::PI * freq * i as f64 / sr as f64 + phase).sin()) as f32).collect()
    }

    // EBU Tech 3341, caso 1: seno de 1 kHz estéreo a −23 dBFS => −23,0 LUFS (±0,1 LU).
    #[test]
    fn ebu_seno_estereo_menos_23() {
        for sr in [44_100u32, 48_000, 96_000] {
            let x = sine(sr, 20.0, 1000.0, -23.0, 0.0);
            let m = analyze(&x, &x, sr);
            let i = m.integrated.unwrap();
            assert!((i + 23.0).abs() <= 0.1, "sr {sr}: {i}");
            assert!((m.momentary_max.unwrap() + 23.0).abs() <= 0.1);
            assert!((m.short_term_max.unwrap() + 23.0).abs() <= 0.1);
        }
    }

    // Un solo canal con el mismo nivel suena 3 LU más bajo.
    #[test]
    fn un_canal_es_3_lu_menos() {
        let x = sine(48_000, 10.0, 1000.0, -20.0, 0.0);
        let z = vec![0.0f32; x.len()];
        let m = analyze(&x, &z, 48_000);
        assert!((m.integrated.unwrap() + 23.0).abs() <= 0.1, "{:?}", m.integrated);
    }

    // La compuerta absoluta ignora el silencio y la relativa los tramos 10 LU por debajo.
    #[test]
    fn compuertas() {
        let mut x = sine(48_000, 10.0, 1000.0, -23.0, 0.0);
        x.extend(vec![0.0; 480_000]);
        assert!((analyze(&x, &x, 48_000).integrated.unwrap() + 23.0).abs() <= 0.1);
        // Tramo fuerte (−20) + tramo 20 dB más bajo: el segundo queda fuera de la compuerta relativa.
        let mut y = sine(48_000, 10.0, 1000.0, -20.0, 0.0);
        y.extend(sine(48_000, 10.0, 1000.0, -40.0, 0.0));
        assert!((analyze(&y, &y, 48_000).integrated.unwrap() + 20.0).abs() <= 0.1);
    }

    #[test]
    fn silencio_no_tiene_integrado() {
        let z = vec![0.0f32; 96_000];
        let m = analyze(&z, &z, 48_000);
        assert!(m.integrated.is_none() && m.lra.is_none());
    }

    // Tech 3342: dos niveles separados 10 LU dan un rango de ~10 LU.
    #[test]
    fn rango_de_loudness() {
        let mut x = sine(48_000, 30.0, 1000.0, -33.0, 0.0);
        x.extend(sine(48_000, 30.0, 1000.0, -23.0, 0.0));
        let lra = analyze(&x, &x, 48_000).lra.unwrap();
        assert!((lra - 10.0).abs() <= 1.0, "{lra}");
    }

    // Seno a fs/4 con fase de 45°: las muestras valen 0,707 pero el pico real es 1,0 (0 dBTP).
    #[test]
    fn true_peak_entre_muestras() {
        let x = sine(48_000, 1.0, 12_000.0, 0.0, std::f64::consts::FRAC_PI_4);
        let m = analyze(&x, &x, 48_000);
        assert!((m.sample_peak_db + 3.0).abs() < 0.1, "{}", m.sample_peak_db);
        assert!(m.true_peak_db.abs() <= 0.3, "{}", m.true_peak_db);
    }

    #[test]
    fn normalizar_y_informe() {
        let x = sine(48_000, 10.0, 1000.0, -30.0, 0.0);
        let m = analyze(&x, &x, 48_000);
        let g = gain_to_target(&m, -23.0).unwrap();
        assert!((g - 7.0).abs() <= 0.1);
        let t = report("prueba", &m, &PRESETS[0]);
        assert!(t.contains("Integrado") && t.contains("NO CUMPLE"));
    }
}
