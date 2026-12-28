//! Repository state shell and shared entry points.

use super::*;
use crate::services::host_events::{HostEvent, HostEventSink};
use crate::services::repository::plugin::plugin_data_root_dir;
use std::collections::BTreeSet;
use std::sync::mpsc::Sender;
use std::sync::PoisonError;

#[derive(Clone)]
/// Watcher 到宿主无关 Runtime 的结构刷新请求。
pub struct RepositoryStructureRefreshRequest {
    pub repo_id: String,
    pub reason: String,
    pub paths: BTreeSet<String>,
}

/// Shared repository runtime state used by application services, runtime services, and repository feature modules.
pub struct RepositoryState {
    /// 这一次打开的程序。一个进程只有一个窗口，Ctrl+Z 靠它认哪些是这个窗口做的。
    pub(super) session_id: String,
    pub(super) root: PathBuf,
    pub(super) registry_path: PathBuf,
    pub(super) initialized: Mutex<bool>,
    pub(super) structure_refresh_tx: Mutex<Option<Sender<RepositoryStructureRefreshRequest>>>,
    pub(super) refreshing_repo_ids: Mutex<BTreeSet<String>>,
    /// 同一个资源库同时只跑一次同步。
    pub(super) sync_gate: SyncGate,
    /// 在列表里降级显示的资源库和告警过的原因，原因没变就不重复告警。
    pub(super) degraded_listing_reasons: Mutex<BTreeMap<String, String>>,
    pub(super) event_sink: Mutex<Option<Arc<dyn HostEventSink>>>,
    /// 盯着的库外文件夹现在怎么样。
    pub(super) watching: gather::Watching,
}

impl RepositoryState {
    /// Creates repository state rooted at the service-data directory.
    pub fn from_root(root: PathBuf) -> Self {
        let registry_path = root.join(REGISTRY_FILE_NAME);
        Self {
            session_id: operation::unique_suffix("session"),
            root,
            registry_path,
            initialized: Mutex::new(false),
            structure_refresh_tx: Mutex::new(None),
            refreshing_repo_ids: Mutex::new(BTreeSet::new()),
            sync_gate: SyncGate::default(),
            degraded_listing_reasons: Mutex::new(BTreeMap::new()),
            event_sink: Mutex::new(None),
            watching: gather::Watching::default(),
        }
    }

    /// Returns the service root used by repository runtime state.
    pub fn root_path(&self) -> PathBuf {
        self.root.clone()
    }

    pub fn set_structure_refresh_sender(
        &self,
        sender: Sender<RepositoryStructureRefreshRequest>,
    ) -> Result<(), String> {
        let mut slot = self
            .structure_refresh_tx
            .lock()
            .map_err(|_| "structure refresh sender lock poisoned".to_string())?;
        *slot = Some(sender);
        Ok(())
    }

    pub fn set_event_sink(&self, sink: Arc<dyn HostEventSink>) -> Result<(), String> {
        let mut slot = self
            .event_sink
            .lock()
            .map_err(|_| "event sink lock poisoned".to_string())?;
        *slot = Some(sink);
        Ok(())
    }

    pub fn queue_repository_structure_refresh(&self, repo_id: String, reason: &str) {
        self.queue_repository_structure_refresh_with_paths(repo_id, reason, BTreeSet::new());
    }

    /// 记录 watcher 提供的变更路径，供同步阶段补偿索引型后端的短暂延迟。
    pub fn queue_repository_structure_refresh_with_paths(
        &self,
        repo_id: String,
        reason: &str,
        paths: BTreeSet<String>,
    ) {
        let Ok(sender) = self.structure_refresh_tx.lock() else {
            crate::app_log!(
                "warn",
                "repository.structure",
                "refreshQueueLockFailed",
                "获取资源库结构刷新队列失败。",
                serde_json::json!({
                    "repoId": repo_id,
                    "reason": reason,
                    "changedPathCount": paths.len(),
                })
            );
            return;
        };
        if let Some(sender) = sender.as_ref() {
            let request = RepositoryStructureRefreshRequest {
                repo_id,
                reason: reason.to_string(),
                paths,
            };
            if let Err(error) = sender.send(request) {
                crate::app_log!(
                    "warn",
                    "repository.structure",
                    "refreshQueueSendFailed",
                    "投递资源库结构刷新请求失败。",
                    serde_json::json!({
                        "repoId": error.0.repo_id,
                        "reason": error.0.reason,
                        "changedPathCount": error.0.paths.len(),
                    })
                );
            }
        } else {
            crate::app_log!(
                "warn",
                "repository.structure",
                "refreshQueueUnavailable",
                "资源库结构刷新队列未就绪。",
                serde_json::json!({
                    "repoId": repo_id,
                    "reason": reason,
                    "changedPathCount": paths.len(),
                })
            );
        }
    }

