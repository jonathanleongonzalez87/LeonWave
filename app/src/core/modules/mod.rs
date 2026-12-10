//! Módulos del núcleo. Usan la misma API que los addons (`crate::api::Addon`), con dueño
//! `Owner::Core`. Un addon promovido termina aquí: se lista en `core_modules()` y su
//! `legacy` id queda como alias (ver ARCHITECTURE.md, "Promoción").

pub mod edit;
pub mod env;
pub mod kratos;
pub mod multitrack;
pub mod odeon;
pub mod transport;
pub mod video;
pub mod wave;

use std::sync::Arc;

use serde_json::Value;

use crate::api::Addon;

pub fn core_modules() -> Vec<(String, Arc<dyn Addon>)> {
    vec![
        ("transport".into(), Arc::new(transport::TransportModule) as Arc<dyn Addon>),
        ("wave".into(), Arc::new(wave::WaveModule)),
        ("mt".into(), Arc::new(multitrack::MultitrackModule)),
        ("video".into(), Arc::new(video::VideoModule)),
        ("edit".into(), Arc::new(edit::EditModule)),
        ("env".into(), Arc::new(env::EnvModule)),
        ("kratos".into(), Arc::new(kratos::KratosModule)),
        ("odeon".into(), Arc::new(odeon::OdeonModule)),
        ("editors".into(), Arc::new(crate::editors::CoreEditors)),
    ]
}

pub fn f(args: &Value, k: &str) -> Option<f64> {
    args.get(k).and_then(|v| v.as_f64())
}
pub fn u(args: &Value, k: &str) -> Option<u32> {
    args.get(k).and_then(|v| v.as_u64()).map(|v| v as u32)
}
pub fn s<'a>(args: &'a Value, k: &str) -> Option<&'a str> {
    args.get(k).and_then(|v| v.as_str())
}
pub fn b(args: &Value, k: &str) -> Option<bool> {
    args.get(k).and_then(|v| v.as_bool())
}
