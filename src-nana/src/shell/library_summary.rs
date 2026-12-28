//! 文件卡片标题下的一行摘要，写哪几个字段由资源库类型插件在 `contributes.libraryKind.summary` 里声明。
//!
//! 类型是每个素材自己的属性，混放时各写各的；没有声明的类型没有这一行。

use std::collections::BTreeMap;

use serde_json::Value;

use super::field_labels::field_text;
use super::files::FileRow;
use super::playback_progress::listening_status;
use crate::backend::services::repository::PluginManifest;

/// 各类型声明的摘要字段，停用的插件不算。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Summaries(BTreeMap<String, Vec<String>>);

impl Summaries {
    pub(super) fn of(plugins: &[PluginManifest]) -> Self {
        let mut summaries = BTreeMap::new();
        for plugin in plugins.iter().filter(|plugin| plugin.enabled) {
            let Some(kind) = plugin.contributes.get("libraryKind") else {
                continue;
            };
            let (Some(id), Some(summary)) = (kind["id"].as_str(), kind.get("summary")) else {
                continue;
            };
            match serde_json::from_value(summary.clone()) {
                Ok(fields) => {
                    summaries.entry(id.to_string()).or_insert(fields);
                }
                Err(error) => {
                    eprintln!("Nana 资源库类型 {id} 的 summary 不是字段名列表，不画摘要：{error}")
                }
            }
        }
        Self(summaries)
    }

    /// 这一类有没有摘要。内容还没读到时先给它留一行，读到以后卡片不变高。
    pub(super) fn declares(&self, row: &FileRow) -> bool {
        let kind = row.asset_kind.as_ref();
        kind.is_some_and(|kind| self.0.contains_key(kind))
    }

    /// 一个文件的摘要，填了的字段用「 · 」连起来；它的类型没有声明时是空串。
    ///
    /// 收听状态按播放进度换算，没放过的用用户自己标的。
    pub(super) fn line(&self, row: &FileRow) -> String {
        let fields = row
            .asset_kind
            .as_ref()
            .filter(|_| row.kind != "directory")
            .and_then(|kind| self.0.get(kind));
        fields
            .into_iter()
            .flatten()
            .map(|key| match key.as_str() {
                "listeningStatus" => field_text(key, &listening_status(&row.metadata).into()),
                _ => field_text(key, row.metadata.get(key).unwrap_or(&Value::Null)),
            })
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

#[cfg(test)]
mod tests;
