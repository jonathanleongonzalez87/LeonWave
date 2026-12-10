//! Identidad visual de LeonWave (paleta del diseño HTML) e íconos vectoriales propios.

use eframe::egui::{self, pos2, vec2, Color32, CornerRadius, FontId, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui};

pub const CARBON: Color32 = Color32::from_rgb(0x26, 0x26, 0x26);
pub const GRAPHITE900: Color32 = Color32::from_rgb(0x1A, 0x19, 0x18);
pub const GRAPHITE700: Color32 = Color32::from_rgb(0x3A, 0x36, 0x33);
pub const SURFACE: Color32 = Color32::from_rgb(0x2F, 0x2C, 0x2A);
pub const DEEP: Color32 = Color32::from_rgb(0x14, 0x13, 0x12);
pub const ORANGE: Color32 = Color32::from_rgb(0xFD, 0x67, 0x24);
pub const CREAM: Color32 = Color32::from_rgb(0xF2, 0xE8, 0xDA);
pub const BRONZE: Color32 = Color32::from_rgb(0xC5, 0x8F, 0x5E);
pub const BRONZE_DEEP: Color32 = Color32::from_rgb(0x86, 0x56, 0x32);
pub const GRAY500: Color32 = Color32::from_rgb(0x6B, 0x62, 0x5A);
pub const GRAY300: Color32 = Color32::from_rgb(0xB5, 0xA8, 0x98);
pub const EMERALD: Color32 = Color32::from_rgb(0x34, 0xD3, 0x99);
pub const AMBER: Color32 = Color32::from_rgb(0xF5, 0x9E, 0x0B);
pub const RED: Color32 = Color32::from_rgb(0xEF, 0x44, 0x44);
pub const SKY: Color32 = Color32::from_rgb(0x38, 0xBD, 0xF8);

pub fn cream_a(a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(0xF2, 0xE8, 0xDA, (a * 255.0) as u8)
}
pub fn orange_a(a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(0xFD, 0x67, 0x24, (a * 255.0) as u8)
}
pub fn bronze_a(a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(0xC5, 0x8F, 0x5E, (a * 255.0) as u8)
}
pub fn with_a(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a * 255.0) as u8)
}

/// Tamaño lógico de la pantalla de inicio (la imagen es 1536×1024, relación 3:2).
pub const SPLASH_SIZE: (f32, f32) = (768.0, 512.0);

/// Familia del logotipo: Space Grotesk Bold (manual de marca Jonathan León).
pub fn brand(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("brand".into()))
}

/// Space Grotesk para el logotipo e Inter para el texto de la interfaz (ambas licencia OFL).
fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert("inter".into(), std::sync::Arc::new(egui::FontData::from_static(include_bytes!("../assets/fonts/Inter-Regular.ttf")).tweak(egui::FontTweak { scale: 0.92, ..Default::default() })));
    fonts.font_data.insert("space-grotesk".into(), std::sync::Arc::new(egui::FontData::from_static(include_bytes!("../assets/fonts/SpaceGrotesk-Bold.ttf"))));
    let prop = fonts.families.entry(egui::FontFamily::Proportional).or_default();
    prop.insert(0, "inter".into());
    let mut brand = vec!["space-grotesk".to_string()];
    brand.extend(prop.iter().cloned());
    fonts.families.insert(egui::FontFamily::Name("brand".into()), brand);
    ctx.set_fonts(fonts);
}

pub fn load_png(ctx: &egui::Context, name: &str, bytes: &[u8]) -> egui::TextureHandle {
    let img = image::load_from_memory(bytes).expect("imagen incluida válida").to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    ctx.load_texture(name, egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()), egui::TextureOptions::LINEAR)
}

pub const ISOTIPO_PNG: &[u8] = include_bytes!("../assets/isotipo_96.png");
pub const SPLASH_PNG: &[u8] = include_bytes!("../assets/splash.png");
/// Relación ancho/alto del isotipo (hexágono regular: √3/2).
pub const ISOTIPO_ASPECT: f32 = 450.0 / 512.0;

pub fn window_icon() -> Option<egui::IconData> {
    let img = image::load_from_memory(include_bytes!("../assets/isotipo_256.png")).ok()?.to_rgba8();
    Some(egui::IconData { width: img.width(), height: img.height(), rgba: img.into_raw() })
}

