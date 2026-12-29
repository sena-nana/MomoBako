//! 任务排的几条队和各自固定的 worker。
//!
//! 有人等着看的（开播、缩略图、排次序）走交互通道，慢慢来的走后台通道。交到外面的（`momobako.entry.take`）也有人等着，
//! 但可能要下载，不能把开播和缩略图堵在后面，另有三条：只找文件在哪、什么也不写的一条；要写暂存的一共最多同时备
//! 两份，正拖着、等着打开的一条，复制的一条，慢的复制挡不住后面的拖出和打开。

use std::sync::{mpsc as std_mpsc, Arc, OnceLock, Weak};

use mutsuki_plugin_api::PluginResult;
use serde_json::Value;
use tokio::runtime::Handle;
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{mpsc, Mutex as AsyncMutex};

use super::protocols::{
    PROTOCOL_ENTRY_TAKE, PROTOCOL_ORDER_CHANGE, PROTOCOL_PLAYBACK_PREPARE,
    PROTOCOL_REPOSITORY_ACTION_RUN, PROTOCOL_THUMBNAIL_REQUEST,
};
use super::task_runtime::{gateway_error, MomoTaskRuntime, RuntimeState, TaskRequest};
use crate::services::repository::is_archive_path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Lane {
    Interactive,
    /// 交出去的都是原件，只找它们在哪。
    Locating,
    /// 要备文件，有人正等着（拖出、打开）。
    Handing,
    /// 要备文件，等的是粘贴。
    Copying,
    Background,
}

impl Lane {
    pub(super) const ALL: [Self; 5] = [
        Self::Interactive,
        Self::Locating,
        Self::Handing,
        Self::Copying,
        Self::Background,
    ];

    /// 一个任务排哪条队。取用的看它要不要写暂存、急不急，导出照后台的来。
    pub(super) fn of(protocol_id: &str, payload: &Value) -> Self {
        match protocol_id {
            PROTOCOL_REPOSITORY_ACTION_RUN
            | PROTOCOL_PLAYBACK_PREPARE
            | PROTOCOL_ORDER_CHANGE
            | PROTOCOL_THUMBNAIL_REQUEST => Self::Interactive,
            PROTOCOL_ENTRY_TAKE
                if payload.pointer("/target/kind").and_then(Value::as_str) == Some("staging") =>
            {
                match (writes(payload), flag(payload, "urgent")) {
                    (false, _) => Self::Locating,
                    (true, true) => Self::Handing,
                    (true, false) => Self::Copying,
                }
            }
            _ => Self::Background,
        }
    }

    pub(super) const fn queue_limit(self) -> usize {
        match self {
            Self::Background => 16,
            _ => 32,
        }
    }

    pub(super) const fn workers(self) -> usize {
        match self {
            Self::Interactive | Self::Locating | Self::Background => 2,
            Self::Handing | Self::Copying => 1,
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Interactive => "interactive",
            Self::Locating => "locating",
            Self::Handing => "handing",
            Self::Copying => "copying",
            Self::Background => "background",
        }
    }
}

fn flag(payload: &Value, key: &str) -> bool {
    payload.get(key).and_then(Value::as_bool) == Some(true)
}

/// 备给剪贴板、拖放和别的软件的这一次要不要写暂存：转格式、另做画面、下载，或者从压缩包里取。整组的成员都是
/// 本机上的原件，不用写。
fn writes(payload: &Value) -> bool {
    let given = |value: &Value, key: &str| value.get(key).is_some_and(|value| !value.is_null());
    let items = payload.get("items").and_then(Value::as_array);
    given(payload, "convert")
        || flag(payload, "picture")
        || items.into_iter().flatten().any(|item| {
            let path = item.get("path").and_then(Value::as_str);
            given(item, "download") || path.is_some_and(is_archive_path)
        })
}

/// 各条队的入口，次序和 [`Lane::ALL`] 一样。
pub(super) struct Lanes([mpsc::Sender<TaskRequest>; Lane::ALL.len()]);

