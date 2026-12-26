//! 打开资源库存储：定位 `.momo`、打开数据库，缺失或损坏时从后端重建。
//!
//! 标签、评分这些只存在库里，后端补不回来。所以只有 SQLite 明确说文件损坏时才重建，原文件改名留底；
//! 磁盘满、没有权限、被占用等错误原样返回，不碰文件。
//!
//! 重建要靠后端列文件。后端调不了、或者重建同步失败时，磁盘上不能留下「已经重建过」的标记
//! （元数据文件和这次新建的数据库），否则下次打开会把空库当成已重建，资源库就一直是空的。

use super::*;
use std::sync::RwLock;

/// 打开资源库存储的结果。
pub(super) enum RepositoryStorage {
    /// 存储可用，连接已就绪。
    Ready(Connection),
    /// 存储缺失或损坏、要从后端重建，但这次没建成（后端调不了或同步失败），下次打开会再试。
    RebuildPending(String),
    /// 更新版本的程序升级过这个库，要先更新程序才能打开。
    NewerVersion(String),
}

/// 打开时看到的磁盘状态，决定要不要从后端重建。
#[derive(Clone, Copy)]
struct StorageCondition {
    database_missing: bool,
    metadata_missing: bool,
    /// 库是这次从空的建起来的，重建没完成时可以删。要看数据库自己怎么说：「文件不存在」也可能只是一时读不到。
    database_created: bool,
}

impl StorageCondition {
    fn observe(storage_paths: &RepositoryStoragePaths) -> Self {
        Self {
            database_missing: !storage_paths.database_path.exists(),
            metadata_missing: !storage_paths
                .metadata_dir
                .join(REPO_METADATA_FILE_NAME)
                .exists(),
            database_created: false,
        }
    }

    fn needs_rebuild(self) -> bool {
        self.database_missing || self.metadata_missing || self.database_created
    }
}

/// 这个数据库文件在本进程里的读写锁。
pub(super) fn storage_lock(database_path: &Path) -> Arc<RwLock<()>> {
    static LOCKS: Mutex<BTreeMap<PathBuf, Arc<RwLock<()>>>> = Mutex::new(BTreeMap::new());
    LOCKS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .entry(database_path.to_path_buf())
        .or_default()
        .clone()
}

impl RepositoryState {
    /// 打开资源库数据库；需要重建却没建成时返回错误。
    pub(super) fn open_repository_connection(
        &self,
        repo_id: &str,
        repo_path: &str,
        backend_record: &RepositoryBackendRecord,
    ) -> Result<Connection, String> {
        match self.open_repository_storage(repo_id, repo_path, backend_record)? {
            RepositoryStorage::Ready(connection) => Ok(connection),
            RepositoryStorage::RebuildPending(error) | RepositoryStorage::NewerVersion(error) => {
                Err(error)
            }
        }
    }

    /// 打开资源库存储，`.momo` 被删、数据库缺失或损坏时从后端重建。
    ///
    /// 每个数据库一把读写锁。打开完好的库只拿读锁，互不等待；要重建时换成写锁，盖住从确认损坏到
    /// 同步完成（或失败清理）的整段，别的线程看不到只建了一半的库，也不会把刚重建好的再挪走。
    pub(super) fn open_repository_storage(
        &self,
        repo_id: &str,
        repo_path: &str,
        backend_record: &RepositoryBackendRecord,
    ) -> Result<RepositoryStorage, String> {
        let repo_root = Path::new(repo_path);
        let storage_paths = ensure_repository_storage_paths(
            &self.root,
            repo_id,
            repo_root,
            &backend_record.plugin_id,
        )?;
        let lock = storage_lock(&storage_paths.database_path);
        {
            let _shared = lock.read().unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(storage) = self.open_intact_storage(repo_id, repo_root, &storage_paths)? {
                return Ok(storage);
            }
        }
        let _exclusive = lock
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // 等锁的时候别的线程可能已经重建好了，刚才的结论作废，重新打开一次再说。
        if let Some(storage) = self.open_intact_storage(repo_id, repo_root, &storage_paths)? {
            return Ok(storage);
        }
        self.rebuild_repository_storage(repo_id, repo_root, &storage_paths, backend_record)
    }