/// Logotipo "LeonWave": «Leon» en crema y «Wave» en naranja, como «LeonRadio».
pub fn wordmark(ui: &mut Ui, size: f32, leon: Color32, wave: Color32) {
    let mut job = egui::text::LayoutJob::default();
    job.append("Leon", 0.0, egui::TextFormat { font_id: brand(size), color: leon, ..Default::default() });
    job.append("Wave", 0.0, egui::TextFormat { font_id: brand(size), color: wave, ..Default::default() });
    ui.add(egui::Label::new(job).selectable(false));
}

pub fn apply(ctx: &egui::Context) {
    install_fonts(ctx);
    let mut v = egui::Visuals::dark();
    v.panel_fill = GRAPHITE900;
    v.window_fill = CARBON;
    v.extreme_bg_color = DEEP;
    v.faint_bg_color = SURFACE;
    v.override_text_color = Some(CREAM);
    v.selection.bg_fill = orange_a(0.55);
    v.selection.stroke = Stroke::new(1.0, ORANGE);
    v.hyperlink_color = ORANGE;
    v.window_stroke = Stroke::new(1.0, cream_a(0.12));
    v.widgets.noninteractive.bg_fill = CARBON;
    v.widgets.noninteractive.weak_bg_fill = CARBON;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, cream_a(0.10));
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, GRAY300);
    v.widgets.inactive.bg_fill = SURFACE;
    v.widgets.inactive.weak_bg_fill = SURFACE;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, cream_a(0.10));
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, CREAM);
    v.widgets.hovered.bg_fill = GRAPHITE700;
    v.widgets.hovered.weak_bg_fill = GRAPHITE700;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, bronze_a(0.6));
    v.widgets.hovered.fg_stroke = Stroke::new(1.0, CREAM);
    v.widgets.active.bg_fill = ORANGE;
    v.widgets.active.weak_bg_fill = orange_a(0.35);
    v.widgets.active.bg_stroke = Stroke::new(1.0, ORANGE);
    v.widgets.active.fg_stroke = Stroke::new(1.0, CREAM);
    v.widgets.open.weak_bg_fill = GRAPHITE700;
    v.slider_trailing_fill = true;
    // Siempre oscuro, aunque Windows esté en tema claro.
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, v);
    ctx.style_mut_of(egui::Theme::Dark, |s| {
        s.spacing.item_spacing = vec2(6.0, 4.0);
        s.spacing.button_padding = vec2(6.0, 2.0);
        s.spacing.interact_size.y = 20.0;
        s.text_styles.insert(egui::TextStyle::Body, FontId::proportional(12.5));
        s.text_styles.insert(egui::TextStyle::Button, FontId::proportional(12.0));
        s.text_styles.insert(egui::TextStyle::Small, FontId::proportional(10.0));
    });
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Select,
    Move,
    Razor,
    Undo,
    Redo,
    Crop,
    Silence,
    Normalize,
    Reverse,
    Split,
    Crossfade,
    Envelope,
    Snap,
    ZoomIn,
    ZoomOut,
    Play,
    Pause,
    Stop,
    ToStart,
    Loop,
    Record,
    SplitH,
    SplitV,
    Close,
    Swap,
    Maximize,
    Wave,
    Tracks,
    Plus,
    Logo,
    Puzzle,
    Folder,
    Mixer,
    Rack,
    Film,
    Info,
    Terminal,
    Spectrum,
    Bolt,
    Save,
    Import,
    Export,
    Trash,
    Marker,
}

fn map(rect: Rect, x: f32, y: f32) -> Pos2 {
    pos2(rect.min.x + x / 24.0 * rect.width(), rect.min.y + y / 24.0 * rect.height())
}

