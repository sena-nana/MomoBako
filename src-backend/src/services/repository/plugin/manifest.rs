//! 插件清单解析、后端形态校验、依赖解析与插件分类判断。

use super::*;
use crate::services::mutsuki_host::ReaderKind;
use crate::services::plugin_permissions::REPOSITORY_READ;

#[allow(dead_code)]
pub(crate) fn parse_plugin_manifest(raw: &str) -> Result<PluginManifest, String> {
    parse_plugin_manifest_with_source(raw, None)
}

pub(in super::super) fn parse_plugin_manifest_with_source(
    raw: &str,
    source_override: Option<&str>,
) -> Result<PluginManifest, String> {
    let mut manifest = serde_json::from_str::<PluginManifest>(raw).map_err(json_error)?;
    manifest.plugin_id = normalized_builtin_plugin_id(&manifest.plugin_id).to_string();
    ensure_backend_plugin_form(&manifest)?;
    defaults_need_same_folder(&manifest)?;
    if manifest.category.trim().is_empty() {
        manifest.category = plugin_category_for_kind(&manifest.kind).to_string();
    }
    if manifest.contributes.is_null() {
        manifest.contributes = serde_json::json!({});
    }
    if let Some(source) = source_override {
        manifest.source = source.to_string();
    }
    manifest.legacy_plugin_ids = plugin_legacy_ids(&manifest);
    manifest.compat.legacy_plugin_ids = plugin_legacy_ids(&manifest);
    if manifest.compat.sdk_version.trim().is_empty() {
        manifest.compat.sdk_version = PLUGIN_SDK_VERSION.to_string();
    }
    Ok(manifest)
}

/// 插件只有后端形态：`sdk` 是 `backend`，`runtime` 是 `native-dylib`、`process` 或 `manifest-only`。
/// 别的形态（包括已删除的前端模块插件）读清单时就拒绝，插件目录里显示为读取失败的插件。
pub(super) fn ensure_backend_plugin_form(manifest: &PluginManifest) -> Result<(), String> {
    if manifest.sdk == "backend"
        && matches!(
            manifest.runtime.as_str(),
            "native-dylib" | "process" | "manifest-only"
        )
    {
        return Ok(());
    }
    crate::app_log!(
        "warn",
        "plugin.runtime",
        "unsupportedPluginForm",
        "插件不是后端形态，不加载。",
        serde_json::json!({
            "pluginId": manifest.plugin_id,
            "sdk": manifest.sdk,
            "runtime": manifest.runtime,
        })
    );
    Err(format!(
        "unsupported plugin form: {} (sdk {}, runtime {}); plugins must be backend native-dylib, process or manifest-only",
        manifest.plugin_id, manifest.sdk, manifest.runtime
    ))
}

pub(in super::super) fn plugin_legacy_ids(manifest: &PluginManifest) -> Vec<String> {
    let mut values = manifest.legacy_plugin_ids.clone();
    values.extend(manifest.compat.legacy_plugin_ids.clone());
    values.sort();
    values.dedup();
    values
}

/// 清单 `contributes.metadataDefaults.sameFolder`：默认字段还取决于同一个文件夹里有哪些别的文件。
/// 不写就是只看文件自己；写成别的类型的整份清单都不收，不然插件作者以为声明了，旧素材却一直不重问。
pub(in super::super) fn defaults_need_same_folder(
    manifest: &PluginManifest,
) -> Result<bool, String> {
    let declared = manifest.contributes.pointer("/metadataDefaults/sameFolder");
    let Some(declared) = declared else {
        return Ok(false);
    };
    declared.as_bool().ok_or_else(|| {
        crate::app_log!(
            "warn",
            "plugin.runtime",
            "invalidPluginManifest",
            "插件清单的 metadataDefaults.sameFolder 不是 true 或 false，不加载。",
            serde_json::json!({ "pluginId": manifest.plugin_id, "sameFolder": declared })
        );
        format!(
            "invalid plugin manifest: {}: contributes.metadataDefaults.sameFolder must be true or false",
            manifest.plugin_id
        )
    })
}

