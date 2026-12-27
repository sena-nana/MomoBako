//! 任务排的几条队和各自固定的 worker。
//!
//! 有人等着看的（开播、缩略图）走交互通道，慢慢来的走后台通道。备文件单独一条、一次只备一份：它也有人等着，
//! 但可能要下载，不能把开播和缩略图堵在后面。

use std::sync::{mpsc as std_mpsc, Arc, OnceLock, Weak};

use mutsuki_plugin_api::PluginResult;
use serde_json::Value;
use tokio::runtime::Handle;
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{mpsc, Mutex as AsyncMutex};

use super::protocols::{
    PROTOCOL_ENTRY_TAKE, PROTOCOL_PLAYBACK_PREPARE, PROTOCOL_REPOSITORY_ACTION_RUN,
    PROTOCOL_THUMBNAIL_REQUEST,
};
use super::task_runtime::{gateway_error, MomoTaskRuntime, RuntimeState, TaskRequest};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Lane {
    Interactive,
    /// 备给剪贴板、拖放和别的软件的。
    Staging,
    Background,
}

impl Lane {
    pub(super) const ALL: [Self; 3] = [Self::Interactive, Self::Staging, Self::Background];

    /// 一个任务排哪条队。备文件的由目标认，导出照后台的来。
    pub(super) fn of(protocol_id: &str, payload: &Value) -> Self {
        match protocol_id {
            PROTOCOL_REPOSITORY_ACTION_RUN
            | PROTOCOL_PLAYBACK_PREPARE
            | PROTOCOL_THUMBNAIL_REQUEST => Self::Interactive,
            PROTOCOL_ENTRY_TAKE
                if payload.pointer("/target/kind").and_then(Value::as_str) == Some("staging") =>
            {
                Self::Staging
            }
            _ => Self::Background,
        }
    }

    pub(super) const fn queue_limit(self) -> usize {
        match self {
            Self::Interactive | Self::Staging => 32,
            Self::Background => 16,
        }
    }

    pub(super) const fn workers(self) -> usize {
        match self {
            Self::Interactive | Self::Background => 2,
            Self::Staging => 1,
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Interactive => "interactive",
            Self::Staging => "staging",
            Self::Background => "background",
        }
    }
}

/// 各条队的入口，次序和 [`Lane::ALL`] 一样。
pub(super) struct Lanes([mpsc::Sender<TaskRequest>; 3]);

/// 各条队的出口。
pub(super) struct LaneEnds([(Lane, mpsc::Receiver<TaskRequest>); 3]);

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