fn line(p: &Painter, r: Rect, pts: &[(f32, f32)], s: Stroke) {
    let v: Vec<Pos2> = pts.iter().map(|&(x, y)| map(r, x, y)).collect();
    p.add(Shape::line(v, s));
}
fn closed(p: &Painter, r: Rect, pts: &[(f32, f32)], s: Stroke) {
    let v: Vec<Pos2> = pts.iter().map(|&(x, y)| map(r, x, y)).collect();
    p.add(Shape::closed_line(v, s));
}
fn fill(p: &Painter, r: Rect, pts: &[(f32, f32)], c: Color32) {
    let v: Vec<Pos2> = pts.iter().map(|&(x, y)| map(r, x, y)).collect();
    p.add(Shape::convex_polygon(v, c, Stroke::NONE));
}
fn arc(cx: f32, cy: f32, rad: f32, a0: f32, a1: f32) -> Vec<(f32, f32)> {
    (0..=10).map(|i| {
        let a = a0 + (a1 - a0) * i as f32 / 10.0;
        (cx + rad * a.cos(), cy + rad * a.sin())
    }).collect()
}
fn circle(p: &Painter, r: Rect, cx: f32, cy: f32, rad: f32, s: Stroke) {
    p.circle_stroke(map(r, cx, cy), rad / 24.0 * r.width(), s);
}

