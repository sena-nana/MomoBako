//! Momo 插件目录、依赖状态与 Mutsuki 执行路由。

use super::plugin::{read_validated_v2_plugin_archive, sha256_path};
use super::*;

use crate::services::logging::write_log;
use crate::services::mutsuki_host;
use crate::services::plugin_error::{PluginCallError, PLUGIN_UNAVAILABLE, UI_INVALID_REQUEST};
use crate::services::plugin_permissions;

#[derive(Clone, Debug)]
pub(super) struct DiscoveredPluginManifest {
    pub(super) manifest: PluginManifest,
    pub(super) archive_path: PathBuf,
    pub(super) manifest_prefix: String,
}

#[derive(Clone)]
pub(super) struct PluginCatalogEntry {
    pub(super) manifest: PluginManifest,
    pub(super) archive_path: PathBuf,
    pub(super) manifest_prefix: String,
}

#[derive(Clone)]
pub(super) struct PluginCatalog {
    pub(super) registrations: BTreeMap<String, PluginCatalogEntry>,
    pub(super) legacy_ids: BTreeMap<String, String>,
    /// 启用的素材类型规则。随目录缓存，清单写坏时只在重新读目录时记一次日志。
    pub(super) asset_kinds: Arc<AssetKinds>,
}

/// 已由 Momo 完成目录发现、依赖解析和包定位的原生插件输入。
#[derive(Clone, Debug)]
pub(crate) struct NativePluginSpec {
    pub(crate) manifest: PluginManifest,
    pub(crate) archive_path: PathBuf,
    pub(crate) manifest_prefix: String,
    pub(crate) package_hash: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PluginSettings {
    pub(super) plugins: BTreeMap<String, PluginSettingsEntry>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PluginSettingsEntry {
    pub(super) enabled: Option<bool>,
}

impl PluginCatalog {
    pub(super) fn load(service_root: &Path) -> Self {
        let settings = load_plugin_settings(service_root).unwrap_or_default();
        let mut manifests = load_runtime_plugin_manifests(service_root);
        drop_contested_aliases(&mut manifests);
        let mut registrations = BTreeMap::new();
        let mut legacy_ids = BTreeMap::new();
        for discovered in manifests {
            let mut manifest = discovered.manifest;
            apply_plugin_settings(&mut manifest, &settings);
            for legacy_id in plugin_legacy_ids(&manifest) {
                legacy_ids.insert(legacy_id, manifest.plugin_id.clone());
            }
            registrations.insert(
                manifest.plugin_id.clone(),
                PluginCatalogEntry {
                    manifest,
                    archive_path: discovered.archive_path,
                    manifest_prefix: discovered.manifest_prefix,
                },
            );
        }

        let asset_kinds = Arc::new(AssetKinds::from_manifests(
            registrations.values().map(|entry| &entry.manifest),
        ));
        Self {
            registrations,
            legacy_ids,
            asset_kinds,
        }
    }

    pub(super) fn list_manifests(&self) -> Vec<PluginManifest> {
        let mut manifests = self
            .registrations
            .values()
            .map(|registration| {
                let mut manifest = registration.manifest.clone();
                if matches!(manifest.runtime.as_str(), "native-dylib" | "process")
                    && manifest.enabled
                    && !(manifest.plugin_id == LOCAL_FILESYSTEM_PLUGIN_ID
                        && test_local_filesystem_adapter_enabled())
                {
                    #[cfg(test)]
                    if manifest.plugin_id == LOCAL_FILESYSTEM_PLUGIN_ID
                        && !test_local_filesystem_adapter_enabled()
                    {
                        manifest.status = "unavailable".to_string();
                        manifest.disable_reason = Some("原生运行时不可用。".to_string());
                        return manifest;
                    }
                    if let Some(error) =
                        mutsuki_host::plugin_unavailable_reason(&manifest.plugin_id)
                    {
                        manifest.status = "unavailable".to_string();
                        manifest.disable_reason = Some(error);
                    }
                }
                manifest
            })
            .collect::<Vec<_>>();
        resolve_plugin_manifest_dependencies(&mut manifests);
        manifests
    }

    pub(super) fn resolved_manifests_by_id(&self) -> BTreeMap<String, PluginManifest> {
        self.list_manifests()
            .into_iter()
            .map(|manifest| (manifest.plugin_id.clone(), manifest))
            .collect()
    }

    pub(super) fn resolved_manifest(&self, plugin_id: &str) -> Option<PluginManifest> {
        let normalized = self.normalize_plugin_id(plugin_id);
        self.list_manifests()
            .into_iter()
            .find(|manifest| manifest.plugin_id == normalized)
    }

    pub(super) fn manifest(&self, plugin_id: &str) -> Option<&PluginManifest> {
        let normalized = self.normalize_plugin_id(plugin_id);
        self.registrations
            .get(normalized.as_str())
            .map(|registration| &registration.manifest)
    }

    pub(super) fn registration(&self, plugin_id: &str) -> Option<&PluginCatalogEntry> {
        let normalized = self.normalize_plugin_id(plugin_id);
        self.registrations.get(normalized.as_str())
    }

    pub(super) fn normalize_plugin_id(&self, plugin_id: &str) -> String {
        let trimmed = plugin_id.trim();
        self.legacy_ids
            .get(trimmed)
            .cloned()
            .unwrap_or_else(|| trimmed.to_string())
    }

    /// 插件当前接不了调用时返回原因：未注册、被禁用、依赖不满足或运行时不可用。
    pub(super) fn call_unavailable_reason(&self, plugin_id: &str) -> Option<String> {
        match self.resolved_manifest(plugin_id) {
            Some(manifest) => manifest_call_block_reason(&manifest),
            None => Some("插件未注册。".to_string()),
        }
    }

    pub(super) fn call(
        &self,
        plugin_id: &str,
        method: &str,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        self.call_with_runtime(plugin_id, method, payload)
            .map(|result| result.payload)
    }

    pub(super) fn call_with_runtime(
        &self,
        plugin_id: &str,
        method: &str,
        payload: serde_json::Value,
    ) -> Result<PluginRuntimeCallResult, String> {
        let resolved_manifest = self
            .resolved_manifest(plugin_id)
            .ok_or_else(|| format!("unsupported plugin: {plugin_id}"))?;
        if let Some(reason) = manifest_call_block_reason(&resolved_manifest) {
            if let Some(error) = given_up_process_error(&resolved_manifest) {
                let error = String::from(error);
                log_backend_plugin_call_failure(&resolved_manifest.plugin_id, method, &error);
                return Err(error);
            }
            return Err(format!(
                "plugin call blocked by dependency status: {} {method} ({reason})",
                resolved_manifest.plugin_id
            ));
        }
        // `ui.*` 有自己的时限、来源和素材检查，不能从普通调用绕过去。
        if plugin_permissions::normalized_method(method).starts_with("ui.") {
            return Err(PluginCallError::new(
                UI_INVALID_REQUEST,
                format!("{method} 只能经插件界面调用发出"),
            )
            .into());
        }
        plugin_permissions::check_call(&resolved_manifest, method, &payload)?;
        let runtime = plugin_call_runtime(&resolved_manifest);
        let response = mutsuki_host::call_plugin(&resolved_manifest.plugin_id, method, payload)
            .inspect_err(|error| {
                log_backend_plugin_call_failure(&resolved_manifest.plugin_id, method, error);
            })?;
        Ok(PluginRuntimeCallResult {
            plugin_id: resolved_manifest.plugin_id,
            payload: response,
            runtime,
        })
    }

    pub(super) fn playlist_players(&self) -> Vec<PlaylistPlayerRegistration> {
        let mut players = Vec::new();
        for registration in self.registrations.values() {
            if !registration.manifest.enabled || registration.manifest.status == "error" {
                continue;
            }
            let Some(contributes) = registration.manifest.contributes.as_object() else {
                continue;
            };
            let Some(raw_players) = contributes.get("playlistPlayers") else {
                continue;
            };
            let Ok(parsed) =
                serde_json::from_value::<Vec<PlaylistPlayerContribution>>(raw_players.clone())
            else {
                continue;
            };
            for player in parsed {
                players.push(PlaylistPlayerRegistration {
                    plugin_id: registration.manifest.plugin_id.clone(),
                    player_type_id: player.player_type_id,
                    label: player.label,
                    file_class: player.file_class,
                    supported_extensions: player
                        .supported_extensions
                        .into_iter()
                        .map(|value| value.trim().to_ascii_lowercase())
                        .filter(|value| !value.is_empty())
                        .collect(),
                    supports_seek: player.supports_seek,
                    supports_volume: player.supports_volume,
                    supports_preview_navigation: player.supports_preview_navigation,
                    description: player.description,
                });
            }
        }
        players.sort_by(|left, right| {
            left.label
                .to_lowercase()
                .cmp(&right.label.to_lowercase())
                .then_with(|| left.player_type_id.cmp(&right.player_type_id))
        });
        players
    }

    pub(super) fn playlist_player(
        &self,
        player_type_id: &str,
    ) -> Option<PlaylistPlayerRegistration> {
        let normalized = player_type_id.trim();
        self.playlist_players()
            .into_iter()
            .find(|player| player.player_type_id == normalized)
    }

    /// 启用的插件里，哪些格式会用到旁边的文件、引用怎么读。写错的读清单时就不收了。
    pub(super) fn nearby_files(&self) -> Vec<plugin::NearbyFiles> {
        let manifests = self.registrations.values().map(|entry| &entry.manifest);
        manifests
            .filter(|manifest| manifest.enabled)
            .filter_map(|manifest| nearby_files_of(manifest).ok())
            .collect()
    }

    /// 同步时补默认字段的解析器。没有声明读取资源库的不在里面，拿不到任何路径。
    pub(super) fn metadata_default_providers(&self) -> Vec<(String, String)> {
        let mut providers = Vec::new();
        let resolved_manifests = self.resolved_manifests_by_id();
        for registration in self.registrations.values() {
            let Some(manifest) = resolved_manifests.get(&registration.manifest.plugin_id) else {
                continue;
            };
            if !manifest.enabled
                || matches!(
                    manifest.status.as_str(),
                    "disabled" | "unavailable" | "error"
                )
            {
                continue;
            }
            let Some(contributes) = manifest.contributes.as_object() else {
                continue;
            };
            let Some(defaults) = contributes
                .get("metadataDefaults")
                .and_then(|value| value.as_object())
            else {
                continue;
            };
            let Some(action) = defaults
                .get("action")
                .and_then(|value| value.as_str())
                .map(str::trim)
                .filter(|value| !value.is_empty())
            else {
                continue;
            };
            if let Some(reason) = parser_block_reason(manifest) {
                log_blocked_parser(&manifest.plugin_id, &reason);
                continue;
            }
            providers.push((manifest.plugin_id.clone(), action.to_string()));
        }
        providers.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
        providers
    }
}

/// 记下为什么没有调用一个解析器。
pub(super) fn log_blocked_parser(plugin_id: &str, reason: &str) {
    crate::app_log!(
        "warn",
        "plugin",
        "parserPermissionMissing",
        "解析器没有声明读取资源库的权限，没有调用它。",
        serde_json::json!({ "pluginId": plugin_id, "reason": reason })
    );
}

/// 已解析依赖的插件被禁用、依赖不满足或运行时不可用时，返回拦下调用的原因。
fn manifest_call_block_reason(manifest: &PluginManifest) -> Option<String> {
    let blocked = !manifest.enabled
        || matches!(
            manifest.status.as_str(),
            "disabled" | "unavailable" | "error"
        );
    blocked.then(|| {
        manifest
            .disable_reason
            .clone()
            .unwrap_or_else(|| "插件不可用。".to_string())
    })
}

/// 已解析依赖的插件接不了调用时的错误，带合同里的错误码，给界面调用用。
pub(super) fn manifest_call_block_error(manifest: &PluginManifest) -> Option<PluginCallError> {
    let reason = manifest_call_block_reason(manifest)?;
    Some(
        given_up_process_error(manifest)
            .unwrap_or_else(|| PluginCallError::new(PLUGIN_UNAVAILABLE, reason)),
    )
}

/// 插件不可用是因为进程放弃重启时，返回带合同错误码的错误。被禁用或依赖不满足的不算。
fn given_up_process_error(manifest: &PluginManifest) -> Option<PluginCallError> {
    if !manifest.enabled {
        return None;
    }
    mutsuki_host::plugin_process_error(&manifest.plugin_id)
}

fn test_local_filesystem_adapter_enabled() -> bool {
    #[cfg(test)]
    {
        return super::test_plugin::local_filesystem_adapter_enabled();
    }
    #[cfg(not(test))]
    false
}

/// 返回可交给独立 ABI Host 的产品级插件输入；包扫描、依赖和 staging 仍归 Momo 所有。
pub(crate) fn native_plugin_specs(service_root: &Path) -> Vec<NativePluginSpec> {
    let catalog = plugin_catalog(service_root);
    catalog
        .registrations
        .values()
        .filter(|registration| {
            registration.manifest.enabled
                && matches!(
                    registration.manifest.runtime.as_str(),
                    "native-dylib" | "process"
                )
        })
        .map(|registration| NativePluginSpec {
            package_hash: registration
                .manifest
                .package_hash
                .clone()
                .unwrap_or_else(|| {
                    format!(
                        "legacy-{}-{}",
                        registration.manifest.plugin_id, registration.manifest.version
                    )
                }),
            manifest: registration.manifest.clone(),
            archive_path: registration.archive_path.clone(),
            manifest_prefix: registration.manifest_prefix.clone(),
        })
        .collect()
}

fn log_backend_plugin_call_failure(plugin_id: &str, method: &str, error: &str) {
    let _ = write_log(SystemLogWriteRequest {
        level: "error".to_string(),
        category: "plugin.backend".to_string(),
        action: "callFailed".to_string(),
        message: "后端插件调用失败。".to_string(),
        context: Some(serde_json::json!({
            "pluginId": plugin_id,
            "method": method,
            "error": error,
        })),
        repo_id: None,
        plugin_id: Some(plugin_id.to_string()),
        source_kind: Some("backend-plugin".to_string()),
        source_label: Some(plugin_id.to_string()),
        location: Some(SystemLogLocationInput {
            module_path: Some(module_path!().to_string()),
            file: Some(file!().to_string()),
            line: Some(line!()),
        }),
    });
}

pub(super) fn plugin_call_runtime(manifest: &PluginManifest) -> Option<PluginCallRuntime> {
    if !manifest.degraded {
        return None;
    }
    Some(PluginCallRuntime {
        degraded: true,
        degradation_reason: manifest.degradation_reason.clone(),
        dependency_status: manifest.dependency_status.clone(),
    })
}

pub(super) fn plugin_catalog(service_root: &Path) -> PluginCatalog {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, (u64, PluginCatalog)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = service_root.to_path_buf();
    let fingerprint = plugin_catalog_fingerprint(service_root);
    if let Ok(catalogs) = cache.lock() {
        if let Some((cached_fingerprint, catalog)) = catalogs.get(&key) {
            if *cached_fingerprint == fingerprint {
                return catalog.clone();
            }
        }
    }

    let catalog = PluginCatalog::load(service_root);
    if let Ok(mut catalogs) = cache.lock() {
        catalogs.insert(key, (fingerprint, catalog.clone()));
    }
    catalog
}

/// 只读取目录元数据来判断 catalog 是否失效，避免每个调用重复解压并解析全部 ZIP。
fn plugin_catalog_fingerprint(service_root: &Path) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    hash_plugin_catalog_path(&runtime_plugins_dir(service_root), &mut hasher);
    hash_plugin_catalog_path(&service_root.join("plugin-state.json"), &mut hasher);
    hasher.finish()
}

fn hash_plugin_catalog_path(path: &Path, hasher: &mut impl Hasher) {
    path.hash(hasher);
    let Ok(metadata) = fs::metadata(path) else {
        return;
    };
    metadata.len().hash(hasher);
    metadata
        .modified()
        .ok()
        .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
        .map(|value| value.as_nanos())
        .hash(hasher);
    if !metadata.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return;
    };
    let mut paths = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect::<Vec<_>>();
    paths.sort();
    for path in paths {
        hash_plugin_catalog_path(&path, hasher);
    }
}

