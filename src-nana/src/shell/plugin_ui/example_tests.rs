//! 示例插件「分集命名」在真实外壳里的样子：预览、改动确认、设置和工具页。取数据和事件由示例自己的处理函数回答。
//!
//! 截图留在 `target/nana-live-visual/plugin-example-*.png`。

use std::collections::BTreeMap;

use nana_ui_devtools::agent::{AgentSession, RuntimeAgentSession, protocol::ThemeName};
use serde_json::{Value, json};

use super::session::UiSessions;
use super::tests::{bundled, shows};
use super::*;
use crate::backend::services::repository::{
    FileBrowserSnapshot, PluginConfigSnapshot, PluginUiAction, PluginUiActionKind,
    PluginUiCallRequest, PluginUiCallResponse, PluginUiChange,
};
use crate::shell::view_harness::ShellHarness;
use crate::shell::{
    FileRow, FilesMessage, ShellMessage, ShellPage, ShellViewModel, WorkspacePanel,
};

#[path = "../../../../External/Plugins/example/plugin-ui/src/naming.rs"]
mod naming;

/// 拓展页一屏放得下插件卡片的窗口高度。
const TALL: u32 = 1500;
const PLUGIN: &str = "example.episode-naming";

fn config() -> Value {
    json!({ "separator": " - ", "digits": 2, "episodeTitle": true })
}

/// 两集番剧，装好示例插件。
fn model() -> ShellViewModel {
    let mut model = crate::shell::acceptance_gap_models()
        .into_iter()
        .find(|(name, _)| *name == "live-files-plain")
        .expect("文件页场景")
        .1;
    let entry = |number: u32, title: &str| {
        let name = format!("第{number:02}话.mkv");
        json!({ "path": name, "name": name, "kind": "file", "extension": "mkv",
            "sizeBytes": 1000, "sizeLabel": "312 MB", "modifiedAt": "2026-12-01T08:00:00Z",
            "assetId": format!("a{number}"), "status": "ready", "thumbnailPath": null,
            "thumbnailCustom": false, "tags": [], "aliasPaths": [], "isVirtual": false,
            "assetKind": "anime", "assetGroup": null,
            "metadata": { "title": "雾港列车", "episodeNumber": number, "episodeTitle": title } })
    };
    let entries = [entry(1, "启程"), entry(2, "雾中的站台")];
    let snapshot: FileBrowserSnapshot = serde_json::from_value(json!({
        "repoId": "acceptance-repo", "rootPath": "D:/Libraries", "backendPluginId": "local",
        "backendKind": "filesystem", "cacheState": "ready", "currentPath": "",
        "totalEntries": 2, "loadedCount": 2, "hasMore": false, "entries": entries,
    }))
    .expect("目录快照");
    model.files.rows = snapshot.entries.iter().map(FileRow::from_entry).collect();
    model.page = ShellPage::SelectedFile;
    let (manifest, bundle) = bundled("example/plugin-ui");
    let uis = PluginUis::load(
        &[bundle],
        std::slice::from_ref(&manifest),
        &PluginUis::default(),
    );
    assert_eq!(uis.problem(PLUGIN), None);
    model.admin.tool_pages =
        crate::shell::admin::support::tool_pages_from_plugins(std::slice::from_ref(&manifest));
    model.admin.plugins = vec![manifest];
    model.admin.plugin_uis = uis;
    let values: BTreeMap<String, Value> = serde_json::from_value(config()).expect("配置");
    model.admin.config_snapshots.insert(
        PLUGIN.into(),
        PluginConfigSnapshot {
            plugin_id: PLUGIN.into(),
            data_directory: String::new(),
            schema: Value::Null,
            values,
        },
    );
    model
}

/// 照后端的合同把请求交给示例的处理函数，响应再归约，直到没有新的调用。
fn run(model: &mut ShellViewModel) {
    for _ in 0..4 {
        let effects = UiSessions::take_effects(&mut model.plugin_ui);
        if effects.is_empty() {
            return;
        }
        for effect in effects {
            let UiEffect::Call { call, request, .. } = effect else {
                panic!("只该有界面调用：{effect:?}");
            };
            let response = answer(model, &request);
            let result = Ok(response);
            let message = PluginUiMessage::Answered { call, result };
            model.reduce(ShellMessage::PluginUi(message));
        }
    }
    panic!("界面一直在取数据");
}