pub fn paint_icon(p: &Painter, r: Rect, icon: Icon, c: Color32) {
    use std::f32::consts::PI;
    let s = Stroke::new(1.6, c);
    match icon {
        Icon::Select => {
            line(p, r, &[(5., 4.), (19., 4.)], s);
            line(p, r, &[(12., 4.), (12., 20.)], s);
            line(p, r, &[(5., 20.), (19., 20.)], s);
        }
        Icon::Move => {
            line(p, r, &[(2., 12.), (22., 12.)], s);
            line(p, r, &[(12., 2.), (12., 22.)], s);
            line(p, r, &[(5., 9.), (2., 12.), (5., 15.)], s);
            line(p, r, &[(9., 5.), (12., 2.), (15., 5.)], s);
            line(p, r, &[(19., 9.), (22., 12.), (19., 15.)], s);
            line(p, r, &[(9., 19.), (12., 22.), (15., 19.)], s);
        }
        Icon::Razor => {
            closed(p, r, &[(14.5, 3.5), (20.5, 9.5), (8., 22.), (2., 22.), (2., 16.)], s);
            line(p, r, &[(12., 6.), (18., 12.)], s);
        }
        Icon::Undo | Icon::Redo => {
            let mut pts = vec![(4., 9.), (14.5, 9.)];
            pts.extend(arc(14.5, 14.5, 5.5, -PI / 2.0, PI / 2.0));
            pts.push((11., 20.));
            let head = [(9., 14.), (4., 9.), (9., 4.)];
            let flip = |v: &[(f32, f32)]| -> Vec<(f32, f32)> { v.iter().map(|&(x, y)| if icon == Icon::Redo { (24. - x, y) } else { (x, y) }).collect() };
            line(p, r, &flip(&pts), s);
            line(p, r, &flip(&head), s);
        }
        Icon::Crop => {
            circle(p, r, 6., 6., 3., s);
            circle(p, r, 6., 18., 3., s);
            line(p, r, &[(20., 4.), (8.12, 15.88)], s);
            line(p, r, &[(14.47, 14.48), (20., 20.)], s);
            line(p, r, &[(8.12, 8.12), (12., 12.)], s);
        }
        Icon::Silence => {
            closed(p, r, &[(11., 5.), (6., 9.), (2., 9.), (2., 15.), (6., 15.), (11., 19.)], s);
            line(p, r, &[(23., 9.), (17., 15.)], s);
            line(p, r, &[(17., 9.), (23., 15.)], s);
        }
        Icon::Normalize => {
            line(p, r, &[(3., 17.), (9., 11.), (13., 15.), (21., 7.)], s);
            line(p, r, &[(17., 7.), (21., 7.), (21., 11.)], s);
        }
        Icon::Reverse | Icon::Loop => {
            line(p, r, &[(17., 2.), (21., 6.), (17., 10.)], s);
            let mut top = vec![(3., 11.)];
            top.extend(arc(7., 10., 4., PI, PI * 1.5));
            top.push((21., 6.));
            line(p, r, &top, s);
            line(p, r, &[(7., 22.), (3., 18.), (7., 14.)], s);
            let mut bot = vec![(21., 13.)];
            bot.extend(arc(17., 14., 4., 0.0, PI * 0.5));
            bot.push((3., 18.));
            line(p, r, &bot, s);
        }
        Icon::Split => {
            line(p, r, &[(12., 3.), (12., 21.)], s);
            line(p, r, &[(8., 7.), (12., 3.), (16., 7.)], s);
            line(p, r, &[(8., 17.), (12., 21.), (16., 17.)], s);
        }
        Icon::Crossfade => {
            let a: Vec<(f32, f32)> = (0..=12).map(|i| {
                let t = i as f32 / 12.0;
                (3. + 18. * t, 18. - 12. * (t * PI / 2.0).sin())
            }).collect();
            let b: Vec<(f32, f32)> = (0..=12).map(|i| {
                let t = i as f32 / 12.0;
                (3. + 18. * t, 6. + 12. * (t * PI / 2.0).sin())
            }).collect();
            line(p, r, &a, s);
            line(p, r, &b, s);
        }
        Icon::Envelope => line(p, r, &[(22., 12.), (18., 12.), (15., 21.), (9., 3.), (6., 12.), (2., 12.)], s),
        Icon::Snap => {
            let mut m = vec![(6., 3.), (6., 10.)];
            m.extend(arc(12., 10., 6., PI, 0.0));
            m.push((18., 3.));
            line(p, r, &m, s);
            line(p, r, &[(6., 7.), (10., 7.)], s);
            line(p, r, &[(14., 7.), (18., 7.)], s);
        }
        Icon::ZoomIn | Icon::ZoomOut => {
            circle(p, r, 11., 11., 7., s);
            line(p, r, &[(21., 21.), (16.65, 16.65)], s);
            line(p, r, &[(8., 11.), (14., 11.)], s);
            if icon == Icon::ZoomIn {
                line(p, r, &[(11., 8.), (11., 14.)], s);
            }
        }
        Icon::Play => fill(p, r, &[(8., 5.), (19., 12.), (8., 19.)], c),
        Icon::Pause => {
            p.rect_filled(Rect::from_min_max(map(r, 6., 5.), map(r, 10., 19.)), CornerRadius::same(1), c);
            p.rect_filled(Rect::from_min_max(map(r, 14., 5.), map(r, 18., 19.)), CornerRadius::same(1), c);
        }
        Icon::Stop => {
            p.rect_filled(Rect::from_min_max(map(r, 6., 6.), map(r, 18., 18.)), CornerRadius::same(2), c);
        }
        Icon::ToStart => {
            p.rect_filled(Rect::from_min_max(map(r, 6., 6.), map(r, 8., 18.)), CornerRadius::ZERO, c);
            fill(p, r, &[(9.5, 12.), (18., 6.), (18., 18.)], c);
        }
        Icon::Record => {
            p.circle_filled(r.center(), r.width() * 0.22, RED);
        }
        Icon::SplitH | Icon::SplitV => {
            closed(p, r, &[(3., 4.), (21., 4.), (21., 20.), (3., 20.)], s);
            if icon == Icon::SplitH {
                line(p, r, &[(12., 4.), (12., 20.)], s);
            } else {
                line(p, r, &[(3., 12.), (21., 12.)], s);
            }
        }
        Icon::Close => {
            line(p, r, &[(6., 6.), (18., 18.)], s);
            line(p, r, &[(18., 6.), (6., 18.)], s);
        }
        Icon::Swap => {
            line(p, r, &[(4., 8.), (20., 8.)], s);
            line(p, r, &[(16., 4.), (20., 8.), (16., 12.)], s);
            line(p, r, &[(20., 16.), (4., 16.)], s);
            line(p, r, &[(8., 12.), (4., 16.), (8., 20.)], s);
        }
        Icon::Maximize => {
            line(p, r, &[(4., 9.), (4., 4.), (9., 4.)], s);
            line(p, r, &[(15., 4.), (20., 4.), (20., 9.)], s);
            line(p, r, &[(20., 15.), (20., 20.), (15., 20.)], s);
            line(p, r, &[(9., 20.), (4., 20.), (4., 15.)], s);
        }
        Icon::Wave => line(p, r, &[(2., 12.), (4., 12.), (6., 7.), (9., 17.), (12., 3.), (15., 19.), (18., 8.), (20., 12.), (22., 12.)], s),
        Icon::Tracks => {
            closed(p, r, &[(3., 4.), (13., 4.), (13., 8.), (3., 8.)], s);
            closed(p, r, &[(7., 10.), (21., 10.), (21., 14.), (7., 14.)], s);
            closed(p, r, &[(4., 16.), (16., 16.), (16., 20.), (4., 20.)], s);
        }
        Icon::Plus => {
            line(p, r, &[(12., 5.), (12., 19.)], s);
            line(p, r, &[(5., 12.), (19., 12.)], s);
        }
        Icon::Folder => closed(p, r, &[(2., 6.), (9., 6.), (11., 9.), (22., 9.), (22., 20.), (2., 20.)], s),
        Icon::Mixer => {
            for (x, y) in [(6., 14.), (12., 8.), (18., 16.)] {
                line(p, r, &[(x, 3.), (x, 21.)], s);
                fill(p, r, &[(x - 3., y - 1.5), (x + 3., y - 1.5), (x + 3., y + 1.5), (x - 3., y + 1.5)], c);
            }
        }
        Icon::Rack => {
            for y in [4., 10., 16.] {
                closed(p, r, &[(3., y), (21., y), (21., y + 4.), (3., y + 4.)], s);
                circle(p, r, 7., y + 2., 0.9, s);
                line(p, r, &[(12., y + 2.), (18., y + 2.)], s);
            }
        }
        Icon::Film => {
            closed(p, r, &[(3., 5.), (21., 5.), (21., 19.), (3., 19.)], s);
            fill(p, r, &[(10., 8.5), (16., 12.), (10., 15.5)], c);
        }
        Icon::Info => {
            circle(p, r, 12., 12., 9., s);
            line(p, r, &[(12., 11.), (12., 17.)], s);
            fill(p, r, &[(11., 7.), (13., 7.), (13., 9.), (11., 9.)], c);
        }
        Icon::Terminal => {
            closed(p, r, &[(2., 4.), (22., 4.), (22., 20.), (2., 20.)], s);
            line(p, r, &[(6., 9.), (10., 12.), (6., 15.)], s);
            line(p, r, &[(12., 16.), (17., 16.)], s);
        }
        Icon::Spectrum => {
            for (i, h) in [6., 12., 17., 9., 14., 5.].into_iter().enumerate() {
                let x = 4. + i as f32 * 3.2;
                line(p, r, &[(x, 21.), (x, 21. - h)], Stroke::new(2.2, c));
            }
        }
        Icon::Save => {
            closed(p, r, &[(4., 4.), (17., 4.), (20., 7.), (20., 20.), (4., 20.)], s);
            closed(p, r, &[(8., 4.), (8., 9.), (15., 9.), (15., 4.)], s);
            closed(p, r, &[(7., 20.), (7., 14.), (17., 14.), (17., 20.)], s);
        }
        Icon::Import | Icon::Export => {
            let up = matches!(icon, Icon::Export);
            line(p, r, &[(12., 3.), (12., 15.)], s);
            line(p, r, &[(7., if up { 8. } else { 10. }), (12., if up { 3. } else { 15. }), (17., if up { 8. } else { 10. })], s);
            line(p, r, &[(4., 15.), (4., 20.), (20., 20.), (20., 15.)], s);
        }
        Icon::Trash => {
            line(p, r, &[(4., 7.), (20., 7.)], s);
            line(p, r, &[(9., 7.), (9., 4.), (15., 4.), (15., 7.)], s);
            closed(p, r, &[(6., 7.), (7., 20.), (17., 20.), (18., 7.)], s);
            line(p, r, &[(10., 11.), (10., 17.)], s);
            line(p, r, &[(14., 11.), (14., 17.)], s);
        }
        Icon::Marker => {
            line(p, r, &[(6., 3.), (6., 21.)], s);
            closed(p, r, &[(6., 4.), (19., 4.), (15., 8.), (19., 12.), (6., 12.)], s);
        }
        Icon::Bolt => closed(p, r, &[(13., 2.), (5., 13.), (11., 13.), (10., 22.), (19., 10.), (13., 10.)], s),
        Icon::Puzzle => {
            closed(p, r, &[(4., 8.), (9., 8.), (9., 5.), (13., 5.), (13., 8.), (18., 8.), (18., 12.), (21., 12.), (21., 16.), (18., 16.), (18., 20.), (4., 20.)], s);
        }
        Icon::Logo => {
            let s2 = Stroke::new(1.8, c);
            closed(p, r, &[(12., 2.), (21., 7.), (21., 17.), (12., 22.), (3., 17.), (3., 7.)], s2);
            // Silueta felina del isotipo, en piezas convexas.
            fill(p, r, &[(7.5, 14.5), (10.2, 10.4), (12.4, 11.2), (10.1, 14.5)], c);
            fill(p, r, &[(10.2, 10.4), (14.3, 8.0), (16.0, 10.2), (13.8, 11.3), (12.4, 11.2)], c);
            fill(p, r, &[(12.4, 11.2), (13.8, 11.3), (15.4, 14.5), (13.1, 14.5)], c);
        }
    }
}

