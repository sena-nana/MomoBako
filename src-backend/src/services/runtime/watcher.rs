//! Filesystem watcher lifecycle and repository watch-set synchronization.

use super::external_api::ExternalApi;
use crate::services::repository::{
    backend_summary_supports_local_root_access, is_unlisted_name, only_read, RepositoryState,
    RepositoryStructureRefreshRequest, RepositoryStructureUpdatedEvent, RepositorySummary,
};
use notify::{Config, Event, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        mpsc::{channel, Receiver, Sender},
        Arc, Mutex, OnceLock, Weak,
    },
    thread,
    time::{Duration, Instant},
};

const STRUCTURE_REFRESH_DEBOUNCE_MS: u64 = 400;

fn log_watcher_error(action: &str, message: &str, context: serde_json::Value) {
    crate::app_log!("warn", "runtime.watcher", action, message, context);
}

/// 仅为状态正常且路径真实存在的本地仓库建立监听，避免缺失路径阻塞应用启动。
fn repository_watch_path(summary: &RepositorySummary) -> Option<PathBuf> {
    let path = PathBuf::from(&summary.path);
    (summary.status == "ready"
        && backend_summary_supports_local_root_access(&summary.backend)
        && summary
            .backend
            .capabilities
            .iter()
            .any(|value| value == "watch")
        && path.is_absolute()
        && (path.is_dir() || path.is_file()))
    .then_some(path)
}

#[derive(Debug)]
pub(crate) struct RepositoryWatcher {
    watcher: RecommendedWatcher,
    watched_paths: BTreeSet<PathBuf>,
}

impl RepositoryWatcher {
    /// Starts the shared filesystem watcher and synchronizes the initial watch-set.
    pub(crate) fn start(
        repository_state: Arc<RepositoryState>,
        _write_lock: Arc<Mutex<()>>,
    ) -> Result<Arc<Mutex<Self>>, String> {
        let (tx, rx) = channel::<notify::Result<Event>>();
        let watcher = RecommendedWatcher::new(
            move |result| {
                if tx.send(result).is_err() {
                    log_watcher_error(
                        "eventDispatchFailed",
                        "文件监听事件投递失败。",
                        serde_json::json!({}),
                    );
                }
            },
            Config::default(),
        )
        .map_err(|error| error.to_string())?;

        let handle = Arc::new(Mutex::new(Self {
            watcher,
            watched_paths: BTreeSet::new(),
        }));
        let repository_state_for_thread = repository_state.clone();

        thread::spawn(move || {
            while let Ok(first) = rx.recv() {
                // 拷贝、解压会连着来一串事件：把已到的一次取完，整批只读一遍资源库列表。
                let events = std::iter::once(first)
                    .chain(rx.try_iter())
                    .collect::<Vec<_>>();
                handle_fs_events(&repository_state_for_thread, events);
            }
        });

        sync_watched_paths(&repository_state, &handle)?;
        Ok(handle)
    }
}

pub(crate) fn start_structure_refresh_worker(
    repository_state: Arc<RepositoryState>,
    write_lock: Arc<Mutex<()>>,
    external_api: Arc<OnceLock<Weak<ExternalApi>>>,
) -> Result<Sender<RepositoryStructureRefreshRequest>, String> {
    let (tx, rx) = channel::<RepositoryStructureRefreshRequest>();
    thread::spawn(move || {
        run_structure_refresh_worker(repository_state, write_lock, external_api, rx);
    });
    Ok(tx)
}

/// Reconciles the runtime watch-set with currently attached local repositories.
pub(crate) fn sync_watched_paths(
    repository_state: &Arc<RepositoryState>,
    watcher_handle: &Arc<Mutex<RepositoryWatcher>>,
) -> Result<(), String> {
    let repositories = repository_state.list_repositories_without_asset_counts()?;
    let kept = repositories.iter().map(|repo| repo.repo_id.as_str());
    repository_state.stop_removed_follow_ups(&kept.collect());
    let desired_paths = repositories
        .into_iter()
        .filter_map(|repository| repository_watch_path(&repository))
        .collect::<BTreeSet<_>>();

    let mut watcher = watcher_handle
        .lock()
        .map_err(|_| "watcher state lock poisoned".to_string())?;
    let current_paths = watcher.watched_paths.clone();

    for path in current_paths.difference(&desired_paths) {
        watcher
            .watcher
            .unwatch(path)
            .map_err(|error| error.to_string())?;
    }

    for path in desired_paths.difference(&current_paths) {
        watcher
            .watcher
            .watch(path, RecursiveMode::Recursive)
            .map_err(|error| error.to_string())?;
    }

    watcher.watched_paths = desired_paths;
    Ok(())
}

