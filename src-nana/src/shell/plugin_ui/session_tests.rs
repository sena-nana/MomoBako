//! 会话、内置事件、过期响应、设置草稿和改动确认。

use std::collections::BTreeMap;

use serde_json::json;

use super::*;
use crate::backend::services::repository::{
    PluginConfigSnapshot, PluginManifest, PluginUiActionKind, PluginUiActionsResult,
    PluginUiBundle, PluginUiChange,
};
use crate::shell::plugin_ui::PluginUis;
use crate::shell::view_harness::ShellHarness;
use crate::shell::{FileRow, WorkspacePanel, admin::AdminEffect};

const PLUGIN: &str = "user.works";
const REPO: &str = "acceptance-repo";

const PREVIEW: &str = r#"<template><Column>
<Text>{{ asset.name }}</Text>
<Text v-if="data">{{ data.line }}</Text>
<Text>{{ state.tab }}</Text>
<Button label="整理名称" @click="tidy(asset.id, state.tab)"/>
<TextInput label="备注" v-model="state.tab"/>
</Column></template>"#;
const SETTINGS: &str = "<template><Text>{{ config.server }} {{ state.limit }}</Text></template>";
const TOOL: &str = r#"<template><Text>{{ data.line }}</Text></template>"#;

fn manifest() -> PluginManifest {
    serde_json::from_value(json!({
        "pluginId": PLUGIN, "name": "作品", "version": "1.0.0", "description": "", "kind": "tool", "sdk": "backend", "entry": {}, "compat": { "sdkVersion": "1" },
        "enabled": true, "source": "user", "runtime": "process", "status": "ready",
        "capabilities": [], "permissions": [],
        "contributes": {
            "uiHandler": { "data": { "action": "ui.data" }, "event": { "action": "ui.event" } },
            "toolPages": [{ "toolPageId": "user.works.tool", "label": "整理" }],
            "settings": { "fields": [
                { "key": "server", "label": "服务器", "type": "string" },
                { "key": "limit", "label": "上限", "type": "number", "default": 5 }
            ] }
        }
    }))
    .expect("清单")
}

fn uis(manifest: &PluginManifest) -> PluginUis {
    let item = |value| serde_json::from_value(value).expect("界面声明");
    let bundle = PluginUiBundle {
        plugin_id: PLUGIN.into(),
        plugin_name: "作品".into(),
        official: true,
        items: vec![
            item(
                json!({ "id": "p", "slot": "preview", "kinds": ["anime"], "entry": "ui/p.vue",
                "capabilityId": "ui.preview.anime", "state": { "tab": "简介" } }),
            ),
            item(json!({ "id": "s", "slot": "settings", "entry": "ui/s.vue",
                "state": { "limit": 1, "server": "", "tab": "a" } })),
            item(json!({ "id": "t", "slot": "tool", "entry": "ui/t.vue",
                "toolPageId": "user.works.tool" })),
        ],
        templates: BTreeMap::from([
            ("ui/p.vue".to_string(), PREVIEW.to_string()),
            ("ui/s.vue".to_string(), SETTINGS.to_string()),
            ("ui/t.vue".to_string(), TOOL.to_string()),
        ]),
        ..PluginUiBundle::default()
    };
    let loaded = PluginUis::load(
        &[bundle],
        std::slice::from_ref(manifest),
        &PluginUis::default(),
    );
    assert_eq!(loaded.problem(PLUGIN), None);
    loaded
}

/// 文件页里两集番剧，插件已经装好。
fn model() -> ShellViewModel {
    let mut model = crate::shell::acceptance_gap_models()
        .into_iter()
        .find(|(name, _)| *name == "live-files-plain")
        .expect("文件页场景")
        .1;
    let file = model
        .files
        .rows
        .iter()
        .find(|row| row.kind == "file")
        .expect("文件")
        .clone();
    let row = |id: &str| FileRow {
        path: format!("{id}.mkv"),
        name: format!("{id}.mkv"),
        asset_id: Some(id.into()),
        asset_kind: Some("anime".into()),
        ..file.clone()
    };
    model.files.rows = vec![row("a1"), row("a2")];
    model.page = crate::shell::ShellPage::SelectedFile;
    model.admin.plugins = vec![manifest()];
    model.admin.plugin_uis = uis(&model.admin.plugins[0]);
    assert_eq!(model.workspace.active_repo_id.as_deref(), Some(REPO));
    model
}