/// 按 Source manifest 声明调用播放源准备方法，宿主不识别具体媒体协议。
pub(super) fn call_source_prepare_entry_playback(
    service_root: &Path,
    plugin_id: &str,
    payload: serde_json::Value,
) -> Result<serde_json::Value, String> {
    #[cfg(test)]
    if let Some(hook) = test_support::downloader_playback_hook()? {
        return hook(payload);
    }

    let catalog = plugin_catalog(service_root);
    let manifest = catalog
        .manifest(plugin_id)
        .ok_or_else(|| format!("source plugin is unavailable: {plugin_id}"))?;
    let method = manifest
        .contributes
        .get("source")
        .and_then(|source| source.get("media"))
        .and_then(|media| media.get("preparePlaybackMethod"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            format!(
                "source plugin does not declare contributes.source.media.preparePlaybackMethod: {}",
                manifest.plugin_id
            )
        })?
        .to_string();
    catalog.call(&manifest.plugin_id, &method, payload)
}

#[cfg(test)]
pub(crate) fn set_test_downloader_playback_hook(
    hook: Option<fn(serde_json::Value) -> Result<serde_json::Value, String>>,
) {
    test_support::set_test_downloader_playback_hook(hook);
}

#[cfg(test)]
pub(crate) fn set_test_downloader_track_package_hook(
    hook: Option<fn(serde_json::Value) -> Result<serde_json::Value, String>>,
) {
    test_support::set_test_downloader_track_package_hook(hook);
}

