//! Mutsuki 长任务到现有 RepositoryService 的领域调用适配。

use std::{
    cell::{Cell, RefCell},
    sync::{Mutex, MutexGuard, TryLockError},
    thread,
    time::Duration,
};

use mutsuki_runtime_contracts::{DomainEvent, RunnerResult, RuntimeError, ScalarValue, Task};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};

use super::protocols::*;
use super::task_runtime::TaskGuard;
use crate::services::plugin_permissions::LibraryOwner;
use crate::services::repository::{
    copy_entries, download_playlist_with_progress_cancellable, draw_until_current, free_bytes,
    import_eagle_library, CancellationCheck, CoverFrom, DownloaderPlaylistRequest,
    DuplicateMergeProgress, DuplicateMergeResponse, EntryDeleteRequest, EntryDeleteResponse,
    EntryPlaybackProgressEvent, EntryPlaybackRequest, Gather, GatherProgress, Lookup,
    LookupProgress, MetadataLookupRequest, NeverCancelled, OperationOutcome, OperationProgress,
    OrderTask, Permit, PluginLookupHost, RepositoryMutationResponse, RepositoryState, SyncRequest,
    SyncResult, TagChange, Take, TakeProgress, TakeRequest, WriteHold,
};
use crate::services::runtime::{sync_watched_paths, RepositoryRuntime};

const ERROR_INVALID_PAYLOAD: &str = "momobako.invalid_payload";
const ERROR_OPERATION_FAILED: &str = "momobako.operation_failed";

/// 复用 RepositoryRuntime 的写锁与 watcher 同步语义。
pub(super) struct RepositoryTaskExecutor<'a> {
    runtime: &'a RepositoryRuntime,
    cancellation: &'a dyn CancellationCheck,
    /// 任务还在跑的时候就把进度写进快照，任务弹层能看着它走。
    report: &'a dyn Fn(&Value),
    /// 插件提交的才有，宿主自己的不查。
    guard: Option<&'a dyn TaskGuard>,
}

impl<'a> RepositoryTaskExecutor<'a> {
    pub(super) fn new(
        runtime: &'a RepositoryRuntime,
        cancellation: &'a dyn CancellationCheck,
        report: &'a dyn Fn(&Value),
    ) -> Self {
        Self {
            runtime,
            cancellation,
            report,
            guard: None,
        }
    }

    pub(super) fn guarded(mut self, guard: Option<&'a dyn TaskGuard>) -> Self {
        self.guard = guard;
        self
    }

    /// 新建、导入和挂载。插件提交的在执行时再查一次归属：排队时文件夹里的元数据可能换过了。
    fn open_library<Request: DeserializeOwned>(
        &self,
        task: &Task,
        open: impl FnOnce(
            &RepositoryState,
            Request,
            Option<Permit<'_>>,
        ) -> Result<RepositoryMutationResponse, String>,
    ) -> Result<RepositoryMutationResponse, String> {
        self.collection_write(|state| {
            let request = decode_request(task)?;
            match self.guard {
                Some(guard) => {
                    let permit = |owners: &[LibraryOwner]| guard.check_opening(task, owners);
                    open(state, request, Some(&permit))
                }
                None => open(state, request, None),
            }
        })
    }

    /// 在资源库全局写锁内执行普通领域写操作。
    fn write<T>(
        &self,
        operation: impl FnOnce(&crate::services::repository::RepositoryState) -> Result<T, String>,
    ) -> Result<T, String> {
        let _guard = acquire_cancellable_lock(&self.runtime.write_lock, self.cancellation)?;
        self.cancellation.checkpoint()?;
        operation(&self.runtime.repository_state)
    }

    /// 执行会改变资源库集合的操作，并刷新 watcher 监听根目录。
    fn collection_write<T>(
        &self,
        operation: impl FnOnce(&crate::services::repository::RepositoryState) -> Result<T, String>,
    ) -> Result<T, String> {
        let _guard = acquire_cancellable_lock(&self.runtime.write_lock, self.cancellation)?;
        self.cancellation.checkpoint()?;
        let response = operation(&self.runtime.repository_state)?;
        sync_watched_paths(&self.runtime.repository_state, &self.runtime.watcher_handle)?;
        self.cancellation.checkpoint()?;
        Ok(response)
    }

