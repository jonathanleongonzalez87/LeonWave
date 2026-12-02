//! Niveles de los vúmetros (pico con caída), por pista y master.

use std::collections::HashMap;

/// Caída del pico mostrado, en dB por segundo (estimado).
pub const METER_FALL_DB_PER_S: f32 = 24.0;
/// Rango visible de los vúmetros: -48 dB .. +6 dB (escala del master en el diseño HTML).
pub const METER_FLOOR_DB: f32 = -48.0;
pub const METER_TOP_DB: f32 = 6.0;

#[derive(Default, Clone)]
pub struct Meters {
    pub master: [f32; 2],
    pub tracks: HashMap<u32, [f32; 2]>,
}

fn fall(cur: f32, new: f32, dt: f32) -> f32 {
    if new >= cur {
        return new;
    }
    let factor = 10f32.powf(-METER_FALL_DB_PER_S * dt / 20.0);
    (cur * factor).max(new)
}

impl Meters {
    pub fn update_master(&mut self, l: f32, r: f32, dt: f32) {
        self.master = [fall(self.master[0], l, dt), fall(self.master[1], r, dt)];
    }
    pub fn update_track(&mut self, id: u32, l: f32, r: f32, dt: f32) {
        let e = self.tracks.entry(id).or_default();
        *e = [fall(e[0], l, dt), fall(e[1], r, dt)];
    }
    pub fn track(&self, id: u32) -> [f32; 2] {
        self.tracks.get(&id).copied().unwrap_or_default()
    }
    /// Nivel lineal -> fracción 0..1 de la escala del vúmetro.
    pub fn frac(lin: f32) -> f32 {
        if lin <= 1e-6 {
            return 0.0;
        }
        let db = 20.0 * lin.log10();
        ((db - METER_FLOOR_DB) / (METER_TOP_DB - METER_FLOOR_DB)).clamp(0.0, 1.0)
    }
}