/// 各条队的出口。
pub(super) struct LaneEnds([(Lane, mpsc::Receiver<TaskRequest>); Lane::ALL.len()]);

impl Lanes {
    pub(super) fn open() -> (Self, LaneEnds) {
        let opened = Lane::ALL.map(|lane| (lane, mpsc::channel(lane.queue_limit())));
        let senders = opened.each_ref().map(|(_, (sender, _))| sender.clone());
        let receivers = opened.map(|(lane, (_, receiver))| (lane, receiver));
        (Self(senders), LaneEnds(receivers))
    }

    pub(super) fn sender(&self, lane: Lane) -> &mpsc::Sender<TaskRequest> {
        &self.0[lane as usize]
    }

    /// 给一批任务在这条队里占好位置，不够就一个也不占。
    pub(super) fn reserve(
        &self,
        lane: Lane,
        count: usize,
        batch_id: &str,
    ) -> PluginResult<Option<mpsc::PermitIterator<'_, TaskRequest>>> {
        if count == 0 {
            return Ok(None);
        }
        let name = lane.name();
        let permits = self.sender(lane).try_reserve_many(count);
        permits.map(Some).map_err(|error| match error {
            TrySendError::Full(()) => gateway_error(
                "plugin.task.queue_full",
                "plugin.task.submit",
                format!("batch {batch_id} needs {count} slots in the {name} lane"),
                "retry the complete batch after lane capacity becomes available",
            ),
            TrySendError::Closed(()) => gateway_error(
                "plugin.task.queue_closed",
                "plugin.task.submit",
                format!("the {name} lane is closed for batch {batch_id}"),
                "reload or restart the plugin host before retrying",
            ),
        })
    }
}

impl LaneEnds {
    /// 每条队配上它的 worker。
    pub(super) fn serve(self, state: &Arc<RuntimeState>) {
        for (lane, receiver) in self.0 {
            spawn_lane_workers(Arc::downgrade(state), receiver, lane);
        }
    }
}

fn spawn_lane_workers(
    state: Weak<RuntimeState>,
    receiver: mpsc::Receiver<TaskRequest>,
    lane: Lane,
) {
    let handle = task_runtime_handle();
    let receiver = Arc::new(AsyncMutex::new(receiver));
    for worker_id in 0..lane.workers() {
        let state = state.clone();
        let receiver = receiver.clone();
        handle.spawn(async move {
            loop {
                let request = receiver.lock().await.recv().await;
                let Some(request) = request else { break };
                let Some(state) = state.upgrade() else { break };
                let result_runtime = MomoTaskRuntime { state };
                tokio::task::spawn_blocking(move || {
                    result_runtime.run_blocking(request);
                })
                .await
                .unwrap_or_else(|error| {
                    crate::app_log!(
                        "error",
                        "momo.taskRuntime",
                        "workerStopped",
                        "Momo 任务 worker 异常停止。",
                        serde_json::json!({ "lane": lane.name(), "workerId": worker_id, "error": error.to_string() })
                    );
                });
            }
        });
    }
}

/// 返回当前 Tokio reactor；同步宿主入口或单元测试没有 reactor 时，复用一个受控后台 runtime。
fn task_runtime_handle() -> Handle {
    if let Ok(handle) = Handle::try_current() {
        return handle;
    }

    static FALLBACK_HANDLE: OnceLock<Handle> = OnceLock::new();
    FALLBACK_HANDLE
        .get_or_init(|| {
            let (sender, receiver) = std_mpsc::sync_channel(1);
            std::thread::Builder::new()
                .name("momo-task-runtime".to_string())
                .spawn(move || {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .expect("Momo fallback task runtime should start");
                    sender
                        .send(runtime.handle().clone())
                        .expect("Momo fallback task runtime handle should be delivered");
                    runtime.block_on(std::future::pending::<()>());
                })
                .expect("Momo fallback task runtime thread should start");
            receiver
                .recv()
                .expect("Momo fallback task runtime handle should be received")
        })
        .clone()
}
