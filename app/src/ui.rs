use eframe::egui::{
    self, Color32, Frame, Margin, Painter, Pos2, Rect, Shadow, Stroke, StrokeKind, TextureHandle,
    Vec2,
};

use crate::theme::{Palette, ThemeKind};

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
        GlassKind::Card => Shadow {
            offset: [0, 3],
            blur: 12,
            spread: 0,
            color: palette.shadow.gamma_multiply(0.42),
        },
        GlassKind::Control => Shadow::NONE,
    };
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, palette.glass_border))
        .corner_radius(radius)
        .inner_margin(margin)
        .shadow(shadow)
}

/// Paints the opaque card surface shared by every asset card.
///
/// `hovered` is an animated 0..=1 value so the lift and highlight ease in and out.
pub fn paint_glass_card(
    painter: &Painter,
    rect: Rect,
    radius: f32,
    palette: Palette,
    hovered: f32,
    focused: bool,
) {
    let hovered = hovered.clamp(0.0, 1.0);
    let mut shadow = egui::epaint::RectShape::filled(
        rect.translate(Vec2::new(0.0, 3.0 + 2.0 * hovered)),
        radius,
        palette.shadow.gamma_multiply(0.72),
    );
    shadow.blur_width = 10.0 + 4.0 * hovered;
    painter.add(shadow);

    painter.rect_filled(
        rect,
        radius,
        palette.panel.lerp_to_gamma(palette.hover, hovered),
    );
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
        rect.translate(Vec2::new(0.0, 6.0)),
        radius,
        palette.shadow.gamma_multiply(0.72),
    );
    shadow.blur_width = shadow_blur;
    painter.add(shadow);
    painter.rect_filled(rect, radius, fill);
    painter.rect_stroke(
        rect.shrink(0.5),
        (radius - 0.5).max(0.0),
        Stroke::new(1.0_f32, palette.glass_border),
        StrokeKind::Inside,
    );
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
    let ground = match palette.theme {
        ThemeKind::CoolSilver => Color32::from_rgb(24, 30, 44),
        ThemeKind::PearlLight => Color32::from_rgb(247, 249, 253),
    };
    let surface_rgb = mix_rgb(ground, base, if palette.dark { 0.18 } else { 0.10 });
    let surface = surface_rgb;
    let hover_rgb = mix_rgb(
        surface_rgb,
        Color32::from_rgb(255, 255, 255),
        if palette.dark { 0.08 } else { 0.42 },
    );
    let surface_hover = hover_rgb;
    let preview_rgb = mix_rgb(surface_rgb, base, if palette.dark { 0.08 } else { 0.03 });
    CharacterTone {
        base,
        glow: Color32::from_rgba_unmultiplied(r, g, b, if palette.dark { 48 } else { 26 }),
        surface,
        surface_hover,
        preview: preview_rgb,
    }
}

pub fn paint_character_surface(
    painter: &Painter,
    rect: Rect,
    radius: f32,
    palette: Palette,
    tone: CharacterTone,
    hovered: f32,
    focused: bool,
) {
    let hovered = hovered.clamp(0.0, 1.0);
    let mut shadow = egui::epaint::RectShape::filled(
        rect.translate(Vec2::new(0.0, 5.0 + 3.0 * hovered)),
        radius,
        palette.shadow.gamma_multiply(0.78),
    );
    shadow.blur_width = 18.0 + 5.0 * hovered;
    painter.add(shadow);
    painter.rect_filled(
        rect,
        radius,
        tone.surface.lerp_to_gamma(tone.surface_hover, hovered),
    );
    let edge_alpha = 112.0 + 56.0 * hovered;
    painter.rect_stroke(
        rect.shrink(0.5),
        (radius - 0.5).max(0.0),
        Stroke::new(
            1.0_f32,
            Color32::from_rgba_unmultiplied(
                tone.base.r(),
                tone.base.g(),
                tone.base.b(),
                edge_alpha.round() as u8,
            ),
        ),
        StrokeKind::Inside,
    );
    if focused {
        painter.rect_stroke(
            rect.shrink(1.5),
            (radius - 1.5).max(0.0),
            Stroke::new(1.25_f32, palette.accent.gamma_multiply(0.76)),
            StrokeKind::Inside,
        );
    }
}

