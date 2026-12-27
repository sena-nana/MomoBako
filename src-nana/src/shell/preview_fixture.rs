//! 预览页相关测试共用的场景：根目录换成给定的文件，像双击一样读回当前文件的详情，停在它的预览上。
//!
//! 场景照验收底子（`for_page`，内置插件全部启用）。

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::backend::services::repository::{
    AssetDetail, AssetSummary, MetadataEntry, PluginManifest, PluginUiBundle,
};
use crate::shell::files::FileRow;
use crate::shell::plugin_ui::{PluginUis, UiPlace};
use crate::shell::{InspectEffect, ShellMessage, ShellPage, ShellViewModel};

pub(crate) const REPO: &str = "acceptance-repo";

pub(crate) type Meta = BTreeMap<String, Value>;

/// ASMR 音频的元数据：库类型、条目类型，作品目录（有时），再加 `extra`。
pub(crate) fn audio(work_root: Option<&str>, extra: &[(&str, Value)]) -> Meta {
    let mut metadata = Meta::from([
        ("libraryKind".to_string(), json!("asmr")),
        ("asmrEntryKind".to_string(), json!("audio")),
    ]);
    if let Some(root) = work_root {
        metadata.insert("workRoot".into(), json!(root));
    }
    metadata.extend(
        extra
            .iter()
            .map(|(key, value)| (key.to_string(), value.clone())),
    );
    metadata
}

/// 主类型：后端认出来的那个，场景里照元数据写的库类型。
fn kind(metadata: &Meta) -> Option<String> {
    metadata.get("libraryKind")?.as_str().map(str::to_string)
}

pub(crate) fn asset_id(path: &str) -> String {
    path.replace('/', "-")
}

pub(crate) fn row(path: &str, metadata: &Meta) -> FileRow {
    let name = path.rsplit('/').next().unwrap_or(path).to_string();
    FileRow {
        work_folder: None,
        asset_kind: kind(metadata),
        asset_group: None,
        path: path.into(),
        extension: name
            .rsplit_once('.')
            .map(|(_, extension)| extension.to_string()),
        name,
        kind: "file".into(),
        asset_id: Some(asset_id(path)),
        is_virtual: false,
        local_absolute_path: None,
        thumbnail_path: None,
        hardlink_state: None,
        pixel_width: 0,
        pixel_height: 0,
        texture_ready: false,
        palette: Vec::new(),
        size_bytes: 0,
        size_label: String::new(),
        modified_at: String::new(),
        tags: Vec::new(),
        alias_paths: Vec::new(),
        thumbnail_custom: false,
        provider_id: None,
        provider_item_id: None,
        source_payload: None,
        metadata: metadata.clone(),
        protected_tip: String::new(),
        content: Default::default(),
    }
}

pub(crate) fn detail(path: &str, metadata: &Meta, version: i64) -> AssetDetail {
    let filename = path.rsplit('/').next().unwrap_or(path).to_string();
    AssetDetail {
        asset_kind: kind(metadata),
        summary: AssetSummary {
            work_folder: None,
            within_work: false,
            added_to_library_at: None,
            asset_id: asset_id(path),
            repo_id: REPO.into(),
            path: path.into(),
            extension: filename
                .rsplit_once('.')
                .map(|(_, extension)| extension.to_string())
                .unwrap_or_default(),
            filename,
            size_bytes: 1,
            size_label: "1 B".into(),
            status: "ready".into(),
            modified_at: String::new(),
            last_accessed_at: None,
            version,
            tags: Vec::new(),
            thumbnail_path: None,
            hardlink_group_id: None,
            hardlink_state: None,
            is_virtual: false,
            provider_id: None,
            provider_item_id: None,
            source_payload: None,
            local_absolute_path: None,
        },
        metadata: metadata
            .iter()
            .map(|(key, value)| MetadataEntry {
                key: key.clone(),
                value_type: "json".into(),
                value: value.clone(),
                version,
                updated_at: String::new(),
            })
            .collect(),
        revisions: Vec::new(),
        can_undo: false,
        can_redo: false,
        progress: None,
    }
}

