//! 模板读到的 `asset`：由文件行算出，只放模板读的那几样。
//!
//! 结构按合同：`{ id, kind, name, extension, size, modifiedAt, rating, tags, progress, fields }`，
//! `fields` 只有该类型在 `libraryKind.fields` 里声明的字段。`_image` 归宿主，`AssetImage` 用它找缩略图。

use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use nana_ui_template::DataPath;
use serde_json::{Map, Value, json};

use super::super::files::FileRow;
use super::super::files_view::PreviewLook;

/// 模板读素材的哪些内容。`data`、`config` 不在这里。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::shell) struct Reads {
    /// `asset` 下面的键。
    parts: Vec<String>,
    /// `asset.fields` 下面的键。
    fields: Vec<String>,
    /// 整个读走了 `asset` 或 `asset.fields`，要给全部声明过的字段。
    all_fields: bool,
}

impl Reads {
    pub(super) fn of(paths: &[DataPath]) -> Self {
        let mut reads = Self::default();
        let assets = paths
            .iter()
            .map(DataPath::segments)
            .filter(|segments| segments.first().is_some_and(|name| name == "asset"));
        for segments in assets {
            match segments {
                [_] => {
                    reads.all_fields = true;
                    let whole = ["id", "kind", "name", "extension", "size", "modifiedAt"]
                        .into_iter()
                        .chain(["rating", "tags", "progress", "fields", "_image"]);
                    whole.for_each(|part| push(&mut reads.parts, part));
                }
                [_, part, rest @ ..] => {
                    push(&mut reads.parts, part);
                    match (part.as_str(), rest) {
                        ("fields", [field, ..]) => push(&mut reads.fields, field),
                        ("fields", []) => reads.all_fields = true,
                        _ => {}
                    }
                }
                [] => {}
            }
        }
        reads
    }

    /// 按名字读的字段。
    pub(super) fn fields(&self) -> impl Iterator<Item = &str> {
        self.fields.iter().map(String::as_str)
    }

    /// 只按名字读字段，别的都不读。
    pub(super) fn only_fields(&self) -> bool {
        !self.all_fields && self.parts.iter().all(|part| part == "fields")
    }

    /// 把模板读的内容算进指纹，它们没变时卡片沿用上一份。名字、大小、时间和缩略图别处已经算过。
    pub(in crate::shell) fn hash(&self, row: &FileRow, hasher: &mut impl Hasher) {
        row.asset_kind.hash(hasher);
        row.tags.hash(hasher);
        row.size_bytes.hash(hasher);
        if self.all_fields {
            for (key, value) in &row.metadata {
                key.hash(hasher);
                value.hash(hasher);
            }
            return;
        }
        for key in self.fields().chain(["rating", "progressPercent"]) {
            row.metadata.get(key).hash(hasher);
        }
    }

    /// 给模板的数据。`declared` 是这种类型声明过的字段，`metadata` 是列表元数据，叠上已经读回的详情。
    pub(super) fn data(
        &self,
        row: &FileRow,
        declared: &[String],
        overlay: Option<&BTreeMap<String, Value>>,
    ) -> Arc<Value> {
        let field = |key: &str| {
            overlay
                .and_then(|overlay| overlay.get(key))
                .or_else(|| row.metadata.get(key))
                .cloned()
                .unwrap_or(Value::Null)
        };
        let mut asset = Map::new();
        for part in &self.parts {
            let value = match part.as_str() {
                "id" => json!(row.asset_id),
                "kind" => json!(row.asset_kind),
                "name" => json!(row.display_title()),
                "extension" => json!(row.extension),
                "size" => json!(row.size_bytes),
                "modifiedAt" => json!(row.modified_at),
                "rating" => field("rating"),
                "tags" => json!(row.tags),
                "progress" => field("progressPercent"),
                "_image" => PreviewLook::of(row).to_value(),
                "fields" => Value::Object(
                    declared
                        .iter()
                        .filter(|key| self.all_fields || self.fields.contains(key))
                        .map(|key| (key.clone(), field(key)))
                        .filter(|(_, value)| !value.is_null())
                        .collect(),
                ),
                _ => continue,
            };
            asset.insert(part.clone(), value);
        }
        Arc::new(json!({ "asset": asset }))
    }
}

fn push(list: &mut Vec<String>, value: &str) {
    if !list.iter().any(|known| known == value) {
        list.push(value.to_string());
    }
}