    pub fn set_repository_structure_refreshing(
        &self,
        repo_id: &str,
        refreshing: bool,
    ) -> Result<(), String> {
        let mut refreshing_repo_ids = self
            .refreshing_repo_ids
            .lock()
            .map_err(|_| "structure refreshing set lock poisoned".to_string())?;
        if refreshing {
            refreshing_repo_ids.insert(repo_id.to_string());
        } else {
            refreshing_repo_ids.remove(repo_id);
        }
        Ok(())
    }

    pub fn repository_structure_refresh_in_progress(&self, repo_id: &str) -> bool {
        self.refreshing_repo_ids
            .lock()
            .map(|set| set.contains(repo_id))
            .unwrap_or(false)
    }

    /// 把一个事件交给宿主。宿主还没接上时返回原因，由调用方决定怎么记。
    pub fn emit_host_event(&self, event: HostEvent) -> Result<(), String> {
        let sink = self
            .event_sink
            .lock()
            .map_err(|_| "event sink lock poisoned".to_string())?
            .clone();
        sink.ok_or("event sink not ready")?.emit(event)
    }

    pub fn emit_repository_structure_updated(&self, event: RepositoryStructureUpdatedEvent) {
        let (repo_id, reason) = (event.repo_id.clone(), event.reason.clone());
        if let Err(error) = self.emit_host_event(HostEvent::RepositoryStructureUpdated(event)) {
            crate::app_log!(
                "warn",
                "repository.structure",
                "structureEventEmitFailed",
                "发送资源库结构更新事件失败。",
                serde_json::json!({ "repoId": repo_id, "reason": reason, "error": error })
            );
        }
    }

    pub fn repository_structure_indexed_at(&self, repo_id: &str) -> Result<Option<String>, String> {
        let repo = self.load_repository_record(repo_id)?;
        let connection = self.open_repository_connection(&repo)?;
        latest_directory_indexed_at(&connection, &repo.library).map_err(db_error)
    }

