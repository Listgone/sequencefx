use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::library::safe_file_stem;
use crate::{CoreError, Library, Result};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExportManifest {
    pub format_version: u32,
    pub name: String,
    pub fps: f32,
    pub width: u32,
    pub height: u32,
    pub frame_count: usize,
    pub source_format: String,
    pub content_hash: String,
    pub frames: Vec<String>,
    pub note: String,
}

#[derive(Clone, Debug)]
pub struct ExportResult {
    pub directory: PathBuf,
    pub frame_count: usize,
}

/// Writes original frame bytes into a new folder, numbered consecutively without conversion.
pub fn export_effect(library: &Library, id: i64, parent: &Path) -> Result<ExportResult> {
    let effect = library.get_effect(id)?;
    if effect.deleted_at.is_some() {
        return Err(CoreError::EffectNotFound);
    }
    fs::create_dir_all(parent)?;
    let base = format!("{}_sequence", safe_file_stem(&effect.name));
    let directory = unique_directory(parent, &base);
    fs::create_dir(&directory)?;
    let digits = effect.frame_count.max(1).ilog10() as usize + 1;
    let mut names = Vec::with_capacity(effect.frame_count);
    let write_result = (|| -> Result<()> {
        for (index, frame) in effect.frames.iter().enumerate() {
            let name = format!(
                "{}_{:0width$}.{}",
                safe_file_stem(&effect.name),
                index + 1,
                frame.extension,
                width = digits.max(4)
            );
            fs::copy(library.blob_path(&frame.blob_hash)?, directory.join(&name))?;
            names.push(name);
        }
        let manifest = ExportManifest {
            format_version: 1,
            name: effect.name.clone(),
            fps: effect.fps,
            width: effect.width,
            height: effect.height,
            frame_count: effect.frame_count,
            source_format: effect.format.clone(),
            content_hash: effect.content_hash.clone(),
            frames: names.clone(),
            note: "帧文件为原始字节的连续编号副本；未重采样、未补帧、未重编码。".into(),
        };
        fs::write(
            directory.join("sequencefx.json"),
            serde_json::to_vec_pretty(&manifest)?,
        )?;
        Ok(())
    })();
    if let Err(error) = write_result {
        let _ = fs::remove_dir_all(&directory);
        return Err(error);
    }
    Ok(ExportResult {
        directory,
        frame_count: names.len(),
    })
}

fn unique_directory(parent: &Path, base: &str) -> PathBuf {
    let first = parent.join(base);
    if !first.exists() {
        return first;
    }
    for number in 2..10_000 {
        let candidate = parent.join(format!("{base}_{number}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    parent.join(format!("{base}_{}", std::process::id()))
}
