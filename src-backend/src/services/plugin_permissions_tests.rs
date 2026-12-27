//! 插件权限规则和任务网关的测试。

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use mutsuki_runtime_contracts::{CancelPolicy, Task};
use serde_json::json;

use super::*;

fn manifest(permissions: &[&str], contributes: Value) -> PluginManifest {
    serde_json::from_value(json!({
        "pluginId": "user.sample",
        "name": "Sample",
        "version": "0.1.0",
        "kind": "service",
        "description": "",
        "capabilities": [],
        "enabled": true,
        "sdk": "backend",
        "entry": {},
        "source": "user",
        "runtime": "process",
        "permissions": permissions,
        "contributes": contributes,
        "compat": { "sdkVersion": "1" },
        "status": "ready"
    }))
    .expect("test manifest should decode")
}

/// 源码里的 `plugin.toml` 用了跨行内联表，打包时才规整；测试直接读源码，先把那一段并成一行。
pub(crate) fn single_line_tables(source: &str) -> String {
    let (head, rest) = source
        .split_once("protocol_classes = {")
        .expect("plugin.toml should list protocol classes");
    let (table, tail) = rest.split_once('}').expect("table should be closed");
    let table = table
        .trim()
        .trim_end_matches(',')
        .replace(['\r', '\n'], " ");
    format!("{head}protocol_classes = {{ {table} }}{tail}")
}

/// 每一行：清单声明、方法、载荷、需要的权限。声明齐全时放行，少任意一个就拒绝。
#[test]
fn every_capability_needs_its_declared_permission() {
    let source = json!({ "source": {
        "authentication": { "statusMethod": "login.status", "clearMethod": "login.clear" },
        "media": { "preparePlaybackMethod": "media.play", "downloadEntryMethod": "media.save" },
        "entryActions": [{ "operation": "clear-cache", "method": "cache.drop" }]
    } });
    let parser = json!({ "parser": { "action": "read.tags" } });
    let defaults = json!({ "metadataDefaults": { "action": "fill" } });
    let provider = json!({ "provider": { "lookup": { "action": "lookup" } } });
    let none = json!({});
    let cases = [
        (
            &none,
            "filesystem.listFiles",
            json!({}),
            vec!["filesystem:read"],
        ),
        (
            &none,
            "filesystem.deleteEntry",
            json!({}),
            vec!["filesystem:write"],
        ),
        (
            &none,
            "filesystem.somethingNew",
            json!({}),
            vec!["filesystem:write"],
        ),
        (
            &none,
            " momobako.filesystem.moveEntry",
            json!({}),
            vec!["filesystem:write"],
        ),
        (
            &none,
            "custom",
            json!({ "repoRoot": "/r" }),
            vec!["readRepository"],
        ),
        (
            &none,
            "custom",
            json!({ "archivePath": "/a.zip" }),
            vec!["readArchive"],
        ),
        (
            &none,
            "custom",
            json!({ "destinationPath": "/d" }),
            vec!["filesystem:write"],
        ),
        (
            &none,
            "custom",
            json!({ "config": { "credentialRef": "k" } }),
            vec!["credential:read"],
        ),
        (
            &none,
            "custom",
            json!({ "config": { "account": { "cookie": "k" } } }),
            vec!["credential:read"],
        ),
        (
            &none,
            "custom",
            json!({ "config": { "accounts": [{ "accessToken": "k" }] } }),
            vec!["credential:read"],
        ),
        (&none, "auth.anything", json!({}), vec!["credential:write"]),
        (&source, "login.status", json!({}), vec!["credential:read"]),
        (&source, "login.clear", json!({}), vec!["credential:write"]),
        (
            &source,
            "media.play",
            json!({ "managedCacheRoot": "/c" }),
            vec!["filesystem:read", "filesystem:write"],
        ),
        (&source, "media.save", json!({}), vec!["filesystem:write"]),
        (&source, "cache.drop", json!({}), vec!["filesystem:write"]),
        (
            &parser,
            "read.tags",
            json!({ "entries": [{ "absolutePath": "/a.mp3" }] }),
            vec!["readRepository", "writeCandidates"],
        ),
        (
            &defaults,
            "fill",
            json!({}),
            vec!["readMetadata", "writeCandidates"],
        ),
        (
            &provider,
            "lookup",
            json!({}),
            vec!["useProvider", "writeCandidates"],
        ),
    ];
    for (contributes, method, payload, needed) in cases {
        let call = |granted: &[&str]| {
            check_call(&manifest(granted, contributes.clone()), method, &payload)
        };
        assert_eq!(call(&needed), Ok(()), "{method} 声明齐全时应放行");
        for missing in &needed {
            let granted = needed
                .iter()
                .copied()
                .filter(|permission| permission != missing)
                .collect::<Vec<_>>();
            let error = call(&granted).expect_err("缺权限时应拒绝");
            assert_eq!(error.code, PERMISSION_DENIED, "{method} 缺 {missing}");
            assert!(error.message.contains(missing), "{}", error.message);
        }
    }
}

