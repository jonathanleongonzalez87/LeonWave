//! Catálogo de efectos y procesos, agrupado por categorías (Issue #112).
//!
//! Un **efecto** va en la pila del bastidor y suena en tiempo real, en cualquier sala. Un
//! **proceso** solo existe en Edición de Onda: escribe directo en el archivo (selección o todo).
//! Este es el único lugar donde se declara qué hay, con qué nombre y en qué categoría; los menús
//! («Agregar Efecto» y el menú Efectos) se arman desde aquí.

/// Categorías, en el orden de los menús.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    Amplitude,
    Delay,
    Diagnostics,
    Filter,
    Modulation,
    Restoration,
    Reverb,
    Special,
    Stereo,
    TimePitch,
    Generate,
}

impl Category {
    pub const ALL: [Category; 11] = [
        Category::Amplitude,
        Category::Delay,
        Category::Diagnostics,
        Category::Filter,
        Category::Modulation,
        Category::Restoration,
        Category::Reverb,
        Category::Special,
        Category::Stereo,
        Category::TimePitch,
        Category::Generate,
    ];
    /// Nombre en los menús. Un addon que registra un operador con esta categoría aparece en ella.
    pub fn label(self) -> &'static str {
        match self {
            Category::Amplitude => "Amplitud y compresión",
            Category::Delay => "Retardo y eco",
            Category::Diagnostics => "Diagnóstico",
            Category::Filter => "Filtro y ecualizador",
            Category::Modulation => "Modulación",
            Category::Restoration => "Reducción de ruido / Restauración",
            Category::Reverb => "Reverberación",
            Category::Special => "Especiales",
            Category::Stereo => "Imagen estéreo",
            Category::TimePitch => "Tiempo y tono",
            Category::Generate => "Generar",
        }
    }
    /// Issue de GitHub donde se sigue lo que falta de la categoría.
    pub fn issue(self) -> u32 {
        match self {
            Category::Amplitude => 121,
            Category::Delay => 115,
            Category::Diagnostics => 120,
            Category::Filter => 113,
            Category::Modulation => 118,
            Category::Restoration => 114,
            Category::Reverb => 116,
            Category::Special => 122,
            Category::Stereo => 117,
            Category::TimePitch => 22,
            Category::Generate => 119,
        }
    }
    /// ¿Tiene (o tendrá) efectos de pila? Diagnóstico y Generar son solo procesos.
    pub fn has_effects(self) -> bool {
        !matches!(self, Category::Diagnostics | Category::Generate)
    }
    /// ¿Tiene (o tendrá) procesos de Edición de Onda?
    pub fn has_processes(self) -> bool {
        matches!(self, Category::Amplitude | Category::Diagnostics | Category::Restoration | Category::Special | Category::TimePitch | Category::Generate)
    }
    /// Categoría cuyo nombre es `name` (la que usa un operador de addon).
    pub fn from_label(name: &str) -> Option<Category> {
        Category::ALL.into_iter().find(|c| c.label() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Va en la pila del bastidor; la clave es la de `FxParams::from_key`.
    Effect,
    /// Solo Edición de Onda; la clave es el id del operador.
    Process,
}

#[derive(Clone, Copy, Debug)]
pub struct Entry {
    pub key: &'static str,
    pub name: &'static str,
    pub category: Category,
    pub kind: Kind,
    pub desc: &'static str,
}

const fn fx(key: &'static str, name: &'static str, category: Category, desc: &'static str) -> Entry {
    Entry { key, name, category, kind: Kind::Effect, desc }
}
const fn pr(key: &'static str, name: &'static str, category: Category, desc: &'static str) -> Entry {
    Entry { key, name, category, kind: Kind::Process, desc }
}

/// Todo el catálogo del núcleo. Los addons suman procesos registrando operadores con la categoría
/// por nombre (ver `Category::from_label`).
pub const ENTRIES: [Entry; 27] = [
    // Amplitud y compresión
    fx("gate", "Puerta de Ruido", Category::Amplitude, "Puerta o expansor: baja lo que queda bajo el umbral"),
    fx("comp", "Compresor", Category::Amplitude, "Compresor de una banda con rodilla y compensación"),
    fx("deesser", "De-esser", Category::Amplitude, "Reduce las sibilancias («s», «t»)"),
    fx("limiter", "Limitador", Category::Amplitude, "Limitador con lookahead: nada pasa del techo"),
    fx("echo", "Eco", Category::Delay, "Repeticiones que se van apagando"),
    fx("delay", "Retardo", Category::Delay, "Repeticiones por tiempo o por tempo de la sesión"),
    pr("core.wave.amplify", "Amplificar", Category::Amplitude, "Ganancia constante (+3 dB)"),
    pr("core.wave.normalize", "Normalizar", Category::Amplitude, "Lleva el pico a −1.0 dBFS"),
    pr("core.wave.loudness_normalize", "Normalizar a LUFS", Category::Amplitude, "Lleva el loudness integrado al objetivo del preset"),
    pr("core.wave.fade_in", "Fundido de entrada", Category::Amplitude, "Lineal de 0 a 100 %"),
    pr("core.wave.fade_out", "Fundido de salida", Category::Amplitude, "Lineal de 100 a 0 %"),
    pr("core.wave.silence", "Silenciar", Category::Amplitude, "Reemplaza por silencio"),
    pr("core.wave.invert", "Invertir fase", Category::Amplitude, "Invierte la polaridad"),
    // Filtro y ecualizador
    fx("eq", "EQ Paramétrico", Category::Filter, "7 bandas: pasa altos y bajos, estantes y campanas"),
    fx("geq", "EQ Gráfico", Category::Filter, "10, 20 o 30 bandas fijas"),
    fx("sci", "Filtro Científico", Category::Filter, "Orden alto: Butterworth, Chebyshev, Bessel o elíptico"),
    fx("fft", "Filtro FFT", Category::Filter, "Curva dibujada a mano, sin desplazar el audio"),
    fx("notch", "Rechazo de Banda", Category::Filter, "8 muescas estrechas: zumbido de red y sus armónicos"),
    // Reducción de ruido y restauración
    fx("dereverb", "Reducción de Reverberación", Category::Restoration, "Atenúa la cola de la sala en una grabación"),
    fx("adaptive_nr", "Reducción Adaptativa", Category::Restoration, "Limpia ruido variable sin capturar muestra"),
    fx("dehum", "DeHummer", Category::Restoration, "Zumbido eléctrico de 50/60 Hz y sus armónicos"),
    pr("core.wave.noise_capture", "Capturar huella de ruido", Category::Restoration, "Mide el ruido de la selección"),
    pr("core.wave.noise_reduce", "Reducir ruido (huella)", Category::Restoration, "Resta el ruido capturado"),
    pr("core.wave.dehiss", "Reducir siseo", Category::Restoration, "Ruido de cinta o de micrófono"),
    pr("core.wave.declick", "Quitar clics", Category::Restoration, "Repara clics y chasquidos"),
    pr("core.wave.restore", "Restauración automática", Category::Restoration, "Clics, crepitaciones y ruido en un solo paso"),
    // Tiempo y tono
    pr("core.wave.reverse", "Invertir en el tiempo", Category::TimePitch, "Reproduce al revés"),
];

/// Entrada del catálogo por clave.
pub fn entry(key: &str) -> Option<&'static Entry> {
    ENTRIES.iter().find(|e| e.key == key)
}

/// Lo de una categoría y un tipo, en el orden del catálogo.
pub fn of(category: Category, kind: Kind) -> impl Iterator<Item = &'static Entry> {
    ENTRIES.iter().filter(move |e| e.category == category && e.kind == kind)
}

/// Todos los efectos de pila (lo que ofrece «Agregar Efecto»).
pub fn effects() -> impl Iterator<Item = &'static Entry> {
    ENTRIES.iter().filter(|e| e.kind == Kind::Effect)
}
