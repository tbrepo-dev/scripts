//! TRON-style look: near-black glass panels, cyan light lines, orange accents.

use eframe::egui::{self, Color32, FontFamily, FontId, Stroke, TextStyle};

pub const BG: Color32 = Color32::from_rgb(3, 6, 10);
pub const PANEL: Color32 = Color32::from_rgb(6, 12, 18);
pub const PANEL_HI: Color32 = Color32::from_rgb(10, 22, 31);
pub const CYAN: Color32 = Color32::from_rgb(25, 230, 255);
pub const CYAN_DIM: Color32 = Color32::from_rgb(10, 88, 104);
pub const CYAN_FAINT: Color32 = Color32::from_rgb(8, 36, 46);
pub const ORANGE: Color32 = Color32::from_rgb(255, 122, 26);
pub const TEXT: Color32 = Color32::from_rgb(190, 238, 248);
pub const TEXT_DIM: Color32 = Color32::from_rgb(98, 140, 154);

pub fn apply(ctx: &egui::Context) {
    let mut style = (*ctx.global_style()).clone();
    let mut v = egui::Visuals::dark();
    v.override_text_color = Some(TEXT);
    v.panel_fill = PANEL;
    v.window_fill = PANEL;
    v.extreme_bg_color = BG;
    v.faint_bg_color = PANEL_HI;
    v.window_stroke = Stroke::new(1.0, CYAN_DIM);
    v.selection.bg_fill = Color32::from_rgba_unmultiplied(25, 230, 255, 70);
    v.selection.stroke = Stroke::new(1.0, CYAN);
    v.hyperlink_color = CYAN;
    v.slider_trailing_fill = true;
    let r = egui::CornerRadius::same(1);
    v.window_corner_radius = r;
    v.menu_corner_radius = r;

    v.widgets.noninteractive.bg_fill = PANEL;
    v.widgets.noninteractive.weak_bg_fill = PANEL;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, CYAN_FAINT);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.noninteractive.corner_radius = r;

    v.widgets.inactive.bg_fill = PANEL_HI;
    v.widgets.inactive.weak_bg_fill = PANEL_HI;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, CYAN_DIM);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.inactive.corner_radius = r;

    v.widgets.hovered.bg_fill = Color32::from_rgb(8, 52, 64);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(8, 52, 64);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, CYAN);
    v.widgets.hovered.fg_stroke = Stroke::new(1.5, Color32::WHITE);
    v.widgets.hovered.corner_radius = r;

    v.widgets.active.bg_fill = Color32::from_rgb(12, 80, 98);
    v.widgets.active.weak_bg_fill = Color32::from_rgb(12, 80, 98);
    v.widgets.active.bg_stroke = Stroke::new(1.5, ORANGE);
    v.widgets.active.fg_stroke = Stroke::new(1.5, Color32::WHITE);
    v.widgets.active.corner_radius = r;

    v.widgets.open.bg_fill = Color32::from_rgb(8, 52, 64);
    v.widgets.open.weak_bg_fill = Color32::from_rgb(8, 52, 64);
    v.widgets.open.bg_stroke = Stroke::new(1.0, CYAN);
    v.widgets.open.corner_radius = r;

    style.visuals = v;
    style.spacing.item_spacing = egui::vec2(6.0, 4.0);
    style.spacing.slider_width = 120.0;
    style.spacing.button_padding = egui::vec2(8.0, 3.0);
    style.spacing.interact_size.y = 20.0;
    style.text_styles = [
        (TextStyle::Heading, FontId::new(16.0, FontFamily::Monospace)),
        (TextStyle::Body, FontId::new(12.5, FontFamily::Monospace)),
        (TextStyle::Button, FontId::new(12.5, FontFamily::Monospace)),
        (TextStyle::Small, FontId::new(10.5, FontFamily::Monospace)),
        (TextStyle::Monospace, FontId::new(12.0, FontFamily::Monospace)),
    ]
    .into();
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_style_of(egui::Theme::Dark, style.clone());
    ctx.set_style_of(egui::Theme::Light, style);
}

/// A light-line: bright core with soft glow layers.
pub fn glow_line(painter: &egui::Painter, a: egui::Pos2, b: egui::Pos2, color: Color32) {
    for (w, alpha) in [(7.0, 14u8), (4.0, 34), (2.0, 90)] {
        painter.line_segment([a, b], Stroke::new(w, Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), alpha)));
    }
    painter.line_segment([a, b], Stroke::new(1.0, color));
}

/// L-shaped corner brackets around a rect (the classic HUD frame)
pub fn brackets(painter: &egui::Painter, r: egui::Rect, len: f32, color: Color32) {
    let s = Stroke::new(1.5, color);
    let (l, t, rr, b) = (r.left(), r.top(), r.right(), r.bottom());
    for (cx, cy, dx, dy) in [(l, t, 1.0, 1.0), (rr, t, -1.0, 1.0), (l, b, 1.0, -1.0), (rr, b, -1.0, -1.0)] {
        painter.line_segment([egui::pos2(cx, cy), egui::pos2(cx + dx * len, cy)], s);
        painter.line_segment([egui::pos2(cx, cy), egui::pos2(cx, cy + dy * len)], s);
    }
}

pub fn section<R>(ui: &mut egui::Ui, title: &str, default_open: bool, add: impl FnOnce(&mut egui::Ui) -> R) {
    let text = egui::RichText::new(format!("// {}", title.to_uppercase())).color(CYAN).strong();
    egui::CollapsingHeader::new(text).default_open(default_open).show(ui, |ui| {
        add(ui);
    });
    let r = ui.available_rect_before_wrap();
    let y = ui.cursor().top();
    ui.painter().line_segment([egui::pos2(r.left(), y), egui::pos2(r.right(), y)], Stroke::new(1.0, CYAN_FAINT));
    ui.add_space(2.0);
}