/// 根目录换成 `files` 的验收模型，读回 `current` 的详情，停在它的预览上。
pub(crate) fn scene(files: &[(&str, Meta)], current: &str) -> ShellViewModel {
    let mut model = ShellViewModel::for_page(ShellPage::SelectedFile);
    model.files.rows = files
        .iter()
        .map(|(path, metadata)| row(path, metadata))
        .collect();
    open(&mut model, files, current);
    model
}

/// 像双击一样选中 `path` 并读回它的详情。
pub(crate) fn open(model: &mut ShellViewModel, files: &[(&str, Meta)], path: &str) {
    let metadata = files
        .iter()
        .find(|(item, _)| *item == path)
        .map(|(_, metadata)| metadata.clone())
        .expect("场景里的文件");
    model.reduce(ShellMessage::SelectFile {
        path: path.into(),
        asset_id: Some(asset_id(path)),
    });
    model.reduce(ShellMessage::AssetDetailLoaded(Ok(detail(
        path, &metadata, 1,
    ))));
    model.inspect.take_effects();
    model.files.take_effects();
    model.admin.take_effects();
}

/// 这次归约排下的元数据保存请求里的元数据。
pub(crate) fn saved(model: &mut ShellViewModel) -> Option<BTreeMap<String, Value>> {
    model
        .inspect
        .take_effects()
        .into_iter()
        .find_map(|effect| match effect {
            InspectEffect::SaveMetadata { metadata, .. } => Some(metadata),
            _ => None,
        })
}

/// 把正在预览的文件交给一个插件画：模板里只有宿主的媒体组件。宿主自己的音视频页让位，画面走通用的
/// 预览框，底下有完整的播放条。
pub(crate) fn drawn_by_plugin(model: &mut ShellViewModel) {
    const PLUGIN: &str = "user.player";
    const KIND: &str = "anime";
    let manifest: PluginManifest = serde_json::from_value(json!({
        "pluginId": PLUGIN, "name": "播放", "version": "1.0.0", "description": "",
        "kind": "tool", "sdk": "backend", "entry": {}, "compat": { "sdkVersion": "1" },
        "enabled": true, "source": "user", "runtime": "process", "status": "ready",
        "capabilities": [], "permissions": [], "contributes": {}
    }))
    .expect("清单");
    let bundle = PluginUiBundle {
        plugin_id: PLUGIN.into(),
        plugin_name: "播放".into(),
        official: true,
        items: vec![
            serde_json::from_value(json!({
                "id": "p", "slot": "preview", "kinds": [KIND], "entry": "ui/p.vue",
                "capabilityId": "ui.preview.anime"
            }))
            .expect("界面声明"),
        ],
        templates: BTreeMap::from([(
            "ui/p.vue".to_string(),
            "<template><MediaPlayer/></template>".to_string(),
        )]),
        ..PluginUiBundle::default()
    };
    model.admin.plugin_uis = PluginUis::load(
        &[bundle],
        std::slice::from_ref(&manifest),
        &PluginUis::default(),
    );
    assert_eq!(model.admin.plugin_uis.problem(PLUGIN), None);
    model.admin.plugins.push(manifest);
    let path = model.inspect.open_path().expect("在预览").to_string();
    for row in model.files.rows.iter_mut().filter(|row| row.path == path) {
        row.asset_kind = Some(KIND.into());
    }
    model.reduce(ShellMessage::TaskProgressLoaded(Vec::new()));
    assert!(
        model.plugin_ui.surface(&UiPlace::Preview).is_some(),
        "插件画预览"
    );
}

/// 预览里装着播放器的会话、宿主又没有自己的页面：底下是完整的播放条。
pub(crate) fn with_full_bar(model: &mut ShellViewModel) {
    let path = "notes/page.pdf";
    model.reduce(ShellMessage::SelectFile {
        path: path.into(),
        asset_id: None,
    });
    model.inspect.body = crate::shell::inspect::PreviewBody::Media(model.player.session.clone());
}