    /// 打开不用重建的库；缺失、是空的或者损坏时返回 `None`，这几种情况都不动磁盘上的文件。
    fn open_intact_storage(
        &self,
        repo_id: &str,
        repo_root: &Path,
        storage_paths: &RepositoryStoragePaths,
    ) -> Result<Option<RepositoryStorage>, String> {
        let condition = StorageCondition::observe(storage_paths);
        if condition.needs_rebuild() {
            return Ok(None);
        }
        let mut connection = match open_repository_database(&storage_paths.database_path, false) {
            Ok((connection, _)) => connection,
            Err(DatabaseOpenError::Empty) => return Ok(None),
            Err(error) if error.is_damaged() => return Ok(None),
            Err(error @ DatabaseOpenError::Newer) => {
                return Ok(Some(RepositoryStorage::NewerVersion(error.into())));
            }
            // 磁盘满、没有权限、被占用、升级没成功都不是损坏：库原样留着，把错误交出去。
            Err(error) => {
                return Err(log_open_failure(
                    repo_id,
                    &storage_paths.database_path,
                    error,
                ));
            }
        };
        self.prepare_repository_storage(
            &mut connection,
            repo_id,
            repo_root,
            storage_paths,
            condition,
        )?;
        Ok(Some(RepositoryStorage::Ready(connection)))
    }

    /// 从后端重建存储。调用方要拿着这个库的写锁。
    fn rebuild_repository_storage(
        &self,
        repo_id: &str,
        repo_root: &Path,
        storage_paths: &RepositoryStoragePaths,
        backend_record: &RepositoryBackendRecord,
    ) -> Result<RepositoryStorage, String> {
        // 后端调不了就别开始重建：建出来的空库和元数据会被下次打开当成已重建，损坏的库也先不动。
        if let Some(error) = self.rebuild_blocked_error(&backend_record.plugin_id) {
            return Ok(RepositoryStorage::RebuildPending(error));
        }
        let mut condition = StorageCondition::observe(storage_paths);
        let database_path = &storage_paths.database_path;
        let opened = match open_repository_database(database_path, true) {
            Err(error) if error.is_damaged() => {
                // 后台补索引的线程可能还开着这个文件，先让它关掉。
                let _paused = search_index::pause(database_path)?;
                // 原文件改名留底，再建新库、从后端重新同步内容。
                let kept = set_aside_damaged_database(database_path)?;
                crate::app_log!(
                    "warn",
                    "repository.storage",
                    "damagedDatabaseSetAside",
                    "资源库数据库损坏，原文件已改名留底，正在从后端重建。",
                    serde_json::json!({
                        "repoId": repo_id,
                        "keptAs": kept.to_string_lossy(),
                        "error": String::from(error),
                    })
                );
                open_repository_database(database_path, true)
            }
            opened => opened,
        };
        // 上次新建到一半留下的空文件也算这次新建的，要从后端补内容。
        let (mut connection, created) =
            opened.map_err(|error| log_open_failure(repo_id, database_path, error))?;
        condition.database_created = created;
        match self.prepare_repository_storage(
            &mut connection,
            repo_id,
            repo_root,
            storage_paths,
            condition,
        ) {
            Ok(()) => Ok(RepositoryStorage::Ready(connection)),
            Err(error) => {
                // 重建没完成：只丢掉这次新建的库，元数据也还没写，下次打开会从头再建。
                drop(connection);
                if condition.database_created {
                    discard_unfinished_database(database_path);
                }
                Ok(RepositoryStorage::RebuildPending(error))
            }
        }
    }

    /// 补身份记录；需要重建时从后端全量同步，同步成功后才写元数据文件。
    fn prepare_repository_storage(
        &self,
        connection: &mut Connection,
        repo_id: &str,
        repo_root: &Path,
        storage_paths: &RepositoryStoragePaths,
        condition: StorageCondition,
    ) -> Result<(), String> {
        let repo = self.load_repository_record(repo_id)?;
        if condition.needs_rebuild()
            || !repository_identity_record_is_current(connection, &repo).map_err(db_error)?
        {
            ensure_repository_identity_record(connection, &repo)?;
        }
        if !condition.needs_rebuild() {
            return Ok(());
        }
        // `.momo` 被删或被读链路部分重建后，这里补一次同步，确保首次打开就能看到内容。
        let tx = connection.transaction().map_err(db_error)?;
        sync_repository_files(
            &self.root,
            &tx,
            &repo,
            &HashSet::new(),
            &std::collections::BTreeSet::new(),
            &NeverCancelled,
        )
        .map_err(db_error)?;
        tx.commit().map_err(db_error)?;
        // 元数据文件是「已经重建过」的标记，同步成功后才写；同步失败时下次打开还会重建。
        if condition.metadata_missing {
            write_repository_metadata(
                &storage_paths.metadata_dir,
                &repo.summary.repo_id,
                &repo.summary.name,
                repo_root,
                &repo.backend_record.plugin_id,
                &repo.backend_record.config,
                None,
            )?;
        }
        Ok(())
    }