    /// 调用已有 RepositoryService，并把结果编码为 Core inline output。
    pub(super) fn execute(
        &self,
        task: &Task,
        events: &mut Vec<DomainEvent>,
    ) -> Result<RunnerResult, RuntimeError> {
        match task.protocol_id.as_str() {
            PROTOCOL_REPOSITORY_CREATE => finish_operation(
                task,
                events,
                self.open_library(task, RepositoryState::create_repository_permitted),
            ),
            PROTOCOL_REPOSITORY_IMPORT => finish_operation(
                task,
                events,
                self.open_library(task, RepositoryState::import_repository_permitted),
            ),
            PROTOCOL_REPOSITORY_ATTACH => finish_operation(
                task,
                events,
                self.open_library(task, RepositoryState::attach_repository_folder_permitted),
            ),
            PROTOCOL_REPOSITORY_RELOCATE => finish_operation(
                task,
                events,
                self.collection_write(|state| {
                    self.guard.map_or(Ok(()), |guard| guard.check(task))?;
                    state.relocate_repository(decode_request(task)?)
                }),
            ),
            PROTOCOL_REPOSITORY_SYNC => finish_operation(task, events, self.sync(task)),
            PROTOCOL_GATHER => self.gather(task, events, |gather, request| gather.run(request)),
            PROTOCOL_EAGLE_IMPORT => self.gather(task, events, import_eagle_library),
            PROTOCOL_ENTRY_COPY => self.gather(task, events, copy_entries),
            PROTOCOL_ENTRY_MOVE => finish_operation(
                task,
                events,
                self.write(|state| {
                    state.move_entries_cancellable(decode_request(task)?, self.cancellation)
                }),
            ),
            PROTOCOL_ENTRY_DELETE => {
                let request = decode_request::<EntryDeleteRequest>(task)
                    .map_err(|error| operation_error(task, error))?;
                finish_operation(
                    task,
                    events,
                    self.write(|state| self.delete_entries(state, request)),
                )
            }
            PROTOCOL_OPERATION_APPLY => finish_operation(task, events, self.apply_operation(task)),
            PROTOCOL_ORGANIZE_RUN => finish_operation(
                task,
                events,
                self.write(|state| {
                    state.run_organize(decode_request(task)?, self.cancellation, &mut |progress| {
                        self.report_live(progress)
                    })
                }),
            ),
            PROTOCOL_ORGANIZE_PLAN => finish_operation(
                task,
                events,
                self.write(|state| {
                    state.run_organize_plan(
                        decode_request(task)?,
                        self.cancellation,
                        &mut |progress| self.report_live(progress),
                    )
                }),
            ),
            PROTOCOL_DUPLICATES_MERGE => {
                finish_operation(task, events, self.merge_duplicates(task))
            }
            PROTOCOL_REPOSITORY_ACTION_RUN => finish_operation(
                task,
                events,
                self.write(|state| state.run_repository_action(decode_request(task)?)),
            ),
            PROTOCOL_THUMBNAIL_REQUEST => finish_operation(
                task,
                events,
                decode_request(task).and_then(|request| {
                    draw_until_current(
                        || {
                            let state = &self.runtime.repository_state;
                            Ok(state.prepare_thumbnail(
                                &request,
                                CoverFrom::Found,
                                self.cancellation,
                            ))
                        },
                        |prepared| self.write(|state| state.store_thumbnail(&request, prepared)),
                    )
                }),
            ),
            PROTOCOL_PLAYBACK_PREPARE => self.prepare_playback(task, events),
            PROTOCOL_PLAYLIST_DOWNLOAD => self.download_playlist(task, events),
            PROTOCOL_METADATA_LOOKUP => self.lookup_metadata(task, events),
            PROTOCOL_ENTRY_TAKE => self.take_entries(task, events),
            PROTOCOL_TAG_CHANGE => self.change_tags(task, events),
            PROTOCOL_ORDER_CHANGE => finish_operation(task, events, self.change_order(task)),
            protocol_id => Err(runtime_error(
                "task.unsupported",
                protocol_id,
                "内建长任务 runner 不支持该协议。",
            )),
        }
    }

