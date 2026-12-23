use eframe::egui::{
    self, Color32, CornerRadius, Frame, Margin, Painter, Rect, Shadow, Stroke, StrokeKind, Vec2,
};

use crate::theme::Palette;

#[derive(Clone, Copy)]
pub enum GlassKind {
    Shell,
    Card,
    Control,
}

pub fn glass_frame(palette: Palette, radius: u8, margin: Margin, kind: GlassKind) -> Frame {
    let fill = match kind {
        GlassKind::Shell => palette.shell_glass,
        GlassKind::Card | GlassKind::Control => palette.panel,
    };
    let shadow = match kind {
        GlassKind::Shell => Shadow {
            offset: [0, 8],
            blur: 24,
            spread: 0,
            color: palette.shadow,
        },
        GlassKind::Card | GlassKind::Control => Shadow::NONE,
    };
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, palette.glass_border))
        .corner_radius(radius)
        .inner_margin(margin)
        .shadow(shadow)
}

/// Paints the translucent card material shared by every asset card.
pub fn paint_glass_card(
    painter: &Painter,
    rect: Rect,
    radius: f32,
    palette: Palette,
    hovered: bool,
    focused: bool,
) {
    let mut shadow = egui::epaint::RectShape::filled(
        rect.translate(Vec2::new(0.0, if hovered { 6.0 } else { 4.0 })),
        radius,
        palette.shadow,
    );
    shadow.blur_width = if hovered { 18.0 } else { 13.0 };
    painter.add(shadow);

    painter.rect_filled(
        rect,
        radius,
        if hovered {
            palette.hover
        } else {
            palette.panel
        },
    );
    paint_glass_glint(painter, rect, radius, palette, hovered);
    painter.rect_stroke(
        rect.shrink(0.5),
        (radius - 0.5).max(0.0),
        Stroke::new(1.0_f32, palette.glass_border),
        StrokeKind::Inside,
    );
    if focused {
        painter.rect_stroke(
            rect.shrink(1.5),
            (radius - 1.5).max(0.0),
            Stroke::new(2.0_f32, palette.accent),
            StrokeKind::Inside,
        );
    }
}

pub fn paint_glass_panel(
    painter: &Painter,
    rect: Rect,
    radius: f32,
    palette: Palette,
    fill: Color32,
    shadow_blur: f32,
) {
    let mut shadow = egui::epaint::RectShape::filled(
        rect.translate(Vec2::new(0.0, 8.0)),
        radius,
        palette.shadow,
    );
    shadow.blur_width = shadow_blur;
    painter.add(shadow);
    painter.rect_filled(rect, radius, fill);
    paint_glass_glint(painter, rect, radius, palette, true);
    painter.rect_stroke(
        rect.shrink(0.5),
        (radius - 0.5).max(0.0),
        Stroke::new(1.0_f32, palette.glass_border),
        StrokeKind::Inside,
    );
}

pub fn paint_glass_glint(
    painter: &Painter,
    rect: Rect,
    radius: f32,
    palette: Palette,
    strong: bool,
) {
    let inset = radius.clamp(4.0, rect.width().min(rect.height()) * 0.5);
    let left = rect.left() + inset;
    let right = rect.right() - inset;
    if right > left {
        painter.line_segment(
            [
                egui::pos2(left, rect.top() + 1.2),
                egui::pos2(right, rect.top() + 1.2),
            ],
            Stroke::new(
                1.0_f32,
                palette
                    .glass_highlight
                    .gamma_multiply(if strong { 0.9 } else { 0.62 }),
            ),
        );
        painter.line_segment(
            [
                egui::pos2(left, rect.bottom() - 1.2),
                egui::pos2(right, rect.bottom() - 1.2),
            ],
            Stroke::new(1.0_f32, palette.glass_reflection),
        );
    }
}

/// A softly recessed stage used inside asset cards for transparent previews.
pub fn paint_preview_well(painter: &Painter, rect: Rect, radius: f32, palette: Palette) {
    painter.rect_filled(rect, radius, palette.canvas_glass.gamma_multiply(0.72));
    painter.rect_stroke(
        rect.shrink(0.5),
        (radius - 0.5).max(0.0),
        Stroke::new(1.0_f32, palette.glass_reflection),
        StrokeKind::Inside,
    );
    let mut shade = egui::epaint::RectShape::filled(
        rect.shrink(1.0),
        CornerRadius::same((radius - 1.0).max(0.0) as u8),
        palette.shadow.gamma_multiply(0.18),
    );
    shade.blur_width = 8.0;
    painter.add(shade);
}
