//! 墙上卡片的角标写什么，由资源库类型插件在 `contributes.libraryKind.badge` 里声明：
//! 设计稿写几个画板，游戏写在不在玩，便携软件写便携版。
//!
//! 声明是一列候选，取第一条说得出话的。没有声明的类型没有角标。

use std::collections::BTreeMap;

use serde_json::Value;

use super::field_labels::field_text;
use super::files::FileRow;
use crate::backend::services::repository::PluginManifest;

/// 一条候选。
#[derive(Clone, Debug, Default)]
struct Badge {
    field: String,
    /// 接在值后面的量词。值是 1 或更小时不用说。
    suffix: String,
    /// 只有这几个值才写。
    only: Vec<String>,
}

impl Badge {
    fn parse(value: &Value) -> Option<Self> {
        let only = value.get("only").and_then(Value::as_array);
        let only = only.into_iter().flatten().filter_map(Value::as_str);
        Some(Self {
            field: value.get("field")?.as_str()?.to_string(),
            suffix: value["suffix"].as_str().unwrap_or_default().to_string(),
            only: only.map(str::to_string).collect(),
        })
    }
}

/// 各类型声明的角标，停用的插件不算。
#[derive(Clone, Debug, Default)]
pub(super) struct Badges(BTreeMap<String, Vec<Badge>>);

impl Badges {
    pub(super) fn of(plugins: &[PluginManifest]) -> Self {
        let mut badges = BTreeMap::new();
        for plugin in plugins.iter().filter(|plugin| plugin.enabled) {
            let Some(kind) = plugin.contributes.get("libraryKind") else {
                continue;
            };
            let (Some(id), Some(badge)) = (kind["id"].as_str(), kind.get("badge")) else {
                continue;
            };
            let list = badge.as_array().into_iter().flatten();
            let list = list.filter_map(Badge::parse).collect::<Vec<_>>();
            if badge.as_array().is_none_or(|all| all.len() != list.len()) {
                eprintln!("Nana 资源库类型 {id} 的 badge 有写错的，那几条不画");
            }
            badges.entry(id.to_string()).or_insert(list);
        }
        Self(badges)
    }

    /// 这个文件的角标，没有要说的时是空串。
    pub(super) fn line(&self, row: &FileRow) -> String {
        let kind = row.asset_kind.as_ref().filter(|_| row.kind != "directory");
        let badges = kind.and_then(|kind| self.0.get(kind));
        let mut texts = badges.into_iter().flatten().filter_map(|badge| {
            let value = row.metadata.get(&badge.field)?;
            let text = field_text(&badge.field, value).trim().to_string();
            let few = !badge.suffix.is_empty() && value.as_f64().is_some_and(|count| count <= 1.0);
            let other = !badge.only.is_empty() && !badge.only.contains(&text);
            (!text.is_empty() && !few && !other).then(|| format!("{text}{}", badge.suffix))
        });
        texts.next().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::shell::preview_fixture::{Meta, row};

    fn plugin(name: &str) -> PluginManifest {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../External/Plugins");
        let text = std::fs::read_to_string(format!("{folder}/{name}/manifest.json"));
        serde_json::from_str(&text.expect("清单")).expect("清单 JSON")
    }

    #[test]
    fn each_kind_says_its_own_thing() {
        let badges =
            Badges::of(&["library-design", "library-game", "library-software"].map(plugin));
        let line = |kind: &str, metadata: Value| {
            let metadata: Meta = serde_json::from_value(metadata).expect("元数据");
            let mut row = row("a.bin", &metadata);
            row.asset_kind = Some(kind.into());
            badges.line(&row)
        };
        assert_eq!(line("design", json!({ "artboards": 6 })), "6 个画板");
        assert_eq!(line("design", json!({ "artboards": 1 })), "");
        assert_eq!(line("game", json!({ "playStatus": "玩完了" })), "玩完了");
        assert_eq!(
            line("software", json!({ "installerType": "便携版" })),
            "便携版"
        );
        assert_eq!(line("software", json!({ "installerType": "MSI" })), "");
        assert_eq!(line("image", json!({ "artboards": 6 })), "");
    }
}