#[cfg(test)]
pub(super) fn set_test_backend_stat_entry_hook(
    hook: Option<fn(&RepositoryRecord, &Path, &str) -> Option<Result<FileSystemEntry, String>>>,
) {
    test_support::set_test_backend_stat_entry_hook(hook);
}

pub(super) fn load_runtime_plugin_manifests(service_root: &Path) -> Vec<DiscoveredPluginManifest> {
    let mut manifests = load_plugin_manifests_from_runtime(runtime_plugins_dir(service_root));
    manifests.extend(load_plugin_manifests_from_runtime_with_provenance(
        runtime_plugins_dir(service_root).join("builtin"),
        "bundled",
    ));
    manifests.extend(load_plugin_manifests_from_runtime_with_provenance(
        runtime_plugins_dir(service_root).join("user"),
        "user-installed",
    ));
    manifests.sort_by(|left, right| left.manifest.plugin_id.cmp(&right.manifest.plugin_id));
    manifests
}

pub(super) fn load_plugin_manifests_from_runtime(
    runtime_root: PathBuf,
) -> Vec<DiscoveredPluginManifest> {
    load_plugin_manifests_from_runtime_inner(runtime_root, None)
}

fn load_plugin_manifests_from_runtime_with_provenance(
    runtime_root: PathBuf,
    provenance: &'static str,
) -> Vec<DiscoveredPluginManifest> {
    load_plugin_manifests_from_runtime_inner(runtime_root, Some(provenance))
}