/// Botón de ícono 28×28 con fondo al pasar el mouse y estado activo (como el diseño HTML).
pub fn icon_button(ui: &mut Ui, icon: Icon, tooltip: &str, active: bool, color: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::click());
    let p = ui.painter();
    if active {
        p.rect_filled(rect, CornerRadius::same(4), with_a(color, 0.2));
        p.rect_stroke(rect, CornerRadius::same(4), Stroke::new(1.0, with_a(color, 0.45)), StrokeKind::Inside);
    } else if resp.hovered() {
        p.rect_filled(rect, CornerRadius::same(4), GRAPHITE700);
    }
    let c = if active || resp.hovered() { if active { color } else { CREAM } } else { color };
    paint_icon(p, rect.shrink(7.0), icon, c);
    resp.on_hover_text(tooltip)
}

/// Fila de menú con ícono a la izquierda (el hueco se reserva aunque no haya ícono, para alinear) y atajo a la derecha.
pub fn menu_item(ui: &mut Ui, icon: Option<Icon>, text: &str, shortcut: Option<&str>, enabled: bool, selected: bool) -> Response {
    let col = if enabled { CREAM } else { with_a(GRAY300, 0.5) };
    let g = ui.painter().layout_no_wrap(text.to_string(), FontId::proportional(12.0), col);
    let sc = shortcut.filter(|s| !s.is_empty()).map(|s| ui.painter().layout_no_wrap(s.to_string(), FontId::proportional(10.5), GRAY300));
    let need = 28.0 + g.size().x + sc.as_ref().map(|s| 28.0 + s.size().x).unwrap_or(0.0) + 8.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(need.max(ui.available_width()), 22.0), if enabled { Sense::click() } else { Sense::hover() });
    let p = ui.painter();
    if selected {
        p.rect_filled(rect, CornerRadius::same(4), with_a(ORANGE, 0.18));
    } else if resp.hovered() && enabled {
        p.rect_filled(rect, CornerRadius::same(4), GRAPHITE700);
    }
    if let Some(i) = icon {
        let ic = if !enabled { with_a(GRAY300, 0.4) } else if selected || resp.hovered() { ORANGE } else { GRAY300 };
        paint_icon(p, Rect::from_center_size(pos2(rect.min.x + 14.0, rect.center().y), vec2(14.0, 14.0)), i, ic);
    }
    p.galley(pos2(rect.min.x + 28.0, rect.center().y - g.size().y / 2.0), g, col);
    if let Some(s) = sc {
        p.galley(pos2(rect.max.x - 8.0 - s.size().x, rect.center().y - s.size().y / 2.0), s, GRAY300);
    }
    resp
}

