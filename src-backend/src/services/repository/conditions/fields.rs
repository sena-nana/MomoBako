//! 字段目录：每个字段从哪里取值、是什么类型。全程序只有这一处。
//!
//! `asset.`、`media.`、`progress.` 开头的是宿主自己的字段，不在目录里的就是认不出；
//! 其余一律是元数据的键，插件和用户都能加，没有值时算「不是」而不是「不知道」。

use super::super::field_values::split_field;
use super::super::progress::StoredProgress;
use super::*;

/// 字段的类型，决定能用哪些比较。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum FieldType {
    /// 文字，一个字段可以有几个值。
    Text,
    Number,
    Time,
    Folder,
    Color,
    /// 名字、路径、状态、标签和全部元数据合在一起。
    Everything,
    /// 元数据的键，值是什么类型看写进去的内容。
    Open,
}

/// 宿主自己的、在一件素材上有取值的字段。索引照这份存；和 [`field_type`] 的一致由测试守着。
pub(in super::super) const HOST_FIELDS: [&str; 14] = [
    "asset.name",
    "asset.path",
    "asset.extension",
    "asset.status",
    "asset.kind",
    "media.shape",
    "progress.status",
    "tags",
    "asset.sizeBytes",
    "progress.percent",
    "media.ratio",
    "asset.addedAt",
    "asset.modifiedAt",
    "progress.lastOpenedAt",
];

/// 字段是什么类型；认不出时没有。
pub(in super::super) fn field_type(field: &str) -> Option<FieldType> {
    Some(match field {
        "asset.text" => FieldType::Everything,
        "asset.name" | "asset.path" | "asset.extension" | "asset.status" | "asset.kind"
        | "media.shape" | "progress.status" | "tags" => FieldType::Text,
        "asset.sizeBytes" | "progress.percent" | "media.ratio" => FieldType::Number,
        "asset.addedAt" | "asset.modifiedAt" | "progress.lastOpenedAt" => FieldType::Time,
        "asset.folder" => FieldType::Folder,
        "media.color" => FieldType::Color,
        _ => {
            let (key, _) = split_field(field);
            let host = ["asset.", "media.", "progress."]
                .iter()
                .any(|prefix| key.starts_with(prefix));
            if host || key.trim().is_empty() {
                return None;
            }
            FieldType::Open
        }
    })
}

/// 正在判断的一件素材。
pub(in super::super) struct Subject<'a> {
    pub(in super::super) repo_name: &'a str,
    pub(in super::super) asset: &'a AssetSummary,
    pub(in super::super) metadata: &'a BTreeMap<String, serde_json::Value>,
    pub(in super::super) kind: Option<&'a str>,
    pub(in super::super) progress: Option<&'a StoredProgress>,
    /// 这类素材的宽高写在哪两个元数据字段。
    pub(in super::super) dimensions: (&'a str, &'a str),
}

impl Subject<'_> {
    /// 合在一起搜的文字，已经转成小写。
    pub(in super::super) fn everything(&self) -> String {
        let asset = self.asset;
        let mut text = [
            self.repo_name,
            &asset.filename,
            &asset.path,
            &asset.status,
            &asset.tags.join(" "),
        ]
        .join(" ");
        for (key, value) in self.metadata {
            text.push_str(&format!(" {key} {}", json_value_to_search_text(value)));
        }
        text.to_lowercase()
    }

    /// 宿主字段的值；元数据的键直接取元数据。没有值时是空的。
    pub(in super::super) fn values(&self, field: &str) -> Vec<serde_json::Value> {
        use serde_json::json;
        let asset = self.asset;
        let progress = self.progress.and_then(StoredProgress::current);
        let one = |value: Option<serde_json::Value>| value.into_iter().collect::<Vec<_>>();
        match field {
            "asset.name" => vec![json!(asset.filename)],
            "asset.path" | "asset.folder" => vec![json!(asset.path)],
            "asset.extension" => vec![json!(asset.extension.to_lowercase())],
            "asset.status" => vec![json!(asset.status)],
            "asset.kind" => one(self.kind.map(|kind| json!(kind))),
            "asset.sizeBytes" => vec![json!(asset.size_bytes)],
            "asset.modifiedAt" => vec![json!(asset.modified_at)],
            "asset.addedAt" => one(asset.added_to_library_at.as_ref().map(|at| json!(at))),
            "tags" => asset.tags.iter().map(|tag| json!(tag)).collect(),
            "progress.status" => one(progress.map(|progress| json!(progress.status))),
            "progress.percent" => one(progress.map(|progress| json!(progress.percent))),
            "progress.lastOpenedAt" => one(progress.map(|progress| json!(progress.last_opened_at))),
            "media.ratio" => one(self.ratio().map(|ratio| json!(ratio))),
            "media.shape" => self
                .ratio()
                .map(shapes)
                .unwrap_or_default()
                .into_iter()
                .map(|shape| json!(shape))
                .collect(),
            key => match self.metadata.get(key) {
                None | Some(serde_json::Value::Null) => Vec::new(),
                Some(serde_json::Value::Array(items)) => items.clone(),
                Some(value) => vec![value.clone()],
            },
        }
    }

    /// 宽除以高。
    pub(in super::super) fn ratio(&self) -> Option<f64> {
        let side = |key: &str| {
            self.metadata
                .get(key)
                .and_then(json_value_to_f64)
                .filter(|side| *side > 0.0)
        };
        Some(side(self.dimensions.0)? / side(self.dimensions.1)?)
    }
}

/// 形状。很宽或很高的同时算横图或竖图。
fn shapes(ratio: f64) -> Vec<&'static str> {
    let mut shapes = vec![match ratio {
        ratio if ratio > 1.05 => "landscape",
        ratio if ratio < 0.95 => "portrait",
        _ => "square",
    }];
    if !(0.5..=2.0).contains(&ratio) {
        shapes.push("panorama");
    }
    shapes
}