/// 清单有没有声明读取资源库。没有声明的插件，宿主不把文件路径交给它。
///
/// 这只管宿主交出去的东西：插件是独立进程，自己去读磁盘宿主拦不住。
pub(in super::super) fn plugin_declares_repository_read(manifest: &PluginManifest) -> bool {
    manifest
        .permissions
        .iter()
        .any(|permission| REPOSITORY_READ.contains(&permission.as_str()))
}

/// 要读文件的解析器没有声明权限时，说明为什么不调用它。
pub(in super::super) fn parser_block_reason(manifest: &PluginManifest) -> Option<String> {
    let parses = ["parser", "metadataDefaults"].iter().any(|key| {
        manifest
            .contributes
            .get(key)
            .is_some_and(|contribution| contribution.get("action").is_some())
    });
    (parses && !plugin_declares_repository_read(manifest)).then(|| {
        format!(
            "「{}」没有在清单里声明读取资源库文件的权限（readRepository），没有把文件交给它。",
            manifest.name
        )
    })
}

/// 清单 `contributes.imageDecoder` 的内容，扩展名已经规整成小写、不带点。
pub(crate) struct ImageDecoderContribution {
    pub(crate) action: String,
    pub(crate) extensions: Vec<String>,
    /// 逐帧读取用的动作和能这么读的扩展名，没有声明时是空的。
    pub(crate) frame_action: String,
    pub(crate) frame_extensions: Vec<String>,
}

/// 清单 `contributes.pageReader` 的内容，扩展名同样规整过。
pub(crate) struct PageReaderContribution {
    pub(crate) list_action: String,
    pub(crate) extract_action: String,
    /// 总是当书读的。
    pub(crate) extensions: Vec<String>,
    /// 普通压缩包：元数据里有 `pageCount` 时才当书读。
    pub(crate) archives: Vec<String>,
    /// 页是照要的大小现画的。
    pub(crate) scalable: bool,
}

/// 清单 `contributes.textReader` 的内容，扩展名同样规整过。
pub(crate) struct TextReaderContribution {
    pub(crate) open_action: String,
    pub(crate) read_action: String,
    pub(crate) file_action: String,
    pub(crate) extensions: Vec<String>,
}

/// 清单 `contributes.fontReader` 或 `contributes.modelReader` 的内容，扩展名同样规整过。
pub(crate) struct AssetReaderContribution {
    pub(crate) open_action: String,
    pub(crate) thumbnail_action: String,
    pub(crate) extensions: Vec<String>,
}

/// 清单 `contributes.designReader` 的内容，扩展名同样规整过。
pub(crate) struct DesignReaderContribution {
    pub(crate) open_action: String,
    pub(crate) draw_action: String,
    pub(crate) extensions: Vec<String>,
}

/// 清单 `contributes.workReader` 的内容：按素材类型认，不看扩展名。
pub(crate) struct WorkReaderContribution {
    pub(crate) open_action: String,
    pub(crate) thumbnail_action: String,
    pub(crate) kinds: Vec<String>,
}

/// 清单 `contributes.archiveReader` 的内容，扩展名同样规整过。
pub(crate) struct ArchiveReaderContribution {
    pub(crate) list_action: String,
    pub(crate) extract_action: String,
    pub(crate) cancel_action: String,
    pub(crate) extensions: Vec<String>,
}

/// 读图片解码的声明。没有声明时为空；不合规则时说明为什么不用它。
pub(crate) fn image_decoder_of(
    manifest: &PluginManifest,
) -> Option<Result<ImageDecoderContribution, String>> {
    let declared = manifest.contributes.get("imageDecoder")?;
    let action = declared_text(declared, "action");
    let extensions = declared_extensions(declared, "extensions");
    let (frame_action, frame_extensions) = declared
        .get("frames")
        .map(|frames| {
            (
                declared_text(frames, "action"),
                declared_extensions(frames, "extensions"),
            )
        })
        .unwrap_or_default();
    let half_frames = declared.get("frames").is_some()
        && (frame_action.is_empty() || frame_extensions.is_empty());
    let missing = if action.is_empty() || extensions.is_empty() {
        Some("action 或 extensions")
    } else {
        half_frames.then_some("frames 的 action 或 extensions")
    };
    let checked = check_file_handler(manifest, "图片解码", missing);
    Some(checked.map(|()| ImageDecoderContribution {
        action,
        extensions,
        frame_action,
        frame_extensions,
    }))
}

