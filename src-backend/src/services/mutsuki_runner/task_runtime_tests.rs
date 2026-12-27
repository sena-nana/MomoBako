//! Momo task runtime 的有界队列、终态与 ABI 回归测试。

use super::*;
use crate::services::mutsuki_runner::protocols::{
    EntryTake, PROTOCOL_ENTRY_DELETE, PROTOCOL_PLAYBACK_PREPARE, PROTOCOL_REPOSITORY_ATTACH,
    PROTOCOL_REPOSITORY_SYNC, PROTOCOL_THUMBNAIL_REQUEST,
};
use crate::services::plugin_permissions::{tests::manifest, PermissionedTaskGateway};
use crate::services::repository::{
    test_support::{
        create_repository_without_initial_sync, create_test_state,
        install_unreachable_filesystem_source_plugin,
    },
    SyncRequest, TakeItem, TakeNaming, TakeRequest, TakeTarget,
};
use crate::services::runtime::{external_api::ExternalApi, watcher::RepositoryWatcher};
use mutsuki_plugin_api::PluginHostContext;
use mutsuki_runtime_wire::{
    decode_binary_response, encode_binary_request, CancelTaskRequest, SubmitTaskBatchRequest,
    TaskOutcomeRequest, WireRequest, DEFAULT_WIRE_LIMITS,
};
use std::fs;
use std::path::PathBuf;
use std::thread;

/// 一个别人的来源插件。
const OTHER_SOURCE: &str = "user.other-source";
const TEST_TIMEOUT: Duration = Duration::from_secs(5);

/// 为 ABI dispatch 测试提供真实 RepositoryRuntime 与 watcher。
struct RuntimeFixture {
    runtime: RepositoryRuntime,
    root: PathBuf,
    repo_root: PathBuf,
    repo_id: String,
}

impl RuntimeFixture {
    fn new(label: &str) -> Self {
        let (state, root, repo_root, _) = create_test_state(label);
        let repo_id = create_repository_without_initial_sync(&state, &repo_root);
        state
            .sync_repository(SyncRequest {
                repo_id: repo_id.clone(),
            })
            .expect("initial repository index should be created");
        let repository_state = Arc::new(state);
        let write_lock = Arc::new(Mutex::new(()));
        let watcher_handle = RepositoryWatcher::start(repository_state.clone(), write_lock.clone())
            .expect("test repository watcher should start");
        let runtime = RepositoryRuntime {
            external_api: Arc::new(
                ExternalApi::idle(
                    &root.join("state"),
                    repository_state.clone(),
                    Arc::clone(&write_lock),
                )
                .unwrap(),
            ),
            repository_state,
            watcher_handle,
            write_lock,
        };
        Self {
            runtime,
            root,
            repo_root,
            repo_id,
        }
    }
}