    /// 后端插件接不了调用时，返回「要重建但建不了」的错误。
    fn rebuild_blocked_error(&self, plugin_id: &str) -> Option<String> {
        plugin_catalog(&self.root)
            .call_unavailable_reason(plugin_id)
            .map(|reason| {
                format!(
                    "repository storage needs a rebuild but its backend plugin is unavailable: {plugin_id} ({reason})"
                )
            })
    }
}

/// 记下打不开数据库的原因，返回给界面看的错误文字。
fn log_open_failure(repo_id: &str, database_path: &Path, error: DatabaseOpenError) -> String {
    let error = String::from(error);
    crate::app_log!(
        "error",
        "repository.storage",
        "openDatabaseFailed",
        "资源库数据库打不开，文件没有改动。",
        serde_json::json!({
            "repoId": repo_id,
            "path": database_path.to_string_lossy(),
            "error": error,
        })
    );
    error
}

/// 数据库文件旁边带后缀的文件，例如 `metadata.db-wal`。
fn database_sidecar(database_path: &Path, suffix: &str) -> PathBuf {
    let mut path = database_path.as_os_str().to_owned();
    path.push(suffix);
    PathBuf::from(path)
}

/// 把损坏的库改名成 `metadata.damaged-<时间>.db`，返回新路径。
///
/// WAL 和 SHM 跟着改成同一个名字，这样留底的几份仍是一套，能用工具打开抢救。
/// 有一个改不了就把已经改的改回来并报错，不能让库和它的 WAL 分家。
fn set_aside_damaged_database(database_path: &Path) -> Result<PathBuf, String> {
    let stamp = now_rfc3339().replace(':', "-");
    let kept = database_path.with_file_name(format!("metadata.damaged-{stamp}.db"));
    let mut moved = Vec::new();
    for suffix in ["", "-wal", "-shm"] {
        let from = database_sidecar(database_path, suffix);
        let to = database_sidecar(&kept, suffix);
        let renamed = if to.exists() {
            Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists))
        } else {
            fs::rename(&from, &to)
        };
        match renamed {
            Ok(()) => moved.push((from, to)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && !suffix.is_empty() => {}
            Err(error) => {
                let mut stranded = Vec::new();
                for (from, to) in moved.iter().rev() {
                    if let Err(error) = fs::rename(to, from) {
                        stranded.push(format!("{}: {error}", to.display()));
                    }
                }
                crate::app_log!(
                    "error",
                    "repository.storage",
                    "setAsideDamagedDatabaseFailed",
                    "损坏的数据库改名留底失败，没有重建。",
                    serde_json::json!({
                        "path": from.to_string_lossy(),
                        "error": error.to_string(),
                        "notRestored": stranded,
                    })
                );
                return Err(format!(
                    "damaged repository database could not be set aside: {}",
                    io_error(error)
                ));
            }
        }
    }
    Ok(kept)
}

/// 删掉重建没完成时新建的数据库文件（连同 WAL、SHM），让下次打开重新重建。
fn discard_unfinished_database(database_path: &Path) {
    for suffix in ["", "-wal", "-shm"] {
        let path = database_sidecar(database_path, suffix);
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => crate::app_log!(
                "warn",
                "repository.storage",
                "discardUnfinishedDatabaseFailed",
                "重建没完成，删除这次新建的数据库文件失败，下次打开可能看到空库。",
                serde_json::json!({
                    "path": path.to_string_lossy().to_string(),
                    "error": error.to_string(),
                })
            ),
        }
    }
}