fn answer(model: &ShellViewModel, request: &PluginUiCallRequest) -> PluginUiCallResponse {
    let row = model
        .files
        .rows
        .iter()
        .find(|row| request.asset_id.is_some() && row.asset_id == request.asset_id);
    let name = row.map(|row| row.name.trim_end_matches(".mkv"));
    let payload = json!({
        "uiId": request.ui_id, "state": request.state, "event": request.event,
        "asset": row.map(|row| json!({ "id": row.asset_id, "name": name, "fields": row.metadata })),
    });
    let method = if request.event.is_some() {
        "ui.event"
    } else {
        "ui.data"
    };
    let mut answer = naming::handle(method, &payload, &config()).expect("示例的响应");
    let actions = answer["actions"].as_array().into_iter().flatten();
    let actions = actions
        .map(|action| PluginUiAction {
            kind: PluginUiActionKind::Rename,
            asset_id: action["assetId"].as_str().expect("素材").into(),
            name: name.expect("名字").into(),
            path: row.expect("素材").path.clone(),
            changes: vec![PluginUiChange {
                field: "name".into(),
                before: json!(name),
                after: action["args"]["name"].clone(),
            }],
        })
        .collect();
    PluginUiCallResponse {
        instance_id: request.instance_id.clone(),
        request_id: request.request_id.clone(),
        data: Some(answer["data"].take()).filter(|data| !data.is_null()),
        actions,
        error: None,
    }
}

fn shot(model: &ShellViewModel, name: &str, theme: ThemeName, (width, height): (u32, u32)) {
    let document = crate::acceptance_document_at_width(model.clone(), width as f32).expect("文档");
    let mut session = RuntimeAgentSession::new(document, width, height).expect("会话");
    session.set_theme(theme).expect("主题");
    session.flush().expect("排版");
    // 离屏会话没有帧时钟，对话框的进场动效要推着走完。
    let context = session.document_mut().context_mut();
    let now = context.animation_now();
    context.advance_animations(now + std::time::Duration::from_secs(1));
    session.flush().expect("动效走完后的排版");
    let directory =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/nana-live-visual");
    std::fs::create_dir_all(&directory).expect("截图目录");
    let path = directory.join(format!("plugin-example-{name}-{theme:?}.png"));
    session.screenshot_png(path).expect("截图");
}

#[test]
fn the_example_previews_and_proposes_a_name() {
    let mut model = model();
    model.reduce(ShellMessage::Files(FilesMessage::OpenRow(
        "第01话.mkv".into(),
    )));
    run(&mut model);
    let mut harness = ShellHarness::mount(model);
    assert!(shows(&harness.window, "可以改成：雾港列车 - 01 - 启程"));
    shot(&harness.model, "preview", ThemeName::Light, (1440, 900));
    shot(&harness.model, "preview", ThemeName::Dark, (1100, 900));
    harness.click_label("改名");
    run(&mut harness.model);
    assert!(actions::confirming(&harness.model));
    shot(&harness.model, "confirm", ThemeName::Light, (1440, 900));
}

#[test]
fn the_example_draws_its_settings_and_tool_page() {
    let mut model = model();
    model.workspace.panel = WorkspacePanel::Extensions;
    model.reduce(ShellMessage::PluginUi(PluginUiMessage::Refresh(0)));
    run(&mut model);
    let tool = model.plugin_ui.surface(&UiPlace::Tool(
        model
            .admin
            .plugin_uis
            .tools(PLUGIN, "example.episode-naming.try")[0]
            .stamp,
    ));
    assert!(tool.is_some_and(|tool| tool.notice.is_none()));
    let mut harness = ShellHarness::mount(model);
    let input = harness.input("作品");
    harness.focus(input);
    harness.type_text("雾港列车");
    harness.sync();
    harness.flush();
    harness.click_label("看结果");
    run(&mut harness.model);
    harness.sync();
    harness.flush();
    assert!(shows(&harness.window, "雾港列车 - 01"));
    shot(&harness.model, "tool", ThemeName::Light, (1440, 900));

    let mut model = harness.model.clone();
    model.admin.active_settings_plugin_id = Some(PLUGIN.into());
    model.reduce(ShellMessage::PluginUi(PluginUiMessage::Refresh(0)));
    run(&mut model);
    // 设置在工具页下面的插件卡片里，窗口够高才点得到。
    let mut harness = ShellHarness::mount_at(model, 1440.0, TALL as f32);
    assert!(shows(&harness.window, "例如：星海旅人 - 03 - 启程"));
    harness.click_label("下划线");
    run(&mut harness.model);
    harness.sync();
    harness.flush();
    assert!(shows(&harness.window, "例如：星海旅人_03_启程"));
    shot(&harness.model, "settings", ThemeName::Light, (1440, TALL));
    shot(&harness.model, "settings", ThemeName::Dark, (1100, TALL));
}