impl Drop for RuntimeFixture {
    fn drop(&mut self) {
        for _ in 0..20 {
            if fs::remove_dir_all(&self.root).is_ok() || !self.root.exists() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

fn dispatch<R: WireRequest>(
    context: &PluginHostContext,
    request_id: u64,
    request: &R,
) -> Result<R::Response, RuntimeError> {
    let frame = encode_binary_request(request_id, request, DEFAULT_WIRE_LIMITS)
        .expect("ABI request should encode");
    let response = context.dispatch_binary_request(&frame);
    decode_binary_response::<R>(&response, request_id, DEFAULT_WIRE_LIMITS)
}

fn repository_sync_request(repo_id: &str, batch_id: &str, task_id: &str) -> SubmitTaskBatchRequest {
    SubmitTaskBatchRequest {
        batch: TaskBatch::one(
            batch_id,
            Task::new(
                task_id,
                PROTOCOL_REPOSITORY_SYNC,
                serde_json::json!({ "repoId": repo_id }),
            ),
        ),
    }
}

fn wait_for_outcome(context: &PluginHostContext, handle: &TaskHandle) -> TaskOutcome {
    let deadline = Instant::now() + TEST_TIMEOUT;
    loop {
        let outcome = dispatch(
            context,
            900,
            &TaskOutcomeRequest {
                handle: handle.clone(),
            },
        )
        .expect("task outcome dispatch should succeed");
        if let Some(outcome) = outcome {
            return outcome;
        }
        assert!(
            Instant::now() < deadline,
            "task did not publish a terminal outcome"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn completed_outcome(task_id: &str) -> TaskOutcome {
    TaskOutcome::Completed {
        task_id: task_id.to_string(),
        output: Some(Value::Null),
        output_ref: None,
    }
}

#[test]
fn outcome_store_applies_ttl_and_fifo_capacity() {
    let started_at = Instant::now();
    let mut outcomes = OutcomeStore::new(4, Duration::from_secs(30));
    for index in 0..100 {
        let task_id = format!("capacity-{index}");
        outcomes.publish_at(
            task_id.clone(),
            completed_outcome(&task_id),
            started_at + Duration::from_millis(index),
        );
    }
    assert_eq!(outcomes.terminal.len(), 4);
    assert_eq!(outcomes.expired.len(), 4);
    assert!(matches!(
        outcomes.lookup_at("capacity-0", started_at + Duration::from_secs(1)),
        OutcomeLookup::Missing
    ));
    assert!(matches!(
        outcomes.lookup_at("capacity-95", started_at + Duration::from_secs(1)),
        OutcomeLookup::Expired
    ));
    assert!(matches!(
        outcomes.lookup_at("capacity-99", started_at + Duration::from_secs(1)),
        OutcomeLookup::Retained(_)
    ));
    assert!(matches!(
        outcomes.lookup_at("capacity-99", started_at + Duration::from_secs(31)),
        OutcomeLookup::Expired
    ));
    assert_eq!(outcomes.terminal.len(), 0);
    assert_eq!(outcomes.expired.len(), 4);
    assert!(matches!(
        outcomes.lookup_at("capacity-99", started_at + Duration::from_secs(62)),
        OutcomeLookup::Missing
    ));
    assert_eq!(outcomes.expired.len(), 0);
}

#[test]
fn mixed_batch_capacity_failure_enqueues_nothing() {
    let fixture = RuntimeFixture::new("issue-13-batch-atomic");
    let runtime = MomoTaskRuntime::new(fixture.runtime.clone());
    let mut tasks = vec![Task::new(
        "interactive-task",
        PROTOCOL_THUMBNAIL_REQUEST,
        serde_json::json!({}),
    )];
    tasks.extend((0..=Lane::Background.queue_limit()).map(|index| {
        Task::new(
            format!("background-task-{index}"),
            PROTOCOL_REPOSITORY_SYNC,
            serde_json::json!({}),
        )
    }));
    let error = runtime
        .submit_batch(TaskBatch {
            batch_id: "capacity-failure".to_string(),
            tick_id: None,
            tasks,
            resource_plan: None,
        })
        .expect_err("oversized background lane reservation should fail");
    assert_eq!(error.error.code, "plugin.task.queue_full");
    assert!(!runtime.cancel("interactive-task"));
    assert!(!runtime.cancel("background-task-0"));
}

#[test]
fn abi_dispatch_submit_then_outcome_returns_completed_terminal_state() {
    let fixture = RuntimeFixture::new("issue-13-abi-outcome");
    let runtime = Arc::new(MomoTaskRuntime::new(fixture.runtime.clone()));
    let context = PluginHostContext::default().with_task_gateway(runtime);
    let handles = dispatch(
        &context,
        1,
        &repository_sync_request(&fixture.repo_id, "abi-outcome-batch", "abi-outcome-task"),
    )
    .expect("ABI submit dispatch should succeed");
    let [handle] = handles.as_slice() else {
        panic!("ABI submit should return one handle")
    };

    let outcome = wait_for_outcome(&context, handle);
    assert!(matches!(
        outcome,
        TaskOutcome::Completed { ref task_id, .. } if task_id == "abi-outcome-task"
    ));
}

#[test]
fn abi_dispatch_distinguishes_evicted_and_unknown_task_handles() {
    let fixture = RuntimeFixture::new("issue-13-abi-outcome-state");
    let runtime = Arc::new(MomoTaskRuntime::with_outcome_policy(
        fixture.runtime.clone(),
        1,
        Duration::from_secs(30),
    ));
    let context = PluginHostContext::default().with_task_gateway(runtime);

    let first_handles = dispatch(
        &context,
        20,
        &repository_sync_request(&fixture.repo_id, "abi-first-batch", "abi-first-task"),
    )
    .expect("first ABI submit should succeed");
    let [first_handle] = first_handles.as_slice() else {
        panic!("first ABI submit should return one handle")
    };
    wait_for_outcome(&context, first_handle);

    let second_handles = dispatch(
        &context,
        21,
        &repository_sync_request(&fixture.repo_id, "abi-second-batch", "abi-second-task"),
    )
    .expect("second ABI submit should succeed");
    let [second_handle] = second_handles.as_slice() else {
        panic!("second ABI submit should return one handle")
    };
    wait_for_outcome(&context, second_handle);

    let expired = dispatch(
        &context,
        22,
        &TaskOutcomeRequest {
            handle: first_handle.clone(),
        },
    )
    .expect_err("evicted outcome should be expired");
    assert_eq!(expired.code, ERR_TASK_EXPIRED);

    let duplicate = dispatch(
        &context,
        23,
        &repository_sync_request(&fixture.repo_id, "abi-duplicate-batch", "abi-first-task"),
    )
    .expect_err("expired tombstone should keep the task id reserved");
    assert_eq!(duplicate.code, "plugin.task.duplicate");

    let mut unknown_handle = first_handle.clone();
    unknown_handle.task_id = "abi-unknown-task".to_string();
    let unknown = dispatch(
        &context,
        24,
        &TaskOutcomeRequest {
            handle: unknown_handle,
        },
    )
    .expect_err("unregistered handle should be unknown");
    assert_eq!(unknown.code, ERR_TASK_NOT_FOUND);
}

#[test]
fn abi_dispatch_submit_returns_handle_before_cancelled_task_finishes() {
    let fixture = RuntimeFixture::new("issue-13-abi-cancel");
    fs::write(fixture.repo_root.join("keep.txt"), b"keep")
        .expect("delete fixture should be written");
    fixture
        .runtime
        .repository_state
        .sync_repository(SyncRequest {
            repo_id: fixture.repo_id.clone(),
        })
        .expect("delete fixture should be indexed");
    let runtime = Arc::new(MomoTaskRuntime::new(fixture.runtime.clone()));
    let context = PluginHostContext::default().with_task_gateway(runtime);
    let held = fixture
        .runtime
        .write_lock
        .lock()
        .expect("test should hold the repository write lock");

    let handles = dispatch(
        &context,
        10,
        &SubmitTaskBatchRequest {
            batch: TaskBatch::one(
                "abi-cancel-batch",
                Task::new(
                    "abi-cancel-task",
                    PROTOCOL_ENTRY_DELETE,
                    serde_json::json!({
                        "repoId": fixture.repo_id,
                        "paths": ["keep.txt"],
                        "mode": "delete"
                    }),
                ),
            ),
        },
    )
    .expect("ABI submit must return while the task is blocked");
    let [handle] = handles.as_slice() else {
        panic!("ABI submit should return one handle")
    };
    assert!(dispatch(
        &context,
        11,
        &TaskOutcomeRequest {
            handle: handle.clone(),
        },
    )
    .expect("running outcome dispatch should succeed")
    .is_none());
    dispatch(
        &context,
        12,
        &CancelTaskRequest {
            handle: handle.clone(),
        },
    )
    .expect("ABI cancel dispatch should succeed");
    drop(held);

    let outcome = wait_for_outcome(&context, handle);
    assert!(matches!(
        outcome,
        TaskOutcome::Cancelled { ref task_id, .. } if task_id == "abi-cancel-task"
    ));
    assert!(fixture.repo_root.join("keep.txt").is_file());
}

/// 宿主等着结果的任务失败时交回领域原因的原话，不再套协议、路由和证据的调试格式；
/// 调试格式只留在任务快照里。
#[test]
fn awaited_task_failure_returns_the_domain_message() {
    let fixture = RuntimeFixture::new("task-failure-message");
    let runtime = MomoTaskRuntime::new(fixture.runtime.clone());
    let error = runtime
        .execute(
            PROTOCOL_PLAYBACK_PREPARE,
            serde_json::json!({ "repoId": 1, "path": "missing.mp3" }),
        )
        .expect_err("invalid playback payload should fail");
    assert!(
        error.starts_with("invalid momobako.playback.prepare payload:"),
        "失败原因应是领域原话：{error}"
    );
    assert!(!error.contains("[protocol."), "不该带路由：{error}");
    assert!(!error.contains("String("), "不该带证据的调试格式：{error}");
}

/// 只找文件的不进备文件的队；要备的里面复制和拖出、打开各有各的 worker，慢的复制挡不住后面的，也都不占交互 worker。
#[test]
fn a_slow_copy_does_not_hold_up_drags_and_opens() {
    let lane = |mut payload: Value| {
        payload["target"] = serde_json::json!({ "kind": "staging" });
        Lane::of(EntryTake::ID, &payload)
    };
    let groups =
        serde_json::json!({ "items": [], "groups": { "groupBy": ["album"], "groupIds": [] } });
    assert_eq!(lane(groups.clone()), Lane::Locating);
    let mut dragged = groups;
    dragged["urgent"] = true.into();
    assert_eq!(lane(dragged), Lane::Locating);
    let local =
        serde_json::json!({ "items": [{ "path": "a.txt", "download": null }], "convert": null });
    assert_eq!(lane(local), Lane::Locating);

    let download = serde_json::json!({ "pluginId": "p", "method": "m", "payload": {} });
    for (mut written, what) in [
        (
            serde_json::json!({ "items": [{ "path": "a.zip//b.txt" }] }),
            "压缩包里的",
        ),
        (
            serde_json::json!({ "items": [{ "path": "歌", "download": download }] }),
            "在线的",
        ),
        (
            serde_json::json!({ "items": [{ "path": "a.png" }], "picture": true }),
            "另做画面的",
        ),
        (
            serde_json::json!({ "items": [{ "path": "a.png" }], "convert": { "format": "png" } }),
            "转格式的",
        ),
    ] {
        assert_eq!(lane(written.clone()), Lane::Copying, "{what}");
        written["urgent"] = true.into();
        assert_eq!(lane(written), Lane::Handing, "{what}");
    }
    let folder = serde_json::json!({ "target": { "kind": "folder" }, "urgent": true });
    assert_eq!(Lane::of(EntryTake::ID, &folder), Lane::Background);
    assert_eq!((Lane::Copying.workers(), Lane::Handing.workers()), (1, 1));
}

/// 提交了就走的，结果在做完时交回来，没成的和取消了的也交。
#[test]
fn submitted_takes_hand_their_results_back() {
    let fixture = RuntimeFixture::new("take-submit");
    fs::write(fixture.repo_root.join("a.txt"), b"a").unwrap();
    let runtime = MomoTaskRuntime::new(fixture.runtime.clone());
    let request = |path: &str| TakeRequest {
        repo_id: fixture.repo_id.clone(),
        items: vec![TakeItem {
            path: path.into(),
            download: None,
            asset_id: None,
        }],
        convert: None,
        groups: None,
        picture: false,
        target: TakeTarget::Staging,
        urgent: false,
    };
    let (sender, results) = std::sync::mpsc::channel();
    let submit = |id: &str, path: &str| {
        let (sender, id) = (sender.clone(), id.to_string());
        let reserved = runtime.reserve(id.clone()).unwrap();
        reserved.submit::<EntryTake>(request(path), move |result| {
            sender
                .send((id, result.map(|done| done.result.files.len())))
                .unwrap();
        });
    };
    let next = || results.recv_timeout(TEST_TIMEOUT).unwrap();
    submit("take.1", "a.txt");
    assert_eq!(next(), ("take.1".to_string(), Ok(1)));
    // 编号在交结果以前就收回了，没成的也一样交回来。
    submit("take.1", "没有.txt");
    assert!(next().1.is_err());

    let reserved = runtime.reserve("take.2".into()).unwrap();
    assert!(runtime.cancel("take.2"));
    let cancelled = sender.clone();
    reserved.submit::<EntryTake>(request("a.txt"), move |result| {
        let result = result.map(|done| done.result.files.len());
        cancelled.send(("take.2".to_string(), result)).unwrap();
    });
    assert_eq!(next(), ("take.2".to_string(), Err(CANCELLED.to_string())));
    assert!(runtime.active_task_ids().is_empty());
}

/// 后台通道占满时：备给剪贴板的不跟它们排队，马上有结果；排着队的导出可以按编号取消，不等前面的。
#[test]
fn staging_skips_the_background_queue_and_queued_exports_can_be_cancelled() {
    let fixture = RuntimeFixture::new("take-lanes");
    fs::write(fixture.repo_root.join("a.txt"), b"a").unwrap();
    let runtime = MomoTaskRuntime::new(fixture.runtime.clone());
    let held = fixture.runtime.write_lock.lock().unwrap();
    for index in 0..Lane::Background.workers() {
        let id = format!("blocker-{index}");
        let request = repository_sync_request(&fixture.repo_id, &id, &id);
        runtime.submit_batch(request.batch).unwrap();
    }
    let out = fixture.root.join("交付");
    let request = |target| TakeRequest {
        repo_id: fixture.repo_id.clone(),
        items: vec![TakeItem {
            path: "a.txt".into(),
            download: None,
            asset_id: None,
        }],
        convert: None,
        groups: None,
        picture: false,
        target,
        urgent: false,
    };
    let staged = runtime.run::<EntryTake>(request(TakeTarget::Staging));
    assert_eq!(staged.unwrap().result.files.len(), 1);

    let reserved = runtime.reserve("take.1".into()).unwrap();
    assert!(runtime.reserve("take.1".into()).is_err(), "编号正在用");
    let export = request(TakeTarget::Folder {
        path: out.display().to_string(),
        naming: TakeNaming::Original,
        metadata: false,
    });
    let again = export.clone();
    let waiting = thread::spawn(move || reserved.run::<EntryTake>(export));
    let queued = || {
        let snapshots = runtime.progress_snapshots();
        snapshots
            .iter()
            .any(|one| one.task_id == "take.1" && one.status == "queued")
    };
    let deadline = Instant::now() + TEST_TIMEOUT;
    while !queued() {
        assert!(Instant::now() < deadline, "导出没有排上队");
        thread::sleep(Duration::from_millis(5));
    }
    assert!(runtime.cancel("take.1"));
    let error = waiting.join().unwrap().err().unwrap();
    assert!(error.contains(CANCELLED), "{error}");
    assert!(!runtime.cancel("take.1"), "已经结束了");

    // 占好了还没提交就取消：提交时直接算取消。
    let reserved = runtime.reserve("take.2".into()).unwrap();
    assert!(runtime.cancel("take.2"));
    assert!(reserved.run::<EntryTake>(again).is_err());
    drop(runtime.reserve("take.2".into()).unwrap());
    drop(held);
    assert!(!out.exists());
}

/// 只留下排进来的任务，由测试自己决定什么时候、在哪个线程执行。本机来源的测试替身只在测试线程里有。
#[derive(Default)]
struct HeldTasks(Mutex<Vec<(Task, Arc<dyn TaskGuard>)>>);

impl GuardedTasks for HeldTasks {
    fn submit_guarded(
        &self,
        batch: TaskBatch,
        guard: Arc<dyn TaskGuard>,
    ) -> PluginResult<Vec<TaskHandle>> {
        let tasks = batch.tasks.into_iter().map(|task| (task, guard.clone()));
        self.0.lock().unwrap().extend(tasks);
        Ok(Vec::new())
    }
}

impl PluginTaskGateway for HeldTasks {
    fn submit_batch(&self, _: TaskBatch) -> PluginResult<Vec<TaskHandle>> {
        panic!("插件的任务都要带着归属检查")
    }
    fn cancel_task(&self, _: &TaskHandle) -> PluginResult<()> {
        Ok(())
    }
    fn task_outcome(&self, _: &TaskHandle) -> PluginResult<Option<TaskOutcome>> {
        Ok(None)
    }
}

/// 排队时文件夹里的元数据被换成别人的来源：插件提交的执行时拒绝，宿主自己提交的不查。
#[test]
fn a_folder_changed_while_queued_is_refused_for_plugins_only() {
    let fixture = RuntimeFixture::new("attach-changed");
    let state = fixture.runtime.repository_state.clone();
    install_unreachable_filesystem_source_plugin(&state, OTHER_SOURCE);
    let runtime = MomoTaskRuntime::new(fixture.runtime.clone());
    let queue = Arc::new(HeldTasks::default());
    let gateway = PermissionedTaskGateway::new(
        &manifest(&["filesystem:write"], serde_json::json!({})),
        queue.clone(),
        state.clone(),
    );
    let folder = serde_json::json!({ "path": fixture.repo_root.to_string_lossy() });
    let attach = |id: &str| Task::new(id, PROTOCOL_REPOSITORY_ATTACH, folder.clone());
    let submit = |id: &str| gateway.submit_batch(TaskBatch::one(id, attach(id)));
    let run = |task: Task, guard: Option<Arc<dyn TaskGuard>>| {
        let prepared = MomoTaskRuntime::prepare_gateway_task(task, guard);
        runtime.run_blocking(prepared.request);
        let outcome = runtime.task_outcome(&prepared.handle).unwrap();
        format!("{:?}", outcome.expect("要有结果"))
    };
    let run_queued = || {
        let (task, guard) = queue.0.lock().unwrap().remove(0);
        run(task, Some(guard))
    };

    submit("attach-own").unwrap();
    let own = run_queued();
    assert!(own.starts_with("Completed"), "{own}");

    submit("attach-changed").expect("提交时还是本机的");
    let metadata = fixture.repo_root.join(".momo/repository.json");
    let written = fs::read_to_string(&metadata).unwrap();
    let mut changed: Value = serde_json::from_str(&written).unwrap();
    changed["backendPluginId"] = OTHER_SOURCE.into();
    let changed = changed.to_string();
    fs::write(&metadata, &changed).unwrap();
    let refused = run_queued();
    assert!(refused.contains("只能用本机资源库"), "{refused}");
    let kept = state.list_repositories().unwrap();
    assert!(kept.iter().all(|one| one.backend.plugin_id != OTHER_SOURCE));
    assert_eq!(fs::read_to_string(&metadata).unwrap(), changed);
    assert!(submit("attach-again").is_err(), "提交时也用同一个判断");

    let host = run(attach("attach-host"), None);
    assert!(!host.contains("只能用本机资源库"), "{host}");
}