/// 读取页的声明，规矩和图片解码一样。
pub(crate) fn page_reader_of(
    manifest: &PluginManifest,
) -> Option<Result<PageReaderContribution, String>> {
    let declared = manifest.contributes.get("pageReader")?;
    let list_action = declared_text(declared, "listAction");
    let extract_action = declared_text(declared, "extractAction");
    let extensions = declared_extensions(declared, "extensions");
    let missing = list_action.is_empty() || extract_action.is_empty() || extensions.is_empty();
    let checked = check_file_handler(
        manifest,
        "取页",
        missing.then_some("listAction、extractAction 或 extensions"),
    );
    Some(checked.map(|()| PageReaderContribution {
        list_action,
        extract_action,
        extensions,
        archives: declared_extensions(declared, "archives"),
        scalable: declared.get("scalable") == Some(&serde_json::Value::Bool(true)),
    }))
}

/// 读文字书的声明，规矩也一样。
pub(crate) fn text_reader_of(
    manifest: &PluginManifest,
) -> Option<Result<TextReaderContribution, String>> {
    let declared = manifest.contributes.get("textReader")?;
    let reader = TextReaderContribution {
        open_action: declared_text(declared, "openAction"),
        read_action: declared_text(declared, "readAction"),
        file_action: declared_text(declared, "fileAction"),
        extensions: declared_extensions(declared, "extensions"),
    };
    let actions = [
        &reader.open_action,
        &reader.read_action,
        &reader.file_action,
    ];
    let missing = actions.iter().any(|action| action.is_empty()) || reader.extensions.is_empty();
    let checked = check_file_handler(
        manifest,
        "打开文字书",
        missing.then_some("openAction、readAction、fileAction 或 extensions"),
    );
    Some(checked.map(|()| reader))
}

/// 读打开字体或模型的声明，规矩也一样。
pub(crate) fn asset_reader_of(
    manifest: &PluginManifest,
    kind: ReaderKind,
) -> Option<Result<AssetReaderContribution, String>> {
    let declared = manifest.contributes.get(kind.key())?;
    let reader = AssetReaderContribution {
        open_action: declared_text(declared, "openAction"),
        thumbnail_action: declared_text(declared, "thumbnailAction"),
        extensions: declared_extensions(declared, "extensions"),
    };
    let missing = reader.open_action.is_empty()
        || reader.thumbnail_action.is_empty()
        || reader.extensions.is_empty();
    let checked = check_file_handler(
        manifest,
        kind.label(),
        missing.then_some("openAction、thumbnailAction 或 extensions"),
    );
    Some(checked.map(|()| reader))
}

/// 读打开设计稿的声明，规矩也一样。
pub(crate) fn design_reader_of(
    manifest: &PluginManifest,
) -> Option<Result<DesignReaderContribution, String>> {
    let declared = manifest.contributes.get("designReader")?;
    let reader = DesignReaderContribution {
        open_action: declared_text(declared, "openAction"),
        draw_action: declared_text(declared, "drawAction"),
        extensions: declared_extensions(declared, "extensions"),
    };
    let missing = reader.open_action.is_empty()
        || reader.draw_action.is_empty()
        || reader.extensions.is_empty();
    let checked = check_file_handler(
        manifest,
        "打开设计稿",
        missing.then_some("openAction、drawAction 或 extensions"),
    );
    Some(checked.map(|()| reader))
}

/// 读软件、游戏和项目的声明，规矩也一样。
pub(crate) fn work_reader_of(
    manifest: &PluginManifest,
) -> Option<Result<WorkReaderContribution, String>> {
    let declared = manifest.contributes.get("workReader")?;
    let kinds = declared.get("kinds").and_then(serde_json::Value::as_array);
    let kinds = kinds.into_iter().flatten();
    let reader = WorkReaderContribution {
        open_action: declared_text(declared, "openAction"),
        thumbnail_action: declared_text(declared, "thumbnailAction"),
        kinds: kinds
            .filter_map(serde_json::Value::as_str)
            .map(|kind| kind.trim().to_string())
            .filter(|kind| !kind.is_empty())
            .collect(),
    };
    let missing = reader.open_action.is_empty()
        || reader.thumbnail_action.is_empty()
        || reader.kinds.is_empty();
    let checked = check_file_handler(
        manifest,
        "打开软件、游戏和项目",
        missing.then_some("openAction、thumbnailAction 或 kinds"),
    );
    Some(checked.map(|()| reader))
}

