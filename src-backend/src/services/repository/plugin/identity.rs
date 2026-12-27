//! 插件编号和旧编号（`legacyPluginIds`）归谁。
//!
//! 资源库、设置和调用都按编号找插件，旧编号会换成现在的编号再找。所以一个编号只能认一个插件：官方的前缀不给用户装的
//! 插件用，旧编号也不能指着别的插件。

use std::collections::BTreeSet;

use super::*;

/// 官方插件用的前缀。
const RESERVED_PREFIXES: [&str; 2] = ["momobako.", "builtin."];

/// 不是随附的插件，编号和旧编号都不能用官方的前缀。安装时查，直接放进插件目录的读清单时也查。
pub(in super::super) fn refuse_reserved_ids(manifest: &PluginManifest) -> Result<(), String> {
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
        .find_map(|id| Some((installed.manifest(&id)?, id)));
    let Some((owner, id)) = taken else {
        return Ok(());
    };
    // 安装不会顺手换掉别的包，换了编号的新版本要用户先删掉旧的。
    let replaces = owner.plugin_id == id && owner.provenance.as_deref() == Some("user-installed");
    let reason = match replaces {
        true => format!(
            "它是已经安装的「{}」。如果这是换了编号的新版本，先在插件管理里删掉「{0}」再安装；资源库会认到新插件，设置要重新填。\
             有资源库在用它时删不掉，先对那些资源库选「只删除记录」，装好以后再加回来",
            owner.name
        ),
        false => "已经是别的插件的编号".to_string(),
    };
    Err(refused(&manifest.plugin_id, &id, &reason))
}

/// 去掉认不清的旧编号：和一个插件的编号一样的不要；几个插件都写了的给随附的那个，都不是随附的就谁也不给。
///
/// 安装时已经挡过，这里管的是直接放进插件目录的。从清单里去掉，界面和依赖检查看到的也一样。
pub(in super::super) fn drop_contested_aliases(manifests: &mut [DiscoveredPluginManifest]) {
    let ids = manifests.iter().map(|one| one.manifest.plugin_id.clone());
    let ids = ids.collect::<BTreeSet<_>>();
    // 随附的插件和别的分开记，前一份有的就不看后一份。
    let mut claims = BTreeMap::<String, [BTreeSet<String>; 2]>::new();
    for one in manifests.iter() {
        let bundled = one.manifest.provenance.as_deref() == Some("bundled");
        for alias in plugin_legacy_ids(&one.manifest) {
            let owners = claims.entry(alias.trim().to_string()).or_default();
            owners[usize::from(!bundled)].insert(one.manifest.plugin_id.clone());
        }
    }
    let owner = |alias: &str| {
        let owners = claims.get(alias)?.iter().find(|ids| !ids.is_empty())?;
        owners.first().filter(|_| owners.len() == 1)
    };
    for one in manifests {
        let manifest = &mut one.manifest;
        let plugin_id = manifest.plugin_id.clone();
        let clear = |alias: &String| {
            let alias = alias.trim();
            if alias == plugin_id {
                return false;
            }
            if !ids.contains(alias) && owner(alias) == Some(&plugin_id) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bundled_plugin_keeps_its_old_id() {
        let plugin = |id: &str, provenance: &str| {
            let mut manifest = broken_plugin_manifest(Path::new(id), "");
            manifest.plugin_id = id.to_string();
            manifest.provenance = Some(provenance.to_string());
            manifest.legacy_plugin_ids = vec!["old".to_string()];
            DiscoveredPluginManifest {
                manifest,
                archive_path: PathBuf::new(),
                manifest_prefix: String::new(),
            }
        };
        let kept = |mut manifests: Vec<DiscoveredPluginManifest>| {
            drop_contested_aliases(&mut manifests);
            manifests
                .into_iter()
                .filter(|one| !one.manifest.legacy_plugin_ids.is_empty())
                .map(|one| one.manifest.plugin_id)
                .collect::<Vec<_>>()
        };
        let user = || plugin("user.a", "user-installed");
        let loose = || plugin("user.b", "legacy");
        let bundled = || plugin("momobako.c", "bundled");
        assert_eq!(kept(vec![user(), loose(), bundled()]), ["momobako.c"]);
        assert_eq!(kept(vec![user(), loose()]), Vec::<String>::new());
        assert_eq!(kept(vec![user()]), ["user.a"]);
    }
}
