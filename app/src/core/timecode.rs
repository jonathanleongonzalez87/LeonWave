//! Timecode SMPTE: tasas de cuadros (con y sin drop-frame), conversión tiempo real <-> HH:MM:SS:FF
//! y desplazamiento de inicio de sesión. Las posiciones del proyecto viven siempre en segundos
//! reales; cambiar de tasa solo cambia cómo se leen.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum FrameRate {
    F23976,
    F24,
    #[default]
    F25,
    F2997Ndf,
    F2997Df,
    F30,
    F50,
    F5994Ndf,
    F5994Df,
    F60,
}

pub const ALL_RATES: [FrameRate; 10] = [
    FrameRate::F23976,
    FrameRate::F24,
    FrameRate::F25,
    FrameRate::F2997Ndf,
    FrameRate::F2997Df,
    FrameRate::F30,
    FrameRate::F50,
    FrameRate::F5994Ndf,
    FrameRate::F5994Df,
    FrameRate::F60,
];

/// Inicio habitual en cine: 01:00:00:00.
pub const DEFAULT_START: [u32; 4] = [1, 0, 0, 0];

impl FrameRate {
    /// Cuadros por segundo del conteo (la base del timecode).
    pub fn timebase(self) -> i64 {
        match self {
            Self::F23976 | Self::F24 => 24,
            Self::F25 => 25,
            Self::F2997Ndf | Self::F2997Df | Self::F30 => 30,
            Self::F50 => 50,
            Self::F5994Ndf | Self::F5994Df | Self::F60 => 60,
        }
    }
    /// Las tasas «NTSC» corren 1000/1001 más lento que su base.
    fn fractional(self) -> bool {
        matches!(self, Self::F23976 | Self::F2997Ndf | Self::F2997Df | Self::F5994Ndf | Self::F5994Df)
    }
    pub fn fps(self) -> f64 {
        let tb = self.timebase() as f64;
        if self.fractional() {
            tb * 1000.0 / 1001.0
        } else {
            tb
        }
    }
    pub fn drop_frame(self) -> bool {
        matches!(self, Self::F2997Df | Self::F5994Df)
    }
    /// Cuadros que se saltan cada minuto (salvo los múltiplos de diez).
    fn drop_count(self) -> i64 {
        match self {
            Self::F2997Df => 2,
            Self::F5994Df => 4,
            _ => 0,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::F23976 => "23.976",
            Self::F24 => "24",
            Self::F25 => "25",
            Self::F2997Ndf => "29.97 NDF",
            Self::F2997Df => "29.97 DF",
            Self::F30 => "30",
            Self::F50 => "50",
            Self::F5994Ndf => "59.94 NDF",
            Self::F5994Df => "59.94 DF",
            Self::F60 => "60",
        }
    }
    pub fn from_label(s: &str) -> Option<Self> {
        ALL_RATES.into_iter().find(|r| r.label().eq_ignore_ascii_case(s.trim()))
    }

    /// Número de cuadro (desde 00:00:00:00) -> (h, m, s, f).
    pub fn frames_to_tc(self, frames: i64) -> [u32; 4] {
        let tb = self.timebase();
        let mut n = frames.max(0);
        let d = self.drop_count();
        if d > 0 {
            let per_min = tb * 60 - d;
            let per_10min = tb * 600 - 9 * d;
            let (blocks, rest) = (n / per_10min, n % per_10min);
            n += 9 * d * blocks;
            if rest >= d {
                n += d * ((rest - d) / per_min);
            }
        }
        [(n / (tb * 3600)) as u32, ((n / (tb * 60)) % 60) as u32, ((n / tb) % 60) as u32, (n % tb) as u32]
    }

    /// (h, m, s, f) -> número de cuadro. Un código que no existe en DF (p. ej. 00:01:00;00)
    /// se lleva al primer cuadro válido del minuto.
    pub fn tc_to_frames(self, tc: [u32; 4]) -> i64 {
        let tb = self.timebase();
        let (h, m, s, f) = (tc[0] as i64, tc[1] as i64, tc[2] as i64, tc[3] as i64);
        let mut n = ((h * 3600 + m * 60 + s) * tb) + f;
        let d = self.drop_count();
        if d > 0 {
            let minutes = h * 60 + m;
            n -= d * (minutes - minutes / 10);
            if m % 10 != 0 && s == 0 && f < d {
                n += d - f;
            }
        }
        n.max(0)
    }