/// 读打开压缩包的声明，规矩也一样。
pub(crate) fn archive_reader_of(
    manifest: &PluginManifest,
) -> Option<Result<ArchiveReaderContribution, String>> {
    let declared = manifest.contributes.get("archiveReader")?;
    let reader = ArchiveReaderContribution {
        list_action: declared_text(declared, "listAction"),
        extract_action: declared_text(declared, "extractAction"),
        cancel_action: declared_text(declared, "cancelAction"),
        extensions: declared_extensions(declared, "extensions"),
    };
    let missing = reader.list_action.is_empty()
        || reader.extract_action.is_empty()
        || reader.cancel_action.is_empty()
        || reader.extensions.is_empty();
    let checked = check_file_handler(
        manifest,
        "打开压缩包",
        missing.then_some("listAction、extractAction、cancelAction 或 extensions"),
    );
    Some(checked.map(|()| reader))
}

/// 替宿主打开文件的插件要守的规矩，不合时说明原因。
///
/// 只收独立进程：要处理来路不明的文件，坏文件最多让插件重启，不能带倒宿主。
pub(super) fn check_file_handler(
    manifest: &PluginManifest,
    ability: &str,
    missing: Option<&str>,
) -> Result<(), String> {
    let reason = if manifest.runtime != "process" {
        "不是独立进程插件".to_string()
    } else if !plugin_declares_repository_read(manifest) {
        "没有声明读取资源库文件的权限（readRepository）".to_string()
    } else if let Some(missing) = missing {
        format!("没有写 {missing}")
    } else {
        return Ok(());
    };
    Err(format!(
        "「{}」声明了{ability}，但{reason}，没有用它。",
        manifest.name
    ))
}

pub(super) fn declared_text(declared: &serde_json::Value, key: &str) -> String {
    declared
        .get(key)
        .and_then(|text| text.as_str())
        .map_or("", str::trim)
        .to_string()
}

/// 清单 `contributes.nearbyFiles.extensions`：这些格式里写着旁边别的文件，移走旁边的它会缺东西。
pub(in super::super) fn nearby_extensions_of(manifest: &PluginManifest) -> Vec<String> {
    let declared = manifest.contributes.get("nearbyFiles");
    declared.map_or_else(Vec::new, |declared| {
        declared_extensions(declared, "extensions")
    })
}

pub(super) fn declared_extensions(declared: &serde_json::Value, key: &str) -> Vec<String> {
    declared
        .get(key)
        .and_then(|extensions| extensions.as_array())
        .into_iter()
        .flatten()
        .filter_map(|extension| extension.as_str())
        .map(|extension| {
            extension
                .trim()
                .trim_start_matches('.')
                .to_ascii_lowercase()
        })
        .filter(|extension| !extension.is_empty())
        .collect()
}

