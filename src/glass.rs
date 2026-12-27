//! The look: true black, thin glass panes with blood red edges, and nothing that moves on its own.
use eframe::egui::{Color32, CornerRadius, Frame, Margin, Mesh, Painter, Rect, Shadow, Stroke, pos2, vec2};

pub const BLACK: Color32 = Color32::BLACK;
pub const SURFACE: Color32 = Color32::from_rgb(0x07, 0x08, 0x0C);
pub const RAISED: Color32 = Color32::from_rgb(0x10, 0x11, 0x16);
pub const BLOOD: Color32 = Color32::from_rgb(0x22, 0x07, 0x07);
/// Blood red bright enough to read on black. Only for what is selected, failed or risky.
pub const EMBER: Color32 = Color32::from_rgb(0xE5, 0x52, 0x50);
pub const TEXT: Color32 = Color32::from_rgb(0xF2, 0xEE, 0xE8);
pub const MUTED: Color32 = Color32::from_rgb(0xA6, 0xA2, 0x9E);

const RADIUS: u8 = 18;

/// A pane that floats on its own red shadow.
pub fn pane() -> Frame {
    card()
        .corner_radius(CornerRadius::same(RADIUS))
        .shadow(Shadow { offset: [0, 4], blur: 18, spread: 1, color: BLOOD })
}

/// A flat pane, for things inside other panes.
pub fn card() -> Frame {
    Frame::new()
        .fill(SURFACE)
        .stroke(Stroke::new(1.0, BLOOD))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(12))
}

pub fn pill() -> Frame {
    card().fill(BLACK).corner_radius(CornerRadius::same(255)).inner_margin(Margin::same(3))
}

/// The glass edge: a little light on top, blood red gathering at the bottom.
pub fn edges(painter: &Painter, pane: Rect) {
    let light = TEXT.gamma_multiply(0.22);
    fade(painter, Rect::from_min_size(pane.min, vec2(pane.width(), 1.0)), light, light);
    let pool = Rect::from_min_max(pos2(pane.left(), pane.bottom() - 8.0), pane.max);
    fade(painter, pool, Color32::TRANSPARENT, BLOOD);
}

/// A strip that fades out before the rounded corners.
fn fade(painter: &Painter, strip: Rect, top: Color32, bottom: Color32) {
    let strip = strip.shrink2(vec2(f32::from(RADIUS), 0.0));
    let mut mesh = Mesh::default();
    for (along, strength) in [(0.0, 0.0), (0.2, 1.0), (0.8, 1.0), (1.0, 0.0)] {
        let x = strip.left() + strip.width() * along;
        mesh.colored_vertex(pos2(x, strip.top()), top.gamma_multiply(strength));
        mesh.colored_vertex(pos2(x, strip.bottom()), bottom.gamma_multiply(strength));
    }
    for i in [0, 2, 4] {
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i + 1, i + 2, i + 3);
    }
    painter.add(mesh);
}