fn load_plugin_manifests_from_runtime_inner(
    runtime_root: PathBuf,
    provenance: Option<&str>,
) -> Vec<DiscoveredPluginManifest> {
    match read_plugin_manifests_from_dir_with_provenance(&runtime_root, provenance) {
        Ok(manifests) => manifests,
        Err(error) => {
            crate::app_log!(
                "error",
                "plugin.runtime",
                "manifestScanFailed",
                "读取运行时插件清单失败。",
                serde_json::json!({
                    "runtimeRoot": runtime_root.display().to_string(),
                    "error": error,
                })
            );
            Vec::new()
        }
    }
}

fn read_plugin_manifests_from_dir_with_provenance(
    root: &Path,
    provenance: Option<&str>,
) -> Result<Vec<DiscoveredPluginManifest>, String> {
    let mut manifests = Vec::new();
    if !root.is_dir() {
        return Ok(manifests);
    }
    for entry in fs::read_dir(root).map_err(io_error)? {
        let entry = entry.map_err(io_error)?;
        let plugin_path = entry.path();
        if plugin_path.is_dir() {
            match read_discovered_plugin_manifest_from_directory(&plugin_path) {
                Ok(Some(discovered)) => manifests.push(discovered),
                Ok(None) => {}
                Err(error) => manifests.push(DiscoveredPluginManifest {
                    manifest: broken_plugin_manifest(&plugin_path, &error),
                    archive_path: plugin_path,
                    manifest_prefix: String::new(),
                }),
            }
            continue;
        }
        if plugin_path.extension().and_then(|value| value.to_str()) != Some("momoplug") {
            continue;
        }
        match read_discovered_plugin_manifest_from_archive_with_provenance(&plugin_path, provenance)
        {
            Ok(discovered) => manifests.push(discovered),
            Err(error) => manifests.push(DiscoveredPluginManifest {
                manifest: broken_plugin_manifest(&plugin_path, &error),
                archive_path: plugin_path,
                manifest_prefix: String::new(),
            }),
        }
    }
    manifests.sort_by(|left, right| left.manifest.plugin_id.cmp(&right.manifest.plugin_id));
    Ok(manifests)
}

