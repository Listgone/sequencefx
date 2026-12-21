use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{AnimateTask, CharacterVariant, Effect};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct EffectSummary {
    pub id: i64,
    pub name: String,
    pub fps: f32,
    pub width: u32,
    pub height: u32,
    pub frame_count: usize,
    pub content_hash: String,
    pub tags: Vec<String>,
    pub favorite: bool,
    /// Small PNG first-frame preview encoded as a data URL for the Animate CEP panel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
}

impl From<&Effect> for EffectSummary {
    fn from(effect: &Effect) -> Self {
        Self {
            id: effect.id,
            name: effect.name.clone(),
            fps: effect.fps,
            width: effect.width,
            height: effect.height,
            frame_count: effect.frame_count,
            content_hash: effect.content_hash.clone(),
            tags: effect.tags.clone(),
            favorite: effect.favorite,
            thumbnail: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct MaterializedEffect {
    pub effect_id: i64,
    pub content_hash: String,
    pub fps: f32,
    pub width: u32,
    pub height: u32,
    pub frame_count: usize,
    pub directory: PathBuf,
    pub frames: Vec<PathBuf>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BridgeRequest {
    pub v: u32,
    pub id: String,
    pub method: String,
    #[serde(default)]
    pub effect_id: Option<i64>,
    #[serde(default)]
    pub content_hash: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub task_id: Option<i64>,
    #[serde(default)]
    pub task_ok: Option<bool>,
    #[serde(default)]
    pub task_error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BridgeResponse {
    pub v: u32,
    pub id: String,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effects: Option<Vec<EffectSummary>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub materialized: Option<MaterializedEffect>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub animate_task: Option<AnimateTask>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variants: Option<Vec<CharacterVariant>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant_thumbnails: Option<HashMap<i64, String>>,
}