    /// Segundos reales -> cuadro (hacia abajo, con un margen contra el ruido de coma flotante).
    pub fn seconds_to_frames(self, sec: f64) -> i64 {
        (sec.max(0.0) * self.fps() + 1e-6).floor() as i64
    }
    pub fn frames_to_seconds(self, frames: i64) -> f64 {
        frames as f64 / self.fps()
    }
    /// Ajusta un tiempo al cuadro más cercano.
    pub fn snap(self, sec: f64) -> f64 {
        (sec.max(0.0) * self.fps()).round() / self.fps()
    }
    pub fn frame_len(self) -> f64 {
        1.0 / self.fps()
    }

    /// Posición de sesión (segundos reales) -> timecode, con el inicio de sesión `start`.
    pub fn to_tc(self, sec: f64, start: [u32; 4]) -> [u32; 4] {
        self.frames_to_tc(self.tc_to_frames(start) + self.seconds_to_frames(sec))
    }
    /// Timecode -> posición de sesión en segundos reales (puede ser negativa si es anterior al inicio).
    pub fn from_tc(self, tc: [u32; 4], start: [u32; 4]) -> f64 {
        self.frames_to_seconds(self.tc_to_frames(tc) - self.tc_to_frames(start))
    }
    pub fn format(self, tc: [u32; 4]) -> String {
        let sep = if self.drop_frame() { ';' } else { ':' };
        let w = if self.timebase() >= 100 { 3 } else { 2 };
        format!("{:02}:{:02}:{:02}{sep}{:0w$}", tc[0], tc[1], tc[2], tc[3], w = w)
    }
    pub fn format_at(self, sec: f64, start: [u32; 4]) -> String {
        self.format(self.to_tc(sec, start))
    }
}

