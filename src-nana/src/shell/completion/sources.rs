//! 能按编号查这种素材的来源：启用的插件在 `contributes.provider` 里声明 `domain`（库类型）和 `lookup.action`。

use serde_json::Value;

use crate::backend::services::repository::PluginManifest;

/// 一个来源。编号怎么写、从哪几个字段取都由插件声明。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Source {
    pub plugin_id: String,
    pub action: String,
    /// 给用户看的名字。
    pub label: String,
    /// 它交回的候选写的 `source`。
    pub name: String,
    /// 编号的样子，写在空着的输入框里。
    pub example: String,
    /// 文件上可能已经有编号的字段，先列的优先。
    pub id_fields: Vec<String>,
}

/// 管这种素材的来源。先后照库插件 `optional` 里列的，没列的在后面，按插件清单的先后。
pub(super) fn sources(plugins: &[PluginManifest], kind: Option<&str>) -> Vec<Source> {
    let Some(kind) = kind else {
        return Vec::new();
    };
    let preferred = plugins
        .iter()
        .find(|plugin| {
            plugin
                .contributes
                .pointer("/libraryKind/id")
                .and_then(Value::as_str)
                == Some(kind)
        })
        .map(|plugin| plugin.optional.as_slice())
        .unwrap_or_default();
    let mut found: Vec<Source> = plugins
        .iter()
        .filter(|plugin| {
            plugin.enabled
                && plugin.runtime != "manifest-only"
                && !matches!(plugin.status.as_str(), "disabled" | "unavailable" | "error")
        })
        .filter_map(|plugin| read(plugin, kind))
        .collect();
    found.sort_by_key(|source| {
        preferred
            .iter()
            .position(|id| *id == source.plugin_id)
            .unwrap_or(usize::MAX)
    });
    found
}

fn read(plugin: &PluginManifest, kind: &str) -> Option<Source> {
    let provider = plugin.contributes.get("provider")?;
    let lookup = provider.get("lookup")?;
    let text = |value: &Value, key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
    };
    if text(provider, "domain")? != kind {
        return None;
    }
    Some(Source {
        plugin_id: plugin.plugin_id.clone(),
        action: text(lookup, "action")?,
        label: text(provider, "label").unwrap_or_else(|| plugin.name.clone()),
        name: text(provider, "source").unwrap_or_default(),
        example: text(lookup, "example").unwrap_or_default(),
        id_fields: lookup
            .get("idFields")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
    })
}