fn open(model: &mut ShellViewModel, id: &str) {
    model.reduce(ShellMessage::Files(FilesMessage::OpenRow(format!(
        "{id}.mkv"
    ))));
}

/// 取走这次归约排下的界面调用。
fn calls(model: &mut ShellViewModel) -> Vec<(UiCall, PluginUiCallRequest, PluginUiCancellation)> {
    let effects = model.plugin_ui.take_effects();
    effects
        .into_iter()
        .map(|effect| match effect {
            UiEffect::Call {
                call,
                request,
                cancellation,
            } => (call, *request, cancellation),
            other => panic!("不该有别的请求：{other:?}"),
        })
        .collect()
}

fn response(value: Value) -> PluginUiCallResponse {
    PluginUiCallResponse {
        instance_id: String::new(),
        request_id: String::new(),
        data: Some(value),
        actions: Vec::new(),
        error: None,
    }
}

fn answer(
    model: &mut ShellViewModel,
    call: &UiCall,
    result: Result<PluginUiCallResponse, PluginCallError>,
) {
    let call = call.clone();
    model.reduce(ShellMessage::PluginUi(PluginUiMessage::Answered {
        call,
        result,
    }));
}

fn data(model: &ShellViewModel) -> Value {
    let shown = model
        .plugin_ui
        .surface(&UiPlace::Preview)
        .expect("预览会话");
    shown.data["data"].clone()
}

fn send(model: &mut ShellViewModel, name: &str, args: Vec<Value>) {
    let session = &model.plugin_ui.open[&UiPlace::Preview];
    let event = UiEvent {
        ui: session.ui.stamp,
        instance: Some(session.instance),
        asset_id: None,
        name: name.into(),
        args,
        state: session.local.get(),
    };
    model.reduce(ShellMessage::PluginUi(PluginUiMessage::Event(event)));
}

#[test]
fn a_preview_fetches_for_its_asset_and_drops_what_comes_late() {
    let mut model = model();
    open(&mut model, "a1");
    let first = calls(&mut model);
    assert_eq!(first.len(), 1);
    let (call, request, cancellation) = &first[0];
    assert_eq!(request.asset_id.as_deref(), Some("a1"));
    assert_eq!(request.repo_id, REPO);
    assert_eq!(request.state, json!({ "tab": "简介" }));
    answer(&mut model, call, Ok(response(json!({ "line": "一" }))));
    assert_eq!(data(&model), json!({ "line": "一" }));
    assert!(calls(&mut model).is_empty(), "没变就不重取");

    // 内容变了：保留旧内容，重新取。
    model.files.rows[0]
        .metadata
        .insert("episodeNumber".into(), json!(3));
    model.reduce(ShellMessage::PluginUi(PluginUiMessage::Refresh(0)));
    let again = calls(&mut model);
    assert_eq!(again.len(), 1);
    assert_eq!(data(&model), json!({ "line": "一" }));
    answer(&mut model, call, Ok(response(json!({ "line": "过期" }))));
    assert_eq!(data(&model), json!({ "line": "一" }), "旧请求的响应不要");
    assert!(!cancellation.is_cancelled() || !again[0].2.is_cancelled());

    open(&mut model, "a2");
    assert!(again[0].2.is_cancelled(), "换了素材，在途的取消");
    assert_eq!(data(&model), Value::Null, "上一个素材的数据不带过来");
    answer(
        &mut model,
        &again[0].0,
        Ok(response(json!({ "line": "晚到" }))),
    );
    assert_eq!(data(&model), Value::Null);

    let current = calls(&mut model);
    model.reduce(ShellMessage::Files(FilesMessage::ExitPreview));
    assert!(model.plugin_ui.surface(&UiPlace::Preview).is_none());
    assert!(current[0].2.is_cancelled(), "离开预览就取消");
}

#[test]
fn a_failed_fetch_says_why_and_keeps_the_old_data() {
    let mut model = model();
    open(&mut model, "a1");
    let first = calls(&mut model).remove(0);
    answer(&mut model, &first.0, Ok(response(json!({ "line": "一" }))));
    let instance = first.0.instance.expect("会话");
    model.reduce(ShellMessage::PluginUi(PluginUiMessage::Refresh(instance)));
    let second = calls(&mut model).remove(0);
    let error = PluginCallError {
        code: plugin_error::UI_REPOSITORY_UNAVAILABLE.into(),
        message: "database is locked".into(),
    };
    answer(&mut model, &second.0, Err(error));
    let shown = model.plugin_ui.surface(&UiPlace::Preview).expect("会话");
    let notice = shown.notice.expect("说明");
    assert!(notice.text.contains("先在应用里打开它"), "{}", notice.text);
    assert!(notice.retry);
    assert_eq!(data(&model), json!({ "line": "一" }));
    model.reduce(ShellMessage::PluginUi(PluginUiMessage::Refresh(instance)));
    let third = calls(&mut model).remove(0);
    answer(&mut model, &third.0, Ok(response(json!({ "line": "二" }))));
    let shown = model.plugin_ui.surface(&UiPlace::Preview).expect("会话");
    assert_eq!(shown.notice, None, "取到以后说明收起");
}

