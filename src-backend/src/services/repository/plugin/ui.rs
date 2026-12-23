//! 插件界面声明 `contributes.ui`：校验包里的界面文件，并把校验过的内容交给宿主装载。
//!
//! 这里只管清单结构、登记和哈希，不解析模板；模板由桌面端用 `nana-ui-template` 解析。

use super::*;

/// 宿主认识的界面合同版本。
const UI_CONTRACT_VERSION: u32 = 1;
const UI_TEMPLATE_ROLE: &str = "ui";
const UI_ASSET_ROLE: &str = "ui-asset";
const MAX_TEMPLATE_BYTES: u64 = 256 * 1024;
const MAX_ASSET_BYTES: u64 = 2 * 1024 * 1024;
const MAX_ASSETS_BYTES: u64 = 16 * 1024 * 1024;
/// 一个插件全部模板的总大小。
const MAX_TEMPLATES_BYTES: u64 = 2 * 1024 * 1024;
const MAX_ITEMS: usize = 32;
/// 一个界面的本地状态：名字个数和初值的 JSON 大小。
const MAX_STATE_NAMES: usize = 64;
const MAX_STATE_BYTES: usize = 64 * 1024;
const ASSET_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "svg"];

#[derive(Debug, Deserialize)]
struct UiContribution {
    version: u32,
    #[serde(default)]
    items: Vec<PluginUiItem>,
}

/// 清单里的界面声明。没有声明时为空；版本不认识时返回原因，插件的其他能力照常用。
fn declared_ui(manifest: &PluginManifest) -> Result<Vec<PluginUiItem>, String> {
    let Some(raw) = manifest.contributes.get("ui") else {
        return Ok(Vec::new());
    };
    let version = raw.get("version").and_then(serde_json::Value::as_u64);
    if version != Some(u64::from(UI_CONTRACT_VERSION)) {
        return Err(format!(
            "plugin UI contract version is not supported: {}",
            raw.get("version").unwrap_or(&serde_json::Value::Null)
        ));
    }
    serde_json::from_value::<UiContribution>(raw.clone())
        .map(|ui| {
            debug_assert_eq!(ui.version, UI_CONTRACT_VERSION);
            ui.items
        })
        .map_err(|error| format!("invalid contributes.ui: {error}"))
}

fn validate_item(item: &PluginUiItem) -> Result<(), String> {
    let fail = |reason: &str| Err(format!("plugin UI item {}: {reason}", item.id));
    if item.id.trim().is_empty() {
        return Err("plugin UI item requires an id".to_string());
    }
    let for_kinds = !matches!(item.slot, PluginUiSlot::Settings | PluginUiSlot::Tool);
    if for_kinds != item.kinds.iter().any(|kind| !kind.trim().is_empty()) {
        return fail(if for_kinds {
            "this slot requires kinds"
        } else {
            "this slot does not take kinds"
        });
    }
    if matches!(item.slot, PluginUiSlot::Tile | PluginUiSlot::Preview)
        && item
            .capability_id
            .as_deref()
            .unwrap_or_default()
            .trim()
            .is_empty()
    {
        return fail("this slot requires capabilityId");
    }
    if matches!(item.slot, PluginUiSlot::Tool)
        && item
            .tool_page_id
            .as_deref()
            .unwrap_or_default()
            .trim()
            .is_empty()
    {
        return fail("this slot requires toolPageId");
    }
    if item.aspect.is_some() && (item.slot != PluginUiSlot::Tile || item.aspect_ratio().is_none()) {
        return fail("aspect must be width:height on a tile, between 5:9 and 12:5");
    }
    if item.grid.is_some() && item.slot != PluginUiSlot::View {
        return fail("grid is only for a view");
    }
    if item.slot == PluginUiSlot::Tile && !item.state.is_empty() {
        return fail("tiles have no local state");
    }
    if let Some(name) = item.state.keys().find(|name| !is_state_name(name)) {
        return fail(&format!("local state name is not an identifier: {name}"));
    }
    let state_bytes = serde_json::to_string(&item.state).map_or(0, |state| state.len());
    if item.state.len() > MAX_STATE_NAMES || state_bytes > MAX_STATE_BYTES {
        return fail("local state is too large");
    }
    if !item.entry.ends_with(".vue") {
        return fail("entry must be a .vue file");
    }
    Ok(())
}