    /// 监听报来的变化现在能不能处理。整库同步在跑时不行，等它跑完再来；处理完以前拿着返回的不放。
    pub(crate) fn enter_changed_paths(&self, repo_id: &str) -> Option<SyncPass<'_>> {
        self.sync_gate.try_enter(repo_id)
    }

    /// Initializes registry storage lazily before repository operations run.
    pub fn ensure_initialized(&self) -> Result<(), String> {
        let mut initialized = self
            .initialized
            .lock()
            .map_err(|_| "repository state lock poisoned".to_string())?;
        if *initialized {
            return Ok(());
        }

        fs::create_dir_all(&self.root).map_err(io_error)?;
        migrate_builtin_plugin_data_dirs(&self.root)?;
        let registry = open_registry_connection(&self.registry_path)?;
        registry
            .execute_batch(REGISTRY_SCHEMA_SQL)
            .map_err(db_error)?;
        migrate_registry_schema(&registry).map_err(db_error)?;
        settle_duplicates(&self.root, &registry)?;
        migrate_netease_repository_records(&self.root, &registry)?;
        *initialized = true;
        Ok(())
    }

    /// Lists registered repositories together with runtime-derived status information.
    pub fn list_repositories(&self) -> Result<Vec<RepositorySummary>, String> {
        let repositories = self.load_repository_records()?;
        let registry = open_registry_connection(&self.registry_path)?;
        repositories
            .into_iter()
            .map(|mut repo| {
                let (asset_count, synced) = self.listed_contents(&repo)?;
                if repo.summary.status != "missing" {
                    repo.learn_again(&self.root, &registry);
                }
                Ok(RepositorySummary {
                    asset_count,
                    synced,
                    ..repo.summary
                })
            })
            .collect()
    }

    /// 只读登记表，不打开各资源库的存储，`asset_count` 一律为 0。
    /// 文件监听这类只关心路径和状态的调用方用它，免得每个文件事件都把所有资源库的数据库开一遍。
    pub(crate) fn list_repositories_without_asset_counts(
        &self,
    ) -> Result<Vec<RepositorySummary>, String> {
        Ok(self
            .load_repository_records()?
            .into_iter()
            .map(|repo| repo.summary)
            .collect())
    }

    /// 列表里的资源数，和有没有完整同步过。后端插件未注册、存储要重建却没建成、或者库是更新版本升级过的时只列出
    /// 不打开，资源数记 0，免得一个资源库拖垮整张列表。
    fn listed_contents(&self, repo: &RepositoryRecord) -> Result<(i64, bool), String> {
        if repo.summary.status == "missing" {
            return Ok((0, false));
        }
        // 插件未注册时连存储放在资源库目录还是服务目录都定不了，不能去碰存储。
        if !backend_summary_is_registered(&repo.summary.backend) {
            self.track_listing_degraded(repo, Some("后端插件未注册。"));
            return Ok((0, false));
        }
        match self.open_repository_storage(&repo)? {
            RepositoryStorage::Ready(connection) => {
                self.track_listing_degraded(repo, None);
                let count = load_active_asset_count(&connection).map_err(db_error)?;
                Ok((count, was_synced(&connection, &repo.library)?))
            }
            RepositoryStorage::RebuildPending(reason) | RepositoryStorage::NewerVersion(reason) => {
                self.track_listing_degraded(repo, Some(&reason));
                Ok((0, false))
            }
        }
    }

    /// 位置上认不出是它的，记一次日志。
    pub(super) fn track_away(&self, repo: &RepositoryRecord) {
        if repo.away {
            self.track_listing_degraded(repo, Some(&repo.not_recognized()));
        }
    }

    /// 资源库在列表里降级时告警；同一个原因只告警一次，恢复正常后清掉记录，下次再出问题还会告警。
    fn track_listing_degraded(&self, repo: &RepositoryRecord, reason: Option<&str>) {
        let mut reasons = self
            .degraded_listing_reasons
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(reason) = reason else {
            reasons.remove(&repo.summary.repo_id);
            return;
        };
        if reasons.get(&repo.summary.repo_id).map(String::as_str) == Some(reason) {
            return;
        }
        reasons.insert(repo.summary.repo_id.clone(), reason.to_string());
        crate::app_log!(
            "warn",
            "repository.query",
            "listingDegraded",
            "资源库暂时打不开存储，列表只显示它，资源数记 0。",
            serde_json::json!({
                "repoId": repo.summary.repo_id.as_str(),
                "pluginId": repo.backend_record.plugin_id.as_str(),
                "path": repo.summary.path.as_str(),
                "reason": reason,
            })
        );
    }

    /// Stops helper processes whose pid/status files live under plugin data directories.
    pub fn shutdown_runtime_helpers(&self) -> Result<(), String> {
        self.ensure_initialized()?;
        let plugin_root = plugin_data_root_dir(&self.root);
        if !plugin_root.is_dir() {
            return Ok(());
        }
        // 清单读不出来就当没有：下面认进程看时间，不会停错。
        let told = plugins_told_at_start(self).unwrap_or_else(|error| {
            crate::app_log!(
                "warn",
                "runtime.helper",
                "pluginListNotRead",
                "插件清单读不出来，辅助进程都由宿主来停。",
                serde_json::json!({ "error": error })
            );
            BTreeSet::new()
        });
        let own_care = told
            .iter()
            .map(|plugin_id| plugin_data_dir(&self.root, plugin_id))
            .collect::<BTreeSet<_>>();
        for entry in fs::read_dir(plugin_root).map_err(io_error)? {
            let entry = entry.map_err(io_error)?;
            if !entry.path().is_dir() || own_care.contains(&entry.path()) {
                continue;
            }
            shutdown_helper_state_dir(&entry.path())?;
        }
        Ok(())
    }
}
