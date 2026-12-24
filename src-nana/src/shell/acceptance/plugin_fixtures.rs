//! 验收场景共用的插件和设置包夹具：真实插件清单、`get_cache_snapshot`、
//! `get_api_design_snapshot` 和 `get_external_api_connection_status` 应答。
//!
//! 产品启动结束时读一次设置包、插件列表换新后读一次播放器类型，底子（`shell/acceptance/base_scene.rs`）和
//! 管理面板的场景（`shell/acceptance/admin_scenes.rs`）都用这里的应答回答这两个请求。

use std::fs;
use std::path::PathBuf;

use serde_json::{Map, Value, json};

use crate::backend::services::repository::{
    ApiDesignSnapshot, CacheSnapshot, CacheUsage, PlaylistPlayerContribution, PluginManifest,
    PluginUiBundle, PluginUiItem,
};
use crate::backend::services::runtime::ExternalApiConnectionStatus;

use super::super::admin::AdminMessage;
use super::base_scene::NOW;

/// 读仓库自带的插件清单，按目录名排序（Vite `import.meta.glob` 的顺序），改成已启用、
/// 依赖就绪的内置插件。读不到或解析失败的清单记日志后跳过。
pub(super) fn bundled_plugins(keep: impl Fn(&str) -> bool) -> Vec<PluginManifest> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../External/Plugins");
    let mut manifests = match fs::read_dir(&root) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .map(|entry| entry.path().join("manifest.json"))
            .filter(|path| path.is_file())
            .collect::<Vec<_>>(),
        Err(error) => {
            eprintln!("Nana 验收读不到插件目录 {}：{error}", root.display());
            return Vec::new();
        }
    };
    manifests.sort();
    manifests
        .into_iter()
        .filter_map(|path| {
            let text = fs::read_to_string(&path)
                .map_err(|error| eprintln!("Nana 验收读不到插件清单 {}：{error}", path.display()))
                .ok()?;
            let mut manifest: Map<String, Value> = serde_json::from_str(&text)
                .map_err(|error| {
                    eprintln!("Nana 验收插件清单不是 JSON {}：{error}", path.display())
                })
                .ok()?;
            let plugin_id = manifest
                .get("pluginId")
                .and_then(Value::as_str)?
                .to_string();
            if !keep(&plugin_id) {
                return None;
            }
            mock_install(&mut manifest);
            serde_json::from_value(Value::Object(manifest))
                .map_err(|error| eprintln!("Nana 验收插件清单字段不全 {plugin_id}：{error}"))
                .ok()
        })
        .collect()
}

/// 这些插件自带的界面，模板读插件源码目录里的文件。读不到的记日志后跳过那个插件。
pub(super) fn ui_bundles(plugins: &[PluginManifest]) -> Vec<PluginUiBundle> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../External/Plugins");
    let load = |plugin: &PluginManifest| {
        let declared = plugin.contributes.get("ui")?.get("items")?.clone();
        let items = serde_json::from_value::<Vec<PluginUiItem>>(declared)
            .map_err(|error| error.to_string())
            .and_then(|items| {
                let folder = plugin.plugin_id.trim_start_matches("momobako.");
                let folder = root.join(folder.replace('.', "-"));
                let templates = items
                    .iter()
                    .map(|item| {
                        fs::read_to_string(folder.join(&item.entry))
                            .map(|text| (item.entry.clone(), text))
                            .map_err(|error| format!("{}：{error}", item.entry))
                    })
                    .collect::<Result<_, _>>()?;
                Ok((items, templates))
            });
        match items {
            Ok((items, templates)) => Some(PluginUiBundle {
                plugin_id: plugin.plugin_id.clone(),
                plugin_name: plugin.name.clone(),
                official: true,
                templates,
                items,
                ..PluginUiBundle::default()
            }),
            Err(error) => {
                eprintln!("Nana 验收读不到插件界面 {}：{error}", plugin.plugin_id);
                None
            }
        }
    };
    plugins.iter().filter_map(load).collect()
}