/// 本地状态的名字：字母或下划线开头，后面是字母、数字和下划线。
fn is_state_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|char| char.is_ascii_alphanumeric() || char == '_')
}

/// 安装和读取插件包时校验界面声明：入口都登记过，登记的界面文件大小和类型合规。
///
/// 版本不认识时不算包损坏，留给装载时说明原因。
pub(super) fn validate_plugin_ui<R: Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    prefix: &str,
    envelope: &PluginPackageEnvelope,
    manifest: &PluginManifest,
) -> Result<(), String> {
    let mut assets_bytes = 0;
    let mut template_bytes = 0;
    for artifact in &envelope.artifacts {
        let limit = match artifact.role.as_str() {
            UI_TEMPLATE_ROLE => MAX_TEMPLATE_BYTES,
            UI_ASSET_ROLE => MAX_ASSET_BYTES,
            _ => continue,
        };
        let size = archive
            .by_name(&format!("{prefix}{}", artifact.path))
            .map_err(|_| format!("plugin artifact is missing: {}", artifact.path))?
            .size();
        if size > limit {
            return Err(format!(
                "plugin UI file is too large: {} ({size} bytes, limit {limit})",
                artifact.path
            ));
        }
        if artifact.role == UI_TEMPLATE_ROLE {
            template_bytes += size;
        }
        if artifact.role == UI_ASSET_ROLE {
            assets_bytes += size;
            let extension = artifact.path.rsplit('.').next().unwrap_or_default();
            if !ASSET_EXTENSIONS.contains(&extension) {
                return Err(format!("unsupported plugin UI asset: {}", artifact.path));
            }
        }
    }
    if assets_bytes > MAX_ASSETS_BYTES {
        return Err(format!(
            "plugin UI assets are too large: {assets_bytes} bytes, limit {MAX_ASSETS_BYTES}"
        ));
    }
    // 模板会一起读进内存，没有入口引用的也算。
    if template_bytes > MAX_TEMPLATES_BYTES {
        return Err(format!(
            "plugin UI templates are too large: {template_bytes} bytes, limit {MAX_TEMPLATES_BYTES}"
        ));
    }
    let Some(version) = manifest.contributes.pointer("/ui/version") else {
        return match manifest.contributes.get("ui") {
            Some(_) => Err("contributes.ui requires a version".to_string()),
            None => Ok(()),
        };
    };
    if version.as_u64() != Some(u64::from(UI_CONTRACT_VERSION)) {
        return Ok(());
    }
    let items = declared_ui(manifest)?;
    if items.len() > MAX_ITEMS {
        return Err(format!("too many plugin UI items: {}", items.len()));
    }
    let mut ids = HashSet::new();
    for item in &items {
        validate_item(item)?;
        if !ids.insert(item.id.as_str()) {
            return Err(format!("duplicate plugin UI item: {}", item.id));
        }
        if !envelope
            .artifacts
            .iter()
            .any(|artifact| artifact.role == UI_TEMPLATE_ROLE && artifact.path == item.entry)
        {
            return Err(format!(
                "plugin UI entry is not declared in {PLUGIN_PACKAGE_MANIFEST}: {}",
                item.entry
            ));
        }
    }
    Ok(())
}

/// 读出启用插件的界面。一个插件读不出来只影响它自己，原因写在 `error` 里并记日志。
pub(in super::super) fn load_plugin_uis(service_root: &Path) -> Vec<PluginUiBundle> {
    let mut bundles = Vec::new();
    for entry in plugin_catalog(service_root).registrations.values() {
        let manifest = &entry.manifest;
        if !manifest.enabled || manifest.contributes.get("ui").is_none() {
            continue;
        }
        let mut bundle = PluginUiBundle {
            plugin_id: manifest.plugin_id.clone(),
            plugin_name: manifest.name.clone(),
            package_hash: manifest.package_hash.clone().unwrap_or_default(),
            official: is_official(manifest),
            items: Vec::new(),
            templates: BTreeMap::new(),
            assets: BTreeMap::new(),
            error: None,
        };
        if let Err(error) = read_ui_files(entry, &mut bundle) {
            crate::app_log!(
                "error",
                "plugin",
                "ui.load",
                format!("插件 {} 的界面读不出来：{error}", manifest.plugin_id)
            );
            bundle.items.clear();
            bundle.error = Some(error);
        }
        bundles.push(bundle);
    }
    bundles
}

