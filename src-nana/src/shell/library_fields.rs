//! 资源库类型插件声明的字段怎么用到文件列表上：列表多出哪几列，能多按哪几个字段排。
//!
//! 插件在 `contributes.libraryKind` 里声明 `fields` 和 `sortFields`。资源库自己不记类型，
//! 所以按目录里的文件认：哪一种类型的字段填得最多就用哪一种。

use std::collections::BTreeSet;

use serde_json::Value;

use super::field_labels::present_value;
use super::files::FileRow;
use crate::backend::services::repository::PluginManifest;

/// 只看前面这么多个文件，几千个文件的目录不用每次全扫。
const SAMPLE: usize = 200;
/// 列表最多多出几列。
const MAX_COLUMNS: usize = 4;
/// 每种资源库的文件都有、或者列表别处已经写着的字段：不用来认类型，也不单独成列。
const COMMON: &[&str] = &[
    "libraryKind",
    "entryType",
    "title",
    "trackTitle",
    "comment",
    "note",
    "link",
    "tagGroups",
    "rating",
    "favorite",
    "type",
    "color",
    "addedToLibraryAt",
    "originalSizeBytes",
    "createdAt",
    "updatedAt",
    "fileCreatedAt",
    "fileModifiedAt",
    "thumbnailPalette",
    "palette",
    "cover",
    "coverArt",
    "lyrics",
];

/// 这个目录用得上的资源库类型字段。都按插件声明的先后。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct LibraryFields {
    /// 列表多出的列。
    pub columns: Vec<String>,
    /// 能多按哪些字段排。
    pub sorts: Vec<String>,
}

/// 按目录里的文件认资源库类型，给出有值的字段。
///
/// 算法：先收集抽样文件里有值的键；每种启用的类型数一数自己声明的专有字段有几个在里面，取最多的，
/// 一样多取插件列表里靠前的；一个都没有就没有类型。元数据写明了 `libraryKind` 的文件，
/// 那种类型直接胜出。
pub(super) fn library_fields<'a>(
    plugins: &[PluginManifest],
    rows: impl IntoIterator<Item = &'a FileRow>,
) -> LibraryFields {
    let mut present = BTreeSet::new();
    let mut stated = None;
    for row in rows
        .into_iter()
        .filter(|row| row.kind != "directory")
        .take(SAMPLE)
    {
        stated = stated.or_else(|| row.metadata.get("libraryKind").and_then(Value::as_str));
        for (key, value) in &row.metadata {
            if !present.contains(key.as_str()) && present_value(value) {
                present.insert(key.as_str());
            }
        }
    }
    let own = |key: &&str| !COMMON.contains(key) && present.contains(key);
    let mut best: Option<(usize, &Value)> = None;
    for kind in plugins
        .iter()
        .filter(|plugin| plugin.enabled)
        .filter_map(|plugin| plugin.contributes.get("libraryKind"))
    {
        let score = if stated.is_some() && kind.get("id").and_then(Value::as_str) == stated {
            usize::MAX
        } else {
            keys(kind, "fields").filter(own).count()
        };
        if score > best.map_or(0, |(score, _)| score) {
            best = Some((score, kind));
        }
    }
    let Some((_, kind)) = best else {
        return LibraryFields::default();
    };
    LibraryFields {
        columns: keys(kind, "fields")
            .filter(own)
            .take(MAX_COLUMNS)
            .map(str::to_string)
            .collect(),
        sorts: keys(kind, "sortFields")
            .filter(|key| present.contains(key))
            .map(str::to_string)
            .collect(),
    }
}

fn keys<'a>(kind: &'a Value, list: &str) -> impl Iterator<Item = &'a str> + use<'a> {
    kind.get(list)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

#[cfg(test)]
mod tests;
