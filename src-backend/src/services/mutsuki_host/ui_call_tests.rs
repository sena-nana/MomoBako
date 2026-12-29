//! 从安装包到子进程的整条路径：界面调用的入口检查、权限拦截和进程重启。

use std::io::Write;

use serde_json::json;

use super::*;
use crate::services::plugin_error::*;
use crate::services::repository::test_support::{
    create_repository_without_initial_sync, create_test_state, insert_asset_metadata_number,
    install_library_kind_plugin, test_asset_id,
};
use crate::services::repository::{
    runtime_plugins_dir, Alone, NeverCancelled, OperationAction, OperationRequest,
    PluginCallRequest, PluginInstallRequest, PluginUiCallKind, PluginUiCallRequest,
    PluginUiCallResponse, PluginUiEvent, RepositoryState, SyncRequest, PLUGIN_UI_REQUEST_LIMIT,
};
use crate::services::runtime::external_api::ExternalApi;
use crate::services::runtime::watcher::RepositoryWatcher;

pub(super) const PLUGIN_ID: &str = "user.ui-sample";

pub(super) struct Fixture {
    pub(super) runtime: RepositoryRuntime,
    pub(super) host: Arc<MomoPluginRuntime>,
    root: PathBuf,
    pub(super) repo_id: String,
}

impl Fixture {
    /// 建一个有 `clip.mkv` 的资源库，按正常安装流程装上假插件，再给当前线程装宿主。
    fn new(label: &str, permissions: &[&str], handler: Value) -> Self {
        Self::with_manifest(label, &manifest(permissions, handler))
    }

    pub(super) fn with_manifest(label: &str, manifest: &Value) -> Self {
        Self::with_package(label, |package| write_package(package, manifest))
    }

    /// `write` 把安装包写到给它的路径。
    pub(super) fn with_package(label: &str, write: impl FnOnce(&Path)) -> Self {
        let (state, root, repo_root, _) = create_test_state(label);
        fs::write(repo_root.join("clip.mkv"), "clip").unwrap();
        fs::write(repo_root.join("gone.mkv"), "gone").unwrap();
        let repo_id = create_repository_without_initial_sync(&state, &repo_root);
        install_library_kind_plugin(
            &state,
            "momobako.library.sample",
            json!({ "id": "sample", "match": [{ "extensions": ["mkv"] }],
                "fields": ["episodeNumber", "sessionToken", "author"] }),
        );
        let sync = || {
            state
                .sync_repository(SyncRequest {
                    repo_id: repo_id.clone(),
                })
                .unwrap()
        };
        sync();
        fs::remove_file(repo_root.join("gone.mkv")).unwrap();
        sync();
        for key in ["episodeNumber", "sessionToken", "undeclared"] {
            insert_asset_metadata_number(&state, &repo_id, "clip.mkv", key, "7");
        }
        // 声明过的字段，但里层带着凭据。
        insert_asset_metadata_number(
            &state,
            &repo_id,
            "clip.mkv",
            "author",
            r#"{"name":"a","account":[{"cookie":"x"}]}"#,
        );
        install_package(&state, &root, write);
        let repository_state = Arc::new(state);
        let write_lock = Arc::default();
        let runtime = RepositoryRuntime {
            external_api: Arc::new(
                ExternalApi::idle(
                    &root.join("state"),
                    repository_state.clone(),
                    Arc::clone(&write_lock),
                )
                .unwrap(),
            ),
            watcher_handle: RepositoryWatcher::start(
                repository_state.clone(),
                Arc::clone(&write_lock),
            )
            .unwrap(),
            repository_state,
            write_lock,
        };
        let tasks = Arc::new(MomoTaskRuntime::new(runtime.clone()));
        let host = Arc::new(MomoPluginRuntime::new(runtime.clone(), tasks));
        host.reload().expect("sample plugin should load");
        TEST_HOST.with(|slot| *slot.borrow_mut() = Some(host.clone()));
        Self {
            runtime,
            host,
            root,
            repo_id,
        }
    }

    /// 再装一个假插件。
    pub(super) fn install(&self, manifest: &Value) {
        let write = |package: &Path| write_package(package, manifest);
        install_package(&self.runtime.repository_state, &self.root, write);
        self.host.reload().expect("插件重新加载");
    }