/// 读取测试运行时的监听集合，用于核对取消后 watcher 未发生漂移。
#[cfg(test)]
pub(crate) fn watched_paths_for_test(
    watcher_handle: &Arc<Mutex<RepositoryWatcher>>,
) -> Result<BTreeSet<PathBuf>, String> {
    watcher_handle
        .lock()
        .map(|watcher| watcher.watched_paths.clone())
        .map_err(|_| "watcher state lock poisoned".to_string())
}

/// 把一批文件事件换算成各资源库里的相对路径，排进结构刷新队列。
fn handle_fs_events(repository_state: &RepositoryState, events: Vec<notify::Result<Event>>) {
    let mut paths = Vec::new();
    for event in events {
        match event {
            Ok(event) if only_read(&event.kind) => {}
            Ok(event) => paths.extend(event.paths),
            Err(error) => log_watcher_error(
                "eventReadFailed",
                "文件监听事件读取失败。",
                serde_json::json!({ "error": error.to_string() }),
            ),
        }
    }
    if paths.is_empty() {
        return;
    }
    // 只要路径和状态，不打开各资源库的数据库：开关连接本身就会在 `.momo` 里引出新的文件事件。读列表会读
    // `.momo` 里的元数据文件，只读的通知上面已经去掉了。
    let repositories = match repository_state.list_repositories_without_asset_counts() {
        Ok(repositories) => repositories,
        Err(error) => {
            log_watcher_error(
                "listRepositoriesFailed",
                "处理文件监听事件时读取资源库列表失败。",
                serde_json::json!({ "error": error }),
            );
            return;
        }
    };
    for (repo_id, changed_paths) in changed_paths_by_repository(&repositories, paths) {
        repository_state.queue_repository_structure_refresh_with_paths(
            repo_id,
            "watcher",
            changed_paths,
        );
    }
}

/// 按资源库归并变更路径。不收的文件夹（`.git`、`node_modules`）里的变化不管。`.momo` 里的变化（同步写库、数据库的 WAL 文件）和资源库根目录本身不算结构变化：
/// 给它们排刷新会再去读写 `.momo`、再引出事件，监听就会自己转起来停不下，真正的文件变化反而一直排不上。
fn changed_paths_by_repository(
    repositories: &[RepositorySummary],
    paths: Vec<PathBuf>,
) -> BTreeMap<String, BTreeSet<String>> {
    let mut changed_paths_by_repo = BTreeMap::<String, BTreeSet<String>>::new();
    for path in paths {
        for repository in repositories
            .iter()
            .filter(|repo| repository_event_path_is_inside(Path::new(&repo.path), &path))
        {
            if let Some(relative_path) =
                repository_relative_event_path(Path::new(&repository.path), &path)
            {
                changed_paths_by_repo
                    .entry(repository.repo_id.clone())
                    .or_default()
                    .insert(relative_path);
            }
        }
    }
    changed_paths_by_repo
}

