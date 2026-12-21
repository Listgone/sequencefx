use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use image::ImageReader;
use serde::{Deserialize, Serialize};

use crate::{CoreError, Result};

pub const SUPPORTED_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp"];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CandidateFrame {
    pub path: PathBuf,
    pub original_name: String,
    pub extension: String,
    pub number: Option<u64>,
    pub width: u32,
    pub height: u32,
    pub byte_size: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", content = "detail")]
pub enum GroupIssue {
    Missing(Vec<u64>),
    Duplicate(Vec<u64>),
    MixedFormats(Vec<String>),
    MixedDimensions(Vec<String>),
    Unreadable(String),
}

impl GroupIssue {
    pub fn is_blocking(&self) -> bool {
        !matches!(self, Self::Missing(_))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImportGroup {
    pub name: String,
    pub source_directory: PathBuf,
    pub frames: Vec<CandidateFrame>,
    pub issues: Vec<GroupIssue>,
}

impl ImportGroup {
    pub fn refresh(&mut self) {
        self.issues = inspect_group(&self.frames);
    }

    pub fn has_blocking_issue(&self) -> bool {
        self.issues.iter().any(GroupIssue::is_blocking)
    }

    pub fn has_missing_frames(&self) -> bool {
        self.issues
            .iter()
            .any(|issue| matches!(issue, GroupIssue::Missing(_)))
    }
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct FrameSortKey {
    pub number: Option<u64>,
    pub name_lower: String,
    pub name: String,
}

pub fn extension_of(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if SUPPORTED_EXTENSIONS.contains(&ext.as_str()) {
        Some(if ext == "jpg" { "jpeg".into() } else { ext })
    } else {
        None
    }
}

/// Returns the frame number and normalized stem prefix for a file name.
pub fn split_frame_name(stem: &str) -> (String, Option<u64>) {
    let digit_start = stem
        .char_indices()
        .rev()
        .take_while(|(_, ch)| ch.is_ascii_digit())
        .last()
        .map(|(index, _)| index);
    let Some(start) = digit_start else {
        return (stem.to_string(), None);
    };
    let number = stem[start..].parse::<u64>().ok();
    let prefix = stem[..start]
        .trim_end_matches(|ch: char| matches!(ch, '_' | '-' | '.' | ' ' | '#' | '（' | '('));
    (prefix.to_string(), number)
}

pub fn frame_sort_key(frame: &CandidateFrame) -> FrameSortKey {
    FrameSortKey {
        number: frame.number,
        name_lower: frame.original_name.to_lowercase(),
        name: frame.original_name.clone(),
    }
}

fn visit(path: &Path, files: &mut Vec<PathBuf>, seen_dirs: &mut BTreeSet<PathBuf>) -> Result<()> {
    if path.is_file() {
        if extension_of(path).is_some() {
            files.push(path.to_path_buf());
        }
        return Ok(());
    }
    if !path.is_dir() {
        return Ok(());
    }
    let canonical = fs::canonicalize(path)?;
    if !seen_dirs.insert(canonical) {
        return Ok(());
    }
    let mut entries = fs::read_dir(path)?.collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(|entry| entry.file_name().to_string_lossy().to_lowercase());
    for entry in entries {
        let file_type = entry.file_type()?;
        // Do not follow directory symlinks/junctions; they can form cycles or escape a dropped folder.
        if file_type.is_dir() {
            visit(&entry.path(), files, seen_dirs)?;
        } else if file_type.is_file() && extension_of(&entry.path()).is_some() {
            files.push(entry.path());
        }
    }
    Ok(())
}

/// Recursively collects supported static images, without following directory links.
pub fn scan_inputs(inputs: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut dirs = BTreeSet::new();
    for input in inputs {
        if input.is_dir() {
            dirs.clear();
            visit(input, &mut files, &mut dirs)?;
        } else if input.is_file() && extension_of(input).is_some() {
            files.push(input.clone());
        }
    }
    files.sort_by(|a, b| {
        a.parent()
            .cmp(&b.parent())
            .then_with(|| a.file_name().cmp(&b.file_name()))
    });
    files.dedup();
    Ok(files)
}

fn inspect_frame(path: &Path) -> Result<CandidateFrame> {
    let extension =
        extension_of(path).ok_or_else(|| CoreError::Unsupported(path.display().to_string()))?;
    let original_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| CoreError::Unsupported("文件名不是有效的 Unicode".into()))?
        .to_string();
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default();
    let (_, number) = split_frame_name(stem);
    let metadata = fs::metadata(path)?;
    let reader = ImageReader::open(path)?
        .with_guessed_format()
        .map_err(|err| CoreError::Image(err.to_string()))?;
    let (width, height) = reader
        .into_dimensions()
        .map_err(|err| CoreError::Image(format!("{}：{err}", path.display())))?;
    Ok(CandidateFrame {
        path: path.to_path_buf(),
        original_name,
        extension,
        number,
        width,
        height,
        byte_size: metadata.len(),
    })
}

/// Inspects dimensions and calculates blocking and warning issues for a group.
pub fn inspect_group(frames: &[CandidateFrame]) -> Vec<GroupIssue> {
    let mut issues = Vec::new();
    if frames
        .iter()
        .any(|frame| frame.width == 0 || frame.height == 0)
    {
        issues.push(GroupIssue::Unreadable("图片文件头无法解析".into()));
    }
    let mut numbers = BTreeMap::<u64, usize>::new();
    for frame in frames {
        if let Some(number) = frame.number {
            *numbers.entry(number).or_default() += 1;
        }
    }
    let duplicates = numbers
        .iter()
        .filter_map(|(number, count)| (*count > 1).then_some(*number))
        .collect::<Vec<_>>();
    if !duplicates.is_empty() {
        issues.push(GroupIssue::Duplicate(duplicates));
    }
    if let (Some(&min), Some(&max)) = (numbers.keys().next(), numbers.keys().next_back()) {
        if max - min <= 1_000_000 {
            let missing = (min..=max)
                .filter(|number| !numbers.contains_key(number))
                .collect::<Vec<_>>();
            if !missing.is_empty() {
                issues.push(GroupIssue::Missing(missing));
            }
        }
    }
    let formats = frames
        .iter()
        .map(|frame| frame.extension.as_str())
        .collect::<BTreeSet<_>>();
    if formats.len() > 1 {
        issues.push(GroupIssue::MixedFormats(
            formats.into_iter().map(str::to_string).collect(),
        ));
    }
    let dimensions = frames
        .iter()
        .map(|frame| format!("{}×{}", frame.width, frame.height))
        .collect::<BTreeSet<_>>();
    if dimensions.len() > 1 {
        issues.push(GroupIssue::MixedDimensions(
            dimensions.into_iter().collect(),
        ));
    }
    issues
}

/// Groups files by parent directory and normalized stem. Invalid headers become one-frame
/// groups with an `Unreadable` issue so that one bad file never hides the rest of a drop.
pub fn group_files(files: &[PathBuf]) -> Vec<ImportGroup> {
    let mut buckets: BTreeMap<(PathBuf, String), Vec<CandidateFrame>> = BTreeMap::new();
    let mut unreadable = Vec::new();
    for path in files {
        match inspect_frame(path) {
            Ok(frame) => {
                let parent = path.parent().unwrap_or_else(|| Path::new("")).to_path_buf();
                let stem = path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or_default();
                let (prefix, _) = split_frame_name(stem);
                let key_name = if prefix.is_empty() {
                    parent
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or("未命名特效")
                        .to_string()
                } else {
                    prefix
                };
                buckets.entry((parent, key_name)).or_default().push(frame);
            }
            Err(error) => {
                let parent = path.parent().unwrap_or_else(|| Path::new("")).to_path_buf();
                let original_name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("无法读取的文件")
                    .to_string();
                let stem = path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or_default();
                let (prefix, number) = split_frame_name(stem);
                let extension = extension_of(path).unwrap_or_else(|| "unknown".into());
                let mut group = ImportGroup {
                    name: if prefix.is_empty() {
                        original_name.clone()
                    } else {
                        prefix.clone()
                    },
                    source_directory: parent,
                    frames: vec![CandidateFrame {
                        path: path.clone(),
                        original_name: original_name.clone(),
                        extension,
                        number,
                        width: 0,
                        height: 0,
                        byte_size: fs::metadata(path).map(|m| m.len()).unwrap_or(0),
                    }],
                    issues: vec![GroupIssue::Unreadable(error.to_string())],
                };
                // Keep the concrete decoder error rather than replacing it with a generic issue.
                let _ = &mut group;
                unreadable.push(group);
            }
        }
    }
    let mut groups = buckets
        .into_iter()
        .map(|((directory, name), mut frames)| {
            frames.sort_by_key(frame_sort_key);
            let mut group = ImportGroup {
                name,
                source_directory: directory,
                frames,
                issues: Vec::new(),
            };
            group.refresh();
            group
        })
        .collect::<Vec<_>>();
    groups.extend(unreadable);
    groups.sort_by(|a, b| {
        a.source_directory
            .cmp(&b.source_directory)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_frame_names() {
        assert_eq!(split_frame_name("fire_0001"), ("fire".into(), Some(1)));
        assert_eq!(split_frame_name("火-12"), ("火".into(), Some(12)));
        assert_eq!(split_frame_name("glow.0003"), ("glow".into(), Some(3)));
        assert_eq!(split_frame_name("single"), ("single".into(), None));
    }

    #[test]
    fn reports_missing_numbers_without_inventing_frames() {
        let frame = |number, name: &str| CandidateFrame {
            path: PathBuf::from(name),
            original_name: name.into(),
            extension: "png".into(),
            number: Some(number),
            width: 10,
            height: 10,
            byte_size: 1,
        };
        let issues = inspect_group(&[frame(1, "a"), frame(3, "b")]);
        assert_eq!(issues, vec![GroupIssue::Missing(vec![2])]);
    }

    #[test]
    fn duplicates_and_mixed_sources_are_blocking() {
        let frame = |number, extension: &str, width| CandidateFrame {
            path: PathBuf::from(format!("{number}.{extension}")),
            original_name: format!("{number}.{extension}"),
            extension: extension.into(),
            number: Some(number),
            width,
            height: 10,
            byte_size: 1,
        };
        let issues = inspect_group(&[
            frame(1, "png", 10),
            frame(1, "jpeg", 12),
            frame(2, "png", 10),
        ]);
        assert!(
            issues
                .iter()
                .any(|issue| matches!(issue, GroupIssue::Duplicate(_)))
        );
        assert!(
            issues
                .iter()
                .any(|issue| matches!(issue, GroupIssue::MixedFormats(_)))
        );
        assert!(
            issues
                .iter()
                .any(|issue| matches!(issue, GroupIssue::MixedDimensions(_)))
        );
        assert!(issues.iter().any(GroupIssue::is_blocking));
    }
}
