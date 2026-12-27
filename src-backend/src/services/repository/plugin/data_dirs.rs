//! 插件设置与数据目录。

use super::*;

pub(super) fn plugin_settings_path(service_root: &Path) -> PathBuf {
    service_root.join("plugin-state.json")
}

pub(in super::super) fn broken_plugin_manifest(archive_path: &Path, error: &str) -> PluginManifest {
    let file_stem = archive_path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("broken-plugin");
    PluginManifest {
        plugin_id: format!("broken.{}", slugify_ascii_component(file_stem)),
        package_format_version: None,
        package_hash: None,
        provenance: Some("legacy".to_string()),
        trust_level: Some("legacy".to_string()),
        deployment: Some("manifest".to_string()),
        target_triple: None,
        legacy_plugin_ids: Vec::new(),
        name: format!("Broken Plugin ({file_stem})"),
        version: "0.0.0".to_string(),
        r#type: Some(PluginTypeDefinition {
            layer: "integration-capability-hook".to_string(),
            kind: "broken".to_string(),
        }),
        kind: "broken".to_string(),
        category: "service".to_string(),
        description: format!("Failed to read plugin archive: {error}"),
        capabilities: Vec::new(),
        enabled: false,
        sdk: "backend".to_string(),
        entry: serde_json::json!({}),
        contributes: serde_json::json!({}),
        source: "user".to_string(),
        runtime: "manifest-only".to_string(),
        permissions: Vec::new(),
        requires: Vec::new(),
        optional: Vec::new(),
        compat: PluginCompat {
            sdk_version: PLUGIN_SDK_VERSION.to_string(),
            legacy_plugin_ids: Vec::new(),
        },
        status: "error".to_string(),
        dependency_status: PluginDependencyStatus::default(),
        disable_reason: Some("插件清单读取失败。".to_string()),
        degraded: false,
        degradation_reason: None,
        archive_path: Some(archive_path.to_string_lossy().to_string()),
    }
}

pub(crate) fn runtime_plugins_dir(service_root: &Path) -> PathBuf {
    service_root.join("plugins")
}

pub(crate) fn plugin_data_root_dir(service_root: &Path) -> PathBuf {
    service_root.join("plugin-data")
}

pub(crate) fn plugin_data_dir(service_root: &Path, plugin_id: &str) -> PathBuf {
    plugin_data_root_dir(service_root).join(plugin_data_dir_name(plugin_id))
}

/// 将旧 Source 的运行目录迁至新 ID；旧 Library 数据目录不会被删除或改名。
pub(in super::super) fn migrate_builtin_plugin_data_dirs(
    service_root: &Path,
) -> Result<(), String> {
    let legacy = plugin_data_dir(service_root, LEGACY_NETEASE_CLOUD_MUSIC_PLUGIN_ID);
    if !legacy.is_dir() {
        return Ok(());
    }
    let current = plugin_data_dir(service_root, NETEASE_CLOUD_MUSIC_PLUGIN_ID);
    if !current.exists() {
        fs::rename(&legacy, &current).map_err(io_error)?;
        return Ok(());
    }
    copy_missing_plugin_data(&legacy, &current)
}

/// 合并旧目录中尚未迁移的运行文件；新 ID 下已有文件始终优先。
pub(super) fn copy_missing_plugin_data(source: &Path, destination: &Path) -> Result<(), String> {
    fs::create_dir_all(destination).map_err(io_error)?;
    for entry in fs::read_dir(source).map_err(io_error)? {
        let entry = entry.map_err(io_error)?;
        let file_type = entry.file_type().map_err(io_error)?;
        let target = destination.join(entry.file_name());
        if file_type.is_dir() {
            copy_missing_plugin_data(&entry.path(), &target)?;
        } else if file_type.is_file() && !target.exists() {
            fs::copy(entry.path(), target).map_err(io_error)?;
        }
    }
    Ok(())
}

pub(super) fn plugin_data_dir_name(plugin_id: &str) -> String {
    let slug = slugify_ascii_component(plugin_id);
    if slug.is_empty() {
        format!("plugin-{}", hash_text_sha256(plugin_id))
    } else {
        slug
    }
}

pub(in super::super) fn ensure_plugin_data_dir(
    service_root: &Path,
    plugin_id: &str,
) -> Result<PathBuf, String> {
    let data_dir = plugin_data_dir(service_root, plugin_id);
    fs::create_dir_all(&data_dir).map_err(io_error)?;
    Ok(data_dir)
}
