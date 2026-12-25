use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::grouping::ImportGroup;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AssetCategory {
    #[default]
    Effect,
    Character,
    Background,
}

impl AssetCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Effect => "effect",
            Self::Character => "character",
            Self::Background => "background",
        }
    }

    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "effect" => Some(Self::Effect),
            "character" => Some(Self::Character),
            "background" => Some(Self::Background),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct FrameInfo {
    pub position: usize,
    pub original_name: String,
    pub extension: String,
    pub width: u32,
    pub height: u32,
    pub byte_size: u64,
    pub blob_hash: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Effect {
    pub id: i64,
    pub name: String,
    pub fps: f32,
    pub width: u32,
    pub height: u32,
    pub frame_count: usize,
    pub format: String,
    pub content_hash: String,
    pub tags: Vec<String>,
    pub notes: String,
    pub favorite: bool,
    pub category: AssetCategory,
    /// `static_action` / `dynamic_action` for characters; `scene` / `season` for backgrounds.
    pub subtype: Option<String>,
    /// Action name, concrete scene name, or one of 春 / 夏 / 秋 / 冬.
    pub group_name: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub deleted_at: Option<i64>,
    pub frames: Vec<FrameInfo>,
}

#[derive(Clone, Debug, Default)]
pub struct EffectPatch {
    pub name: Option<String>,
    pub fps: Option<f32>,
    pub tags: Option<Vec<String>>,
    pub notes: Option<String>,
    pub favorite: Option<bool>,
    pub category: Option<AssetCategory>,
    /// Empty string clears the subtype.
    pub subtype: Option<String>,
    pub group_name: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ImportRequest {
    pub group: ImportGroup,
    pub name: String,
    pub fps: f32,
    pub tags: Vec<String>,
    pub notes: String,
    /// Missing frame numbers are warnings. This flag records the user's explicit confirmation.
    pub confirm_gaps: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct FlaAction {
    pub id: i64,
    pub project_id: i64,
    pub symbol_name: String,
    pub action_name: String,
    /// `static_action` or `dynamic_action`.
    pub subtype: String,
    pub frame_count: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct FlaProject {
    pub id: i64,
    pub path: PathBuf,
    pub name: String,
    pub character_name: String,
    pub file_size: u64,
    pub modified_at: i64,
    pub indexed_at: i64,
    pub deleted_at: Option<i64>,
    pub actions: Vec<FlaAction>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackgroundAsset {
    pub id: i64,
    pub path: PathBuf,
    pub name: String,
    /// `scene` or `season`.
    pub subtype: String,
    /// Scene name, or 春 / 夏 / 秋 / 冬 for seasonal backgrounds.
    pub group_name: String,
    pub favorite: bool,
    pub notes: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub deleted_at: Option<i64>,
}

#[derive(Clone, Debug, Default)]
pub struct BackgroundPatch {
    pub name: Option<String>,
    pub subtype: Option<String>,
    pub group_name: Option<String>,
    pub favorite: Option<bool>,
    pub notes: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ExpressionItem {
    pub id: i64,
    pub pack_id: i64,
    pub symbol_name: String,
    pub display_name: String,
    /// `static_action` or `dynamic_action`.
    pub subtype: String,
    pub frame_count: u32,
    /// False for obvious helper components such as “元件 1”.
    pub suggested: bool,
    /// `missing` / `queued` / `rendering` / `ready` / `failed`.
    pub preview_status: String,
    pub preview_frame_count: u32,
    pub preview_width: u32,
    pub preview_height: u32,
    pub preview_fps: f32,
    pub preview_error: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ExpressionPack {
    pub id: i64,
    pub path: PathBuf,
    pub name: String,
    pub file_size: u64,
    pub modified_at: i64,
    pub indexed_at: i64,
    pub deleted_at: Option<i64>,
    pub items: Vec<ExpressionItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CompositionMatrix {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub tx: f64,
    pub ty: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CompositionKeyframe {
    /// Zero-based frame index on the role action timeline.
    pub frame_index: u32,
    /// Number of display objects above the expression placeholder.
    pub above_count: u32,
    pub matrix: CompositionMatrix,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CharacterTemplate {
    pub id: i64,
    pub project_id: i64,
    pub name: String,
    pub source_path: PathBuf,
    pub action_symbol: String,
    pub placeholder_symbol: String,
    pub frame_count: u32,
    pub keyframes: Vec<CompositionKeyframe>,
    pub placeholder_width: f32,
    pub placeholder_height: f32,
    pub placeholder_center_x: f32,
    pub placeholder_center_y: f32,
    /// Compare the expression preview with the master placeholder and mirror clear mismatches.
    pub auto_orient_expressions: bool,
    /// Horizontally mirror imported expression art before composing it into this master.
    pub mirror_expression: bool,
    pub created_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CharacterVariant {
    pub id: i64,
    pub template_id: i64,
    pub expression_item_id: Option<i64>,
    pub name: String,
    pub character_name: String,
    pub action_name: String,
    pub expression_name: String,
    pub expression_symbol: String,
    pub symbol_name: String,
    pub output_path: PathBuf,
    pub frame_count: u32,
    pub subtype: String,
    pub preview_status: String,
    pub preview_frame_count: u32,
    pub preview_width: u32,
    pub preview_height: u32,
    pub preview_fps: f32,
    pub preview_error: String,
    /// Mirror setting used when this variant was generated.
    pub mirror_expression: bool,
    /// Fingerprint of the managed output FLA, used to detect manual edits made in Animate.
    pub output_modified_at: i64,
    pub output_size: u64,
    pub created_at: i64,
    pub updated_at: i64,
    pub deleted_at: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AnimateTask {
    pub id: i64,
    /// `expression_preview` / `variant_generate` / `variant_preview`.
    pub kind: String,
    pub target_id: i64,
    pub input_path: PathBuf,
    pub output_directory: PathBuf,
    pub output_path: Option<PathBuf>,
    pub symbol_name: String,
    pub replacement_symbol: Option<String>,
    pub placeholder_symbol: Option<String>,
    pub result_symbol_name: Option<String>,
    pub expression_source: Option<PathBuf>,
    pub frame_count: u32,
    pub keyframes_json: String,
    pub above_counts_json: String,
    pub work_directory: PathBuf,
}

impl ImportRequest {
    pub fn source_paths(&self) -> Vec<PathBuf> {
        self.group
            .frames
            .iter()
            .map(|frame| frame.path.clone())
            .collect()
    }
}
