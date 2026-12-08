//! LeonWave: editor de audio de escritorio con áreas divisibles, salas de trabajo,
//! operadores con deshacer/rehacer y addons que pueden graduarse al núcleo.
//!
//! Uso: leonwave [--screenshot <archivo.png>] [--workspace <1..4>]

mod addons;
mod api;
mod app;
mod core;
mod editors;
mod platform;
#[cfg(test)]
mod tests;
mod theme;
mod workspaces;

use std::path::PathBuf;

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let mut screenshot: Option<PathBuf> = None;
    let mut workspace: Option<usize> = None;
    let mut hold_splash = false;
    let mut empty = false;
    let mut video: Option<PathBuf> = None;
    let mut i = 1;
    while i < args.len() {
        if args[i] == "--screenshot" {
            screenshot = args.get(i + 1).map(PathBuf::from);
            i += 1;
        } else if args[i] == "--nueva" {
            // Arranca con una sesión en blanco.
            empty = true;
        } else if args[i] == "--splash" {
            // Con --screenshot: muestra y captura la pantalla de inicio en vez de la app.
            hold_splash = true;
        } else if args[i] == "--video" {
            // Abre un video de referencia al arrancar.
            video = args.get(i + 1).map(PathBuf::from);
            i += 1;
        } else if args[i] == "--workspace" {
            // Abre directamente en la sala N (1 = Edición de Onda, 2 = Multipista...).
            workspace = args.get(i + 1).and_then(|s| s.parse::<usize>().ok()).map(|n| n.saturating_sub(1));
            i += 1;
        }
        i += 1;
    }
    // La pantalla de inicio se dibuja sobre la aplicación y se cierra con un clic.
    let splash = screenshot.is_none() || hold_splash;
    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_title("LeonWave — Estación de Trabajo de Audio Digital")
        .with_inner_size([1440.0, 900.0])
        .with_min_inner_size([960.0, 600.0]);
    if let Some(icon) = theme::window_icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, centered: true, ..Default::default() };
    eframe::run_native("LeonWave", options, Box::new(move |cc| Ok(Box::new(app::LeonWaveApp::new(cc, screenshot, workspace, splash, hold_splash, empty, video)))))
}
