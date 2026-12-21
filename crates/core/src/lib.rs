//! Storage and interchange rules shared by the desktop application and local bridge.

mod error;
mod export;
mod fla;
mod grouping;
mod ipc;
mod library;
mod model;

pub use error::{CoreError, Result};
pub use export::{ExportResult, export_effect};
pub use fla::{
    ParsedCompositionKeyframe, ParsedCompositionTemplate, ParsedExpressionItem,
    ParsedExpressionPack, ParsedFla, ParsedFlaAction, action_symbol_references,
    parse_composition_template, parse_expression_pack, parse_fla,
};
pub use grouping::{
    CandidateFrame, GroupIssue, ImportGroup, SUPPORTED_EXTENSIONS, frame_sort_key, group_files,
    inspect_group, scan_inputs,
};
pub use ipc::{BridgeRequest, BridgeResponse, EffectSummary, MaterializedEffect};
pub use library::Library;
pub use model::{
    AnimateTask, AssetCategory, BackgroundAsset, BackgroundPatch, CharacterTemplate,
    CharacterVariant, CompositionKeyframe, CompositionMatrix, Effect, EffectPatch, ExpressionItem,
    ExpressionPack, FlaAction, FlaProject, FrameInfo, ImportRequest,
};

/// Decode one source frame into an RGBA preview no larger than `max_side`.
///
/// The source file is never modified. Callers should run this on a worker thread.
pub fn decode_preview(path: &std::path::Path, max_side: u32) -> Result<image::RgbaImage> {
    // Content-addressed blobs intentionally have no extension, so format detection must inspect
    // the file signature instead of relying on the path.
    let reader = image::ImageReader::open(path)?
        .with_guessed_format()
        .map_err(|err| CoreError::Image(format!("{}：{err}", path.display())))?;
    let image = reader
        .decode()
        .map_err(|err| CoreError::Image(format!("{}：{err}", path.display())))?;
    let rgba = image.to_rgba8();
    if rgba.width().max(rgba.height()) <= max_side {
        return Ok(rgba);
    }
    let ratio = max_side as f32 / rgba.width().max(rgba.height()) as f32;
    let width = (rgba.width() as f32 * ratio).round().max(1.0) as u32;
    let height = (rgba.height() as f32 * ratio).round().max(1.0) as u32;
    Ok(image::imageops::resize(
        &rgba,
        width,
        height,
        image::imageops::FilterType::Triangle,
    ))
}
