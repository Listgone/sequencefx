use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Shadow, Stroke,
    TextStyle, Visuals,
};
use serde::{Deserialize, Serialize};

use crate::media::StageBackground;

pub const SPACE_XS: f32 = 4.0;
pub const SPACE_S: f32 = 8.0;
pub const SPACE_M: f32 = 12.0;
pub const SPACE_L: f32 = 16.0;
pub const SPACE_XL: f32 = 24.0;
pub const SPACE_2XL: f32 = 32.0;

/// Selectable flat colour schemes: cool dark silver and soft light pearl.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeKind {
    #[default]
    CoolSilver,
    PearlLight,
}

impl ThemeKind {
    pub const ALL: [Self; 2] = [Self::CoolSilver, Self::PearlLight];

    pub fn label(self) -> &'static str {
        match self {
            Self::CoolSilver => "冷银深色",
            Self::PearlLight => "珠光浅色",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::CoolSilver => "冷银",
            Self::PearlLight => "珠光",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::CoolSilver => "冷调深色 · 蓝灰底色与冷银层次",
            Self::PearlLight => "明亮浅色 · 柔雾底色与蓝紫点缀",
        }
    }

    pub fn dark(self) -> bool {
        !matches!(self, Self::PearlLight)
    }

    pub fn next(self) -> Self {
        match self {
            Self::CoolSilver => Self::PearlLight,
            Self::PearlLight => Self::CoolSilver,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub theme: ThemeKind,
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
    pub shadow: Color32,
}

impl Palette {
    pub fn new(theme: ThemeKind) -> Self {
        match theme {
            ThemeKind::CoolSilver => Self {
                theme,
                dark: true,
                canvas: Color32::from_rgb(10, 13, 19),
                shell_glass: Color32::from_rgb(22, 27, 38),
                canvas_glass: Color32::from_rgb(16, 20, 29),
                panel: Color32::from_rgb(25, 31, 44),
                raised: Color32::from_rgb(36, 44, 60),
                hover: Color32::from_rgb(45, 55, 75),
                selected: Color32::from_rgb(37, 50, 79),
                text: Color32::from_rgb(246, 248, 253),
                muted: Color32::from_rgb(177, 187, 205),
                faint: Color32::from_rgb(127, 140, 162),
                accent: Color32::from_rgb(168, 193, 255),
                on_accent: Color32::from_rgb(12, 24, 52),
                danger: Color32::from_rgb(246, 151, 164),
                warning: Color32::from_rgb(240, 202, 148),
                success: Color32::from_rgb(148, 219, 190),
                glass_border: Color32::from_rgb(47, 58, 78),
                shadow: Color32::from_rgba_unmultiplied(0, 0, 0, 112),
            },
            ThemeKind::PearlLight => Self {
                theme,
                dark: false,
                canvas: Color32::from_rgb(201, 213, 232),
                shell_glass: Color32::from_rgb(247, 250, 255),
                canvas_glass: Color32::from_rgb(224, 232, 245),
                panel: Color32::from_rgb(252, 253, 255),
                raised: Color32::from_rgb(232, 240, 251),
                hover: Color32::from_rgb(241, 246, 253),
                selected: Color32::from_rgb(216, 228, 250),
                text: Color32::from_rgb(20, 27, 42),
                muted: Color32::from_rgb(68, 82, 105),
                faint: Color32::from_rgb(98, 112, 134),
                accent: Color32::from_rgb(38, 86, 208),
                on_accent: Color32::from_rgb(247, 250, 255),
                danger: Color32::from_rgb(170, 48, 68),
                warning: Color32::from_rgb(132, 84, 24),
                success: Color32::from_rgb(24, 118, 88),
                glass_border: Color32::from_rgb(196, 207, 224),
                shadow: Color32::from_rgba_unmultiplied(43, 57, 88, 60),
            },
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

/// Paints the flat window backdrop behind the opaque workbench surfaces.
pub fn paint_ambient_background(ctx: &egui::Context, palette: Palette) {
    let rect = ctx.screen_rect();
    if rect.width() <= 1.0 || rect.height() <= 1.0 {
        return;
    }
    ctx.layer_painter(egui::LayerId::background())
        .rect_filled(rect, 0.0, palette.canvas);
}

pub fn apply_theme(ctx: &egui::Context, theme: ThemeKind) -> Palette {
    let palette = Palette::new(theme);
    let dark = palette.dark;
    let visuals = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    // Light mode needs tinted controls and field fills; pure white on white cards disappears.
    let control_fill = if dark {
        palette.raised
    } else {
        Color32::from_rgba_unmultiplied(228, 236, 249, 255)
    };
    let control_hover = if dark {
        palette.hover
    } else {
        Color32::from_rgba_unmultiplied(214, 227, 247, 255)
    };
    let control_active = if dark {
        palette.selected
    } else {
        Color32::from_rgba_unmultiplied(196, 214, 246, 255)
    };
    let field_bg = if dark {
        palette.panel
    } else {
        Color32::from_rgb(234, 241, 252)
    };
    let mut visuals = Visuals {
        dark_mode: dark,
        override_text_color: Some(palette.text),
        window_fill: if dark {
            palette.raised
        } else {
            Color32::from_rgb(248, 251, 255)
        },
        panel_fill: palette.canvas,
        extreme_bg_color: field_bg,
        faint_bg_color: palette.hover,
        code_bg_color: field_bg,
        hyperlink_color: palette.accent,
        warn_fg_color: palette.warning,
        error_fg_color: palette.danger,
        window_corner_radius: CornerRadius::same(12),
        menu_corner_radius: CornerRadius::same(8),
        window_shadow: Shadow {
            offset: [0, 8],
            blur: 24,
            spread: 0,
            color: Color32::from_black_alpha(if dark { 90 } else { 46 }),
        },
        window_stroke: Stroke::new(1.0_f32, palette.glass_border),
        slider_trailing_fill: true,
        ..visuals
    };
    visuals.selection.bg_fill = palette.selected;
    visuals.selection.stroke = Stroke::new(1.0_f32, palette.accent);
    visuals.hyperlink_color = palette.accent;
    visuals.widgets.noninteractive.bg_fill = palette.panel;
    visuals.widgets.noninteractive.weak_bg_fill = palette.panel;
    visuals.widgets.noninteractive.bg_stroke = Stroke::NONE;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, palette.text);
    visuals.widgets.inactive.bg_fill = control_fill;
    visuals.widgets.inactive.weak_bg_fill = control_fill;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, palette.glass_border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, palette.text);
    visuals.widgets.hovered.bg_fill = control_hover;
    visuals.widgets.hovered.weak_bg_fill = control_hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, palette.accent);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, palette.text);
    visuals.widgets.active.bg_fill = control_active;
    visuals.widgets.active.weak_bg_fill = control_active;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, palette.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, palette.text);
    visuals.widgets.open.bg_fill = control_fill;
    visuals.widgets.open.weak_bg_fill = control_fill;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, palette.glass_border);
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
    pub theme: ThemeKind,
    /// Master switch for page transitions, hover motion and looping previews in chrome.
    pub animations: bool,
    /// Multiplier applied to motion durations (0.5 = snappier, 1.5 = calmer).
    pub animation_scale: f32,
    /// Frame rate assigned to newly scanned import groups.
    pub default_import_fps: f32,
    /// Whether the frame preview starts with looping enabled.
    pub default_loop: bool,
    /// Whether opening an effect detail starts playback immediately.
    pub auto_play_preview: bool,
    /// Stage backdrop for newly opened previews; dark keeps transparent frames readable.
    pub default_stage_background: StageBackground,
    /// Launch Adobe Animate automatically when preview or composition tasks are queued.
    pub auto_launch_animate: bool,
    /// Optional manual path to Animate.exe; when empty the executable is auto-detected.
    pub animate_path: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            library: None,
            theme: ThemeKind::CoolSilver,
            animations: true,
            animation_scale: 1.0,
            default_import_fps: 24.0,
            default_loop: true,
            auto_play_preview: false,
            default_stage_background: StageBackground::Dark,
            auto_launch_animate: true,
            animate_path: None,
        }
    }
}