/// Botón pequeño de ícono para cabeceras de área (20×20).
pub fn mini_icon_button(ui: &mut Ui, icon: Icon, tooltip: &str, active: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::click());
    let p = ui.painter();
    if active {
        p.rect_filled(rect, CornerRadius::same(3), orange_a(0.25));
    } else if resp.hovered() {
        p.rect_filled(rect, CornerRadius::same(3), GRAPHITE700);
    }
    let c = if active { ORANGE } else if resp.hovered() { CREAM } else { GRAY300 };
    paint_icon(p, rect.shrink(4.0), icon, c);
    resp.on_hover_text(tooltip)
}

/// Niveles de la regla de decibelios (dBFS) de la sala de edición.
pub const DB_LEVELS: [f32; 6] = [0.0, -3.0, -6.0, -12.0, -18.0, -24.0];

/// Líneas de nivel en dBFS de un canal: simétricas respecto al centro, con la amplitud lineal
/// real (la onda se dibuja con `amp` píxeles para 0 dBFS). `cy` es la línea cero.
pub fn db_lines(p: &Painter, lane: Rect, cy: f32, amp: f32) {
    let mut last = f32::MAX;
    for db in DB_LEVELS {
        let off = 10f32.powf(db / 20.0) * amp;
        if (last - off).abs() < 12.0 {
            continue;
        }
        last = off;
        let (a, w) = if db == 0.0 { (0.20, 1.0) } else if db == -6.0 { (0.10, 1.0) } else { (0.06, 1.0) };
        for y in [cy - off, cy + off] {
            if y > lane.min.y && y < lane.max.y {
                p.line_segment([pos2(lane.min.x, y), pos2(lane.max.x, y)], Stroke::new(w, orange_a(a)));
            }
        }
    }
}

