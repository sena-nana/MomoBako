//! 资源库类型插件声明的字段怎么用到文件列表上：列表多出哪几列，能多按哪几个字段排。
//!
//! 插件在 `contributes.libraryKind` 里声明 `fields` 和 `sortFields`。类型是每个素材自己的属性
//! （后端给的 `assetKind`），同一个目录里可以混着几种，所以每种类型只看自己的素材填了哪些字段。

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::field_labels::present_value;
use super::files::FileRow;
use crate::backend::services::repository::PluginManifest;

/// 只看前面这么多个文件，几千个文件的目录不用每次全扫。
const SAMPLE: usize = 200;
/// 列表最多多出几列。
const MAX_COLUMNS: usize = 4;
/// 每种资源库的文件都有、或者列表别处已经写着的字段：不单独成列。
const COMMON: &[&str] = &[
    "libraryKind",
    "manualGroup",
    "folderLevels",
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

/// 按目录里各素材的类型，给出有值的字段。
///
/// 算法：抽样文件按 `assetKind` 分堆，每堆收集有值的键；素材多的类型排在前面，一样多按插件列表的先后。
/// 依次取各类型声明过、自己那堆里有值的字段，几种类型都有的只出现一次；列最多取
/// [`MAX_COLUMNS`] 个，排序字段全要。没有类型的素材和停用插件的类型不参与。
pub(super) fn library_fields<'a>(
    plugins: &[PluginManifest],
    rows: impl IntoIterator<Item = &'a FileRow>,
) -> LibraryFields {
    let mut present: BTreeMap<&str, (usize, BTreeSet<&str>)> = BTreeMap::new();
    for row in rows
        .into_iter()
        .filter(|row| row.kind != "directory")
        .take(SAMPLE)
    {
        let Some(kind) = row.asset_kind.as_deref() else {
            continue;
        };
        let (count, filled) = present.entry(kind).or_default();
        *count += 1;
        for (key, value) in &row.metadata {
            if !filled.contains(key.as_str()) && present_value(value) {
                filled.insert(key.as_str());
            }
        }
    }
    let mut kinds = plugins
        .iter()
        .filter(|plugin| plugin.enabled)
        .filter_map(|plugin| plugin.contributes.get("libraryKind"))
        .filter_map(|kind| Some((kind, present.get(kind.get("id")?.as_str()?)?)))
        .collect::<Vec<_>>();
    kinds.sort_by_key(|(_, (count, _))| std::cmp::Reverse(*count));
    let mut fields = LibraryFields::default();
    for (kind, (_, filled)) in kinds {
        let own = keys(kind, "fields").filter(|key| !COMMON.contains(key));
        push_new(&mut fields.columns, own, filled);
        push_new(&mut fields.sorts, keys(kind, "sortFields"), filled);
    }
    fields.columns.truncate(MAX_COLUMNS);
    fields
}

/// 把有值、还没列出的字段接在后面。
fn push_new<'a>(
    target: &mut Vec<String>,
    keys: impl Iterator<Item = &'a str>,
    filled: &BTreeSet<&str>,
) {
    for key in keys.filter(|key| filled.contains(key)) {
        if !target.iter().any(|known| known == key) {
            target.push(key.to_string());
        }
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