#[test]
fn built_in_events_stay_in_the_host_and_others_go_to_the_plugin() {
    let mut model = model();
    open(&mut model, "a1");
    let fetch = calls(&mut model).remove(0);
    send(&mut model, "open", vec![json!("a2")]);
    assert_eq!(model.inspect.target_path.as_deref(), Some("a2.mkv"));
    assert!(fetch.2.is_cancelled());
    calls(&mut model);

    send(&mut model, "open", vec![json!("elsewhere")]);
    let shown = model.plugin_ui.surface(&UiPlace::Preview).expect("会话");
    assert!(shown.notice.expect("说明").text.contains("不在当前列表"));
    assert_eq!(model.inspect.target_path.as_deref(), Some("a2.mkv"));

    send(&mut model, "mark", vec![json!("x"), json!(2)]);
    let (call, request, _) = calls(&mut model).remove(0);
    let event = request.event.expect("事件");
    assert_eq!((event.name.as_str(), event.args), ("mark", json!(["x", 2])));
    assert_eq!(request.asset_id.as_deref(), Some("a2"));
    answer(&mut model, &call, Ok(response(json!({ "line": "新" }))));
    assert_eq!(
        data(&model),
        json!({ "line": "新" }),
        "事件带回的数据直接换上"
    );
}

#[test]
fn a_filter_that_would_become_another_condition_is_refused() {
    let mut model = model();
    open(&mut model, "a1");
    send(
        &mut model,
        "filter",
        vec![json!("studio"), json!("A,rating=5")],
    );
    assert!(model.inspect.filters.metadata_filters.is_empty());
    send(&mut model, "filter", vec![json!("studio"), json!("京阿尼")]);
    assert_eq!(model.inspect.filters.metadata_filters, "studio=京阿尼");
}

fn rename(after: &str) -> PluginUiAction {
    PluginUiAction {
        kind: PluginUiActionKind::Rename,
        asset_id: "a1".into(),
        name: "a1".into(),
        path: "a1.mkv".into(),
        changes: vec![PluginUiChange {
            field: "name".into(),
            before: json!("a1"),
            after: json!(after),
        }],
    }
}

fn actions(model: &mut ShellViewModel, message: ActionsMessage) {
    model.reduce(ShellMessage::PluginUi(PluginUiMessage::Actions(message)));
}

#[test]
fn proposed_changes_run_only_after_the_user_agrees_and_can_be_undone() {
    let mut model = model();
    open(&mut model, "a1");
    calls(&mut model);
    send(&mut model, "tidy", Vec::new());
    let (call, ..) = calls(&mut model).remove(0);
    let mut proposed = response(Value::Null);
    proposed.actions = vec![rename("第一集")];
    answer(&mut model, &call, Ok(proposed.clone()));
    assert!(actions::confirming(&model));
    assert!(model.plugin_ui.take_effects().is_empty(), "没点执行不动");

    // 还没处理完时又提一组：不接，写明原因。
    answer(&mut model, &call, Ok(proposed));
    assert!(model.plugin_ui.notice(call.ui).is_some());

    actions(&mut model, ActionsMessage::Confirm);
    actions(&mut model, ActionsMessage::Confirm);
    let effects = model.plugin_ui.take_effects();
    let [
        UiEffect::Apply {
            plugin_id,
            actions: sent,
            ..
        },
    ] = effects.as_slice()
    else {
        panic!("只执行一次：{effects:?}");
    };
    assert_eq!((plugin_id.as_str(), sent.len()), (PLUGIN, 1));
    actions(&mut model, ActionsMessage::Close);
    assert!(actions::confirming(&model), "执行中不能关");
    let done = PluginUiDone {
        action: rename("第一集"),
        revision_id: None,
    };
    let result = PluginUiActionsResult {
        done: vec![done],
        failures: Vec::new(),
    };
    actions(
        &mut model,
        ActionsMessage::Applied {
            repo_id: REPO.into(),
            result: Ok(result.clone()),
        },
    );
    assert_eq!(model.inspect.target_path.as_deref(), Some("第一集.mkv"));
    assert_eq!(model.files.rows[0].path, "第一集.mkv");

    actions(&mut model, ActionsMessage::Undo);
    let effects = model.plugin_ui.take_effects();
    let undos = |effect: &&UiEffect| matches!(effect, UiEffect::Undo { .. });
    assert_eq!(effects.iter().filter(undos).count(), 1);
    actions(
        &mut model,
        ActionsMessage::Undone {
            repo_id: REPO.into(),
            result: Ok(result),
        },
    );
    assert_eq!(model.inspect.target_path.as_deref(), Some("a1.mkv"));
    actions(&mut model, ActionsMessage::Close);
    assert!(!actions::confirming(&model));
}