/// 直接放进插件目录的包不是随附的，同样不能用官方前缀。
///
/// 测试用旧格式的包顶替官方插件，默认不查，要测的自己打开。
fn refuse_official_ids(manifest: &PluginManifest) -> Result<(), String> {
    #[cfg(test)]
    if !super::test_plugin::checks_loose_plugin_ids() {
        return Ok(());
    }
    refuse_reserved_ids(manifest)
}

pub(super) fn read_discovered_plugin_manifest_from_directory(
    plugin_dir: &Path,
) -> Result<Option<DiscoveredPluginManifest>, String> {
    let manifest_path = plugin_dir.join("manifest.json");
    if !manifest_path.is_file() {
        return Ok(None);
    }
    let raw = fs::read_to_string(&manifest_path).map_err(io_error)?;
    let mut manifest = parse_plugin_manifest_with_source(&raw, None)?;
    // 没打包的目录没有经过包校验，清单里自己写的来源和信任级别不算数。
    manifest.provenance = Some("legacy".to_string());
    manifest.trust_level = Some("legacy".to_string());
    refuse_official_ids(&manifest)?;
    Ok(Some(DiscoveredPluginManifest {
        manifest,
        archive_path: plugin_dir.to_path_buf(),
        manifest_prefix: String::new(),
    }))
}