fn repository_relative_event_path(repo_root: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(repo_root).ok()?;
    let raw = relative.to_string_lossy().replace('\\', "/");
    let mut parts = Vec::new();
    for part in raw.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || is_unlisted_name(part) {
            return None;
        }
        parts.push(part);
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

fn run_structure_refresh_worker(
    repository_state: Arc<RepositoryState>,
    write_lock: Arc<Mutex<()>>,
    external_api: Arc<OnceLock<Weak<ExternalApi>>>,
    rx: Receiver<RepositoryStructureRefreshRequest>,
) {
    let mut pending = BTreeMap::<String, (String, Instant, BTreeSet<String>)>::new();
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(request) => {
                pending
                    .entry(request.repo_id)
                    .and_modify(|entry| {
                        entry.0 = request.reason.clone();
                        entry.1 = Instant::now();
                        entry.2.extend(request.paths.clone());
                    })
                    .or_insert((request.reason, Instant::now(), request.paths));
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }

        // 这个线程和程序一样长，外部接口自己的线程起不来时靠它再试。
        if let Some(external_api) = external_api.get().and_then(Weak::upgrade) {
            external_api.tend();
        }
        let now = Instant::now();
        let ready = pending
            .iter()
            .filter_map(|(repo_id, (reason, queued_at, paths))| {
                (now.duration_since(*queued_at).as_millis()
                    >= u128::from(STRUCTURE_REFRESH_DEBOUNCE_MS))
                .then_some((repo_id.clone(), reason.clone(), paths.clone()))
            })
            .collect::<Vec<_>>();

        let owed = repository_state.held_moves_due().into_iter();
        let owed = owed.filter(|repo_id| !pending.contains_key(repo_id));
        let ready = owed
            .map(|repo_id| (repo_id, None))
            .chain(
                ready
                    .into_iter()
                    .map(|(repo_id, reason, paths)| (repo_id, Some((reason, paths)))),
            )
            .collect::<Vec<_>>();
        for (repo_id, changes) in ready {
            // 整库同步在跑就先攒着，跑完再处理，两边不同时写。
            let Some(pass) = repository_state.enter_changed_paths(&repo_id) else {
                continue;
            };
            pending.remove(&repo_id);
            // 上次整库同步留着没写的搬家先了结：变化先写进去的话，新文件夹有了编号，就认不出是搬来的了。
            let locked = |work: &mut dyn FnMut() -> Result<(), String>| {
                let _guard = write_lock
                    .lock()
                    .map_err(|_| "runtime write lock poisoned".to_string())?;
                work()
            };
            let settled = repository_state.sync_held_moves(&repo_id, &pass, &locked);
            let Some((reason, paths)) = changes else {
                if let Some(Ok(result)) = settled {
                    if result.changed {
                        announce(&repository_state, repo_id, "watcher".to_string());
                    }
                }
                continue;
            };
            let Ok(_guard) = write_lock.lock() else {
                log_watcher_error(
                    "writeLockFailed",
                    "结构刷新工作线程获取写锁失败。",
                    serde_json::json!({ "repoId": repo_id }),
                );
                return;
            };
            if let Err(error) = repository_state.set_repository_structure_refreshing(&repo_id, true)
            {
                log_watcher_error(
                    "refreshStateSetFailed",
                    "标记资源库结构刷新状态失败。",
                    serde_json::json!({ "repoId": repo_id, "refreshing": true, "error": error }),
                );
            }
            let sync_result = repository_state.sync_repository_changed_paths(&repo_id, &paths);
            if let Err(error) =
                repository_state.set_repository_structure_refreshing(&repo_id, false)
            {
                log_watcher_error(
                    "refreshStateSetFailed",
                    "标记资源库结构刷新状态失败。",
                    serde_json::json!({ "repoId": repo_id, "refreshing": false, "error": error }),
                );
            }
            match sync_result {
                Ok(result) => {
                    crate::app_log!(
                        "info",
                        "runtime.watcher",
                        "structureRefreshed",
                        "资源库结构刷新完成。",
                        serde_json::json!({
                            "repoId": repo_id,
                            "reason": reason,
                            "changedPathCount": paths.len(),
                            "scannedFiles": result.scanned_files,
                            "createdAssets": result.created_assets,
                            "updatedAssets": result.updated_assets,
                            "deletedAssets": result.deleted_assets,
                        })
                    );
                    announce(&repository_state, repo_id, reason);
                }
                Err(error) => {
                    log_watcher_error(
                        "structureRefreshFailed",
                        "资源库结构刷新失败。",
                        serde_json::json!({
                            "repoId": repo_id,
                            "reason": reason,
                            "changedPathCount": paths.len(),
                            "error": error,
                        }),
                    );
                }
            }
        }
    }
}

/// 告诉界面这个资源库的内容变了。
fn announce(repository_state: &RepositoryState, repo_id: String, reason: String) {
    let indexed_at = repository_state
        .repository_structure_indexed_at(&repo_id)
        .unwrap_or_else(|error| {
            log_watcher_error(
                "indexedAtReadFailed",
                "读取资源库结构索引时间失败。",
                serde_json::json!({ "repoId": repo_id, "error": error }),
            );
            None
        });
    repository_state.emit_repository_structure_updated(RepositoryStructureUpdatedEvent {
        repo_id,
        reason,
        indexed_at,
    });
}

fn normalize_path(path: &Path) -> String {
    let value = path.to_string_lossy().replace('\\', "/");
    #[cfg(windows)]
    {
        value.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        value
    }
}

