use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Mesh, Pos2, Shadow,
    Shape, Stroke, TextStyle, Visuals,
};

pub const SPACE_XS: f32 = 4.0;
pub const SPACE_S: f32 = 8.0;
pub const SPACE_M: f32 = 12.0;
pub const SPACE_L: f32 = 16.0;
pub const SPACE_XL: f32 = 24.0;
pub const SPACE_2XL: f32 = 32.0;

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub canvas: Color32,
    pub shell_glass: Color32,
    pub canvas_glass: Color32,
    pub panel: Color32,
    pub raised: Color32,
    pub hover: Color32,
    pub selected: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub faint: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub danger: Color32,
    pub warning: Color32,
    pub success: Color32,
    pub glass_border: Color32,
    pub glass_highlight: Color32,
    pub glass_reflection: Color32,
    pub shadow: Color32,
    pub glow_cool: Color32,
    pub glow_warm: Color32,
}

impl Palette {
    pub fn new(dark: bool) -> Self {
        if dark {
            Self {
                dark,
                canvas: Color32::from_rgb(11, 15, 23),
                shell_glass: Color32::from_rgba_unmultiplied(24, 30, 43, 222),
                canvas_glass: Color32::from_rgba_unmultiplied(15, 20, 31, 198),
                panel: Color32::from_rgba_unmultiplied(148, 166, 201, 28),
                raised: Color32::from_rgba_unmultiplied(255, 255, 255, 22),
                hover: Color32::from_rgba_unmultiplied(184, 201, 236, 46),
                selected: Color32::from_rgba_unmultiplied(143, 172, 255, 68),
                text: Color32::from_rgb(246, 248, 253),
                muted: Color32::from_rgb(177, 187, 205),
                faint: Color32::from_rgb(127, 140, 162),
                accent: Color32::from_rgb(168, 193, 255),
                on_accent: Color32::from_rgb(12, 24, 52),
                danger: Color32::from_rgb(246, 151, 164),
                warning: Color32::from_rgb(240, 202, 148),
                success: Color32::from_rgb(148, 219, 190),
                glass_border: Color32::from_rgba_unmultiplied(255, 255, 255, 36),
                glass_highlight: Color32::from_rgba_unmultiplied(255, 255, 255, 132),
                glass_reflection: Color32::from_rgba_unmultiplied(163, 193, 255, 30),
                shadow: Color32::from_rgba_unmultiplied(0, 0, 0, 112),
                glow_cool: Color32::from_rgba_unmultiplied(111, 149, 255, 74),
                glow_warm: Color32::from_rgba_unmultiplied(221, 185, 246, 42),
            }
        } else {
            Self {
                dark,
                canvas: Color32::from_rgb(211, 221, 237),
                shell_glass: Color32::from_rgba_unmultiplied(244, 248, 255, 224),
                canvas_glass: Color32::from_rgba_unmultiplied(220, 230, 244, 192),
                panel: Color32::from_rgba_unmultiplied(255, 255, 255, 158),
                raised: Color32::from_rgba_unmultiplied(255, 255, 255, 214),
                hover: Color32::from_rgba_unmultiplied(255, 255, 255, 240),
                selected: Color32::from_rgba_unmultiplied(88, 128, 226, 48),
                text: Color32::from_rgb(23, 29, 43),
                muted: Color32::from_rgb(83, 95, 116),
                faint: Color32::from_rgb(120, 132, 151),
                accent: Color32::from_rgb(50, 96, 214),
                on_accent: Color32::from_rgb(247, 250, 255),
                danger: Color32::from_rgb(184, 67, 84),
                warning: Color32::from_rgb(151, 101, 39),
                success: Color32::from_rgb(36, 135, 103),
                glass_border: Color32::from_rgba_unmultiplied(255, 255, 255, 236),
                glass_highlight: Color32::from_rgba_unmultiplied(255, 255, 255, 255),
                glass_reflection: Color32::from_rgba_unmultiplied(99, 137, 231, 30),
                shadow: Color32::from_rgba_unmultiplied(43, 57, 88, 46),
                glow_cool: Color32::from_rgba_unmultiplied(94, 137, 248, 66),
                glow_warm: Color32::from_rgba_unmultiplied(210, 179, 240, 44),
            }
        }
    }
}