    fn data(&self, state: Value) -> PluginUiCallRequest {
        PluginUiCallRequest {
            plugin_id: PLUGIN_ID.to_string(),
            kind: PluginUiCallKind::Data,
            repo_id: self.repo_id.clone(),
            ui_id: "sample-view".to_string(),
            instance_id: "i1".to_string(),
            request_id: "r1".to_string(),
            asset_id: None,
            query: None,
            state,
            event: None,
        }
    }

    fn asset(&self, path: &str) -> String {
        test_asset_id(&self.repo_id, path)
    }

    fn send(&self, request: PluginUiCallRequest) -> Result<PluginUiCallResponse, PluginCallError> {
        crate::app::plugin::PluginService::new(self.runtime.clone())
            .call_plugin_ui(request, &PluginUiCancellation::new())
    }

    fn refused(&self, request: PluginUiCallRequest) -> String {
        self.send(request)
            .expect_err("request should be refused")
            .code
    }

    /// 假插件把 `output` 当响应交回，单引号代替双引号。
    fn reply(&self, output: &str) -> PluginUiCallRequest {
        self.data(json!({ "mode": "output", "output": output }))
    }

    /// 和 `reply` 一样，但当成用户触发的事件：只有事件的响应能带候选动作。
    fn event_reply(&self, output: &str) -> PluginUiCallRequest {
        let mut request = self.reply(output);
        request.kind = PluginUiCallKind::Event;
        request.event = Some(PluginUiEvent {
            name: "tidy".into(),
            args: Value::Null,
        });
        request
    }

    fn call(&self, method: &str, payload: Value) -> Result<Value, String> {
        self.runtime
            .repository_state
            .call_plugin(PluginCallRequest {
                plugin_id: PLUGIN_ID.to_string(),
                method: method.to_string(),
                repository_id: None,
                payload,
            })
            .map(|result| result.payload)
    }