pub(in super::super) fn resolve_plugin_manifest_dependencies(manifests: &mut [PluginManifest]) {
    let by_id = manifests
        .iter()
        .map(|manifest| (manifest.plugin_id.clone(), manifest.clone()))
        .collect::<BTreeMap<_, _>>();
    let legacy_ids = manifests
        .iter()
        .flat_map(|manifest| {
            plugin_legacy_ids(manifest)
                .into_iter()
                .map(|legacy_id| (legacy_id, manifest.plugin_id.clone()))
                .collect::<Vec<_>>()
        })
        .collect::<BTreeMap<_, _>>();

    for manifest in manifests {
        let required = resolve_plugin_dependency_list(&manifest.requires, &by_id, &legacy_ids);
        let optional = resolve_plugin_dependency_list(&manifest.optional, &by_id, &legacy_ids);
        let missing_required = dependency_ids_by_status(&required, "missing");
        let missing_optional = dependency_ids_by_status(&optional, "missing");
        let unavailable_required = unavailable_dependency_ids(&required);
        let unavailable_optional = unavailable_dependency_ids(&optional);

        manifest.dependency_status = PluginDependencyStatus {
            required,
            optional,
            missing_required: missing_required.clone(),
            missing_optional: missing_optional.clone(),
            disabled_required: unavailable_required.clone(),
            disabled_optional: unavailable_optional.clone(),
        };

        if !missing_required.is_empty() {
            manifest.enabled = false;
            manifest.status = "unavailable".to_string();
            manifest.disable_reason =
                Some(format!("缺少必需依赖：{}。", missing_required.join("、")));
        } else if !unavailable_required.is_empty() {
            manifest.enabled = false;
            manifest.status = "disabled".to_string();
            manifest.disable_reason = Some(format!(
                "必需依赖不可用：{}。",
                unavailable_required.join("、")
            ));
        } else if manifest.disable_reason.is_none() {
            if !manifest.enabled || manifest.status == "disabled" {
                manifest.disable_reason = Some("插件已被禁用。".to_string());
            } else if manifest.status == "unavailable" {
                manifest.disable_reason = Some("插件运行时不可用。".to_string());
            } else if manifest.status == "error" {
                manifest.disable_reason = Some("插件清单或运行时存在错误。".to_string());
            }
        }

        manifest.degraded = !missing_optional.is_empty() || !unavailable_optional.is_empty();
        manifest.degradation_reason = if manifest.degraded {
            Some(format!(
                "可选依赖不可用，部分能力降级：{}。",
                missing_optional
                    .iter()
                    .chain(unavailable_optional.iter())
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("、")
            ))
        } else {
            None
        };
        let decoder_reason = image_decoder_of(manifest).and_then(Result::err);
        let reader_reason = page_reader_of(manifest).and_then(Result::err);
        let text_reason = text_reader_of(manifest).and_then(Result::err);
        let archive_reason = archive_reader_of(manifest).and_then(Result::err);
        let design_reason = design_reader_of(manifest).and_then(Result::err);
        let work_reason = work_reader_of(manifest).and_then(Result::err);
        let export_reason = exporter_of(manifest).and_then(Result::err);
        let asset_reasons = [ReaderKind::Font, ReaderKind::Model]
            .into_iter()
            .filter_map(|kind| asset_reader_of(manifest, kind).and_then(Result::err))
            .collect::<Vec<_>>();
        for reason in parser_block_reason(manifest)
            .into_iter()
            .chain(decoder_reason)
            .chain(reader_reason)
            .chain(text_reason)
            .chain(archive_reason)
            .chain(design_reason)
            .chain(work_reason)
            .chain(export_reason)
            .chain(asset_reasons)
        {
            manifest.degraded = true;
            manifest.degradation_reason = Some(match manifest.degradation_reason.take() {
                Some(previous) => format!("{previous}{reason}"),
                None => reason,
            });
        }
    }
}

pub(super) fn resolve_plugin_dependency_list(
    dependency_ids: &[String],
    by_id: &BTreeMap<String, PluginManifest>,
    legacy_ids: &BTreeMap<String, String>,
) -> Vec<PluginDependencyState> {
    dependency_ids
        .iter()
        .map(|dependency_id| resolve_plugin_dependency(dependency_id, by_id, legacy_ids))
        .collect()
}

pub(super) fn resolve_plugin_dependency(
    dependency_id: &str,
    by_id: &BTreeMap<String, PluginManifest>,
    legacy_ids: &BTreeMap<String, String>,
) -> PluginDependencyState {
    let normalized = legacy_ids
        .get(dependency_id)
        .cloned()
        .unwrap_or_else(|| dependency_id.to_string());
    let Some(dependency) = by_id.get(&normalized) else {
        return PluginDependencyState {
            plugin_id: dependency_id.to_string(),
            name: None,
            status: "missing".to_string(),
            enabled: false,
            available: false,
        };
    };
    let available =
        plugin_dependency_available(&normalized, by_id, legacy_ids, &mut HashSet::new());
    let status = if available {
        "ready"
    } else if dependency.status == "unavailable" || dependency.status == "error" {
        dependency.status.as_str()
    } else {
        "disabled"
    };
    PluginDependencyState {
        plugin_id: dependency.plugin_id.clone(),
        name: Some(dependency.name.clone()),
        status: status.to_string(),
        enabled: dependency.enabled,
        available,
    }
}