fn repository_event_path_is_inside(repo_root: &Path, path: &Path) -> bool {
    let root = normalize_path(repo_root).trim_end_matches('/').to_string();
    let path = normalize_path(path);
    path == root
        || path
            .strip_prefix(&root)
            .is_some_and(|remaining| remaining.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::repository::RepositoryBackendSummary;
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    fn build_repository_summary(path: &Path, status: &str) -> RepositorySummary {
        RepositorySummary {
            repo_id: "repo-test".to_string(),
            name: "Test Repo".to_string(),
            path: path.to_string_lossy().to_string(),
            backend: RepositoryBackendSummary {
                plugin_id: "local-filesystem".to_string(),
                kind: "filesystem".to_string(),
                name: "Local Filesystem".to_string(),
                capabilities: vec![
                    "browse".to_string(),
                    "read".to_string(),
                    "write".to_string(),
                    "watch".to_string(),
                    "sync".to_string(),
                    "localRootPath".to_string(),
                ],
            },
            status: status.to_string(),
            asset_count: 0,
            updated_at: "2026-07-03T00:00:00Z".to_string(),
            local_cache: None,
            authentication: None,
            library: None,
            synced: false,
        }
    }

    fn unique_test_path(label: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock must be after unix epoch")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "momobako-watcher-{label}-{}-{unique}",
            std::process::id()
        ))
    }

    #[test]
    fn repository_watch_path_returns_existing_ready_path() {
        let repo_root = unique_test_path("existing");
        fs::create_dir_all(&repo_root).expect("test repository root should be created");

        let summary = build_repository_summary(&repo_root, "ready");
        let watch_path = repository_watch_path(&summary);

        assert_eq!(watch_path, Some(repo_root.clone()));
        fs::remove_dir_all(&repo_root).expect("test repository root should be removed");
    }

    #[test]
    fn repository_watch_path_skips_missing_path() {
        let repo_root = unique_test_path("missing");
        let summary = build_repository_summary(&repo_root, "ready");

        assert_eq!(repository_watch_path(&summary), None);
    }

    #[test]
    fn repository_relative_event_path_returns_normalized_file_path() {
        let repo_root = unique_test_path("relative-file");
        let file_path = repo_root.join("Artist").join("track.mp3");

        let relative = repository_relative_event_path(&repo_root, &file_path);

        assert_eq!(relative.as_deref(), Some("Artist/track.mp3"));
    }

    #[test]
    fn repository_relative_event_path_skips_internal_metadata() {
        let repo_root = unique_test_path("relative-meta");
        let metadata_path = repo_root.join(".momo").join("repo.db");

        let relative = repository_relative_event_path(&repo_root, &metadata_path);

        assert_eq!(relative, None);
        for path in ["app/.git/index.lock", "app/node_modules/d/a.js"] {
            let relative = repository_relative_event_path(&repo_root, &repo_root.join(path));
            assert_eq!(relative, None, "{path} 不收，变了也不用同步");
        }
    }

    #[test]
    fn repository_event_path_matches_only_repository_boundary() {
        let repo_root = unique_test_path("boundary");
        let sibling_root = PathBuf::from(format!("{}-other", repo_root.to_string_lossy()));
        let inside_path = repo_root.join("folder").join("asset.png");
        let sibling_path = sibling_root.join("asset.png");

        assert!(repository_event_path_is_inside(&repo_root, &inside_path));
        assert!(!repository_event_path_is_inside(&repo_root, &sibling_path));
    }

    #[test]
    fn changed_paths_by_repository_groups_file_changes_per_repository() {
        let repo_root = unique_test_path("changed-paths");
        let other_root = unique_test_path("changed-paths-other");
        let mut other = build_repository_summary(&other_root, "ready");
        other.repo_id = "repo-other".to_string();
        let repositories = vec![build_repository_summary(&repo_root, "ready"), other];

        let changed = changed_paths_by_repository(
            &repositories,
            vec![
                repo_root.join("Artist").join("track.mp3"),
                repo_root.join("Artist").join("cover.png"),
                other_root.join("clip.mp4"),
            ],
        );

        assert_eq!(changed.len(), 2);
        assert_eq!(
            changed["repo-test"],
            BTreeSet::from([
                "Artist/cover.png".to_string(),
                "Artist/track.mp3".to_string()
            ])
        );
        assert_eq!(
            changed["repo-other"],
            BTreeSet::from(["clip.mp4".to_string()])
        );
    }

    #[test]
    fn changed_paths_by_repository_skips_metadata_and_repository_root_events() {
        let repo_root = unique_test_path("metadata-only");
        let repositories = vec![build_repository_summary(&repo_root, "ready")];

        // 开关数据库连接会在 `.momo` 里生成、删除 WAL 文件；这些事件不能再排一次结构刷新。
        let changed = changed_paths_by_repository(
            &repositories,
            vec![
                repo_root.join(".momo").join("metadata.db-wal"),
                repo_root.join(".momo").join("metadata.db-shm"),
                repo_root.join(".momo"),
                repo_root.clone(),
            ],
        );

        assert!(changed.is_empty());
    }

    /// 读资源库列表会读元数据文件；把「有人读过」当成变化，监听会一直自己叫醒自己。
    #[test]
    fn reading_a_file_is_not_a_change() {
        use notify::event::{AccessKind, AccessMode, CreateKind, EventKind, ModifyKind};
        let opened = AccessKind::Open(AccessMode::Any);
        for access in [
            opened,
            AccessKind::Read,
            AccessKind::Close(AccessMode::Read),
        ] {
            assert!(only_read(&EventKind::Access(access)), "{access:?}");
        }
        for kind in [
            EventKind::Access(AccessKind::Close(AccessMode::Write)),
            EventKind::Create(CreateKind::Any),
            EventKind::Modify(ModifyKind::Any),
            EventKind::Any,
        ] {
            assert!(!only_read(&kind), "{kind:?}");
        }
    }
}