fn settings_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(exe.parent()?.join("sequencefx.settings.json"))
}

impl Settings {
    pub fn load() -> Self {
        let defaults = Self::default();
        let Some(path) = settings_path() else {
            return defaults;
        };
        let Ok(bytes) = fs::read(path) else {
            return defaults;
        };
        #[derive(Deserialize)]
        struct OnDisk {
            library: Option<PathBuf>,
            /// Legacy boolean written before selectable themes existed.
            dark: Option<bool>,
            /// Stored as a loose string so retired theme names fall back cleanly.
            theme: Option<String>,
            animations: Option<bool>,
            animation_scale: Option<f32>,
            default_import_fps: Option<f32>,
            default_loop: Option<bool>,
            auto_play_preview: Option<bool>,
            default_stage_background: Option<StageBackground>,
            /// Marks builds where the default stage backdrop became Dark instead of Checker.
            stage_background_revision: Option<u8>,
            auto_launch_animate: Option<bool>,
            animate_path: Option<PathBuf>,
        }
        serde_json::from_slice::<OnDisk>(&bytes)
            .map(|value| Self {
                library: value.library,
                theme: match value.theme.as_deref() {
                    Some("pearl_light") => ThemeKind::PearlLight,
                    Some("cool_silver") => ThemeKind::CoolSilver,
                    _ => {
                        if value.dark == Some(false) {
                            ThemeKind::PearlLight
                        } else {
                            ThemeKind::CoolSilver
                        }
                    }
                },
                animations: value.animations.unwrap_or(defaults.animations),
                animation_scale: value
                    .animation_scale
                    .filter(|scale| scale.is_finite())
                    .map(|scale| scale.clamp(0.5, 1.5))
                    .unwrap_or(defaults.animation_scale),
                default_import_fps: value
                    .default_import_fps
                    .filter(|fps| fps.is_finite() && (1.0..=240.0).contains(fps))
                    .unwrap_or(defaults.default_import_fps),
                default_loop: value.default_loop.unwrap_or(defaults.default_loop),
                auto_play_preview: value
                    .auto_play_preview
                    .unwrap_or(defaults.auto_play_preview),
                default_stage_background: if value.stage_background_revision.unwrap_or(0) >= 2 {
                    value
                        .default_stage_background
                        .unwrap_or(StageBackground::Dark)
                } else {
                    // Older builds wrote Checker as the implicit default; treat it as "unset".
                    match value.default_stage_background {
                        Some(StageBackground::Light) => StageBackground::Light,
                        _ => StageBackground::Dark,
                    }
                },
                auto_launch_animate: value
                    .auto_launch_animate
                    .unwrap_or(defaults.auto_launch_animate),
                animate_path: value.animate_path,
            })
            .unwrap_or(defaults)
    }

