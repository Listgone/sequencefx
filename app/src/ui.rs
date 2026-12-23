use eframe::egui::{
    self, Color32, CornerRadius, Frame, Margin, Painter, Pos2, Rect, Shadow, Stroke, StrokeKind,
    TextureHandle, Vec2,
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

#[derive(Clone, Copy)]
pub struct CharacterTone {
    pub base: Color32,
    pub glow: Color32,
    pub surface: Color32,
    pub surface_hover: Color32,
    pub preview: Color32,
}

pub fn character_tone(name: &str, palette: Palette) -> CharacterTone {
    const DARK: [(u8, u8, u8); 6] = [
        (137, 171, 244),
        (176, 157, 235),
        (232, 164, 186),
        (131, 205, 187),
        (226, 192, 139),
        (137, 197, 219),
    ];
    const LIGHT: [(u8, u8, u8); 6] = [
        (76, 119, 211),
        (121, 98, 188),
        (188, 91, 127),
        (66, 148, 129),
        (166, 116, 55),
        (62, 133, 164),
    ];
    let hash = name.chars().fold(2_166_136_261_u32, |hash, ch| {
        (hash ^ ch as u32).wrapping_mul(16_777_619)
    });
    let (r, g, b) = if palette.dark {
        DARK[hash as usize % DARK.len()]
    } else {
        LIGHT[hash as usize % LIGHT.len()]
    };
    let base = Color32::from_rgb(r, g, b);
    let ground = if palette.dark {
        Color32::from_rgb(24, 30, 44)
    } else {
        Color32::from_rgb(247, 249, 253)
    };
    let surface_rgb = mix_rgb(ground, base, if palette.dark { 0.18 } else { 0.10 });
    let surface_alpha = if palette.dark { 242 } else { 246 };
    let surface = Color32::from_rgba_unmultiplied(
        surface_rgb.r(),
        surface_rgb.g(),
        surface_rgb.b(),
        surface_alpha,
    );
    let hover_rgb = mix_rgb(
        surface_rgb,
        Color32::from_rgb(255, 255, 255),
        if palette.dark { 0.08 } else { 0.42 },
    );
    let surface_hover =
        Color32::from_rgba_unmultiplied(hover_rgb.r(), hover_rgb.g(), hover_rgb.b(), surface_alpha);
    let preview_rgb = mix_rgb(surface_rgb, base, if palette.dark { 0.08 } else { 0.03 });
    CharacterTone {
        base,
        glow: Color32::from_rgba_unmultiplied(r, g, b, if palette.dark { 72 } else { 36 }),
        surface,
        surface_hover,
        preview: Color32::from_rgba_unmultiplied(
            preview_rgb.r(),
            preview_rgb.g(),
            preview_rgb.b(),
            255,
        ),
    }
}

pub fn paint_character_surface(
    painter: &Painter,
    rect: Rect,
    radius: f32,
    palette: Palette,
    tone: CharacterTone,
    hovered: bool,
    focused: bool,
) {
    let mut shadow = egui::epaint::RectShape::filled(
        rect.translate(Vec2::new(0.0, if hovered { 9.0 } else { 6.0 })),
        radius,
        palette.shadow,
    );
    shadow.blur_width = if hovered { 28.0 } else { 22.0 };
    painter.add(shadow);
    painter.rect_filled(
        rect,
        radius,
        if hovered {
            tone.surface_hover
        } else {
            tone.surface
        },
    );
    paint_glass_glint(painter, rect, radius, palette, hovered);
    let edge_alpha = if hovered { 168 } else { 112 };
    painter.rect_stroke(
        rect.shrink(0.5),
        (radius - 0.5).max(0.0),
        Stroke::new(
            1.0_f32,
            Color32::from_rgba_unmultiplied(
                tone.base.r(),
                tone.base.g(),
                tone.base.b(),
                edge_alpha,
            ),
        ),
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

pub fn paint_soft_glow(painter: &Painter, center: Pos2, radius: f32, color: Color32) {
    const SEGMENTS: usize = 40;
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(center, color);
    let edge = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 0);
    for index in 0..=SEGMENTS {
        let angle = std::f32::consts::TAU * index as f32 / SEGMENTS as f32;
        mesh.colored_vertex(
            Pos2::new(
                center.x + radius * angle.cos(),
                center.y + radius * angle.sin(),
            ),
            edge,
        );
    }
    for index in 0..SEGMENTS {
        mesh.add_triangle(0, index as u32 + 1, index as u32 + 2);
    }
    painter.add(egui::Shape::mesh(mesh));
}

pub fn paint_quad_fill(painter: &Painter, points: [Pos2; 4], color: Color32) {
    let mut mesh = egui::Mesh::default();
    for point in points {
        mesh.colored_vertex(point, color);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

pub fn paint_quad_texture(
    painter: &Painter,
    points: [Pos2; 4],
    texture: &TextureHandle,
    opacity: f32,
) {
    let mut mesh = egui::Mesh::with_texture(texture.id());
    let color = Color32::from_white_alpha((255.0 * opacity.clamp(0.0, 1.0)) as u8);
    let uvs = [
        Pos2::new(0.0, 0.0),
        Pos2::new(1.0, 0.0),
        Pos2::new(1.0, 1.0),
        Pos2::new(0.0, 1.0),
    ];
    for (point, uv) in points.into_iter().zip(uvs) {
        mesh.vertices.push(egui::epaint::Vertex {
            pos: point,
            uv,
            color,
        });
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

pub fn paint_quad_outline(painter: &Painter, points: [Pos2; 4], stroke: Stroke) {
    painter.add(egui::Shape::closed_line(points.to_vec(), stroke));
}

fn mix_rgb(a: Color32, b: Color32, amount: f32) -> Color32 {
    let amount = amount.clamp(0.0, 1.0);
    let mix = |left: u8, right: u8| {
        (left as f32 + (right as f32 - left as f32) * amount)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}
