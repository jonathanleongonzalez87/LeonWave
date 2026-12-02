//! Cosas que dependen del sistema operativo.

use eframe::egui::{self, pos2, Pos2};

/// Posición del cursor dentro de la ventana, en puntos de egui.
/// Mientras se arrastra un archivo desde el explorador, el sistema no avisa del movimiento del
/// mouse a la ventana: en Windows se consulta el cursor directamente.
pub fn cursor_in_window(ctx: &egui::Context) -> Option<Pos2> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::POINT;
        use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;
        let mut pt = POINT { x: 0, y: 0 };
        // SAFETY: `pt` es una variable local válida para escribir.
        let ok = unsafe { GetCursorPos(&mut pt) };
        if ok != 0 {
            let (rect, ppp) = ctx.input(|i| (i.viewport().inner_rect, i.viewport().native_pixels_per_point));
            if let (Some(r), Some(ppp)) = (rect, ppp) {
                return Some(pos2(pt.x as f32 / ppp - r.min.x, pt.y as f32 / ppp - r.min.y));
            }
        }
    }
    ctx.input(|i| i.pointer.latest_pos())
}