    /// 报一次只供显示的进度，不留进任务结果。
    fn report_live(&self, progress: impl Serialize) -> Result<(), String> {
        let progress = serde_json::to_value(progress).map_err(|error| error.to_string())?;
        (self.report)(&progress);
        Ok(())
    }

    /// 删除一个或一批条目。一批算一件事，条目之间可以取消；结果带删除后的目录快照。
    fn delete_entries(
        &self,
        state: &RepositoryState,
        request: EntryDeleteRequest,
    ) -> Result<EntryDeleteResponse, String> {
        let (repo_id, paths, mode, expected) = match request {
            EntryDeleteRequest::Single(request) => (
                request.repo_id,
                vec![request.path],
                request.mode,
                Vec::new(),
            ),
            EntryDeleteRequest::Batch {
                repo_id,
                paths,
                mode,
                expected,
            } => (repo_id, paths, mode, expected),
        };
        state.ensure_unchanged(&repo_id, &expected)?;
        let snapshot =
            state.delete_entries(&repo_id, &paths, mode.as_deref(), self.cancellation)?;
        self.cancellation.checkpoint()?;
        Ok(EntryDeleteResponse {
            repo_id,
            deleted_count: paths.len(),
            snapshot: Some(snapshot),
        })
    }

    /// 准备播放源，并把插件进度转换为 Mutsuki 领域事件。
    fn prepare_playback(
        &self,
        task: &Task,
        events: &mut Vec<DomainEvent>,
    ) -> Result<RunnerResult, RuntimeError> {
        let request = decode_request::<EntryPlaybackRequest>(task)
            .map_err(|error| operation_error(task, error))?;
        let response = self
            .write(|state| {
                let mut emit = |progress: EntryPlaybackProgressEvent| {
                    self.cancellation.checkpoint()?;
                    push_progress_event(events, task, progress)
                };
                let response =
                    state.prepare_entry_playback_source_with_progress(request, &mut emit)?;
                self.cancellation.checkpoint()?;
                Ok(response)
            })
            .map_err(|error| operation_error(task, error))?;
        self.cancellation
            .checkpoint()
            .map_err(|error| operation_error(task, error))?;
        encode_result(task, response, events)
    }

    /// 同步：扫描和问插件时不占写锁，每写一段占一次。
    fn sync(&self, task: &Task) -> Result<SyncResult, String> {
        let locked = |work: &mut dyn FnMut() -> Result<(), String>| {
            let _guard = acquire_cancellable_lock(&self.runtime.write_lock, self.cancellation)?;
            work()
        };
        let state = &self.runtime.repository_state;
        let request = decode_request::<SyncRequest>(task)?;
        let repo_id = request.repo_id.clone();
        let result = state.sync_repository_in_steps(request, &locked, self.cancellation)?;
        // 查重要的图片指纹在后台慢慢算，同步的结果不等它。
        if let Err(error) = state.look_at_pictures(&repo_id) {
            crate::app_log!(
                "warn",
                "repository.duplicates",
                "lookNotStarted",
                "同步以后没能开始在后台看图。",
                serde_json::json!({ "repoId": repo_id, "error": error })
            );
        }
        Ok(result)
    }

    /// 撤销或重做一件事。项数多的中间隔一会儿让出写锁。
    fn apply_operation(&self, task: &Task) -> Result<OperationOutcome, String> {
        let turn = WriteTurn::new(&self.runtime.write_lock, self.cancellation);
        let state = &self.runtime.repository_state;
        let mut outcome = None;
        turn.hold(&mut || {
            let request = decode_request(task)?;
            let applied =
                state.apply_operation(request, &turn, self.cancellation, &mut |progress| {
                    self.report_live(progress)
                })?;
            outcome = Some(applied);
            Ok(())
        })?;
        outcome.ok_or_else(|| "撤销或重做没有结果".to_string())
    }