/// Lee «HH:MM:SS:FF» (con `:`, `;` o `.` entre campos). Los cuadros se validan contra la tasa.
pub fn parse(rate: FrameRate, s: &str) -> Result<[u32; 4], String> {
    let parts: Vec<&str> = s.trim().split([':', ';', '.']).collect();
    if parts.len() != 4 {
        return Err("usa el formato HH:MM:SS:FF".into());
    }
    let mut tc = [0u32; 4];
    for (i, p) in parts.iter().enumerate() {
        tc[i] = p.trim().parse().map_err(|_| "el timecode solo lleva números".to_string())?;
    }
    if tc[0] >= 24 || tc[1] >= 60 || tc[2] >= 60 {
        return Err("horas 0–23, minutos y segundos 0–59".into());
    }
    if tc[3] as i64 >= rate.timebase() {
        return Err(format!("a {} fps los cuadros van de 0 a {}", rate.label(), rate.timebase() - 1));
    }
    Ok(tc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ndf_cuenta_directa() {
        let r = FrameRate::F25;
        assert_eq!(r.frames_to_tc(0), [0, 0, 0, 0]);
        assert_eq!(r.frames_to_tc(25 * 3600 + 25 * 60 + 25 + 3), [1, 1, 1, 3]);
        assert_eq!(r.tc_to_frames([1, 1, 1, 3]), 25 * 3600 + 25 * 60 + 25 + 3);
        // 1 hora de NDF a 29.97 son 107 892 cuadros y dura 3603,6 s: el reloj se atrasa 3,6 s.
        let n = FrameRate::F2997Ndf;
        assert_eq!(n.tc_to_frames([1, 0, 0, 0]), 108_000);
        assert!((n.frames_to_seconds(108_000) - 3603.6).abs() < 1e-9);
    }

    #[test]
    fn df_salta_cuadros_al_cambiar_de_minuto() {
        let d = FrameRate::F2997Df;
        assert_eq!(d.frames_to_tc(1799), [0, 0, 59, 29]);
        assert_eq!(d.frames_to_tc(1800), [0, 1, 0, 2]); // 00:01:00;00 y ;01 no existen
        // Cada décimo minuto no se salta nada.
        assert_eq!(d.frames_to_tc(17_982), [0, 10, 0, 0]);
        assert_eq!(d.tc_to_frames([0, 10, 0, 0]), 17_982);
        assert_eq!(d.tc_to_frames([0, 1, 0, 2]), 1800);
        // Una hora DF = 107 892 cuadros = 3600 s reales (con error < 1 cuadro).
        assert_eq!(d.tc_to_frames([1, 0, 0, 0]), 107_892);
        assert!((d.frames_to_seconds(107_892) - 3600.0).abs() < 0.0001 * 3600.0);
    }

    #[test]
    fn df_ida_y_vuelta_en_todo_el_rango() {
        for r in [FrameRate::F2997Df, FrameRate::F5994Df, FrameRate::F24, FrameRate::F2997Ndf] {
            for n in (0..2_000_000i64).step_by(137) {
                assert_eq!(r.tc_to_frames(r.frames_to_tc(n)), n, "{:?} {n}", r);
            }
        }
    }

    #[test]
    fn df_5994_salta_cuatro() {
        let d = FrameRate::F5994Df;
        assert_eq!(d.frames_to_tc(3599), [0, 0, 59, 59]);
        assert_eq!(d.frames_to_tc(3600), [0, 1, 0, 4]);
    }

    #[test]
    fn cambiar_de_24_a_25_conserva_el_tiempo_real() {
        let start = DEFAULT_START;
        let t = 12.5; // posición real en la sesión
        let a = FrameRate::F24.to_tc(t, start);
        assert_eq!(a, [1, 0, 12, 12]);
        let b = FrameRate::F25.to_tc(t, start);
        assert_eq!(b, [1, 0, 12, 12]);
        // El tiempo real de vuelta es el mismo: no se movió nada.
        assert!((FrameRate::F24.from_tc(a, start) - t).abs() < 1e-9);
        assert!((FrameRate::F25.from_tc(b, start) - t).abs() < FrameRate::F25.frame_len()); // se lee a cuadro entero
        // Un instante que no cae en el mismo cuadro: 12,52 s -> 24 fps: f12; 25 fps: f13.
        assert_eq!(FrameRate::F24.to_tc(12.52, start)[3], 12);
        assert_eq!(FrameRate::F25.to_tc(12.52, start)[3], 13);
    }

    #[test]
    fn formato_y_lectura() {
        assert_eq!(FrameRate::F25.format([1, 2, 3, 4]), "01:02:03:04");
        assert_eq!(FrameRate::F2997Df.format([1, 2, 3, 4]), "01:02:03;04");
        assert_eq!(parse(FrameRate::F24, "01:00:00:00"), Ok([1, 0, 0, 0]));
        assert_eq!(parse(FrameRate::F2997Df, "00:01:00;02"), Ok([0, 1, 0, 2]));
        assert!(parse(FrameRate::F24, "00:00:00:24").is_err());
        assert!(parse(FrameRate::F24, "01:00:00").is_err());
        assert!(parse(FrameRate::F24, "25:00:00:00").is_err());
        assert!(parse(FrameRate::F24, "a:b:c:d").is_err());
        assert_eq!(FrameRate::from_label("29.97 DF"), Some(FrameRate::F2997Df));
    }

    #[test]
    fn snap_a_cuadro() {
        let r = FrameRate::F25;
        assert!((r.snap(1.013) - 1.0).abs() < 1e-9);
        assert!((r.snap(1.03) - 1.04).abs() < 1e-9);
    }

    #[test]
    fn df_inexistente_se_lleva_al_primer_cuadro_valido() {
        let d = FrameRate::F2997Df;
        assert_eq!(d.tc_to_frames([0, 1, 0, 0]), d.tc_to_frames([0, 1, 0, 2]));
        assert_eq!(d.tc_to_frames([0, 1, 0, 1]), d.tc_to_frames([0, 1, 0, 2]));
    }
}
