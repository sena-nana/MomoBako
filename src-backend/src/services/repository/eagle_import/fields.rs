//! Eagle 的 JSON 字段换成这边的写法：文字、数字、时间、颜色，和一件素材要保留下来的元数据。

use super::super::*;
use super::plan::warning;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use time::PrimitiveDateTime;

const EAGLE_CREATED_TIME_METADATA_KEYS: &[(&str, &str)] = &[
    ("btime", "fileCreatedAt"),
    ("createdAt", "fileCreatedAt"),
    ("birthtime", "fileCreatedAt"),
];

const EAGLE_NUMERIC_METADATA_KEYS: &[(&str, &str)] = &[
    ("width", "width"),
    ("height", "height"),
    ("size", "originalSizeBytes"),
];

pub(super) fn build_preserved_metadata(
    asset_id: &str,
    info_dir: &Path,
    asset_metadata: &serde_json::Map<String, Value>,
    mtime_json: &Value,
    warnings: &mut Vec<EagleLibraryImportWarning>,
) -> BTreeMap<String, Value> {
    let mut preserved = BTreeMap::new();
    if let Some(link) = asset_metadata
        .get("url")
        .and_then(normalize_non_empty_string)
    {
        preserved.insert("link".to_string(), Value::String(link));
    }
    for (source_key, target_key) in [("importedAt", "addedToLibraryAt")]
        .into_iter()
        .chain(EAGLE_CREATED_TIME_METADATA_KEYS.iter().copied())
    {
        if preserved.contains_key(target_key) || !asset_metadata.contains_key(source_key) {
            continue;
        }
        if let Some(timestamp) = normalize_eagle_datetime(
            asset_metadata.get(source_key),
            asset_id,
            source_key,
            warnings,
        ) {
            preserved.insert(target_key.to_string(), Value::String(timestamp));
        }
    }
    let mtime_value = lookup_mtime_value(mtime_json, asset_id, info_dir);
    for (source_key, value) in [
        ("modifiedAt", asset_metadata.get("modifiedAt").cloned()),
        ("mtime", mtime_value),
    ] {
        let Some(value) = value else {
            continue;
        };
        if let Some(timestamp) =
            normalize_eagle_datetime(Some(&value), asset_id, source_key, warnings)
        {
            preserved.insert("fileModifiedAt".to_string(), Value::String(timestamp));
            break;
        }
    }
    // 评分在 Eagle 里叫 `star`，有的导出写成 `rating`；没评过的不写。
    let mut stars = ["star", "rating"].into_iter().filter_map(|key| {
        let stars = asset_metadata.get(key)?.as_f64()?;
        (1.0..=5.0).contains(&stars).then(|| stars.round() as u64)
    });
    if let Some(stars) = stars.next() {
        preserved.insert("rating".to_string(), Value::from(stars));
    }
    for (source_key, target_key) in EAGLE_NUMERIC_METADATA_KEYS {
        if let Some(number) = asset_metadata
            .get(*source_key)
            .and_then(normalize_non_negative_number)
        {
            preserved.insert(target_key.to_string(), number);
        } else if asset_metadata.contains_key(*source_key) {
            warnings.push(
                warning("invalidEagleMetadataField")
                    .with_asset_id(asset_id)
                    .with_field(source_key)
                    .with_reason("expected a non-negative number")
                    .into(),
            );
        }
    }
    preserved
}

pub(super) fn dedupe_preserve_order(values: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut result = Vec::new();
    for value in values {
        if seen.insert(value.clone()) {
            result.push(value);
        }
    }
    result
}