#[derive(Clone)]
pub enum FontKind {
    Body,
    Strong,
    Mono,
}

impl FontKind {
    pub fn family(self) -> FontFamily {
        match self {
            Self::Body => FontFamily::Proportional,
            Self::Strong => FontFamily::Name("SequenceFX Strong".into()),
            Self::Mono => FontFamily::Monospace,
        }
    }
}

pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let candidates = [
        (r"C:\Windows\Fonts\msyh.ttc", "SequenceFX CJK"),
        (r"C:\Windows\Fonts\simhei.ttf", "SequenceFX CJK"),
        (r"C:\Windows\Fonts\simsun.ttc", "SequenceFX CJK"),
    ];
    if let Some((path, key)) = candidates
        .iter()
        .find(|(path, _)| std::path::Path::new(path).is_file())
    {
        if let Ok(bytes) = fs::read(path) {
            fonts
                .font_data
                .insert((*key).into(), Arc::new(FontData::from_owned(bytes)));
            for family in [FontFamily::Proportional, FontFamily::Monospace] {
                fonts
                    .families
                    .entry(family)
                    .or_default()
                    .insert(0, (*key).into());
            }
            // Use one system font for both weights to avoid retaining a second 20 MB CJK face.
            // Hierarchy still comes from size, colour and spacing.
            fonts.families.insert(
                FontFamily::Name("SequenceFX Strong".into()),
                vec![(*key).into()],
            );
        }
    }
    if !fonts
        .families
        .contains_key(&FontFamily::Name("SequenceFX Strong".into()))
    {
        fonts.families.insert(
            FontFamily::Name("SequenceFX Strong".into()),
            fonts
                .families
                .get(&FontFamily::Proportional)
                .cloned()
                .unwrap_or_default(),
        );
    }
    ctx.set_fonts(fonts);
}

/// Paints the atmospheric layer behind the translucent workbench surfaces.
pub fn paint_ambient_background(ctx: &egui::Context, palette: Palette) {
    let rect = ctx.screen_rect();
    if rect.width() <= 1.0 || rect.height() <= 1.0 {
        return;
    }
    let painter = ctx.layer_painter(egui::LayerId::background());
    let (top_left, top_right, bottom_left, bottom_right) = if palette.dark {
        (
            Color32::from_rgb(9, 13, 21),
            Color32::from_rgb(20, 26, 40),
            Color32::from_rgb(12, 17, 27),
            Color32::from_rgb(25, 25, 39),
        )
    } else {
        (
            Color32::from_rgb(201, 215, 238),
            Color32::from_rgb(224, 233, 247),
            Color32::from_rgb(209, 222, 241),
            Color32::from_rgb(236, 230, 248),
        )
    };
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.left_top(), top_left);
    mesh.colored_vertex(rect.right_top(), top_right);
    mesh.colored_vertex(rect.left_bottom(), bottom_left);
    mesh.colored_vertex(rect.right_bottom(), bottom_right);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 2, 3);
    painter.add(Shape::mesh(mesh));

    let short = rect.width().min(rect.height());
    paint_soft_glow(
        &painter,
        Pos2::new(
            rect.right() - rect.width() * 0.12,
            rect.top() + rect.height() * 0.15,
        ),
        short * 0.78,
        palette.glow_cool,
    );
    paint_soft_glow(
        &painter,
        Pos2::new(
            rect.left() + rect.width() * 0.22,
            rect.bottom() - rect.height() * 0.08,
        ),
        short * 0.68,
        palette.glow_warm,
    );
    paint_soft_glow(
        &painter,
        Pos2::new(
            rect.left() + rect.width() * 0.58,
            rect.top() - rect.height() * 0.02,
        ),
        short * 0.52,
        Color32::from_rgba_unmultiplied(
            palette.glass_highlight.r(),
            palette.glass_highlight.g(),
            palette.glass_highlight.b(),
            if palette.dark { 22 } else { 96 },
        ),
    );
}

fn paint_soft_glow(painter: &egui::Painter, center: Pos2, radius: f32, color: Color32) {
    const SEGMENTS: usize = 40;
    let mut mesh = Mesh::default();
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
    painter.add(Shape::mesh(mesh));
}