/// 插件清单里声明的播放器，按清单顺序。领域服务的 `list_playlist_players` 也从已启用插件的
/// `contributes.playlistPlayers` 取。字段不全的声明记日志后跳过。
pub(super) fn players_of(plugins: &[PluginManifest]) -> Vec<PlaylistPlayerContribution> {
    plugins
        .iter()
        .filter(|plugin| plugin.enabled)
        .filter_map(|plugin| plugin.contributes.get("playlistPlayers").cloned())
        .flat_map(|players| {
            match serde_json::from_value::<Vec<PlaylistPlayerContribution>>(players) {
                Ok(players) => players,
                Err(error) => {
                    eprintln!("Nana 验收播放器声明解析失败：{error}");
                    Vec::new()
                }
            }
        })
        .collect()
}

/// 一次读完设置包四份数据的应答。
pub(super) fn bundle_loaded(plugins: Vec<PluginManifest>) -> AdminMessage {
    bundle_with(Ok(plugins))
}

/// 插件目录读取失败的设置包：其它三份照常应答，但整批算失败，这三份也不写入。
pub(super) fn bundle_failed(error: &str) -> AdminMessage {
    bundle_with(Err(error.to_string()))
}

fn bundle_with(plugins: Result<Vec<PluginManifest>, String>) -> AdminMessage {
    AdminMessage::SettingsBundleLoaded {
        plugins,
        api: Ok(api_design()),
        external: Ok(external_status()),
    }
}

/// 把清单改成已启用、就绪、内置来源、依赖全部可用。
fn mock_install(manifest: &mut Map<String, Value>) {
    let version = manifest
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("0")
        .to_string();
    let dependencies = |key: &str| {
        manifest
            .get(key)
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|id| json!({ "pluginId": id, "name": null, "status": "ready", "enabled": true, "available": true }))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    let status = json!({
        "required": dependencies("requires"),
        "optional": dependencies("optional"),
        "missingRequired": [],
        "missingOptional": [],
        "disabledRequired": [],
        "disabledOptional": [],
    });
    manifest.insert("enabled".into(), Value::Bool(true));
    manifest.insert("status".into(), Value::String("ready".into()));
    manifest
        .entry("source")
        .or_insert_with(|| Value::String("builtin".into()));
    manifest.insert("provenance".into(), Value::String("bundled".into()));
    manifest.insert(
        "packageHash".into(),
        Value::String(format!("mock-{version}")),
    );
    manifest.insert("dependencyStatus".into(), status);
}

/// 夹具资源库的缓存占用：缩略图和 Office 预览两项。
pub(super) fn cache_snapshot(repo_id: &str) -> CacheSnapshot {
    let usage = |kind: &str, label: &str, files: u64, bytes: u64| CacheUsage {
        kind: kind.into(),
        label: label.into(),
        path: format!("D:/Library/.momo/{kind}"),
        files,
        bytes,
        modified_at: Some("2026-10-08T08:00:00Z".into()),
    };
    CacheSnapshot {
        repo_id: repo_id.into(),
        entries: vec![
            usage("thumbnails", "缩略图", 128, 6_291_456),
            usage("cache/office-preview", "Office 预览 PDF", 3, 1_572_864),
        ],
    }
}

pub(super) fn api_design() -> ApiDesignSnapshot {
    ApiDesignSnapshot {
        transport: "宿主进程内调用；外部客户端走本机回环 HTTP（/external/v1）".into(),
        endpoints: Vec::new(),
    }
}

pub(super) fn external_status() -> ExternalApiConnectionStatus {
    ExternalApiConnectionStatus {
        base_url: "http://127.0.0.1:41595".into(),
        token: "mock-token".into(),
        version: "0.1.0".into(),
        started_at: NOW.into(),
        ready: true,
        connection_file_path:
            "C:/Users/acceptance/AppData/Roaming/com.momobako.desktop/external-api.json".into(),
    }
}