fn read_discovered_plugin_manifest_from_archive_with_provenance(
    archive_path: &Path,
    provenance: Option<&str>,
) -> Result<DiscoveredPluginManifest, String> {
    if let Some(provenance) = provenance {
        let (mut manifest, manifest_prefix) =
            read_validated_v2_plugin_archive(archive_path, provenance)?;
        manifest.archive_path = Some(archive_path.to_string_lossy().to_string());
        return Ok(DiscoveredPluginManifest {
            manifest,
            archive_path: archive_path.to_path_buf(),
            manifest_prefix,
        });
    }
    let (raw, manifest_prefix) = read_plugin_manifest_from_archive(archive_path)?;
    let mut manifest = parse_plugin_manifest_with_source(&raw, None)?;
    refuse_official_ids(&manifest)?;
    manifest.package_hash = Some(sha256_path(archive_path)?);
    manifest.provenance = Some("legacy".to_string());
    manifest.trust_level = Some("legacy".to_string());
    manifest.deployment = Some(
        match manifest.runtime.as_str() {
            "native-dylib" => "abi",
            "process" => "process",
            _ => "manifest",
        }
        .to_string(),
    );
    Ok(DiscoveredPluginManifest {
        manifest,
        archive_path: archive_path.to_path_buf(),
        manifest_prefix,
    })
}

#[cfg(test)]
pub fn install_local_filesystem_test_plugin_archive(service_root: &Path) {
    let runtime_plugin_root = runtime_plugins_dir(service_root);
    let archive_path = runtime_plugin_root.join("local-filesystem.momoplug");
    if archive_path.exists() {
        return;
    }
    if let Some(parent) = archive_path.parent() {
        fs::create_dir_all(parent).expect("plugin archive parent should be created");
    }
    let file = File::create(&archive_path).expect("plugin archive should be created");
    let mut archive = zip::ZipWriter::new(file);
    archive
        .start_file(
            "momobako-local-filesystem-0.1.0/manifest.json",
            zip::write::SimpleFileOptions::default(),
        )
        .expect("manifest entry should start");
    archive
        .write_all(
            serde_json::to_string_pretty(&serde_json::json!({
                "pluginId": LOCAL_FILESYSTEM_PLUGIN_ID,
                "legacyPluginIds": [LEGACY_LOCAL_FILESYSTEM_PLUGIN_ID],
                "name": "Local Filesystem",
                "version": "0.1.0",
                "type": {
                    "layer": "source",
                    "kind": "filesystem"
                },
                "kind": "filesystem",
                "category": "source",
                "description": "Test local filesystem backend.",
                "capabilities": ["browse", "read", "write", "watch", "sync", "localRootPath"],
                "enabled": true,
                "sdk": "backend",
                "entry": {},
                "source": "system",
                "runtime": "manifest-only",
                "permissions": ["filesystem:read", "filesystem:write"],
                "contributes": {
                    "settings": {
                        "schemaVersion": 1,
                        "settingsPage": {
                            "label": "本地文件系统",
                            "description": "配置本地资源库的文件检索方式。",
                            "order": 10
                        },
                        "fields": [
                            {
                                "key": "fileSearchMode",
                                "label": "文件检索方式",
                                "type": "select",
                                "description": "NTFS 与 Everything 不可用时会自动回退到现有扫描。",
                                "default": "recursive",
                                "options": [
                                    { "label": "现有扫描", "value": "recursive" },
                                    { "label": "NTFS 索引", "value": "ntfs" },
                                    { "label": "Everything 索引", "value": "everything" }
                                ]
                            }
                        ]
                    }
                },
                "compat": {
                    "sdkVersion": "1",
                    "legacyPluginIds": []
                },
                "status": "ready"
            }))
            .expect("manifest should encode")
            .as_bytes(),
        )
        .expect("manifest should write");
    archive.finish().expect("plugin archive should finish");
    enable_local_filesystem_adapter();
}