pub(super) fn plugin_dependency_available(
    plugin_id: &str,
    by_id: &BTreeMap<String, PluginManifest>,
    legacy_ids: &BTreeMap<String, String>,
    visited: &mut HashSet<String>,
) -> bool {
    let normalized = legacy_ids
        .get(plugin_id)
        .cloned()
        .unwrap_or_else(|| plugin_id.to_string());
    if !visited.insert(normalized.clone()) {
        return true;
    }
    let Some(manifest) = by_id.get(&normalized) else {
        return false;
    };
    if !manifest.enabled || !matches!(manifest.status.as_str(), "ready" | "") {
        return false;
    }
    manifest
        .requires
        .iter()
        .all(|dependency_id| plugin_dependency_available(dependency_id, by_id, legacy_ids, visited))
}

pub(super) fn dependency_ids_by_status(
    dependencies: &[PluginDependencyState],
    status: &str,
) -> Vec<String> {
    dependencies
        .iter()
        .filter(|dependency| dependency.status == status)
        .map(|dependency| {
            dependency
                .name
                .clone()
                .unwrap_or_else(|| dependency.plugin_id.clone())
        })
        .collect()
}

pub(super) fn unavailable_dependency_ids(dependencies: &[PluginDependencyState]) -> Vec<String> {
    dependencies
        .iter()
        .filter(|dependency| dependency.status != "ready" && dependency.status != "missing")
        .map(|dependency| {
            dependency
                .name
                .clone()
                .unwrap_or_else(|| dependency.plugin_id.clone())
        })
        .collect()
}

pub(in super::super) fn normalized_builtin_plugin_id(plugin_id: &str) -> &str {
    match plugin_id.trim() {
        LEGACY_LOCAL_FILESYSTEM_PLUGIN_ID => LOCAL_FILESYSTEM_PLUGIN_ID,
        other => other,
    }
}

pub(in super::super) fn plugin_category_for_kind(kind: &str) -> &'static str {
    match kind {
        "filesystem" | "webdav" | "cloud" => "source",
        "preview" => "preview",
        "library-kind" => "library-kind",
        "parser" => "parser",
        "metadata" | "provider" | "search" | "watcher" | "download" | "ocr" | "asr" | "ai" => {
            "service"
        }
        _ => "service",
    }
}

pub(in super::super) fn is_source_plugin(manifest: &PluginManifest) -> bool {
    manifest.category == "source"
        || matches!(manifest.kind.as_str(), "filesystem" | "webdav" | "cloud")
}

pub(in super::super) fn ensure_repository_backend_runtime_available(
    registration: &PluginCatalogEntry,
) -> Result<(), String> {
    let manifest = &registration.manifest;
    if !manifest.enabled || manifest.status == "disabled" {
        return Err(format!("plugin is disabled: {}", manifest.plugin_id));
    }
    #[cfg(test)]
    if manifest.plugin_id == LOCAL_FILESYSTEM_PLUGIN_ID
        && manifest.runtime == "manifest-only"
        && local_filesystem_adapter_enabled()
    {
        // 后端单测使用协议等价的 cfg(test) 本地适配器；生产仍要求独立 ABI Host。
        return Ok(());
    }
    #[cfg(test)]
    if test_plugin::test_source_answers(&manifest.plugin_id) {
        return Ok(());
    }
    if manifest.sdk != "backend" || manifest.runtime != "native-dylib" {
        return Err(format!(
            "plugin runtime is not available: {}",
            manifest.plugin_id
        ));
    }
    if let Some(error) = mutsuki_host::plugin_unavailable_reason(&manifest.plugin_id) {
        return Err(format!(
            "plugin runtime is not available: {} ({error})",
            manifest.plugin_id
        ));
    }
    Ok(())
}