    /// 改写已安装的包并重载。`install` 为假时放到插件目录根下，当没校验过的旧包。
    pub(super) fn replace_plugin(&self, manifest: &Value, folder: &str) {
        let plugins = runtime_plugins_dir(&self.root.join("state"));
        for entry in fs::read_dir(plugins.join("user")).unwrap() {
            fs::remove_file(entry.unwrap().path()).unwrap();
        }
        let folder = plugins.join(folder);
        fs::create_dir_all(&folder).unwrap();
        write_package(&folder.join("replaced.momoplug"), manifest);
        self.host.reload().unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        TEST_HOST.with(|slot| slot.borrow_mut().take());
        if let Ok(slots) = self
            .host
            .slots
            .write()
            .map(|mut slots| std::mem::take(&mut *slots))
        {
            drain_slots(slots);
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn both_handlers() -> Value {
    json!({ "data": { "action": "ui.data" }, "event": { "action": "ui.event" } })
}

pub(super) fn manifest(permissions: &[&str], handler: Value) -> Value {
    json!({
        "pluginId": PLUGIN_ID, "name": "UI Sample", "version": "0.1.0", "kind": "service",
        "description": "", "capabilities": [], "enabled": true, "sdk": "backend",
        "runtime": "process", "entry": { "backend": { "executable": "runner" } },
        "source": "user", "status": "ready", "compat": { "sdkVersion": "1" },
        "permissions": permissions, "contributes": { "uiHandler": handler },
        // 插件自己写的来源和信任级别不能算数。
        "provenance": "bundled", "trustLevel": "trusted"
    })
}

/// 按正常安装流程装上，`write` 把安装包写到给它的路径。
fn install_package(state: &RepositoryState, root: &Path, write: impl FnOnce(&Path)) {
    let package = root.join("sample.momoplug");
    write(&package);
    state
        .install_plugin_from_archive(PluginInstallRequest {
            package_path: package.to_string_lossy().to_string(),
        })
        .unwrap();
}

/// 写一个合法的 v2 进程插件包，两份清单里的运行文件都是编好的假插件。
fn write_package(path: &Path, manifest: &Value) {
    let source = include_str!("../../../../External/Plugins/service-archive-preview/plugin.toml");
    let plugin_id = manifest["pluginId"].as_str().unwrap();
    let guest = plugin_permissions::tests::single_line_tables(source)
        .replace("momobako.service.archive-preview", plugin_id)
        .replace("momobako_service_archive_preview_runner.exe", "runner")
        .replace("0.1.0", manifest["version"].as_str().unwrap());
    write_package_files(path, manifest, "runner", &guest);
}

/// 按给的两份清单打包，`executable` 那个文件放假插件，执行清单里的哈希换成它的。
pub(super) fn write_package_files(path: &Path, manifest: &Value, executable: &str, guest: &str) {
    let plugin_id = manifest["pluginId"].as_str().unwrap();
    let runner = fs::read(test_plugin::executable()).unwrap();
    let digest = format!("sha256:{}", hex::encode(Sha256::digest(&runner)));
    let guest = guest.replace("sha256:build", &digest);
    let envelope = json!({
        "formatVersion": 2, "pluginId": plugin_id, "version": manifest["version"],
        "targetTriple": env!("MOMO_TARGET_TRIPLE"), "deployment": "process",
        "productManifest": "manifest.json", "runtimeManifest": "plugin.toml",
        "artifacts": [
            { "role": "runner", "path": executable, "sha256": digest, "executable": true }
        ]
    });
    let mut archive = zip::ZipWriter::new(File::create(path).unwrap());
    for (name, bytes) in [
        ("manifest.json", manifest.to_string().into_bytes()),
        ("momobako.package.json", envelope.to_string().into_bytes()),
        ("plugin.toml", guest.into_bytes()),
        (executable, runner),
    ] {
        archive
            .start_file(
                format!("sample/{name}"),
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        archive.write_all(&bytes).unwrap();
    }
    archive.finish().unwrap();
}

#[test]
fn a_verified_user_plugin_receives_only_the_contract_fields() {
    let fixture = Fixture::new("ui-call-contract", &["readMetadata"], both_handlers());
    let mut request = fixture.data(json!({ "tab": "all" }));
    request.asset_id = Some(fixture.asset("clip.mkv"));
    request.query = Some(json!({ "page": 2 }));
    let response = fixture.send(request).unwrap();
    assert_eq!(
        (response.instance_id.as_str(), response.request_id.as_str()),
        ("i1", "r1")
    );
    let sent = response.data.unwrap()["request"]
        .as_str()
        .unwrap()
        .to_string();
    let sent: Value = serde_json::from_str(&sent).unwrap();
    assert_eq!(sent["method"], "ui.data");
    let payload = sent["payload"].as_object().unwrap();
    let mut keys = payload.keys().map(String::as_str).collect::<Vec<_>>();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "asset",
            "instanceId",
            "query",
            "repoId",
            "requestId",
            "state",
            "uiId"
        ]
    );
    let asset = payload["asset"].as_object().unwrap();
    assert_eq!(asset["name"], "clip");
    assert_eq!(asset["kind"], "sample");
    assert_eq!(
        asset["fields"],
        json!({ "episodeNumber": 7 }),
        "未声明的字段和任何一层带凭据的字段不给"
    );
    assert!(!asset.contains_key("localAbsolutePath") && !asset.contains_key("sourcePayload"));

    let mut event = fixture.data(json!({}));
    event.kind = PluginUiCallKind::Event;
    event.event = Some(PluginUiEvent {
        name: "vote".into(),
        args: json!([1]),
    });
    let sent = fixture.send(event).unwrap().data.unwrap()["request"].to_string();
    assert!(sent.contains("ui.event") && sent.contains("vote"));
}

#[test]
fn malformed_or_sensitive_requests_never_reach_the_plugin() {
    let fixture = Fixture::new("ui-call-refuse", &["readMetadata"], both_handlers());
    let event = |name: &str, args: Value| {
        let mut request = fixture.data(json!({}));
        request.kind = PluginUiCallKind::Event;
        request.event = Some(PluginUiEvent {
            name: name.into(),
            args,
        });
        request
    };
    let mut invalid = vec![
        fixture.data(json!({ "config": {} })),
        fixture.data(json!({ "form": [{ "accountCookie": "x" }] })),
        fixture.data(json!({ "text": "x".repeat(PLUGIN_UI_REQUEST_LIMIT) })),
        event("open", json!({})),
        event("save", json!({ "accessToken": "x" })),
    ];
    let mut with_query = fixture.data(json!({}));
    with_query.query = Some(json!({ "repoRoot": "/" }));
    invalid.push(with_query);
    let mut missing_event = event("save", json!({}));
    missing_event.event = None;
    invalid.push(missing_event);
    let mut data_with_event = event("save", json!({}));
    data_with_event.kind = PluginUiCallKind::Data;
    invalid.push(data_with_event);
    let mut blank = fixture.data(json!({}));
    blank.request_id = " ".into();
    invalid.push(blank);
    let mut unknown_repo = fixture.data(json!({}));
    unknown_repo.repo_id = "other".into();
    invalid.push(unknown_repo);
    for request in invalid {
        assert_eq!(
            fixture.refused(request.clone()),
            UI_INVALID_REQUEST,
            "{request:?}"
        );
    }
    // 设置字段可以叫 token：草稿里的同名值不交给插件，其余照常。
    let draft = fixture.data(json!({ "mode": "echo", "token": "x", "password": "y" }));
    let reached = fixture.send(draft).unwrap().data.unwrap_or_default();
    assert!(!reached.to_string().contains("password"), "{reached}");

    let raw = json!({
        "pluginId": PLUGIN_ID, "kind": "data", "repoId": "r", "uiId": "u", "instanceId": "i",
        "requestId": "q", "repositoryId": "r"
    });
    assert!(serde_json::from_value::<PluginUiCallRequest>(raw).is_err());

    for asset in ["no-such-asset".to_string(), fixture.asset("gone.mkv")] {
        let mut request = fixture.data(json!({}));
        request.asset_id = Some(asset);
        assert_eq!(fixture.refused(request), UI_ASSET_NOT_FOUND);
    }
    let error = fixture.call("momobako.ui.data", json!({})).unwrap_err();
    assert!(
        error.contains(UI_INVALID_REQUEST),
        "普通调用不能绕过界面通道：{error}"
    );
}

#[test]
fn permissions_gate_assets_actions_and_plain_calls() {
    let fixture = Fixture::new("ui-call-permission", &["suggestMove"], both_handlers());
    let mut request = fixture.data(json!({}));
    request.asset_id = Some(fixture.asset("clip.mkv"));
    assert_eq!(fixture.refused(request), PERMISSION_DENIED);
    fixture.send(fixture.data(json!({}))).unwrap();

    let action = |kind: &str, asset: &str| {
        fixture.event_reply(&format!(
            "{{'actions':[{{'kind':'{kind}','assetId':'{asset}','args':{{'directory':'sorted'}}}}]}}"
        ))
    };
    let clip = fixture.asset("clip.mkv");
    let accepted = fixture.send(action("entry.move", &clip)).unwrap();
    assert_eq!(accepted.actions[0].asset_id, clip);
    assert_eq!(
        fixture.refused(action("metadata.update", &clip)),
        PERMISSION_DENIED
    );
    assert_eq!(
        fixture.refused(action("entry.move", "elsewhere")),
        UI_ASSET_NOT_FOUND
    );
    assert_eq!(
        fixture.refused(action("entry.delete", &clip)),
        UI_INVALID_RESPONSE
    );

    let log = test_plugin::call_log("denied");
    let error = fixture
        .call(
            "filesystem.deleteEntry",
            json!({ "log": log, "tag": "denied" }),
        )
        .unwrap_err();
    assert!(
        error.contains(PERMISSION_DENIED) && error.contains("filesystem:write"),
        "{error}"
    );
    assert!(
        test_plugin::logged(&log).is_empty(),
        "被拒绝的调用不能发给插件"
    );
    fixture.call("service.ping", json!({})).unwrap();
}

/// 候选动作先变成给用户确认的清单，执行后能整批撤销；确认期间又改过的不动。
#[test]
fn confirmed_actions_are_applied_and_undone() {
    let fixture = Fixture::new(
        "ui-call-actions",
        &["writeCandidates", "suggestRename", "suggestMove"],
        both_handlers(),
    );
    let clip = fixture.asset("clip.mkv");
    let repo_root = fixture.root.join("repo");
    fs::create_dir_all(repo_root.join("sorted")).unwrap();
    let actions = |items: &[(&str, &str)]| {
        let items = items
            .iter()
            .map(|(kind, args)| format!("{{'kind':'{kind}','assetId':'{clip}','args':{args}}}"))
            .collect::<Vec<_>>();
        fixture.event_reply(&format!("{{'actions':[{}]}}", items.join(",")))
    };
    for bad in [
        ("metadata.update", "{'fields':{'rating':5}}"),
        ("metadata.update", "{'fields':{'sessionToken':'x'}}"),
        ("metadata.update", "{}"),
        ("entry.rename", "{'name':'../clip'}"),
        ("entry.move", "{'directory':'../out'}"),
    ] {
        assert_eq!(
            fixture.refused(actions(&[bad])),
            UI_INVALID_RESPONSE,
            "{bad:?}"
        );
    }
    let response = fixture
        .send(actions(&[
            ("metadata.update", "{'fields':{'episodeNumber':8}}"),
            ("entry.rename", "{'name':'第 8 集'}"),
            ("entry.move", "{'directory':'sorted'}"),
            ("entry.rename", "{'name':'clip'}"),
        ]))
        .unwrap();
    let planned = response.actions;
    assert_eq!(planned.len(), 3, "本来就叫 clip 的那一条去掉");
    assert_eq!(planned[0].name, "clip");
    assert_eq!(planned[0].changes[0].before, json!(7));
    assert_eq!(planned[0].changes[0].after, json!(8));

    let plugins = crate::app::plugin::PluginService::new(fixture.runtime.clone());
    // 文件和来源写回走测试里的直连后端，不经过只装了假插件的宿主。
    let host = TEST_HOST.with(|slot| slot.borrow_mut().take());
    let apply = || {
        plugins
            .apply_plugin_ui_actions(fixture.repo_id.clone(), PLUGIN_ID.into(), planned.clone())
            .unwrap()
    };
    let applied = apply();
    assert_eq!(applied.failures, Vec::<String>::new());
    assert_eq!(applied.done.len(), 3);
    assert!(repo_root.join("sorted/第 8 集.mkv").is_file());

    // 同一份清单再执行一次：现状已经不是确认时看到的样子。
    let again = apply();
    assert_eq!((again.done.len(), again.failures.len()), (0, 3));

    let undo = OperationRequest {
        repo_id: fixture.repo_id.clone(),
        action: OperationAction::Undo,
        operation_id: applied.operation_id,
    };
    let undone = fixture
        .runtime
        .write(move |state| state.apply_operation(undo, &Alone, &NeverCancelled, &mut |_| Ok(())))
        .unwrap();
    assert_eq!(undone.failures, []);
    assert!(repo_root.join("clip.mkv").is_file());
    TEST_HOST.with(|slot| *slot.borrow_mut() = host);
    let mut request = actions(&[("metadata.update", "{'fields':{'episodeNumber':7}}")]);
    request.request_id = "r2".into();
    assert!(
        fixture.send(request).unwrap().actions.is_empty(),
        "撤销以后又是原来的值"
    );
}

#[test]
fn stale_or_broken_responses_are_dropped() {
    let fixture = Fixture::new("ui-call-response", &[], both_handlers());
    let stale = fixture.reply("{'requestId':'r0','data':1}");
    assert_eq!(fixture.refused(stale), UI_STALE_RESPONSE);
    let current = fixture.reply("{'requestId':'r1','error':{'code':'x.y','message':'没有数据'}}");
    let error = fixture.send(current).unwrap().error.unwrap();
    assert_eq!(
        (error.code.as_str(), error.message.as_str()),
        ("x.y", "没有数据")
    );
    assert_eq!(fixture.refused(fixture.reply("[1]")), UI_INVALID_RESPONSE);
    let unasked = "{'actions':[{'kind':'metadata.update','assetId':'a','args':{}}]}";
    assert_eq!(
        fixture.refused(fixture.reply(unasked)),
        UI_INVALID_RESPONSE,
        "用户没有操作时不能提改动"
    );
    let failed = fixture
        .send(fixture.data(json!({ "mode": "fail" })))
        .unwrap_err();
    assert_eq!(
        failed,
        PluginCallError::new(PLUGIN_CALL_FAILED, "插件自己的原因")
    );
    let big = fixture.data(json!({ "mode": "big", "bytes": PLUGIN_UI_RESPONSE_LIMIT + 100 }));
    assert_eq!(fixture.refused(big), RESPONSE_TOO_LARGE);
}

#[test]
fn only_declared_handlers_of_verified_packages_are_open() {
    let fixture = Fixture::new(
        "ui-call-trust",
        &[],
        json!({ "data": { "action": "ui.data" }, "event": { "action": "other" } }),
    );
    fixture.send(fixture.data(json!({}))).unwrap();
    let mut event = fixture.data(json!({}));
    event.kind = PluginUiCallKind::Event;
    event.event = Some(PluginUiEvent {
        name: "vote".into(),
        args: Value::Null,
    });
    assert_eq!(fixture.refused(event), UI_UNSUPPORTED);
    let mut manifest_only = fixture.data(json!({}));
    manifest_only.plugin_id = "momobako.library.sample".into();
    assert_eq!(fixture.refused(manifest_only), UI_UNSUPPORTED);

    // 清单里自称官方，但放在没有包校验的位置。
    fixture.replace_plugin(&manifest(&[], both_handlers()), "");
    assert_eq!(fixture.refused(fixture.data(json!({}))), UI_UNTRUSTED);
}

/// 界面调用走默认的 3 秒时限；卡住期间普通调用照常，进程崩溃后普通调用自动恢复。
#[test]
fn slow_ui_calls_and_crashes_leave_plain_calls_working() {
    let fixture = Fixture::new("ui-call-isolation", &[], both_handlers());
    let main = test_plugin::pid(&fixture.call("service.ping", json!({})).unwrap());
    let ui = test_plugin::pid(&json!({
        "data": fixture.send(fixture.data(json!({}))).unwrap().data
    }));
    assert_ne!(main, ui, "界面调用用单独的进程");
    let started = Instant::now();
    let slow = fixture.data(json!({ "mode": "sleep", "ms": 5000 }));
    assert_eq!(fixture.refused(slow), UI_TIMEOUT);
    assert!(started.elapsed() < Duration::from_millis(4500));
    let after = test_plugin::pid(&fixture.call("service.ping", json!({})).unwrap());
    assert_eq!(after, main);
    fixture.send(fixture.data(json!({}))).unwrap();

    let error = fixture
        .call("service.run", json!({ "mode": "exit" }))
        .unwrap_err();
    assert!(error.contains(PROCESS_EXITED), "{error}");
    let restarted = test_plugin::pid(&fixture.call("service.ping", json!({})).unwrap());
    assert_ne!(restarted, main);
}

/// 存储要重建时马上返回错误，不在界面调用里建目录、建库或同步。
#[test]
fn a_missing_store_is_reported_and_never_rebuilt() {
    let fixture = Fixture::new(
        "ui-call-rebuild",
        &["readMetadata", "suggestMove"],
        both_handlers(),
    );
    let clip = fixture.asset("clip.mkv");
    let mut with_asset = fixture.data(json!({}));
    with_asset.asset_id = Some(clip.clone());
    let action = fixture.event_reply(&format!(
        "{{'actions':[{{'kind':'entry.move','assetId':'{clip}','args':{{'directory':'sorted'}}}}]}}"
    ));
    let store = fixture.root.join("repo").join(".momo");
    let database = fs::read_dir(&store)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|extension| extension == "db"))
        .expect("repository db should exist");

