//! 库类型搜索快捷方式。
//!
//! 写了什么、按什么筛和排都由插件在清单里声明，没有筛选内容的跳过。
//! 当前文件或搜索结果里有这种类型的条目时才显示。

use crate::backend::services::repository::{Condition, PluginManifest, SearchSort};

use super::conditions::fields;

/// 更多条件上的一个库类型快捷方式。
#[derive(Clone, Debug, PartialEq)]
pub struct SearchShortcut {
    pub id: String,
    pub label: String,
    pub conditions: Vec<Condition>,
    pub sort: Vec<SearchSort>,
    /// 贡献它的 `libraryExtension.libraryKind`，用来判断条目是否属于这个库类型。
    pub library_kind: String,
    /// 贡献它的插件，和 id 一起区分同名快捷方式。
    pub plugin_id: String,
}

/// 从已启用插件的 `libraryExtension.searchShortcuts` 收集快捷方式。
pub fn shortcuts_from_plugins(plugins: &[PluginManifest]) -> Vec<SearchShortcut> {
    let mut shortcuts = Vec::new();
    for plugin in plugins {
        if !plugin.enabled || matches!(plugin.status.as_str(), "disabled" | "unavailable" | "error")
        {
            continue;
        }
        let Some(extension) = plugin.contributes.get("libraryExtension") else {
            continue;
        };
        let kind = extension
            .get("libraryKind")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let Some(list) = extension
            .get("searchShortcuts")
            .and_then(|value| value.as_array())
        else {
            continue;
        };
        for item in list {
            match parse_shortcut(kind, item) {
                Some(mut shortcut) => {
                    shortcut.plugin_id = plugin.plugin_id.clone();
                    shortcuts.push(shortcut);
                }
                None => eprintln!("Nana 库类型快捷方式缺少筛选：{} / {kind}", plugin.plugin_id),
            }
        }
    }
    shortcuts
}

fn parse_shortcut(kind: &str, item: &serde_json::Value) -> Option<SearchShortcut> {
    let id = text(item, "id")?;
    let label = text(item, "label").unwrap_or_else(|| id.clone());
    let written = text(item, "metadataFilters").or_else(|| text(item, "metadata"))?;
    let conditions = written.lines().filter_map(condition).collect::<Vec<_>>();
    if conditions.is_empty() {
        return None;
    }
    let sort = item.get("sort").and_then(|sort| {
        let direction = text(sort, "direction").filter(|direction| direction == "desc");
        Some(SearchSort {
            field: text(sort, "field")?,
            direction: direction.unwrap_or_else(|| "asc".into()),
        })
    });
    Some(SearchShortcut {
        id,
        label,
        conditions,
        sort: sort.into_iter().collect(),
        library_kind: kind.to_string(),
        plugin_id: String::new(),
    })
}

/// 清单里的一行「字段=值」。
fn condition(line: &str) -> Option<Condition> {
    let (field, value) = line.split_once('=')?;
    let (field, value) = (field.trim(), value.trim());
    let field = if field == "libraryKind" {
        fields::KIND
    } else {
        field
    };
    (!field.is_empty() && !value.is_empty())
        .then(|| Condition::field(field, "is", vec![value.to_string()]))
}

fn text(value: &serde_json::Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(|item| item.as_str())
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plugin(shortcuts: serde_json::Value) -> PluginManifest {
        PluginManifest {
            plugin_id: "momobako.library.asmr".into(),
            package_format_version: None,
            package_hash: None,
            provenance: None,
            trust_level: None,
            deployment: None,
            target_triple: None,
            legacy_plugin_ids: Vec::new(),
            name: "ASMR".into(),
            version: "0.2.0".into(),
            r#type: None,
            kind: "asmr".into(),
            category: "library-kind".into(),
            description: String::new(),
            capabilities: Vec::new(),
            enabled: true,
            sdk: "backend".into(),
            entry: serde_json::Value::Null,
            contributes: serde_json::json!({
                "libraryExtension": { "libraryKind": "asmr", "searchShortcuts": shortcuts }
            }),
            source: "builtin".into(),
            runtime: "manifest-only".into(),
            permissions: Vec::new(),
            requires: Vec::new(),
            optional: Vec::new(),
            compat: Default::default(),
            status: "ready".into(),
            dependency_status: Default::default(),
            disable_reason: None,
            degraded: false,
            degradation_reason: None,
            archive_path: None,
        }
    }

    /// 自带的 ASMR 清单四条都写全了；只写名字的没有筛选内容，跳过。
    #[test]
    fn the_bundled_shortcuts_are_complete() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../External/Plugins/library-asmr/manifest.json"
        );
        let text = std::fs::read_to_string(path).expect("清单");
        let manifest: PluginManifest = serde_json::from_str(&text).expect("清单 JSON");
        let shortcuts = shortcuts_from_plugins(&[manifest, plugin(serde_json::json!(["works"]))]);
        assert_eq!(shortcuts.len(), 4);
        assert_eq!(shortcuts[0].label, "ASMR 作品");
        let asmr = Condition::field("asset.kind", "is", vec!["asmr".to_string()]);
        assert_eq!(shortcuts[0].conditions, [asmr]);
        assert_eq!(shortcuts[0].sort[0].field, "metadata.workId");
        assert_eq!(shortcuts[0].library_kind, "asmr");
        assert_eq!(shortcuts[0].plugin_id, "momobako.library.asmr");
        assert_eq!(shortcuts[2].sort[0].direction, "desc");
        assert_eq!(shortcuts[3].sort[0].field, "random");
    }

    #[test]
    fn object_shortcuts_keep_their_filters() {
        let shortcuts = shortcuts_from_plugins(&[plugin(serde_json::json!([{
            "id": "circle",
            "label": "社团",
            "metadataFilters": "libraryKind=asmr\ncircle=test",
            "sort": { "field": "metadata.circle", "direction": "desc" }
        }]))]);
        assert_eq!(shortcuts.len(), 1);
        assert_eq!(shortcuts[0].conditions.len(), 2);
        let circle = Condition::field("circle", "is", vec!["test".to_string()]);
        assert_eq!(shortcuts[0].conditions[1], circle);
        assert_eq!(shortcuts[0].sort[0].direction, "desc");
    }
}