    /// 重复的并成一份：核对内容时不占写锁，合并时隔一会儿让一让。
    fn merge_duplicates(&self, task: &Task) -> Result<DuplicateMergeResponse, String> {
        let turn = WriteTurn::new(&self.runtime.write_lock, self.cancellation);
        let report = |progress: DuplicateMergeProgress| {
            if let Err(error) = self.report_live(progress) {
                eprintln!("merge progress could not be encoded: {error}");
            }
        };
        let state = &self.runtime.repository_state;
        state.merge_duplicates(decode_request(task)?, &turn, self.cancellation, &report)
    }

    /// 走收集口的几种：取东西时不占写锁，放进库里时才占一次。
    fn gather<Request: DeserializeOwned, Response: Serialize>(
        &self,
        task: &Task,
        events: &mut Vec<DomainEvent>,
        collect: impl FnOnce(&Gather<'_>, Request) -> Result<Response, String>,
    ) -> Result<RunnerResult, RuntimeError> {
        let report = |progress: GatherProgress| {
            if let Err(error) = self.report_live(progress) {
                eprintln!("gather progress could not be encoded: {error}");
            }
        };
        let locked = |work: &mut dyn FnMut() -> Result<(), String>| {
            let _guard = acquire_cancellable_lock(&self.runtime.write_lock, self.cancellation)?;
            work()
        };
        let gather = Gather {
            state: &self.runtime.repository_state,
            cancellation: self.cancellation,
            report: &report,
            locked: &locked,
        };
        let operation = decode_request(task).and_then(|request| collect(&gather, request));
        finish_operation(task, events, operation)
    }

    /// 改标签：一批占一次写锁，十万件的库里别的事也插得进来。
    fn change_tags(
        &self,
        task: &Task,
        events: &mut Vec<DomainEvent>,
    ) -> Result<RunnerResult, RuntimeError> {
        let report = |progress: OperationProgress| {
            if let Err(error) = self.report_live(progress) {
                eprintln!("tag change progress could not be encoded: {error}");
            }
        };
        let locked = |work: &mut dyn FnMut() -> Result<(), String>| {
            let _guard = acquire_cancellable_lock(&self.runtime.write_lock, self.cancellation)?;
            work()
        };
        let change = TagChange {
            state: &self.runtime.repository_state,
            cancellation: self.cancellation,
            report: &report,
            locked: &locked,
        };
        let operation = decode_request(task).and_then(|request| change.run(request));
        finish_operation(task, events, operation)
    }

    /// 排次序：算的时候不占写锁，写得多时隔一会儿让一让。每次占锁都另起一轮，排队时能取消。
    fn change_order(&self, task: &Task) -> Result<(), String> {
        let report = |progress: OperationProgress| {
            if let Err(error) = self.report_live(progress) {
                eprintln!("order progress could not be encoded: {error}");
            }
        };
        let held = |work: &mut dyn FnMut(&dyn WriteHold) -> Result<(), String>| {
            let turn = WriteTurn::new(&self.runtime.write_lock, self.cancellation);
            turn.hold(&mut || work(&turn))
        };
        OrderTask {
            state: &self.runtime.repository_state,
            cancellation: self.cancellation,
            report: &report,
            held: &held,
        }
        .run(decode_request(task)?)
    }

    /// 取用：只读资源库，不占写锁。
    fn take_entries(
        &self,
        task: &Task,
        events: &mut Vec<DomainEvent>,
    ) -> Result<RunnerResult, RuntimeError> {
        let operation = decode_request::<TakeRequest>(task).and_then(|request| {
            let report = |progress: TakeProgress| {
                if let Err(error) = self.report_live(progress) {
                    eprintln!("take progress could not be encoded: {error}");
                }
            };
            Take {
                state: &self.runtime.repository_state,
                cancellation: self.cancellation,
                report: &report,
                free_bytes: &free_bytes,
            }
            .run(request)
        });
        finish_operation(task, events, operation)
    }

    /// 联网查信息：问的时候不占写锁，每查到一个占一次锁马上存。取消以后已经问到的照样存，所以存的这一步
    /// 等锁时不看取消。
    fn lookup_metadata(
        &self,
        task: &Task,
        events: &mut Vec<DomainEvent>,
    ) -> Result<RunnerResult, RuntimeError> {
        let state: &RepositoryState = &self.runtime.repository_state;
        let operation = decode_request::<MetadataLookupRequest>(task).and_then(|request| {
            let repo_id = request.repo_id.clone();
            let report = |progress: LookupProgress| match serde_json::to_value(progress) {
                Ok(progress) => (self.report)(&progress),
                Err(error) => eprintln!("lookup progress could not be encoded: {error}"),
            };
            let store = |asset_id: &str, candidates: Vec<Value>| {
                let _guard = acquire_cancellable_lock(&self.runtime.write_lock, &NeverCancelled)?;
                state.store_lookup_candidates(&repo_id, asset_id, candidates)
            };
            Lookup {
                state,
                host: &PluginLookupHost::new(state),
                cancellation: self.cancellation,
                report: &report,
                store: &store,
            }
            .run(request)
        });
        finish_operation(task, events, operation)
    }

    /// 下载播放列表，并保留现有下载器的逐项进度数据。
    fn download_playlist(
        &self,
        task: &Task,
        events: &mut Vec<DomainEvent>,
    ) -> Result<RunnerResult, RuntimeError> {
        let request = decode_request::<DownloaderPlaylistRequest>(task)
            .map_err(|error| operation_error(task, error))?;
        let mut emit = |progress| {
            self.cancellation.checkpoint()?;
            push_progress_event(events, task, progress)
        };
        let response = download_playlist_with_progress_cancellable(
            &self.runtime.repository_state,
            request,
            self.cancellation,
            &mut emit,
        )
        .map_err(|error| operation_error(task, error))?;
        encode_result(task, response, events)
    }
}

/// 做很久的事怎么占写锁。头一次排队时可以取消；做起来以后再占回来要等到为止，半路丢下会停在一半。
pub(crate) struct WriteTurn<'a> {
    lock: &'a Mutex<()>,
    cancellation: &'a dyn CancellationCheck,
    held: RefCell<Option<MutexGuard<'a, ()>>>,
    begun: Cell<bool>,
}