/// Rótulos de la regla de dB, pegados al borde izquierdo del canal.
pub fn db_labels(p: &Painter, lane: Rect, cy: f32, amp: f32) {
    let mut last = f32::MAX;
    for db in DB_LEVELS {
        let off = 10f32.powf(db / 20.0) * amp;
        if (last - off).abs() < 12.0 {
            continue;
        }
        last = off;
        let txt = if db == 0.0 { "0 dB".to_string() } else { format!("{}", db as i32) };
        for y in [cy - off, cy + off] {
            if y > lane.min.y + 6.0 && y < lane.max.y - 6.0 {
                let g = p.layout_no_wrap(txt.clone(), FontId::proportional(9.0), GRAY300);
                let r = Rect::from_min_size(pos2(lane.min.x + 2.0, y - g.size().y / 2.0), g.size()).expand2(vec2(3.0, 0.0));
                p.rect_filled(r, CornerRadius::same(2), with_a(GRAPHITE900, 0.8));
                p.galley(r.min + vec2(3.0, 0.0), g, GRAY300);
            }
        }
    }
}

/// Color del degradado de vúmetro (verde → bronce → naranja) en la fracción `t`.
pub fn meter_color(t: f32) -> Color32 {
    let lerp = |a: Color32, b: Color32, k: f32| Color32::from_rgb(
        (a.r() as f32 + (b.r() as f32 - a.r() as f32) * k) as u8,
        (a.g() as f32 + (b.g() as f32 - a.g() as f32) * k) as u8,
        (a.b() as f32 + (b.b() as f32 - a.b() as f32) * k) as u8,
    );
    if t < 0.75 {
        lerp(EMERALD, BRONZE, t / 0.75)
    } else {
        lerp(BRONZE, ORANGE, ((t - 0.75) / 0.2).min(1.0))
    }
}

/// Barra de vúmetro con degradado; `vertical` crece hacia arriba.
pub fn meter(p: &Painter, r: Rect, frac: f32, vertical: bool, muted: bool) {
    p.rect_filled(r, CornerRadius::same(2), DEEP);
    let frac = frac.clamp(0.0, 1.0);
    if frac <= 0.0 {
        return;
    }
    let steps = 24;
    for i in 0..steps {
        let t0 = i as f32 / steps as f32;
        let t1 = (i + 1) as f32 / steps as f32;
        if t0 >= frac {
            break;
        }
        let t1c = t1.min(frac);
        let c = if muted { GRAY500 } else { meter_color(t0) };
        let seg = if vertical {
            Rect::from_min_max(pos2(r.min.x + 1.0, r.max.y - r.height() * t1c), pos2(r.max.x - 1.0, r.max.y - r.height() * t0))
        } else {
            Rect::from_min_max(pos2(r.min.x + r.width() * t0, r.min.y + 1.0), pos2(r.min.x + r.width() * t1c, r.max.y - 1.0))
        };
        p.rect_filled(seg, CornerRadius::ZERO, c);
    }
}

/// Título de sección en mayúsculas pequeñas.
pub fn section(ui: &mut Ui, text: &str) {
    ui.label(egui::RichText::new(text.to_uppercase()).size(10.5).color(GRAY300).strong());
}

/// Etiqueta tipo "píldora" con fondo translúcido.
pub fn pill(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), FontId::proportional(10.0), color);
    let size = galley.size() + vec2(14.0, 6.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(255), with_a(color, 0.18));
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
    resp
}

/// Botón con estilo del diseño (fondo superficie, borde fino).
pub fn button(ui: &mut Ui, text: &str, primary: bool) -> Response {
    let (fg, bg) = if primary { (CARBON, ORANGE) } else { (BRONZE, SURFACE) };
    ui.add(egui::Button::new(egui::RichText::new(text).color(fg).size(11.5)).fill(bg).stroke(Stroke::new(1.0, if primary { ORANGE } else { bronze_a(0.3) })).corner_radius(CornerRadius::same(4)))
}
