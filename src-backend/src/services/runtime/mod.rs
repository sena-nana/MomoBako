//! Repository runtime facade and runtime-layer composition.

pub mod bundled_plugins;
mod executor;
pub(crate) mod external_api;
pub(crate) mod watcher;

use crate::services::host_events::HostEventSink;
use crate::services::mutsuki_host;
use crate::services::repository::{
    clear_secret_staging, clear_staging, start_watching, RepositoryState,
};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};

pub use external_api::{
    ExternalApiConnectionStatus, ExternalClient, ExternalClientsSnapshot, ExternalCollection,
    ExternalService, PairingCode, Scope as ExternalScope,
};
pub(crate) use watcher::{start_structure_refresh_worker, sync_watched_paths, RepositoryWatcher};

/// Runtime shell that coordinates repository-state access, background workers and write serialization.
#[derive(Clone)]
pub struct RepositoryRuntime {
    pub(crate) repository_state: Arc<RepositoryState>,
    pub(crate) watcher_handle: Arc<Mutex<RepositoryWatcher>>,
    pub(crate) write_lock: Arc<Mutex<()>>,
    pub(crate) external_api: Arc<external_api::ExternalApi>,
}

impl RepositoryRuntime {
    /// 在指定的服务数据目录启动 Runtime 和所有常驻后台服务；目录由宿主定（Nana 见 `src-nana/src/app_paths.rs`）。
    pub fn start_at(root: PathBuf) -> Result<Self, String> {
        let repository_state = Arc::new(RepositoryState::from_root(root.clone()));
        let write_lock = Arc::new(Mutex::new(()));
        repository_state.ensure_initialized()?;
        repository_state.shutdown_runtime_helpers()?;
        clear_staging(&root);
        let tended_api = Arc::new(OnceLock::new());
        let structure_refresh_tx = start_structure_refresh_worker(
            repository_state.clone(),
            write_lock.clone(),
            tended_api.clone(),
        )?;
        repository_state.set_structure_refresh_sender(structure_refresh_tx)?;

        let watcher_handle =
            RepositoryWatcher::start(repository_state.clone(), write_lock.clone())?;
        repository_state.clear_old_bytes();
        start_watching(&repository_state, write_lock.clone())?;
        let external_api = Arc::new(external_api::ExternalApi::start(
            &root,
            repository_state.clone(),
            write_lock.clone(),
            external_api::EXTERNAL_PORTS,
        )?);
        // 只有这里放一次，不会放不进去。
        let _ = tended_api.set(Arc::downgrade(&external_api));

        Ok(Self {
            repository_state,
            watcher_handle,
            write_lock,
            external_api,
        })
    }

    /// Returns the active repository-runtime root on disk.
    pub fn service_root(&self) -> PathBuf {
        self.repository_state.root_path()
    }

    /// 配置、安装、删除或启停后原子切换桌面插件 generation。
    pub fn reload_mutsuki_plugins(&self) -> Result<(), String> {
        mutsuki_host::reload_plugins()
    }

    /// 插件宿主装好以后调用一次：在后台通知声明了 `contributes.hostStarted` 的插件，不拖慢启动。
    pub fn notify_plugins_host_started(&self) {
        let failed = |error: String| {
            crate::app_log!(
                "warn",
                "plugin.startup",
                "hostStartedNotSent",
                "没能通知插件宿主已经启动。",
                serde_json::json!({ "error": error })
            );
        };
        let state = self.repository_state.clone();
        let started = std::thread::Builder::new()
            .name("plugin-host-started".into())
            .spawn(move || {
                if let Err(error) = state.notify_plugins_host_started() {
                    failed(error);
                }
            });
        if let Err(error) = started {
            failed(error.to_string());
        }
    }

    pub fn set_event_sink(&self, sink: Arc<dyn HostEventSink>) -> Result<(), String> {
        self.repository_state.set_event_sink(sink)
    }

    /// Performs best-effort cleanup for long-lived helper processes before app shutdown.
    pub fn shutdown_helpers(&self) {
        // 盯着文件夹的线程要等它停下，之后不再碰服务目录。
        self.repository_state.stop_watching();
        // 加密包解开的内容不留在磁盘上。
        crate::services::mutsuki_host::close_all_archives();
        clear_secret_staging(&self.service_root());
        let _ = self
            .repository_state
            .shutdown_runtime_helpers()
            .map_err(|error| {
                crate::app_log!(
                    "warn",
                    "runtime.helper",
                    "shutdownFailed",
                    "运行时辅助进程停止失败。",
                    serde_json::json!({ "error": error })
                )
            });
    }
}