    // 版本旧的库要升级，同样不在这里做。
    let edit = |sql: &str| {
        rusqlite::Connection::open(&database)
            .unwrap()
            .execute_batch(sql)
            .unwrap()
    };
    edit("UPDATE schema_version SET version = version - 1 WHERE component = 'repository'");
    assert_eq!(
        fixture.refused(with_asset.clone()),
        UI_REPOSITORY_UNAVAILABLE
    );
    edit("UPDATE schema_version SET version = version + 1 WHERE component = 'repository'");
    fixture.send(with_asset.clone()).unwrap();

    fs::remove_dir_all(&store).unwrap();
    for request in [with_asset.clone(), action] {
        assert_eq!(fixture.refused(request), UI_REPOSITORY_UNAVAILABLE);
        assert!(!store.exists(), "界面调用不能重建存储");
    }
    let cancelled = PluginUiCancellation::new();
    cancelled.cancel();
    let error = fixture
        .runtime
        .repository_state
        .call_plugin_ui(with_asset, &cancelled)
        .unwrap_err();
    assert_eq!(error.code, UI_CANCELLED);
    assert!(!store.exists());
}

/// 登记表或资源库的数据库被别人独占时，等待受时限和取消约束。
#[test]
fn a_locked_database_does_not_outlast_the_deadline() {
    let fixture = Fixture::new("ui-call-locked", &["readMetadata"], both_handlers());
    let mut request = fixture.data(json!({}));
    request.asset_id = Some(fixture.asset("clip.mkv"));
    let registry = fixture.root.join("state").join("repositories.db");
    let store = fixture.root.join("repo").join(".momo").join("metadata.db");
    for path in [registry, store] {
        assert!(path.is_file(), "{}", path.display());
        let holder = rusqlite::Connection::open(&path).unwrap();
        holder
            .busy_timeout(Duration::from_secs(5))
            .expect("busy timeout should apply");
        holder
            .execute_batch("PRAGMA journal_mode = DELETE; BEGIN EXCLUSIVE;")
            .unwrap();

        let started = Instant::now();
        assert_eq!(fixture.refused(request.clone()), UI_TIMEOUT);
        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_millis(2900) && elapsed < Duration::from_millis(4000),
            "{elapsed:?}"
        );

        let cancellation = PluginUiCancellation::new();
        let started = Instant::now();
        thread::scope(|scope| {
            let trigger = cancellation.clone();
            scope.spawn(move || {
                thread::sleep(Duration::from_millis(200));
                trigger.cancel();
            });
            let error = fixture
                .runtime
                .repository_state
                .call_plugin_ui(request.clone(), &cancellation)
                .unwrap_err();
            assert_eq!(error.code, UI_CANCELLED);
        });
        assert!(started.elapsed() < Duration::from_millis(1500));

        holder.execute_batch("ROLLBACK").unwrap();
        drop(holder);
        fixture.send(request.clone()).unwrap();
    }
}