/// 在拓展页打开这个插件的设置和工具页。
fn extensions(model: &mut ShellViewModel) {
    let values = BTreeMap::from([("server".to_string(), json!("旧"))]);
    let snapshot = PluginConfigSnapshot {
        plugin_id: PLUGIN.into(),
        data_directory: String::new(),
        schema: Value::Null,
        values: values.into_iter().collect(),
    };
    model.admin.config_snapshots.insert(PLUGIN.into(), snapshot);
    model.admin.tool_pages = admin::support::tool_pages_from_plugins(&model.admin.plugins);
    model.admin.active_settings_plugin_id = Some(PLUGIN.into());
    model.workspace.panel = WorkspacePanel::Extensions;
    model.reduce(ShellMessage::PluginUi(PluginUiMessage::Refresh(0)));
}

#[test]
fn a_settings_draft_is_checked_as_a_whole_before_it_is_saved() {
    let mut model = model();
    extensions(&mut model);
    let local = model.plugin_ui.open[&UiPlace::Settings].local.clone();
    let start = json!({ "server": "旧", "limit": 5, "tab": "a" });
    assert_eq!(*local.get(), start, "草稿从现在的配置开始");
    model.admin.take_effects();
    let save = |model: &mut ShellViewModel, draft: Value| {
        local.set(Arc::new(draft));
        model.reduce(ShellMessage::PluginUi(PluginUiMessage::SaveSettings));
        let effects = model.admin.take_effects();
        effects
            .into_iter()
            .filter_map(|effect| match effect {
                AdminEffect::SetConfig { key, value, .. } => Some((key, value)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let wrong = json!({ "server": "新", "limit": "很多", "tab": "b" });
    assert!(save(&mut model, wrong).is_empty(), "有一个不对就都不写");
    assert!(model.admin.action_error.contains("上限"));
    let right = json!({ "server": "新", "limit": 5, "tab": "b" });
    assert_eq!(save(&mut model, right), [("server".into(), json!("新"))]);
}

fn shows(harness: &ShellHarness, text: &str) -> bool {
    crate::shell::plugin_ui::tests::shows(&harness.window, text)
}

#[test]
fn the_surfaces_show_up_where_they_belong_and_take_input() {
    let mut start = model();
    open(&mut start, "a1");
    let (call, ..) = calls(&mut start).remove(0);
    answer(&mut start, &call, Ok(response(json!({ "line": "第一句" }))));
    let mut harness = ShellHarness::mount(start);
    assert!(shows(&harness, "第一句") && shows(&harness, "简介"));
    let input = harness.input("备注");
    harness.focus(input);
    harness.type_text("改");
    harness.sync();
    harness.click_label("整理名称");
    let (_, request, _) = calls(&mut harness.model).remove(0);
    let event = request.event.expect("事件");
    let typed = request.state["tab"].as_str().expect("状态").to_string();
    assert!(typed.contains('改') && typed != "改", "{typed}");
    assert_eq!(
        (event.name.as_str(), event.args),
        ("tidy", json!(["a1", typed]))
    );
    harness.apply(ShellMessage::Files(FilesMessage::ExitPreview));
    harness.finish_motion();
    assert!(!shows(&harness, "第一句"));

    let mut model = model();
    extensions(&mut model);
    let (call, ..) = calls(&mut model).remove(0);
    answer(
        &mut model,
        &call,
        Ok(response(json!({ "line": "工具内容" }))),
    );
    let harness = ShellHarness::mount(model);
    assert!(shows(&harness, "工具内容"));
    assert!(shows(&harness, "旧 5"), "设置界面代替字段表单");
}
