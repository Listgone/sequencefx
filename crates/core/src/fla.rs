use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::{CoreError, Result};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedFlaAction {
    pub symbol_name: String,
    pub action_name: String,
    pub subtype: String,
    pub frame_count: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedFla {
    pub project_name: String,
    pub character_name: String,
    pub actions: Vec<ParsedFlaAction>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedExpressionItem {
    pub symbol_name: String,
    pub display_name: String,
    pub subtype: String,
    pub frame_count: u32,
    pub suggested: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedExpressionPack {
    pub name: String,
    pub items: Vec<ParsedExpressionItem>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParsedCompositionKeyframe {
    pub frame_index: u32,
    pub above_count: u32,
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub tx: f64,
    pub ty: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParsedCompositionTemplate {
    pub action_symbol: String,
    pub placeholder_symbol: String,
    pub frame_count: u32,
    pub keyframes: Vec<ParsedCompositionKeyframe>,
}

pub fn parse_fla(path: &Path) -> Result<ParsedFla> {
    let file = File::open(path)?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|error| CoreError::Fla(error.to_string()))?;
    let symbol_names = archive
        .file_names()
        .filter(|name| name.starts_with("LIBRARY/") && name.ends_with(".xml"))
        .map(str::to_string)
        .collect::<Vec<_>>();
    let mut symbols = Vec::new();
    for name in symbol_names {
        let mut xml = String::new();
        archive
            .by_name(&name)
            .map_err(|error| CoreError::Fla(error.to_string()))?
            .read_to_string(&mut xml)?;
        let document =
            roxmltree::Document::parse(&xml).map_err(|error| CoreError::Fla(error.to_string()))?;
        let root = document.root_element();
        if root.tag_name().name() != "DOMSymbolItem" {
            continue;
        }
        let Some(symbol_name) = root.attribute("name") else {
            continue;
        };
        // Role-action candidates must declare a reusable timeline symbol type. Legacy
        // expression assets such as “表情101” may omit symbolType and are placeholders, not
        // actions; the expression scanner below intentionally accepts those defaults.
        let symbol_type = root.attribute("symbolType").unwrap_or("");
        if !matches!(symbol_type, "graphic" | "movie clip") {
            continue;
        }
        let mut total_frames = 1u32;
        for layer in root
            .descendants()
            .filter(|node| node.tag_name().name() == "DOMLayer")
        {
            let mut layer_end = 0u32;
            for frame in layer
                .descendants()
                .filter(|node| node.tag_name().name() == "DOMFrame")
            {
                let index = frame
                    .attribute("index")
                    .and_then(|value| value.parse::<u32>().ok())
                    .unwrap_or(0);
                let duration = frame
                    .attribute("duration")
                    .and_then(|value| value.parse::<u32>().ok())
                    .unwrap_or(1);
                layer_end = layer_end.max(index.saturating_add(duration));
            }
            total_frames = total_frames.max(layer_end.max(1));
        }
        symbols.push((symbol_name.to_string(), total_frames));
    }
    if symbols.is_empty() {
        return Err(CoreError::Fla(
            "FLA 中没有可索引的图形或影片剪辑元件。".into(),
        ));
    }

    let common_prefix = common_prefix(symbols.iter().map(|(name, _)| name.as_str()));
    let prefix_trimmed =
        common_prefix.trim_end_matches(|ch: char| matches!(ch, '-' | '_' | '·' | ' ' | '　'));
    let actions = symbols
        .into_iter()
        .map(|(symbol_name, frame_count)| {
            let action_name = if prefix_trimmed.is_empty() {
                symbol_name.clone()
            } else if symbol_name == prefix_trimmed {
                "基础动作".to_string()
            } else {
                let suffix = symbol_name
                    .strip_prefix(prefix_trimmed)
                    .unwrap_or(&symbol_name)
                    .trim_matches(|ch: char| matches!(ch, '-' | '_' | '·' | ' ' | '　'));
                if suffix.is_empty() {
                    symbol_name.clone()
                } else {
                    suffix.to_string()
                }
            };
            ParsedFlaAction {
                symbol_name,
                action_name,
                subtype: if frame_count > 1 {
                    "dynamic_action".into()
                } else {
                    "static_action".into()
                },
                frame_count,
            }
        })
        .collect();

    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("FLA 角色")
        .to_string();
    let character_name = ["人物-", "人物图-", "角色-"]
        .iter()
        .find_map(|prefix| stem.strip_prefix(prefix))
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(&stem)
        .to_string();
    Ok(ParsedFla {
        project_name: stem,
        character_name,
        actions,
    })
}

pub fn parse_expression_pack(path: &Path) -> Result<ParsedExpressionPack> {
    let file = File::open(path)?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|error| CoreError::Fla(error.to_string()))?;
    let symbol_names = archive
        .file_names()
        .filter(|name| name.starts_with("LIBRARY/") && name.ends_with(".xml"))
        .map(str::to_string)
        .collect::<Vec<_>>();
    let mut items = Vec::new();
    for name in symbol_names {
        let mut xml = String::new();
        archive
            .by_name(&name)
            .map_err(|error| CoreError::Fla(error.to_string()))?
            .read_to_string(&mut xml)?;
        let document =
            roxmltree::Document::parse(&xml).map_err(|error| CoreError::Fla(error.to_string()))?;
        let root = document.root_element();
        if root.tag_name().name() != "DOMSymbolItem" {
            continue;
        }
        let Some(symbol_name) = root.attribute("name") else {
            continue;
        };
        if !matches!(
            root.attribute("symbolType").unwrap_or("graphic"),
            "graphic" | "movie clip"
        ) {
            continue;
        }
        let mut total_frames = 1u32;
        for layer in root
            .descendants()
            .filter(|node| node.tag_name().name() == "DOMLayer")
        {
            let mut layer_end = 0u32;
            for frame in layer
                .descendants()
                .filter(|node| node.tag_name().name() == "DOMFrame")
            {
                let index = frame
                    .attribute("index")
                    .and_then(|value| value.parse::<u32>().ok())
                    .unwrap_or(0);
                let duration = frame
                    .attribute("duration")
                    .and_then(|value| value.parse::<u32>().ok())
                    .unwrap_or(1);
                layer_end = layer_end.max(index.saturating_add(duration));
            }
            total_frames = total_frames.max(layer_end.max(1));
        }
        let display_name = symbol_name
            .rsplit('/')
            .next()
            .unwrap_or(symbol_name)
            .trim()
            .to_string();
        let suggested = is_recognizable_expression(symbol_name, &display_name);
        items.push(ParsedExpressionItem {
            symbol_name: symbol_name.to_string(),
            display_name,
            subtype: if total_frames > 1 {
                "dynamic_action".into()
            } else {
                "static_action".into()
            },
            frame_count: total_frames,
            suggested,
        });
    }
    if items.is_empty() {
        return Err(CoreError::Fla("FLA 中没有可加入表情库的图形元件。".into()));
    }
    Ok(ParsedExpressionPack {
        name: path
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or("表情包")
            .to_string(),
        items,
    })
}

/// Keeps only symbols that a creator can identify and use as a facial expression.
///
/// Animate packs often contain helper components, generic numbered drawings, mouth-only
/// variants, and decorative overlays. Those remain read-only entries in the source FLA but
/// must not enter preview or character-composition queues as if they were expressions.
pub fn is_recognizable_expression(symbol_name: &str, display_name: &str) -> bool {
    let display = display_name.trim();
    if display.is_empty()
        || display.starts_with("元件")
        || display.starts_with("淘宝")
        || symbol_name.starts_with("重复项目文件夹/")
    {
        return false;
    }

    let compact = display
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect::<String>();
    if compact.is_empty() || compact.chars().all(|character| character.is_numeric()) {
        return false;
    }

    let generic_number = |prefix: &str| {
        compact.strip_prefix(prefix).is_some_and(|suffix| {
            suffix
                .chars()
                .all(|character| character.is_ascii_digit() || matches!(character, '_' | '-'))
        })
    };
    if generic_number("表情") || generic_number("讲话") {
        return false;
    }

    let without_number = compact.trim_end_matches(|character: char| {
        character.is_ascii_digit() || matches!(character, '_' | '-')
    });
    !matches!(
        without_number,
        "眼泪" | "泪水" | "泪滴" | "泪珠" | "眼泪水" | "大锤"
    )
}

/// Reads a pre-arranged Animate composition master without modifying its FLA.
pub fn parse_composition_template(
    path: &Path,
    action_symbol: &str,
    placeholder_symbol: &str,
) -> Result<ParsedCompositionTemplate> {
    let xml = read_symbol_xml(path, action_symbol)?;
    let document =
        roxmltree::Document::parse(&xml).map_err(|error| CoreError::Fla(error.to_string()))?;
    let root = document.root_element();
    let mut frame_count = 1u32;
    let mut keyframes = Vec::new();
    for layer in root
        .descendants()
        .filter(|node| node.tag_name().name() == "DOMLayer")
    {
        let mut layer_end = 0u32;
        for frame in layer
            .children()
            .filter(|node| node.tag_name().name() == "frames")
            .flat_map(|frames| frames.children())
            .filter(|node| node.tag_name().name() == "DOMFrame")
        {
            let index = number_attribute(frame, "index").unwrap_or(0.0).max(0.0) as u32;
            let duration = number_attribute(frame, "duration").unwrap_or(1.0).max(1.0) as u32;
            layer_end = layer_end.max(index.saturating_add(duration));
            let Some(elements) = frame
                .children()
                .find(|node| node.tag_name().name() == "elements")
            else {
                continue;
            };
            let children = elements
                .children()
                .filter(roxmltree::Node::is_element)
                .collect::<Vec<_>>();
            let Some(position) = children.iter().position(|element| {
                element.tag_name().name() == "DOMSymbolInstance"
                    && element.attribute("libraryItemName") == Some(placeholder_symbol)
            }) else {
                continue;
            };
            let matrix = children[position]
                .descendants()
                .find(|node| node.tag_name().name() == "Matrix");
            keyframes.push(ParsedCompositionKeyframe {
                frame_index: index,
                above_count: children.len().saturating_sub(position + 1) as u32,
                a: matrix
                    .and_then(|node| number_attribute(node, "a"))
                    .unwrap_or(1.0),
                b: matrix
                    .and_then(|node| number_attribute(node, "b"))
                    .unwrap_or(0.0),
                c: matrix
                    .and_then(|node| number_attribute(node, "c"))
                    .unwrap_or(0.0),
                d: matrix
                    .and_then(|node| number_attribute(node, "d"))
                    .unwrap_or(1.0),
                tx: matrix
                    .and_then(|node| number_attribute(node, "tx"))
                    .unwrap_or(0.0),
                ty: matrix
                    .and_then(|node| number_attribute(node, "ty"))
                    .unwrap_or(0.0),
            });
        }
        frame_count = frame_count.max(layer_end.max(1));
    }
    if keyframes.is_empty() {
        return Err(CoreError::Fla(format!(
            "动作“{action_symbol}”中没有找到占位表情“{placeholder_symbol}”。"
        )));
    }
    Ok(ParsedCompositionTemplate {
        action_symbol: action_symbol.to_string(),
        placeholder_symbol: placeholder_symbol.to_string(),
        frame_count,
        keyframes,
    })
}

/// Lists symbol instances nested directly inside one action symbol.
pub fn action_symbol_references(path: &Path, action_symbol: &str) -> Result<Vec<String>> {
    let xml = read_symbol_xml(path, action_symbol)?;
    let document =
        roxmltree::Document::parse(&xml).map_err(|error| CoreError::Fla(error.to_string()))?;
    let mut names = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for instance in document
        .descendants()
        .filter(|node| node.tag_name().name() == "DOMSymbolInstance")
    {
        let Some(name) = instance.attribute("libraryItemName") else {
            continue;
        };
        if name != action_symbol && seen.insert(name) {
            names.push(name.to_string());
        }
    }
    Ok(names)
}

fn read_symbol_xml(path: &Path, symbol_name: &str) -> Result<String> {
    let file = File::open(path)?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|error| CoreError::Fla(error.to_string()))?;
    let names = archive
        .file_names()
        .filter(|name| name.starts_with("LIBRARY/") && name.ends_with(".xml"))
        .map(str::to_string)
        .collect::<Vec<_>>();
    for name in names {
        let mut xml = String::new();
        archive
            .by_name(&name)
            .map_err(|error| CoreError::Fla(error.to_string()))?
            .read_to_string(&mut xml)?;
        let document =
            roxmltree::Document::parse(&xml).map_err(|error| CoreError::Fla(error.to_string()))?;
        let root = document.root_element();
        if root.tag_name().name() == "DOMSymbolItem" && root.attribute("name") == Some(symbol_name)
        {
            return Ok(xml);
        }
    }
    Err(CoreError::Fla(format!("FLA 中没有符号“{symbol_name}”。")))
}

fn number_attribute(node: roxmltree::Node<'_, '_>, name: &str) -> Option<f64> {
    node.attribute(name)?.parse::<f64>().ok()
}

fn common_prefix<'a>(mut values: impl Iterator<Item = &'a str>) -> String {
    let Some(first) = values.next() else {
        return String::new();
    };
    let mut prefix = first.chars().collect::<Vec<_>>();
    for value in values {
        let chars = value.chars().collect::<Vec<_>>();
        let common = prefix
            .iter()
            .zip(chars.iter())
            .take_while(|(left, right)| left == right)
            .count();
        prefix.truncate(common);
        if prefix.is_empty() {
            break;
        }
    }
    prefix.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::{common_prefix, is_recognizable_expression, parse_expression_pack, parse_fla};
    use std::path::Path;

    #[test]
    fn finds_shared_action_prefix() {
        assert_eq!(
            common_prefix(["未来原始人", "未来原始人-蹲下", "未来原始人-打坐"].into_iter()),
            "未来原始人"
        );
    }

    #[test]
    fn indexes_supplied_sample_when_configured() {
        let Ok(path) = std::env::var("SEQUENCEFX_FLA_SAMPLE") else {
            return;
        };
        let parsed = parse_fla(Path::new(&path)).unwrap();
        assert_eq!(parsed.character_name, "黑袍");
        assert_eq!(parsed.actions.len(), 3);
        assert_eq!(parsed.actions[0].action_name, "基础动作");
        assert_eq!(parsed.actions[1].action_name, "蹲下");
        assert_eq!(parsed.actions[2].action_name, "打坐");
        assert!(parsed.actions.iter().all(|action| action.frame_count >= 1));
    }

    #[test]
    fn scans_supplied_expression_pack_when_configured() {
        let Ok(path) = std::env::var("SEQUENCEFX_EXPRESSION_SAMPLE") else {
            return;
        };
        let parsed = parse_expression_pack(Path::new(&path)).unwrap();
        assert_eq!(parsed.items.len(), 20);
        assert_eq!(
            parsed.items.iter().filter(|item| item.suggested).count(),
            19
        );
        assert!(parsed.items.iter().any(|item| item.display_name == "开心"));
        assert!(
            parsed
                .items
                .iter()
                .any(|item| item.display_name == "表情" && !item.suggested)
        );
    }

    #[test]
    fn rejects_numbered_generic_mouth_and_accessory_only_symbols() {
        for (symbol, display) in [
            ("1", "1"),
            ("7", "7"),
            ("表情101", "表情101"),
            ("表情/讲话3", "讲话3"),
            ("女性表情包/眼泪1", "眼泪1"),
            ("女性表情包/眼泪5", "眼泪5"),
            ("表情/大锤", "大锤"),
            ("元件 1", "元件 1"),
            ("重复项目文件夹/开心", "开心"),
            ("淘宝&#061懒人动画素材库0254", "淘宝&#061懒人动画素材库0254"),
        ] {
            assert!(
                !is_recognizable_expression(symbol, display),
                "应排除：{symbol}"
            );
        }
        for (symbol, display) in [
            ("表情/大笑", "大笑"),
            ("规则怪谈-阴沉-动&#032", "规则怪谈-阴沉-动&#032"),
            ("男 表情 愤怒2", "男 表情 愤怒2"),
            ("猫眼 生气", "猫眼 生气"),
            ("流汗紧张", "流汗紧张"),
            ("哭泣", "哭泣"),
        ] {
            assert!(
                is_recognizable_expression(symbol, display),
                "应保留：{symbol}"
            );
        }
    }
}
