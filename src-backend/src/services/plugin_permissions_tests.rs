//! 插件权限规则和任务网关的测试。

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use mutsuki_runtime_contracts::{CancelPolicy, Task};
use serde_json::json;

use super::*;

pub(crate) fn manifest(permissions: &[&str], contributes: Value) -> PluginManifest {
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

impl GuardedTasks for CountingGateway {
    fn submit_guarded(
        &self,
        batch: TaskBatch,
        _: Arc<dyn TaskGuard>,
    ) -> PluginResult<Vec<TaskHandle>> {
        self.submit_batch(batch)
    }
}

/// `本机` 是本机资源库，`我的库` 归 `user.sample` 管，`网易云` 归别人。
struct Shelf;

fn of(name: &str) -> Result<LibraryOwner, String> {
    match name {
        "本机" => Ok(LibraryOwner::Local),
        "我的库" => Ok(LibraryOwner::Plugin("user.sample".to_string())),
        "网易云" => Ok(LibraryOwner::Plugin("user.other".to_string())),
        _ => Err("repository not found".to_string()),
    }
}

impl LibraryOwners for Shelf {
    fn of_library(&self, repo_id: &str) -> Result<LibraryOwner, String> {
        of(repo_id)
    }
    /// 路径里写着会用到谁的，几个之间用逗号隔开。
    fn of_creating(
        &self,
        request: &RepositoryMutationRequest,
    ) -> Result<Vec<LibraryOwner>, String> {
        request.path.split(',').map(of).collect()
    }
    fn of_importing(
        &self,
        request: &RepositoryMutationRequest,
    ) -> Result<Vec<LibraryOwner>, String> {
        request.path.split(',').map(of).collect()
    }
    fn of_folder(&self, request: &RepositoryFolderRequest) -> Result<Vec<LibraryOwner>, String> {
        request.path.split(',').map(of).collect()
    }
}

fn gateway(manifest: &PluginManifest, inner: Arc<dyn GuardedTasks>) -> PermissionedTaskGateway {
    PermissionedTaskGateway::new(manifest, inner, Arc::new(Shelf))
}

/// 每个协议一份读得懂的载荷，资源库或位置写成 `library`。
fn payload(protocol: &str, library: &Value) -> Value {
    match protocol {
        PROTOCOL_GATHER => json!({ "repoId": library, "method": "picker", "items": [] }),
        PROTOCOL_EAGLE_IMPORT => {
            json!({ "repoId": library, "libraryPath": "/eagle", "mode": "copy" })
        }
        PROTOCOL_ENTRY_COPY => json!({ "repoId": library, "sourcePaths": ["a.txt"] }),
        PROTOCOL_ENTRY_MOVE => {
            json!({ "repoId": library, "sourcePaths": ["a.txt"], "parentPath": "" })
        }
        PROTOCOL_REPOSITORY_CREATE | PROTOCOL_REPOSITORY_IMPORT => {
            json!({ "name": "库", "path": library })
        }
        PROTOCOL_REPOSITORY_ATTACH => json!({ "path": library }),
        PROTOCOL_REPOSITORY_ACTION_RUN => json!({ "repoId": library, "actionId": "a" }),
        PROTOCOL_ENTRY_TAKE => json!({ "repoId": library, "target": { "kind": "staging" } }),
        PROTOCOL_PLAYLIST_DOWNLOAD => json!({
            "sourceRepositoryId": library, "playlistId": 1, "tracks": [],
            "destination": { "kind": "localFolder", "path": "/music" },
        }),
        _ => json!({ "repoId": library, "path": "a.txt" }),
    }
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
            .map(|(id, protocol)| Task::new(*id, *protocol, payload(protocol, &json!("本机"))))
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
    let from = |id: &str| json!({ "pluginId": id, "method": "online.get", "payload": {} });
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

    // 写成数组宿主也读得懂，一样要拦。
    let mut listed = batch(&[("take", PROTOCOL_ENTRY_TAKE)]);
    let item = json!(["b.mp3", null, ["user.other", "online.get", {}]]);
    let payload = json!(["r", [item], null, null, false, { "kind": "staging" }, false]);
    assert!(
        serde_json::from_value::<crate::services::repository::TakeRequest>(payload.clone()).is_ok()
    );
    listed.tasks[0] = Task::new("take", PROTOCOL_ENTRY_TAKE, payload);
    let error = gateway
        .submit_batch(listed)
        .expect_err("数组里的下载也要看");
    assert_eq!(error.error.code, PERMISSION_DENIED);
}

/// 歌单由宿主带着资源库的凭据去下载，插件只能写自己管的资源库。
#[test]
fn a_playlist_is_only_downloaded_from_the_plugins_own_library() {
    let inner = Arc::new(CountingGateway::default());
    let permissions = manifest(&["network", "filesystem:write"], json!({}));
    let gateway = gateway(&permissions, inner.clone());
    let submit = |library: Value| {
        let mut batch = batch(&[("list", PROTOCOL_PLAYLIST_DOWNLOAD)]);
        let payload = payload(PROTOCOL_PLAYLIST_DOWNLOAD, &library);
        batch.tasks[0] = Task::new("list", PROTOCOL_PLAYLIST_DOWNLOAD, payload);
        gateway.submit_batch(batch)
    };
    for foreign in [
        json!("网易云"),
        json!(" 网易云 "),
        json!("本机"),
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

/// 宿主会带着资源库的凭据去做的任务，只能写本机资源库和自己的来源资源库。
#[test]
fn tasks_only_use_local_libraries_and_the_plugins_own() {
    let everything = manifest(
        &["network", "readRepository", "filesystem:write"],
        json!({}),
    );
    let inner = Arc::new(CountingGateway::default());
    let gateway = gateway(&everything, inner.clone());
    let submit = |protocol: &str, payload: Value| {
        let mut batch = batch(&[("ok", PROTOCOL_THUMBNAIL_REQUEST), ("task", protocol)]);
        batch.tasks[1] = Task::new("task", protocol, payload);
        gateway
            .submit_batch(batch)
            .map_err(|error| error.error.code)
    };
    let refused = Err(PERMISSION_DENIED.to_string());
    for protocol in [
        PROTOCOL_PLAYBACK_PREPARE,
        PROTOCOL_THUMBNAIL_REQUEST,
        PROTOCOL_REPOSITORY_SYNC,
        PROTOCOL_REPOSITORY_RELOCATE,
        PROTOCOL_REPOSITORY_CREATE,
        PROTOCOL_REPOSITORY_IMPORT,
        PROTOCOL_REPOSITORY_ATTACH,
        PROTOCOL_GATHER,
        PROTOCOL_EAGLE_IMPORT,
        PROTOCOL_ENTRY_COPY,
        PROTOCOL_ENTRY_MOVE,
        PROTOCOL_ENTRY_DELETE,
    ] {
        let with = |library: Value| submit(protocol, payload(protocol, &library)).map(|_| ());
        for foreign in [json!("网易云"), json!("没有"), json!(""), Value::Null] {
            let before = inner.0.load(Ordering::SeqCst);
            assert_eq!(with(foreign.clone()), refused, "{protocol} {foreign}");
            assert_eq!(inner.0.load(Ordering::SeqCst), before, "整批都不能进队列");
        }
        assert_eq!(submit(protocol, json!({})).map(|_| ()), refused);
        assert_eq!(with(json!("本机")), Ok(()), "{protocol}");
        assert_eq!(with(json!("我的库")), Ok(()), "{protocol}");
    }
    // 删除一批的写法，和写成数组的请求。
    let many = json!({ "repoId": "网易云", "paths": ["a.txt"] });
    assert_eq!(submit(PROTOCOL_ENTRY_DELETE, many).map(|_| ()), refused);
    let listed = json!(["网易云", "a.mp3"]);
    assert_eq!(
        submit(PROTOCOL_PLAYBACK_PREPARE, listed).map(|_| ()),
        refused
    );
    // 打开一个位置会用到的几个里有一个是别人的。
    let mixed = payload(PROTOCOL_REPOSITORY_IMPORT, &json!("本机,网易云"));
    assert_eq!(
        submit(PROTOCOL_REPOSITORY_IMPORT, mixed).map(|_| ()),
        refused
    );
    // 不用凭据的两种不限资源库。
    for protocol in [PROTOCOL_ENTRY_TAKE, PROTOCOL_REPOSITORY_ACTION_RUN] {
        assert!(submit(protocol, payload(protocol, &json!("网易云"))).is_ok());
    }
}

/// 存和清除缩略图会写文件，从网上取的还要联网；别的动作照旧只要读。
#[test]
fn saving_a_thumbnail_needs_write_and_a_remote_one_network() {
    let url = json!("https://example.com/a.jpg");
    let submit = |permissions: &[&str], action: Value, url: &Value| {
        let mut batch = batch(&[("thumb", PROTOCOL_THUMBNAIL_REQUEST)]);
        let payload =
            json!({ "repoId": "本机", "path": "a.txt", "action": action, "sourceUrl": url });
        batch.tasks[0] = Task::new("thumb", PROTOCOL_THUMBNAIL_REQUEST, payload);
        gateway(
            &manifest(permissions, json!({})),
            Arc::new(CountingGateway::default()),
        )
        .submit_batch(batch)
        .map(|_| ())
    };
    let read = &["filesystem:read"][..];
    let write = &["filesystem:read", "filesystem:write"][..];
    let online = &["filesystem:read", "network"][..];
    let all = &["filesystem:read", "filesystem:write", "network"][..];
    for (permissions, action, url, allowed) in [
        (read, json!("ensure"), &Value::Null, true),
        (read, json!(null), &json!(" "), true),
        (read, json!("save"), &Value::Null, false),
        (write, json!("save"), &Value::Null, true),
        (write, json!("save"), &url, false),
        (online, json!("save"), &url, false),
        (read, json!("clear"), &Value::Null, false),
        (write, json!("clear"), &Value::Null, true),
        (read, json!("ensure"), &url, false),
        (all, json!("save"), &url, true),
    ] {
        let result = submit(permissions, action.clone(), url);
        assert_eq!(result.is_ok(), allowed, "{permissions:?} {action} {url}");
        if let Err(error) = result {
            assert_eq!(error.error.code, PERMISSION_DENIED);
        }
    }
}