#[test]
fn calls_without_host_capabilities_need_nothing() {
    let plain = manifest(&[], json!({}));
    let payload = json!({ "repoRoot": "", "id": 1,
        "config": { "cookie": "", "region": "cn", "account": { "cookie": " ", "name": "a" } } });
    assert_eq!(check_call(&plain, "service.ping", &payload), Ok(()));
}

#[test]
fn ui_assets_and_actions_follow_the_permission_table() {
    let bare = manifest(&[], json!({}));
    assert_eq!(
        check_ui_asset(&bare, "ui.data").unwrap_err().code,
        PERMISSION_DENIED
    );
    let granted = manifest(&["readMetadata", "suggestMove"], json!({}));
    assert_eq!(check_ui_asset(&granted, "ui.data"), Ok(()));
    assert_eq!(check_ui_action(&granted, "entry.move"), Some(Ok(())));
    assert!(matches!(
        check_ui_action(&granted, "entry.rename"),
        Some(Err(_))
    ));
    assert!(matches!(
        check_ui_action(&granted, "metadata.update"),
        Some(Err(_))
    ));
    assert_eq!(check_ui_action(&granted, "entry.delete"), None);
}

/// 内置插件的清单要能通过自己声明的全部方法，否则升级后现有功能会被拦下。
#[test]
fn bundled_plugins_declare_what_they_use() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../External/Plugins");
    let mut checked = 0;
    for entry in std::fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path().join("manifest.json");
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let manifest: PluginManifest = serde_json::from_str(&raw).unwrap();
        if manifest.runtime == "manifest-only" {
            continue;
        }
        let guest = std::fs::read_to_string(path.with_file_name("plugin.toml")).unwrap();
        let guest: mutsuki_runtime_contracts::PluginManifest =
            toml::from_str(&single_line_tables(&guest)).unwrap();
        assert_eq!(
            guest.permissions.effects, manifest.permissions,
            "{} 两份清单的权限不一致",
            manifest.plugin_id
        );
        // 宿主实际会发的载荷：资源库上下文只给来源插件，解析器拿到素材的绝对路径。
        let entries = match manifest.contributes.pointer("/parser/action") {
            Some(_) => json!([{ "path": "a", "absolutePath": "/a" }]),
            None => json!([{ "path": "a" }]),
        };
        let context = if manifest.contributes.get("source").is_some() {
            json!({ "repoRoot": "/repo", "config": {} })
        } else {
            json!({ "entries": entries })
        };
        for protocol in &guest.provides.protocols {
            check_call(&manifest, &protocol.protocol_id, &context).unwrap();
            checked += 1;
        }
        for test in manifest.contributes["apiTests"]
            .as_array()
            .into_iter()
            .flatten()
        {
            check_call(
                &manifest,
                test["method"].as_str().unwrap(),
                &test["payload"],
            )
            .unwrap();
        }
    }
    assert!(checked > 40, "只检查了 {checked} 个方法");
}

#[derive(Default)]
struct CountingGateway(AtomicUsize);

impl PluginTaskGateway for CountingGateway {
    fn submit_batch(&self, batch: TaskBatch) -> PluginResult<Vec<TaskHandle>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(batch
            .tasks
            .iter()
            .map(|task| handle(&task.task_id))
            .collect())
    }
    fn cancel_task(&self, _: &TaskHandle) -> PluginResult<()> {
        Ok(())
    }
    fn task_outcome(&self, _: &TaskHandle) -> PluginResult<Option<TaskOutcome>> {
        Ok(None)
    }
}

/// `我的库` 归 `user.sample` 管，`网易云` 归别人。
fn gateway(
    manifest: &PluginManifest,
    inner: Arc<dyn PluginTaskGateway>,
) -> PermissionedTaskGateway {
    let owner = |repo_id: &str| match repo_id {
        "我的库" => Some("user.sample".to_string()),
        "网易云" => Some("user.other".to_string()),
        _ => None,
    };
    PermissionedTaskGateway::new(manifest, inner, Box::new(owner))
}

fn handle(task_id: &str) -> TaskHandle {
    TaskHandle {
        task_id: task_id.to_string(),
        protocol_id: PROTOCOL_ENTRY_DELETE.to_string(),
        target_binding_id: None,
        cancel_policy: CancelPolicy::Cascade,
        trace_id: None,
        correlation_id: None,
    }
}