impl<'a> WriteTurn<'a> {
    pub(crate) fn new(lock: &'a Mutex<()>, cancellation: &'a dyn CancellationCheck) -> Self {
        Self {
            lock,
            cancellation,
            held: RefCell::new(None),
            begun: Cell::new(false),
        }
    }

    fn take(&self) -> Result<(), String> {
        let guard = match self.begun.replace(true) {
            false => acquire_cancellable_lock(self.lock, self.cancellation),
            true => acquire_cancellable_lock(self.lock, &NeverCancelled),
        }?;
        self.held.replace(Some(guard));
        Ok(())
    }
}

impl WriteHold for WriteTurn<'_> {
    fn hold(&self, work: &mut dyn FnMut() -> Result<(), String>) -> Result<(), String> {
        self.take()?;
        let done = work();
        self.held.take();
        done
    }

    fn outside(&self, work: &mut dyn FnMut()) -> Result<(), String> {
        self.held.take();
        work();
        self.take()
    }
}

fn acquire_cancellable_lock<'a>(
    lock: &'a Mutex<()>,
    cancellation: &dyn CancellationCheck,
) -> Result<MutexGuard<'a, ()>, String> {
    loop {
        cancellation.checkpoint()?;
        match lock.try_lock() {
            Ok(guard) => {
                cancellation.checkpoint()?;
                return Ok(guard);
            }
            Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(10)),
            Err(TryLockError::Poisoned(_)) => {
                return Err("repository write lock poisoned".to_string())
            }
        }
    }
}

fn finish_operation(
    task: &Task,
    events: &mut Vec<DomainEvent>,
    operation: Result<impl Serialize, String>,
) -> Result<RunnerResult, RuntimeError> {
    let output = operation.map_err(|error| operation_error(task, error))?;
    encode_result(task, output, events)
}