pub fn paint_soft_glow(painter: &Painter, center: Pos2, radius: f32, color: Color32) {
    const SEGMENTS: usize = 48;
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(center, color);
    let mid = Color32::from_rgba_unmultiplied(
        color.r(),
        color.g(),
        color.b(),
        (color.a() as f32 * 0.34).round() as u8,
    );
    let edge = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 0);
    for (ring_radius, ring_color) in [(radius * 0.48, mid), (radius, edge)] {
        for index in 0..=SEGMENTS {
            let angle = std::f32::consts::TAU * index as f32 / SEGMENTS as f32;
            mesh.colored_vertex(
                Pos2::new(
                    center.x + ring_radius * angle.cos(),
                    center.y + ring_radius * angle.sin(),
                ),
                ring_color,
            );
        }
    }
    let inner_ring = 1u32;
    let outer_ring = 1 + SEGMENTS as u32 + 1;
    for index in 0..SEGMENTS as u32 {
        mesh.add_triangle(0, inner_ring + index, inner_ring + index + 1);
        let a = inner_ring + index;
        let b = a + 1;
        let c = outer_ring + index;
        let d = c + 1;
        mesh.add_triangle(a, c, b);
        mesh.add_triangle(b, c, d);
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// Projected circular halo used by the character turntable. The vertical radius is smaller
/// because the platform is viewed at a shallow angle.
pub fn paint_soft_ellipse_glow(painter: &Painter, center: Pos2, radii: Vec2, color: Color32) {
    const SEGMENTS: usize = 56;
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(center, color);
    let mid = Color32::from_rgba_unmultiplied(
        color.r(),
        color.g(),
        color.b(),
        (color.a() as f32 * 0.42).round() as u8,
    );
    let edge = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 0);
    for (factor, ring_color) in [(0.52, mid), (1.0, edge)] {
        for index in 0..=SEGMENTS {
            let angle = std::f32::consts::TAU * index as f32 / SEGMENTS as f32;
            mesh.colored_vertex(
                Pos2::new(
                    center.x + radii.x * factor * angle.cos(),
                    center.y + radii.y * factor * angle.sin(),
                ),
                ring_color,
            );
        }
    }
    let inner_ring = 1u32;
    let outer_ring = 1 + SEGMENTS as u32 + 1;
    for index in 0..SEGMENTS as u32 {
        mesh.add_triangle(0, inner_ring + index, inner_ring + index + 1);
        let a = inner_ring + index;
        let b = a + 1;
        let c = outer_ring + index;
        let d = c + 1;
        mesh.add_triangle(a, c, b);
        mesh.add_triangle(b, c, d);
    }
    painter.add(egui::Shape::mesh(mesh));
}

pub fn paint_elliptical_disc(
    painter: &Painter,
    center: Pos2,
    radii: Vec2,
    center_color: Color32,
    mid_color: Color32,
    edge_color: Color32,
) {
    const SEGMENTS: usize = 64;
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(center, center_color);
    for (factor, color) in [(0.52, mid_color), (1.0, edge_color)] {
        for index in 0..=SEGMENTS {
            let angle = std::f32::consts::TAU * index as f32 / SEGMENTS as f32;
            mesh.colored_vertex(
                Pos2::new(
                    center.x + radii.x * factor * angle.cos(),
                    center.y + radii.y * factor * angle.sin(),
                ),
                color,
            );
        }
    }
    let inner_ring = 1u32;
    let outer_ring = 1 + SEGMENTS as u32 + 1;
    for index in 0..SEGMENTS as u32 {
        mesh.add_triangle(0, inner_ring + index, inner_ring + index + 1);
        let a = inner_ring + index;
        let b = a + 1;
        let c = outer_ring + index;
        let d = c + 1;
        mesh.add_triangle(a, c, b);
        mesh.add_triangle(b, c, d);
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