fn batch(tasks: &[(&str, &str)]) -> TaskBatch {
    TaskBatch {
        batch_id: "batch".into(),
        tick_id: None,
        tasks: tasks
            .iter()
            .map(|(id, protocol)| Task::new(*id, *protocol, json!({})))
            .collect(),
        resource_plan: None,
    }
}

#[test]
fn host_tasks_are_refused_as_a_whole_without_permission() {
    let inner = Arc::new(CountingGateway::default());
    let reader = gateway(&manifest(&["readRepository"], json!({})), inner.clone());
    let error = reader
        .submit_batch(batch(&[
            ("a", PROTOCOL_THUMBNAIL_REQUEST),
            ("b", PROTOCOL_ENTRY_DELETE),
        ]))
        .expect_err("缺写权限时整批拒绝");
    assert_eq!(error.error.code, PERMISSION_DENIED);
    let error = reader
        .submit_batch(batch(&[("c", "momobako.unknown.task")]))
        .expect_err("不认识的协议要拒绝");
    assert_eq!(error.error.code, PERMISSION_DENIED);
    assert_eq!(inner.0.load(Ordering::SeqCst), 0, "被拒绝的批次不能进队列");
    assert!(reader
        .submit_batch(batch(&[("d", PROTOCOL_THUMBNAIL_REQUEST)]))
        .is_ok());
    assert_eq!(inner.0.load(Ordering::SeqCst), 1);
}

#[test]
fn host_tasks_of_others_cannot_be_read_or_cancelled() {
    let gateway = gateway(
        &manifest(&["filesystem:write"], json!({})),
        Arc::new(CountingGateway::default()),
    );
    gateway
        .submit_batch(batch(&[("mine", PROTOCOL_ENTRY_DELETE)]))
        .unwrap();
    assert!(gateway.cancel_task(&handle("mine")).is_ok());
    assert!(gateway.task_outcome(&handle("mine")).is_ok());
    for result in [
        gateway.cancel_task(&handle("momobako.task.1")),
        gateway.task_outcome(&handle("momobako.task.1")).map(|_| ()),
    ] {
        assert_eq!(result.unwrap_err().error.code, PERMISSION_DENIED);
    }
}

/// 取用照描述去调下载动作，插件不能借它用别的插件的权限和凭据。
#[test]
fn a_take_only_downloads_with_the_plugin_that_asked() {
    let inner = Arc::new(CountingGateway::default());
    let permissions = manifest(&["readRepository", "filesystem:write"], json!({}));
    let gateway = gateway(&permissions, inner.clone());
    let submit = |download: Value| {
        let mut batch = batch(&[("take", PROTOCOL_ENTRY_TAKE)]);
        let items = json!([{ "path": "a.txt" }, { "path": "b.mp3", "download": download }]);
        let payload = json!({ "repoId": "r", "items": items, "target": { "kind": "staging" } });
        batch.tasks[0] = Task::new("take", PROTOCOL_ENTRY_TAKE, payload);
        gateway.submit_batch(batch)
    };
    let from = |plugin_id: &str| json!({ "pluginId": plugin_id, "method": "online.get" });
    for foreign in [
        from("user.other"),
        from(""),
        json!({ "method": "online.get" }),
    ] {
        let error = submit(foreign).expect_err("不能借别的插件下载");
        assert_eq!(error.error.code, PERMISSION_DENIED);
    }
    assert_eq!(inner.0.load(Ordering::SeqCst), 0);
    assert!(submit(from("user.sample")).is_ok() && submit(Value::Null).is_ok());
}

/// 歌单由宿主带着资源库的凭据去下载，插件只能写自己管的资源库。
#[test]
fn a_playlist_is_only_downloaded_from_the_plugins_own_library() {
    let inner = Arc::new(CountingGateway::default());
    let permissions = manifest(&["network", "filesystem:write"], json!({}));
    let gateway = gateway(&permissions, inner.clone());
    let submit = |library: Value| {
        let mut batch = batch(&[("list", PROTOCOL_PLAYLIST_DOWNLOAD)]);
        let payload = json!({ "sourceRepositoryId": library, "playlistId": 1, "tracks": [] });
        batch.tasks[0] = Task::new("list", PROTOCOL_PLAYLIST_DOWNLOAD, payload);
        gateway.submit_batch(batch)
    };
    for foreign in [
        json!("网易云"),
        json!(" 网易云 "),
        json!("没有"),
        json!(""),
        Value::Null,
    ] {
        let error = submit(foreign).expect_err("不能借别的来源的凭据");
        assert_eq!(error.error.code, PERMISSION_DENIED);
    }
    assert_eq!(inner.0.load(Ordering::SeqCst), 0);
    assert!(submit(json!("我的库")).is_ok());
}
