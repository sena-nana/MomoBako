//! 宿主启动后的通知：插件在清单 `contributes.hostStarted.method` 里写一个方法，宿主每次启动、插件加载好以后调用
//! 一次。用来收拾上一版留下的东西，不用等到有人用这个插件。宿主不按插件编号区别对待。

use super::*;
use std::collections::BTreeSet;

/// 逐个通知声明了的插件。一个失败只记日志，不影响别的。
pub(in super::super) fn notify_host_started(state: &RepositoryState) -> Result<(), String> {
    let catalog = plugin_catalog(&state.root);
    for (plugin_id, method) in host_started_calls(&state.list_plugins()?) {
        if let Err(error) = catalog.call(&plugin_id, &method, serde_json::json!({})) {
            crate::app_log!(
                "warn",
                "plugin.startup",
                "hostStartedFailed",
                "插件没有处理好宿主启动的通知。",
                serde_json::json!({ "pluginId": plugin_id, "method": method, "error": error })
            );
        }
    }
    Ok(())
}

/// 会收到通知的插件。它们自己停掉自己留下的辅助进程，宿主不去动。
pub(in super::super) fn plugins_told_at_start(
    state: &RepositoryState,
) -> Result<BTreeSet<String>, String> {
    let calls = host_started_calls(&state.list_plugins()?);
    Ok(calls.into_iter().map(|(plugin_id, _)| plugin_id).collect())
}

/// 要通知的插件和方法：启用、能调用，并且声明了方法。
fn host_started_calls(manifests: &[PluginManifest]) -> Vec<(String, String)> {
    manifests
        .iter()
        .filter(|manifest| manifest.enabled && manifest.status == "ready")
        .filter_map(|manifest| {
            let method = manifest.contributes.pointer("/hostStarted/method")?;
            let method = method.as_str()?.trim();
            (!method.is_empty()).then(|| (manifest.plugin_id.clone(), method.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_ready_plugins_that_ask_are_told() {
        let plugin = |id: &str, status: &str, enabled: bool, contributes: serde_json::Value| {
            let mut manifest = broken_plugin_manifest(Path::new(id), "");
            manifest.plugin_id = id.to_string();
            manifest.status = status.to_string();
            manifest.enabled = enabled;
            manifest.contributes = contributes;
            manifest
        };
        let asks = serde_json::json!({ "hostStarted": { "method": "demo.hostStarted" } });
        let calls = host_started_calls(&[
            plugin("user.asks", "ready", true, asks.clone()),
            plugin("user.off", "ready", false, asks.clone()),
            plugin("user.broken", "unavailable", true, asks),
            plugin("user.silent", "ready", true, serde_json::json!({})),
            plugin(
                "user.blank",
                "ready",
                true,
                serde_json::json!({ "hostStarted": { "method": " " } }),
            ),
        ]);
        assert_eq!(
            calls,
            [("user.asks".to_string(), "demo.hostStarted".to_string())]
        );
    }
}