/// 解析任务 payload，错误保留协议和 serde 原因。
fn decode_request<T: DeserializeOwned>(task: &Task) -> Result<T, String> {
    serde_json::from_value(task.payload.to_value())
        .map_err(|error| format!("invalid {} payload: {error}", task.protocol_id))
}

/// 将领域响应写入任务的 inline output。
fn encode_result(
    task: &Task,
    output: impl Serialize,
    events: &mut Vec<DomainEvent>,
) -> Result<RunnerResult, RuntimeError> {
    let output = serde_json::to_value(output).map_err(|error| {
        runtime_error(
            ERROR_OPERATION_FAILED,
            &task.protocol_id,
            format!("序列化长任务结果失败：{error}"),
        )
    })?;
    let mut result = RunnerResult::completed(&task.task_id);
    result.output = Some(output);
    result.events = std::mem::take(events);
    Ok(result)
}

/// 将原业务进度事件保存在任务结果中，由 Core 统一关联 task handle。
fn push_progress_event(
    events: &mut Vec<DomainEvent>,
    task: &Task,
    progress: impl Serialize,
) -> Result<(), String> {
    let payload = serde_json::to_value(progress).map_err(|error| error.to_string())?;
    events.push(DomainEvent {
        event_id: format!("{}:progress:{}", task.task_id, events.len() + 1),
        kind: "momobako.task.progress".to_string(),
        payload: json!({
            "taskId": task.task_id,
            "protocolId": task.protocol_id,
            "progress": payload,
        }),
    });
    Ok(())
}

fn operation_error(task: &Task, error: String) -> RuntimeError {
    let code = if error.starts_with("invalid ") {
        ERROR_INVALID_PAYLOAD
    } else {
        ERROR_OPERATION_FAILED
    };
    runtime_error(code, &task.protocol_id, error)
}

fn runtime_error(code: &str, protocol_id: &str, message: impl Into<String>) -> RuntimeError {
    let message = message.into();
    let mut error = RuntimeError::new(
        code,
        "momobako.builtin.long_task",
        format!("protocol.{protocol_id}"),
    );
    error
        .evidence
        .insert("message".to_string(), ScalarValue::String(message));
    error
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::repository::RepositoryFolderRequest;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };

    struct TestCancellation(Arc<AtomicBool>);

    impl CancellationCheck for TestCancellation {
        fn is_cancelled(&self) -> bool {
            self.0.load(Ordering::Acquire)
        }
    }

    #[test]
    fn invalid_payload_is_structured() {
        let task = Task::new(
            "task-invalid",
            PROTOCOL_REPOSITORY_ATTACH,
            Value::String("not-an-object".to_string()),
        );
        let error = decode_request::<RepositoryFolderRequest>(&task)
            .map_err(|cause| operation_error(&task, cause))
            .expect_err("invalid payload should fail");
        assert_eq!(error.code, ERROR_INVALID_PAYLOAD);
        assert_eq!(
            error.evidence.get("message"),
            Some(&ScalarValue::String(
                "invalid momobako.repository.attach payload: invalid type: string \"not-an-object\", expected struct RepositoryFolderRequest"
                    .to_string()
            ))
        );
    }

    #[test]
    fn cancellation_while_waiting_for_write_lock_prevents_acquisition() {
        let lock = Arc::new(Mutex::new(()));
        let held = lock.lock().expect("test lock should be available");
        let requested = Arc::new(AtomicBool::new(false));
        let worker_lock = lock.clone();
        let worker_requested = requested.clone();
        let worker = thread::spawn(move || {
            acquire_cancellable_lock(&worker_lock, &TestCancellation(worker_requested)).map(|_| ())
        });

        thread::sleep(Duration::from_millis(25));
        requested.store(true, Ordering::Release);
        drop(held);

        assert_eq!(
            worker.join().expect("worker should exit").unwrap_err(),
            "repository operation cancelled"
        );
        assert!(lock.try_lock().is_ok());
    }
}