    pub fn save(&self) {
        let Some(path) = settings_path() else {
            return;
        };
        #[derive(Serialize)]
        struct OnDisk<'a> {
            library: &'a Option<PathBuf>,
            /// Kept in sync for older builds that only understood dark / light.
            dark: bool,
            theme: ThemeKind,
            animations: bool,
            animation_scale: f32,
            default_import_fps: f32,
            default_loop: bool,
            auto_play_preview: bool,
            default_stage_background: StageBackground,
            stage_background_revision: u8,
            auto_launch_animate: bool,
            animate_path: &'a Option<PathBuf>,
        }
        if let Ok(bytes) = serde_json::to_vec_pretty(&OnDisk {
            library: &self.library,
            dark: self.theme.dark(),
            theme: self.theme,
            animations: self.animations,
            animation_scale: self.animation_scale,
            default_import_fps: self.default_import_fps,
            default_loop: self.default_loop,
            auto_play_preview: self.auto_play_preview,
            default_stage_background: self.default_stage_background,
            stage_background_revision: 2,
            auto_launch_animate: self.auto_launch_animate,
            animate_path: &self.animate_path,
        }) {
            let _ = fs::write(path, bytes);
        }
    }

    /// Restores all preferences except the currently opened library.
    pub fn reset_preferences(&mut self) {
        let library = self.library.take();
        *self = Self {
            library,
            ..Self::default()
        };
    }
}