pub(super) fn normalize_non_empty_string(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

pub(super) fn normalize_text_values(value: Option<&Value>) -> Vec<String> {
    flatten_scalar_values(value)
        .into_iter()
        .filter_map(|item| match item {
            Value::String(text) => Some(text.trim().to_string()),
            Value::Number(number) => Some(number.to_string()),
            _ => None,
        })
        .filter(|value| !value.is_empty())
        .collect()
}

fn flatten_scalar_values(value: Option<&Value>) -> Vec<Value> {
    let Some(value) = value else {
        return Vec::new();
    };
    match value {
        Value::Array(items) => items
            .iter()
            .flat_map(|item| flatten_scalar_values(Some(item)))
            .collect(),
        Value::Object(map) => {
            for key in ["id", "name", "value", "text"] {
                if let Some(value) = map.get(key) {
                    return flatten_scalar_values(Some(value));
                }
            }
            Vec::new()
        }
        _ => vec![value.clone()],
    }
}

pub(super) fn normalize_non_negative_number(value: &Value) -> Option<Value> {
    if let Some(number) = value.as_i64() {
        return (number >= 0).then(|| Value::Number(number.into()));
    }
    if let Some(number) = value.as_u64() {
        return Some(Value::Number(number.into()));
    }
    if let Some(number) = value.as_f64() {
        return (number >= 0.0).then(|| serde_json::json!(number));
    }
    if let Some(text) = value.as_str() {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Ok(number) = trimmed.parse::<i64>() {
            return (number >= 0).then(|| Value::Number(number.into()));
        }
        if let Ok(number) = trimmed.parse::<f64>() {
            return (number >= 0.0).then(|| serde_json::json!(number));
        }
    }
    None
}

pub(super) fn normalize_eagle_palette(value: Option<&Value>) -> Vec<String> {
    let Some(Value::Array(items)) = value else {
        return Vec::new();
    };
    let mut colors = Vec::new();
    for item in items {
        let color_value = item
            .as_object()
            .and_then(|entry| entry.get("color"))
            .unwrap_or(item);
        if let Some(color) = normalize_hex_color(color_value) {
            if !colors.contains(&color) {
                colors.push(color);
            }
            if colors.len() == 5 {
                break;
            }
        }
    }
    colors
}

/// 一种颜色写成 `#RRGGBB`。Eagle 的色板写的是红绿蓝三个数，也认十六进制的写法。
fn normalize_hex_color(value: &Value) -> Option<String> {
    if let Value::Array(channels) = value {
        let channel = |value: &Value| u8::try_from(value.as_u64()?).ok();
        let channels = channels.iter().map(channel).collect::<Option<Vec<_>>>()?;
        let [r, g, b] = <[u8; 3]>::try_from(channels).ok()?;
        return Some(format!("#{r:02X}{g:02X}{b:02X}"));
    }
    let mut color = value.as_str()?.trim().trim_start_matches('#').to_string();
    if color.len() == 3 && color.chars().all(|ch| ch.is_ascii_hexdigit()) {
        color = color.chars().flat_map(|ch| [ch, ch]).collect();
    }
    if color.len() != 6 || !color.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("#{}", color.to_ascii_uppercase()))
}

fn lookup_mtime_value(mtime_json: &Value, asset_id: &str, info_dir: &Path) -> Option<Value> {
    let source = mtime_json.as_object()?;
    for key in [
        asset_id,
        info_dir
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or(""),
        info_dir
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or(""),
    ] {
        let value = source.get(key)?;
        if let Some(map) = value.as_object() {
            for nested_key in ["modifiedAt", "mtime", "time", "value"] {
                if let Some(nested) = map.get(nested_key) {
                    return Some(nested.clone());
                }
            }
            return None;
        }
        return Some(value.clone());
    }
    None
}

fn normalize_eagle_datetime(
    value: Option<&Value>,
    asset_id: &str,
    source_key: &str,
    warnings: &mut Vec<EagleLibraryImportWarning>,
) -> Option<String> {
    let normalized = value.and_then(parse_eagle_datetime);
    if normalized.is_some() {
        return normalized;
    }
    warnings.push(
        warning("invalidEagleMetadataField")
            .with_asset_id(asset_id)
            .with_field(source_key)
            .with_reason("expected RFC3339 or Unix timestamp seconds/milliseconds")
            .into(),
    );
    None
}

fn parse_eagle_datetime(value: &Value) -> Option<String> {
    if value.is_null() || value.is_boolean() {
        return None;
    }
    if let Some(number) = value.as_f64() {
        return rfc3339_from_eagle_timestamp(number);
    }
    let text = value.as_str()?.trim().to_string();
    if text.is_empty() {
        return None;
    }
    if let Ok(number) = text.parse::<f64>() {
        return rfc3339_from_eagle_timestamp(number);
    }
    OffsetDateTime::parse(
        &text.replace('Z', "+00:00"),
        &time::format_description::well_known::Iso8601::DEFAULT,
    )
    .ok()
    .or_else(|| {
        PrimitiveDateTime::parse(
            &text,
            &time::macros::format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]"),
        )
        .ok()
        .map(|value: PrimitiveDateTime| value.assume_utc())
    })
    .map(|value| value.format(&Rfc3339).unwrap_or_else(|_| now_rfc3339()))
}

fn rfc3339_from_eagle_timestamp(value: f64) -> Option<String> {
    if value <= 0.0 {
        return None;
    }
    let seconds = if value.abs() > 10_000_000_000.0 {
        value / 1000.0
    } else {
        value
    };
    OffsetDateTime::from_unix_timestamp(seconds as i64)
        .ok()
        .and_then(|value| value.format(&Rfc3339).ok())
}

pub(super) fn first_non_empty_string(
    map: &serde_json::Map<String, Value>,
    keys: &[&str],
) -> Option<String> {
    keys.iter()
        .filter_map(|key| map.get(*key))
        .find_map(normalize_non_empty_string)
}
