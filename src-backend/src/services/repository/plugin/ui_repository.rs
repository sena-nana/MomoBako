//! 界面调用读资源库的方式：只读打开，不建目录、不重建、不升级，等锁受时限和取消约束。
//!
//! 平常的 `open_repository` 发现存储缺失时会从后端全量重建，可能要很久；界面调用只有几秒，遇到这种情况
//! 直接返回 `momobako.ui_repository_unavailable`，重建留给用户打开资源库时做。

use rusqlite::OpenFlags;
use std::time::Instant;

use super::*;
use crate::services::mutsuki_host::PluginUiCancellation;
use crate::services::plugin_error::*;

/// 数据库被占用时两次尝试之间的间隔，也是等锁期间发现取消的最长延迟。
const BUSY_RETRY_INTERVAL: Duration = Duration::from_millis(20);

/// 一次界面调用的时限和取消开关。
pub(super) struct UiCallLimit<'a> {
    pub(super) deadline: Instant,
    pub(super) cancellation: &'a PluginUiCancellation,
}

impl UiCallLimit<'_> {
    /// 已经取消或超时时返回对应的错误。
    pub(super) fn check(&self) -> Result<(), PluginCallError> {
        if self.cancellation.is_cancelled() {
            return Err(PluginCallError::new(UI_CANCELLED, "界面调用已取消"));
        }
        if Instant::now() >= self.deadline {
            return Err(PluginCallError::new(UI_TIMEOUT, "界面调用查资源库时超时"));
        }
        Ok(())
    }
}

/// 确认资源库登记过。
pub(super) fn ensure_registered(
    state: &RepositoryState,
    repo_id: &str,
    limit: &UiCallLimit<'_>,
) -> Result<(), PluginCallError> {
    registered_location(state, repo_id, limit).map(|_| ())
}

/// 在一个只读事务里查资源库。存储缺失、损坏或版本旧时返回错误，不修复。
///
/// `read` 只做查询：数据库被占用时会整个重来。
pub(super) fn read_repository<T>(
    state: &RepositoryState,
    repo_id: &str,
    limit: &UiCallLimit<'_>,
    read: impl Fn(&Transaction<'_>, &LibraryKey) -> Result<T, rusqlite::Error>,
) -> Result<T, PluginCallError> {
    let (path, plugin_id, library, known) = registered_location(state, repo_id, limit)?;
    let storage =
        resolve_repository_storage_paths(&state.root, repo_id, Path::new(&path), &plugin_id)
            .map_err(unavailable)?;
    // 位置上换成了别的资源库、认不出来的都不读，这里只读，登记留给平常的读法去改。
    let found = find_library(&storage.metadata_dir, &library.id, &known);
    if !matches!(found, Found::Same | Found::Lost) {
        return Err(unavailable(format!(
            "资源库 {repo_id} 的位置上现在认不出是它"
        )));
    }
    // 元数据文件是「已经重建过」的标记，缺了它库里的内容可能不全。
    if !storage.database_path.is_file()
        || !storage.metadata_dir.join(REPO_METADATA_FILE_NAME).is_file()
    {
        return Err(unavailable(format!(
            "资源库 {repo_id} 的存储缺失，要先重建"
        )));
    }
    read_database(&storage.database_path, limit, |tx| {
        // 版本更新的库也不读：表的意思可能已经变了。
        match refuse_newer_database(tx) {
            Ok(()) => {}
            Err(DatabaseOpenError::Sqlite(error)) => return Err(error),
            Err(error) => return Ok(Err(String::from(error))),
        }
        if repository_schema_needs_migration(tx)? {
            return Ok(Err(format!("资源库 {repo_id} 的数据库版本旧，要先升级")));
        }
        read(tx, &library).map(Ok)
    })?
    .map_err(unavailable)
}

/// 从登记表读资源库的路径、来源插件和编号，没登记过就是请求写错了。
fn registered_location(
    state: &RepositoryState,
    repo_id: &str,
    limit: &UiCallLimit<'_>,
) -> Result<(String, String, LibraryKey, KnownLibrary), PluginCallError> {
    let (path, plugin_id, library_id, known) = read_database(&state.registry_path, limit, |tx| {
        tx.query_row(
            "SELECT path, backend_plugin_id, COALESCE(library_id, repo_id), library_created_at,
               library_db_created_at FROM repositories WHERE repo_id = ?1",
            [repo_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, LibraryId>(2)?,
                    KnownLibrary {
                        created_at: row.get(3)?,
                        db_created_at: row.get(4)?,
                        ..KnownLibrary::default()
                    },
                ))
            },
        )
        .optional()
    })?
    .ok_or_else(|| {
        PluginCallError::new(
            UI_INVALID_REQUEST,
            format!("repository not found: {repo_id}"),
        )
    })?;
    let plugin_id = plugin_catalog(&state.root).normalize_plugin_id(&plugin_id);
    Ok((path, plugin_id, LibraryKey::new(library_id, repo_id), known))
}

/// 只读打开数据库查一次，前后各检查一次取消和时限。
///
/// 不用 SQLite 自己的忙等：它中途发现不了取消，而且每条语句都会重新计时。这里被占用就马上返回，
/// 隔一小段时间重试，等待的总时间不会超过剩下的时限。
fn read_database<T>(
    path: &Path,
    limit: &UiCallLimit<'_>,
    read: impl Fn(&Transaction<'_>) -> Result<T, rusqlite::Error>,
) -> Result<T, PluginCallError> {
    loop {
        limit.check()?;
        match try_read(path, &read) {
            Ok(value) => {
                limit.check()?;
                return Ok(value);
            }
            Err(error) if is_database_busy(&error) => {
                let remaining = limit.deadline.saturating_duration_since(Instant::now());
                std::thread::sleep(BUSY_RETRY_INTERVAL.min(remaining));
            }
            Err(error) => return Err(unavailable(db_error(error))),
        }
    }
}

fn try_read<T>(
    path: &Path,
    read: impl Fn(&Transaction<'_>) -> Result<T, rusqlite::Error>,
) -> Result<T, rusqlite::Error> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let mut connection = Connection::open_with_flags(path, flags)?;
    connection.busy_timeout(Duration::ZERO)?;
    let tx = connection.transaction()?;
    read(&tx)
}

fn unavailable(message: String) -> PluginCallError {
    PluginCallError::new(UI_REPOSITORY_UNAVAILABLE, message)
}
