//! LeonWave: editor de audio de escritorio con áreas divisibles, salas de trabajo,
//! operadores con deshacer/rehacer y addons que pueden graduarse al núcleo.
//!
//! Uso: leonwave [--screenshot <archivo.png>] [--workspace <1..4>]

mod addons;
mod api;
mod app;
mod core;
mod editors;
#[cfg(test)]
mod tests;
mod theme;
mod workspaces;

use std::path::PathBuf;

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let mut screenshot: Option<PathBuf> = None;
    let mut workspace: Option<usize> = None;
    let mut i = 1;
    while i < args.len() {
        if args[i] == "--screenshot" {
            screenshot = args.get(i + 1).map(PathBuf::from);
            i += 1;
        } else if args[i] == "--workspace" {
            // Abre directamente en la sala N (1 = Edición de Onda, 2 = Multipista...).
            workspace = args.get(i + 1).and_then(|s| s.parse::<usize>().ok()).map(|n| n.saturating_sub(1));
            i += 1;
        }
        i += 1;
    }
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("LeonWave — Estación de Trabajo de Audio Digital")
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([960.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native("LeonWave", options, Box::new(move |cc| Ok(Box::new(app::LeonWaveApp::new(cc, screenshot, workspace)))))
}