/// 普通调用的进程放弃重启以后，两种调用都带合同里的错误码。
#[test]
fn a_given_up_process_keeps_its_contract_code() {
    let fixture = Fixture::new("ui-call-given-up", &[], both_handlers());
    let policy = test_plugin::policy(Duration::from_secs(20), 0);
    let loaded = load_process_plugin(test_plugin::launch("main"), policy).unwrap();
    let slot = PluginSlot {
        session: Some(loaded.session),
        ui: Some(loaded.ui),
        generation: 1,
        active_calls: AtomicUsize::new(0),
        draining: AtomicBool::new(false),
        error: None,
    };
    fixture
        .host
        .slots
        .write()
        .unwrap()
        .insert(PLUGIN_ID.to_string(), Arc::new(slot));
    let error = fixture
        .call("service.run", json!({ "mode": "exit" }))
        .unwrap_err();
    assert!(error.contains(PROCESS_EXITED), "{error}");
    let error = fixture.call("service.ping", json!({})).unwrap_err();
    assert!(
        error.starts_with(&format!("插件调用失败（{PROCESS_UNAVAILABLE}）"))
            && error.contains("已停止重启"),
        "{error}"
    );
    assert_eq!(
        fixture.refused(fixture.data(json!({}))),
        PROCESS_UNAVAILABLE
    );
    let listed = fixture.runtime.repository_state.list_plugins().unwrap();
    let listed = listed
        .iter()
        .find(|manifest| manifest.plugin_id == PLUGIN_ID)
        .unwrap();
    assert_eq!(listed.status, "unavailable");
}