/// 官方插件按宿主写入的来源和信任级别判断，不看插件自己写的内容。
pub(crate) fn is_official(manifest: &PluginManifest) -> bool {
    manifest.provenance.as_deref() == Some("bundled")
        && manifest.trust_level.as_deref() == Some("trusted")
}

/// 一次打开包里读出所有界面文件，边读边对哈希，读到的就是校验过的那一份。
fn read_ui_files(entry: &PluginCatalogEntry, bundle: &mut PluginUiBundle) -> Result<(), String> {
    bundle.items = declared_ui(&entry.manifest)?;
    let file = File::open(&entry.archive_path).map_err(io_error)?;
    let mut archive = zip::ZipArchive::new(file).map_err(|error| error.to_string())?;
    let prefix = &entry.manifest_prefix;
    let mut envelope = String::new();
    archive
        .by_name(&format!("{prefix}{PLUGIN_PACKAGE_MANIFEST}"))
        .map_err(|_| format!("plugin package requires {PLUGIN_PACKAGE_MANIFEST}"))?
        .take(MAX_TEMPLATE_BYTES)
        .read_to_string(&mut envelope)
        .map_err(io_error)?;
    let envelope: PluginPackageEnvelope = serde_json::from_str(&envelope).map_err(json_error)?;
    validate_plugin_ui(&mut archive, prefix, &envelope, &entry.manifest)?;
    for artifact in &envelope.artifacts {
        let limit = match artifact.role.as_str() {
            UI_TEMPLATE_ROLE => MAX_TEMPLATE_BYTES,
            UI_ASSET_ROLE => MAX_ASSET_BYTES,
            _ => continue,
        };
        let mut bytes = Vec::new();
        archive
            .by_name(&format!("{prefix}{}", artifact.path))
            .map_err(|_| format!("plugin artifact is missing: {}", artifact.path))?
            .take(limit + 1)
            .read_to_end(&mut bytes)
            .map_err(io_error)?;
        let actual = format!("sha256:{}", hex::encode(Sha256::digest(&bytes)));
        if actual != artifact.sha256 {
            return Err(format!("plugin artifact hash mismatch: {}", artifact.path));
        }
        if artifact.role == UI_TEMPLATE_ROLE {
            let text = String::from_utf8(bytes)
                .map_err(|_| format!("plugin UI template is not UTF-8: {}", artifact.path))?;
            bundle.templates.insert(artifact.path.clone(), text);
        } else {
            bundle.assets.insert(artifact.path.clone(), bytes);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(value: serde_json::Value) -> Result<(), String> {
        let mut base = json!({ "id": "x", "slot": "tile", "kinds": ["anime"],
            "capabilityId": "ui.tile.anime", "entry": "ui/x.vue" });
        base.as_object_mut()
            .unwrap()
            .extend(value.as_object().unwrap().clone());
        validate_item(&serde_json::from_value(base).map_err(|error| error.to_string())?)
    }

    #[test]
    fn each_slot_asks_for_what_it_needs() {
        assert!(item(json!({ "aspect": "2:3" })).is_ok());
        assert!(item(json!({ "aspect": "9:1" })).is_err());
        assert!(item(json!({ "aspect": "0:0" })).is_err());
        assert!(item(json!({ "kinds": [] })).is_err());
        assert!(item(json!({ "capabilityId": null })).is_err());
        assert!(item(json!({ "slot": "inspector", "capabilityId": null })).is_ok());
        assert!(item(json!({ "slot": "inspector", "aspect": "2:3" })).is_err());
        assert!(item(json!({ "slot": "settings" })).is_err());
        assert!(item(json!({ "slot": "settings", "kinds": [] })).is_ok());
        assert!(item(json!({ "slot": "tool", "kinds": [] })).is_err());
        assert!(item(json!({ "slot": "window" })).is_err());
        let view = |grid: serde_json::Value| item(json!({ "slot": "view", "grid": grid }));
        assert!(view(json!({ "layout": "grid", "fold": false, "only": "inProgress" })).is_ok());
        assert!(view(json!({ "layout": "circle" })).is_err());
        assert!(view(json!({ "columns": 3 })).is_err());
        assert!(item(json!({ "slot": "inspector", "grid": {} })).is_err());
        assert!(item(json!({ "entry": "ui/x.js" })).is_err());
    }

    fn package(role: &str, path: &str, content: &[u8], ui: serde_json::Value) -> PathBuf {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let target = std::env::temp_dir().join(format!(
            "momobako-plugin-ui-{}-{}.momoplug",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let mut archive = zip::ZipWriter::new(File::create(&target).unwrap());
        let manifest = json!({
            "pluginId": "user.ui", "name": "UI", "version": "1.0.0", "kind": "library-kind",
            "description": "", "capabilities": [], "enabled": true, "sdk": "backend",
            "entry": {}, "source": "user", "runtime": "manifest-only", "permissions": [],
            "compat": { "sdkVersion": "2", "legacyPluginIds": [] }, "status": "ready",
            "contributes": { "ui": ui }
        });
        let envelope = json!({
            "formatVersion": 2, "pluginId": "user.ui", "version": "1.0.0", "targetTriple": "any",
            "deployment": "manifest", "productManifest": "manifest.json",
            "artifacts": [{ "role": role, "path": path,
                "sha256": format!("sha256:{}", hex::encode(Sha256::digest(content))) }]
        });
        for (name, bytes) in [
            ("manifest.json", manifest.to_string().into_bytes()),
            (PLUGIN_PACKAGE_MANIFEST, envelope.to_string().into_bytes()),
            (path, content.to_vec()),
        ] {
            archive
                .start_file(
                    format!("ui/{name}"),
                    zip::write::SimpleFileOptions::default(),
                )
                .unwrap();
            archive.write_all(&bytes).unwrap();
        }
        archive.finish().unwrap();
        target
    }

    fn tile(entry: &str) -> serde_json::Value {
        json!({ "version": 1, "items": [{ "id": "tile", "slot": "tile", "kinds": ["anime"],
            "capabilityId": "ui.tile.anime", "entry": entry }] })
    }

    fn load(path: &Path) -> Result<PluginUiBundle, String> {
        let (manifest, manifest_prefix) = read_validated_v2_plugin_archive(path, "user-installed")?;
        let mut bundle = PluginUiBundle {
            official: is_official(&manifest),
            ..PluginUiBundle::default()
        };
        let entry = PluginCatalogEntry {
            manifest,
            archive_path: path.to_path_buf(),
            manifest_prefix,
        };
        read_ui_files(&entry, &mut bundle).map(|()| bundle)
    }

    #[test]
    fn declared_templates_are_loaded_and_checked() {
        let good = package("ui", "ui/tile.vue", b"<template/>", tile("ui/tile.vue"));
        let bundle = load(&good).unwrap();
        assert_eq!(bundle.templates["ui/tile.vue"], "<template/>");
        assert!(!bundle.official);

        let undeclared = package("ui", "ui/tile.vue", b"<template/>", tile("ui/other.vue"));
        assert!(load(&undeclared).unwrap_err().contains("not declared"));

        let large = vec![b' '; MAX_TEMPLATE_BYTES as usize + 1];
        let oversized = package("ui", "ui/tile.vue", &large, tile("ui/tile.vue"));
        assert!(load(&oversized).unwrap_err().contains("too large"));

        let script = package("ui-asset", "ui/run.js", b"x", json!({ "version": 1 }));
        assert!(load(&script).unwrap_err().contains("unsupported"));

        // 版本太新：包能装，界面不装载。
        let newer = package("ui", "ui/tile.vue", b"<template/>", json!({ "version": 2 }));
        assert!(read_validated_v2_plugin_archive(&newer, "user-installed").is_ok());
        assert!(load(&newer).unwrap_err().contains("not supported"));

        for path in [good, undeclared, oversized, script, newer] {
            fs::remove_file(path).unwrap();
        }
    }
}
