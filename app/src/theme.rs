use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Shadow, Stroke,
    TextStyle, Visuals,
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
}

impl Palette {
    pub fn new(dark: bool) -> Self {
        if dark {
            Self {
                dark,
                canvas: Color32::from_rgb(24, 26, 29),
                panel: Color32::from_rgb(30, 33, 37),
                raised: Color32::from_rgb(39, 43, 48),
                hover: Color32::from_rgb(49, 54, 61),
                selected: Color32::from_rgb(53, 64, 67),
                text: Color32::from_rgb(235, 237, 234),
                muted: Color32::from_rgb(166, 173, 172),
                faint: Color32::from_rgb(111, 119, 120),
                accent: Color32::from_rgb(91, 157, 145),
                on_accent: Color32::from_rgb(16, 29, 27),
                danger: Color32::from_rgb(226, 121, 116),
                warning: Color32::from_rgb(224, 181, 104),
                success: Color32::from_rgb(126, 181, 141),
            }
        } else {
            Self {
                dark,
                canvas: Color32::from_rgb(244, 243, 239),
                panel: Color32::from_rgb(249, 248, 245),
                raised: Color32::from_rgb(255, 255, 253),
                hover: Color32::from_rgb(235, 235, 230),
                selected: Color32::from_rgb(220, 232, 228),
                text: Color32::from_rgb(34, 39, 40),
                muted: Color32::from_rgb(99, 107, 107),
                faint: Color32::from_rgb(151, 157, 155),
                accent: Color32::from_rgb(50, 119, 106),
                on_accent: Color32::from_rgb(248, 253, 251),
                danger: Color32::from_rgb(174, 66, 61),
                warning: Color32::from_rgb(155, 100, 28),
                success: Color32::from_rgb(55, 126, 81),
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
