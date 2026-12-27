//! 插件编号和旧编号（`legacyPluginIds`）归谁。
//!
//! 资源库、设置和调用都按编号找插件，旧编号会换成现在的编号再找。所以一个编号只能认一个插件：官方的前缀不给用户装的
//! 插件用，旧编号也不能指着别的插件。

use std::collections::BTreeSet;

use super::*;

/// 官方插件用的前缀。
const RESERVED_PREFIXES: [&str; 2] = ["momobako.", "builtin."];

/// 用户安装的插件，编号和旧编号都不能用官方的前缀。
pub(super) fn refuse_reserved_ids(manifest: &PluginManifest) -> Result<(), String> {
    let mut ids = plugin_legacy_ids(manifest);
    ids.push(manifest.plugin_id.clone());
    let reserved = ids.iter().find(|id| {
        let id = id.trim().to_lowercase();
        RESERVED_PREFIXES
            .iter()
            .any(|prefix| id.starts_with(prefix))
    });
    match reserved {
        Some(id) => Err(refused(
            &manifest.plugin_id,
            id,
            "momobako. 和 builtin. 开头的编号留给官方插件",
        )),
        None => Ok(()),
    }
}

/// 要安装的插件，编号和旧编号都不能已经有主。编号本身由安装流程先查过。
pub(super) fn refuse_taken_aliases(
    manifest: &PluginManifest,
    installed: &PluginCatalog,
) -> Result<(), String> {
    let taken = plugin_legacy_ids(manifest)
        .into_iter()
        .find(|id| installed.manifest(id).is_some());
    match taken {
        Some(id) => Err(refused(&manifest.plugin_id, &id, "已经是别的插件的编号")),
        None => Ok(()),
    }
}

/// 去掉认不清的旧编号：和一个插件的编号一样的，或者几个插件都写了的，谁也不给。
///
/// 安装时已经挡过，这里管的是直接放进插件目录的。从清单里去掉，界面和依赖检查看到的也一样。
pub(in super::super) fn drop_contested_aliases(manifests: &mut [DiscoveredPluginManifest]) {
    let ids = manifests.iter().map(|one| one.manifest.plugin_id.clone());
    let ids = ids.collect::<BTreeSet<_>>();
    let mut claims = BTreeMap::<String, BTreeSet<String>>::new();
    for one in manifests.iter() {
        for alias in plugin_legacy_ids(&one.manifest) {
            let owners = claims.entry(alias.trim().to_string()).or_default();
            owners.insert(one.manifest.plugin_id.clone());
        }
    }
    for one in manifests {
        let manifest = &mut one.manifest;
        let plugin_id = manifest.plugin_id.clone();
        let clear = |alias: &String| {
            let alias = alias.trim();
            if alias == plugin_id {
                return false;
            }
            if !ids.contains(alias) && claims.get(alias).is_some_and(|owners| owners.len() == 1) {
                return true;
            }
            refused(&plugin_id, alias, "别的插件也用了，这个旧编号不生效");
            false
        };
        let aliases = plugin_legacy_ids(manifest)
            .into_iter()
            .filter(clear)
            .collect::<Vec<_>>();
        manifest.legacy_plugin_ids = aliases.clone();
        manifest.compat.legacy_plugin_ids = aliases;
    }
}

fn refused(plugin_id: &str, id: &str, reason: &str) -> String {
    crate::app_log!(
        "warn",
        "plugin.runtime",
        "pluginIdRefused",
        "插件的编号或旧编号不能用。",
        serde_json::json!({ "pluginId": plugin_id, "id": id, "reason": reason })
    );
    format!("插件 {plugin_id} 不能用编号 {id}：{reason}")
}
