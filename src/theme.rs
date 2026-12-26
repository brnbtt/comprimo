//! Visual language: near-black layered surfaces, hairline borders, white as the only accent,
//! Segoe UI in three weights.

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Margin, RichText, Sense, Stroke, Ui, Vec2};

pub const BG: Color32 = Color32::from_gray(12);
pub const SURFACE: Color32 = Color32::from_gray(19);
pub const SURFACE_2: Color32 = Color32::from_gray(28);
pub const BORDER: Color32 = Color32::from_gray(35);
pub const BORDER_STRONG: Color32 = Color32::from_gray(58);
pub const TEXT: Color32 = Color32::from_gray(238);
pub const TEXT_2: Color32 = Color32::from_gray(156);
pub const TEXT_3: Color32 = Color32::from_gray(102);
pub const ACCENT: Color32 = Color32::from_gray(246);
pub const ON_ACCENT: Color32 = Color32::from_gray(14);

pub fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

pub fn light() -> FontFamily {
    FontFamily::Name("light".into())
}

pub fn install(ctx: &egui::Context) {
    install_fonts(ctx);

    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = SURFACE;
    v.faint_bg_color = SURFACE;
    v.extreme_bg_color = Color32::from_gray(9);
    v.hyperlink_color = TEXT;
    v.selection.bg_fill = Color32::from_gray(72);
    v.selection.stroke = Stroke::new(1.0, TEXT);
    v.text_cursor.stroke = Stroke::new(1.5, TEXT);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    for (w, bg, stroke) in [
        (&mut v.widgets.inactive, SURFACE_2, BORDER),
        (&mut v.widgets.hovered, Color32::from_gray(36), BORDER_STRONG),
        (&mut v.widgets.active, Color32::from_gray(44), Color32::from_gray(90)),
        (&mut v.widgets.open, Color32::from_gray(36), BORDER_STRONG),
    ] {
        w.bg_fill = bg;
        w.weak_bg_fill = bg;
        w.bg_stroke = Stroke::new(1.0, stroke);
        w.fg_stroke = Stroke::new(1.0, TEXT);
        w.corner_radius = CornerRadius::same(8);
        w.expansion = 0.0;
    }
    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, v);
    ctx.global_style_mut(|s| {
        use egui::TextStyle::*;
        s.text_styles = [
            (Small, FontId::new(12.0, FontFamily::Proportional)),
            (Body, FontId::new(14.0, FontFamily::Proportional)),
            (Button, FontId::new(14.0, FontFamily::Proportional)),
            (Heading, FontId::new(22.0, semibold())),
            (Monospace, FontId::new(13.0, FontFamily::Monospace)),
        ]
        .into();
        s.spacing.item_spacing = egui::vec2(8.0, 8.0);
        s.spacing.button_padding = egui::vec2(14.0, 6.0);
        s.spacing.interact_size.y = 30.0;
    });
}

/// Windows' own Segoe UI in regular, semibold and semilight, with Segoe UI Symbol for glyphs.
fn install_fonts(ctx: &egui::Context) {
    let dir =
        std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("Fonts");
    let mut defs = egui::FontDefinitions::default();
    let mut load = |name: &str, file: &str| -> Option<String> {
        let bytes = std::fs::read(dir.join(file)).ok()?;
        defs.font_data.insert(name.into(), Arc::new(egui::FontData::from_owned(bytes)));
        Some(name.to_string())
    };
    let regular = load("segoe", "segoeui.ttf");
    let bold = load("segoe-semibold", "seguisb.ttf");
    let thin = load("segoe-semilight", "segoeuisl.ttf");
    let symbol = load("segoe-symbol", "seguisym.ttf");

    let fallback = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let family = |first: &Option<String>| -> Vec<String> {
        [first, &regular, &symbol].into_iter().flatten().cloned().chain(fallback.iter().cloned()).collect()
    };
    defs.families.insert(FontFamily::Proportional, family(&None));
    defs.families.insert(semibold(), family(&bold));
    defs.families.insert(light(), family(&thin));
    ctx.set_fonts(defs);
}

// ---------------------------------------------------------------------------------------------
// Building blocks
// ---------------------------------------------------------------------------------------------

pub fn primary(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text).color(ON_ACCENT).family(semibold()))
        .fill(ACCENT)
        .stroke(Stroke::NONE)
        .corner_radius(8)
        .min_size(Vec2::new(84.0, 32.0))
}

pub fn secondary(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text).color(TEXT))
        .fill(SURFACE_2)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(8)
        .min_size(Vec2::new(0.0, 32.0))
}

/// Rounded label like "→ 20 MB".
pub fn pill(ui: &mut Ui, text: &str) {
    egui::Frame::new()
        .fill(SURFACE_2)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(255)
        .inner_margin(Margin::symmetric(10, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(12.0).family(semibold()).color(TEXT_2));
        });
}

pub fn logo(ui: &mut Ui, tex: &egui::TextureHandle, size: f32) {
    ui.add(egui::Image::new(egui::load::SizedTexture::new(tex.id(), Vec2::splat(size))));
}

pub fn load_logo(ctx: &egui::Context) -> egui::TextureHandle {
    let px = 128;
    let image = egui::ColorImage::from_rgba_unmultiplied([px, px], &crate::icon::rgba(px as u32));
    ctx.load_texture("logo", image, egui::TextureOptions::LINEAR)
}

/// The color `t` of the way from `a` to `b`.
pub fn blend(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

/// White disc with a check mark that draws itself in as `t` goes 0 → 1.
pub fn check_badge(ui: &mut Ui, size: f32, t: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let painter = ui.painter();
    let c = rect.center();
    let ease = 1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3);
    painter.circle_filled(c, size / 2.0 * (0.85 + 0.15 * ease), ACCENT);
    let s = size / 2.0;
    let pts =
        [c + Vec2::new(-0.42 * s, 0.02 * s), c + Vec2::new(-0.12 * s, 0.32 * s), c + Vec2::new(0.44 * s, -0.30 * s)];
    let seg1 = (pts[1] - pts[0]).length();
    let seg2 = (pts[2] - pts[1]).length();
    let drawn = ease * (seg1 + seg2);
    let stroke = Stroke::new(size * 0.09, ON_ACCENT);
    if drawn <= seg1 {
        painter.line_segment([pts[0], pts[0] + (pts[1] - pts[0]) * (drawn / seg1)], stroke);
    } else {
        painter.line_segment([pts[0], pts[1]], stroke);
        painter.line_segment([pts[1], pts[1] + (pts[2] - pts[1]) * ((drawn - seg1) / seg2)], stroke);
    }
}

/// Outlined disc with a cross.
pub fn cross_badge(ui: &mut Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let painter = ui.painter();
    let c = rect.center();
    painter.circle_stroke(c, size / 2.0 - 1.0, Stroke::new(1.5, TEXT_2));
    let d = size * 0.17;
    let stroke = Stroke::new(1.8, TEXT);
    painter.line_segment([c + Vec2::new(-d, -d), c + Vec2::new(d, d)], stroke);
    painter.line_segment([c + Vec2::new(-d, d), c + Vec2::new(d, -d)], stroke);
}