pub fn apply_theme(ctx: &egui::Context, dark: bool) -> Palette {
    let palette = Palette::new(dark);
    let visuals = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    let mut visuals = Visuals {
        dark_mode: dark,
        override_text_color: Some(palette.text),
        window_fill: palette.raised,
        panel_fill: palette.canvas,
        extreme_bg_color: palette.panel,
        faint_bg_color: palette.hover,
        code_bg_color: palette.panel,
        hyperlink_color: palette.accent,
        warn_fg_color: palette.warning,
        error_fg_color: palette.danger,
        window_corner_radius: CornerRadius::same(12),
        menu_corner_radius: CornerRadius::same(8),
        window_shadow: Shadow {
            offset: [0, 8],
            blur: 24,
            spread: 0,
            color: Color32::from_black_alpha(if dark { 90 } else { 32 }),
        },
        window_stroke: Stroke::NONE,
        ..visuals
    };
    visuals.selection.bg_fill = palette.selected;
    visuals.selection.stroke = Stroke::new(1.0_f32, palette.accent);
    visuals.hyperlink_color = palette.accent;
    visuals.widgets.noninteractive.bg_fill = palette.panel;
    visuals.widgets.noninteractive.weak_bg_fill = palette.panel;
    visuals.widgets.noninteractive.bg_stroke = Stroke::NONE;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, palette.text);
    visuals.widgets.inactive.bg_fill = palette.raised;
    visuals.widgets.inactive.weak_bg_fill = palette.raised;
    visuals.widgets.inactive.bg_stroke = Stroke::NONE;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, palette.text);
    visuals.widgets.hovered.bg_fill = palette.hover;
    visuals.widgets.hovered.weak_bg_fill = palette.hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, palette.accent);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, palette.text);
    visuals.widgets.active.bg_fill = palette.selected;
    visuals.widgets.active.weak_bg_fill = palette.selected;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, palette.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, palette.text);
    visuals.widgets.open.bg_fill = palette.raised;
    visuals.widgets.open.weak_bg_fill = palette.raised;
    visuals.widgets.open.bg_stroke = Stroke::NONE;
    ctx.set_visuals(visuals);
    ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(if dark {
        egui::SystemTheme::Dark
    } else {
        egui::SystemTheme::Light
    }));

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(SPACE_S, SPACE_S);
    style.spacing.button_padding = egui::vec2(SPACE_M, SPACE_S);
    style.spacing.interact_size.y = 36.0;
    style.spacing.scroll = egui::style::ScrollStyle::floating();
    style.text_styles.insert(
        TextStyle::Heading,
        FontId::new(22.0, FontKind::Strong.family()),
    );
    style
        .text_styles
        .insert(TextStyle::Body, FontId::new(14.0, FontKind::Body.family()));
    style.text_styles.insert(
        TextStyle::Button,
        FontId::new(14.0, FontKind::Body.family()),
    );
    style
        .text_styles
        .insert(TextStyle::Small, FontId::new(12.0, FontKind::Body.family()));
    style.text_styles.insert(
        TextStyle::Monospace,
        FontId::new(13.0, FontKind::Mono.family()),
    );
    ctx.set_style(style);
    palette
}

#[derive(Clone)]
pub struct Settings {
    pub library: Option<PathBuf>,
    pub dark: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            library: None,
            dark: true,
        }
    }
}

fn settings_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(exe.parent()?.join("sequencefx.settings.json"))
}

impl Settings {
    pub fn load() -> Self {
        let Some(path) = settings_path() else {
            return Self::default();
        };
        let Ok(bytes) = fs::read(path) else {
            return Self::default();
        };
        #[derive(serde::Deserialize)]
        struct OnDisk {
            library: Option<PathBuf>,
            dark: Option<bool>,
        }
        serde_json::from_slice::<OnDisk>(&bytes)
            .map(|value| Self {
                library: value.library,
                dark: value.dark.unwrap_or(true),
            })
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(path) = settings_path() else {
            return;
        };
        #[derive(serde::Serialize)]
        struct OnDisk<'a> {
            library: &'a Option<PathBuf>,
            dark: bool,
        }
        if let Ok(bytes) = serde_json::to_vec_pretty(&OnDisk {
            library: &self.library,
            dark: self.dark,
        }) {
            let _ = fs::write(path, bytes);
        }
    }
}
