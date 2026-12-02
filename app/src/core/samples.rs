//! Muestras de un canal de audio. Hoy viven en memoria (copy-on-write); este tipo es el punto
//! único de acceso para poder respaldarlas en disco (caché mapeada) sin tocar el resto del código.

use std::ops::Deref;
use std::sync::Arc;

#[derive(Clone, Default, Debug)]
pub struct Samples(Arc<Vec<f32>>);

impl Samples {
    pub fn from_vec(v: Vec<f32>) -> Self {
        Self(Arc::new(v))
    }
    /// ¿Ambos apuntan al mismo buffer? (canales mono enlazados)
    pub fn ptr_eq(a: &Self, b: &Self) -> bool {
        Arc::ptr_eq(&a.0, &b.0)
    }
    /// Acceso mutable: si los datos se comparten (deshacer, reproducción) se copian antes.
    pub fn make_mut(&mut self) -> &mut Vec<f32> {
        Arc::make_mut(&mut self.0)
    }
}

impl Deref for Samples {
    type Target = [f32];
    fn deref(&self) -> &[f32] {
        &self.0
    }
}
