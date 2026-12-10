//! Entornos acústicos y sus presets de fábrica.
//!
//! Los valores son **aproximaciones artísticas** (tamaños y tiempos de reverberación típicos de
//! cada tipo de espacio), no mediciones de recintos reales. RT60 en tres bandas: graves (< 250 Hz),
//! medios y agudos (> 4 kHz); materiales blandos acortan los agudos, materiales duros los alargan.

/// Propiedades físicas y acústicas de un entorno. `size` en metros (ancho, largo, alto); un eje en
/// 0 significa abierto en esa dirección (calle, patio sin techo, campo).
#[derive(Clone, Debug, PartialEq)]
pub struct Environment {
    pub name: String,
    pub size: [f32; 3],
    /// Tiempo de reverberación (s) en graves, medios y agudos.
    pub rt60: [f32; 3],
    pub predelay_ms: f32,
    /// Dispersión de la cola, 0..1 (difusores de entrada del FDN).
    pub diffusion: f32,
    /// Amplitud estéreo de la reverberación, 0..1.5.
    pub width: f32,
    /// Variación temporal de la cola, 0..1 (evita resonancias metálicas).
    pub modulation: f32,
    /// Apertura al exterior, 0 = cerrado, 1 = campo abierto: baja el nivel de la cola.
    pub openness: f32,
    /// Nivel de la reverberación tardía (ajuste del usuario), 0..2.
    pub late: f32,
}

impl Environment {
    /// Volumen en m³ (solo con los tres ejes cerrados).
    pub fn volume(&self) -> Option<f32> {
        let [w, l, h] = self.size;
        (w > 0.0 && l > 0.0 && h > 0.0).then_some(w * l * h)
    }

    /// Recorrido libre medio aproximado (4V/S) en metros; con ejes abiertos, una estimación
    /// a partir de los ejes cerrados.
    pub fn mean_free_path(&self) -> f32 {
        let [w, l, h] = self.size;
        if let Some(v) = self.volume() {
            let s = 2.0 * (w * l + w * h + l * h);
            return 4.0 * v / s;
        }
        let closed: Vec<f32> = self.size.iter().copied().filter(|x| *x > 0.0).collect();
        if closed.is_empty() {
            10.0
        } else {
            closed.iter().sum::<f32>() / closed.len() as f32
        }
    }

    /// Escala de las líneas de retardo del FDN según el tamaño (tamaño acústico percibido).
    pub fn room_scale(&self) -> f32 {
        let mfp_ms = self.mean_free_path() / super::SPEED_OF_SOUND * 1000.0;
        (mfp_ms / 20.0).clamp(0.35, 2.5)
    }

    /// Nivel efectivo de la cola: lo pide el usuario y lo baja la apertura.
    pub fn late_level(&self) -> f32 {
        self.late.clamp(0.0, 2.0) * (1.0 - 0.85 * self.openness.clamp(0.0, 1.0))
    }
}

/// Preset de fábrica.
pub struct EnvPreset {
    pub name: &'static str,
    pub size: [f32; 3],
    pub rt60: [f32; 3],
    pub predelay_ms: f32,
    pub diffusion: f32,
    pub width: f32,
    pub openness: f32,
}

impl EnvPreset {
    pub fn build(&self) -> Environment {
        Environment {
            name: self.name.into(),
            size: self.size,
            rt60: self.rt60,
            predelay_ms: self.predelay_ms,
            diffusion: self.diffusion,
            width: self.width,
            modulation: 0.3,
            openness: self.openness,
            late: 1.0,
        }
    }
}

const fn p(name: &'static str, size: [f32; 3], rt60: [f32; 3], predelay_ms: f32, diffusion: f32, width: f32, openness: f32) -> EnvPreset {
    EnvPreset { name, size, rt60, predelay_ms, diffusion, width, openness }
}

/// 18 entornos de fábrica (aproximaciones artísticas, ver encabezado).
pub const ENV_PRESETS: [EnvPreset; 18] = [
    p("Habitación", [4.0, 4.0, 2.5], [0.45, 0.40, 0.30], 5.0, 0.6, 0.8, 0.0),
    p("Dormitorio", [4.0, 3.5, 2.5], [0.35, 0.30, 0.20], 4.0, 0.7, 0.8, 0.0),
    p("Sala", [6.0, 5.0, 2.7], [0.60, 0.50, 0.40], 8.0, 0.7, 1.0, 0.0),
    p("Baño", [2.5, 2.0, 2.4], [0.90, 1.00, 0.85], 2.0, 0.5, 0.7, 0.0),
    p("Pasillo", [1.5, 10.0, 2.6], [0.90, 0.80, 0.60], 6.0, 0.4, 0.6, 0.0),
    p("Oficina", [8.0, 6.0, 2.7], [0.60, 0.55, 0.45], 8.0, 0.7, 1.0, 0.0),
    p("Auditorio", [25.0, 30.0, 10.0], [1.80, 1.50, 1.20], 25.0, 0.8, 1.2, 0.0),
    p("Teatro", [20.0, 25.0, 12.0], [1.60, 1.30, 1.00], 22.0, 0.8, 1.2, 0.0),
    p("Iglesia", [15.0, 30.0, 12.0], [2.80, 2.30, 1.70], 30.0, 0.8, 1.3, 0.0),
    p("Catedral", [30.0, 80.0, 30.0], [6.00, 4.50, 3.00], 45.0, 0.9, 1.4, 0.0),
    p("Cueva", [12.0, 30.0, 6.0], [3.20, 2.80, 2.00], 20.0, 0.6, 1.1, 0.1),
    p("Túnel", [6.0, 100.0, 5.0], [2.80, 2.40, 1.60], 15.0, 0.4, 0.8, 0.15),
    p("Patio", [12.0, 12.0, 0.0], [0.90, 0.70, 0.50], 15.0, 0.6, 1.1, 0.6),
    p("Calle", [10.0, 80.0, 0.0], [0.80, 0.60, 0.40], 12.0, 0.5, 1.2, 0.75),
    p("Bosque", [0.0, 0.0, 0.0], [0.60, 0.50, 0.35], 25.0, 0.9, 1.3, 0.85),
    p("Campo abierto", [0.0, 0.0, 0.0], [0.20, 0.15, 0.10], 0.0, 0.5, 1.0, 1.0),
    p("Automóvil", [1.5, 2.5, 1.2], [0.12, 0.10, 0.08], 1.0, 0.5, 0.6, 0.0),
    p("Nave industrial", [40.0, 80.0, 12.0], [3.50, 3.00, 2.20], 35.0, 0.7, 1.3, 0.0),
];

pub fn preset(name: &str) -> Option<&'static EnvPreset> {
    ENV_PRESETS.iter().find(|p| p.name == name)
}
