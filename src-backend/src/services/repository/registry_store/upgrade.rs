//! 资源库数据库升级：先备份，再在一个事务里改结构。
//!
//! 升级失败时事务整个退回，旧库原样留着，并返回 [`DatabaseOpenError::Upgrade`]。打开资源库的一方
//! 只有看到 [`DatabaseOpenError::is_damaged`] 才能重建，否则标签、评分这些只存在库里的内容就没了。

use super::super::metadata_origin::{add_origin_columns, has_origin_columns};
use super::migration::{migrate_repository_schema, sqlite_table_exists};
use super::*;

/// 升级失败的错误都以这句开头。
const SCHEMA_UPGRADE_FAILED: &str = "repository schema upgrade failed";

/// 库是更新版本升级过的，界面原样显示这句。
const NEWER_DATABASE: &str =
    "这个资源库被更新版本的 MomoBako 打开过，当前版本打不开。请先更新 MomoBako，库里的内容没有改动。";

/// 打开资源库数据库的错误。保留 SQLite 的错误码，调用方据此分清「损坏」和「暂时打不开」。
#[derive(Debug)]
pub(in super::super) enum DatabaseOpenError {
    /// SQLite 报的错：被占用、磁盘满、没有权限、文件损坏等。
    Sqlite(rusqlite::Error),
    /// 有内容的旧库没能备份或升级，内容没有改动。
    Upgrade(String),
    /// 库是空的，而调用方不让建表。
    Empty,
    /// 更新版本的程序升级过这个库。用旧写法改它会弄坏数据，所以不打开。
    Newer,
}

impl DatabaseOpenError {
    /// SQLite 明确说文件损坏或不是数据库。别的错误换个时候可能就好了，不算损坏。
    pub(in super::super) fn is_damaged(&self) -> bool {
        use rusqlite::ffi::ErrorCode;
        matches!(
            self,
            Self::Sqlite(error) if matches!(
                error.sqlite_error_code(),
                Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
            )
        )
    }
}

impl From<rusqlite::Error> for DatabaseOpenError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error)
    }
}

impl From<DatabaseOpenError> for String {
    fn from(error: DatabaseOpenError) -> Self {
        match error {
            DatabaseOpenError::Sqlite(error) => db_error(error),
            DatabaseOpenError::Upgrade(message) => message,
            DatabaseOpenError::Empty => "repository database is empty".to_string(),
            DatabaseOpenError::Newer => NEWER_DATABASE.to_string(),
        }
    }
}

/// 确认数据库是当前结构，空的建表，旧的就地升级。
#[cfg(test)]
pub(in super::super) fn ensure_repository_schema_current(
    connection: &Connection,
) -> Result<bool, DatabaseOpenError> {
    ensure_repository_schema(connection, true)
}

/// 确认数据库是当前结构，旧的就地升级。返回这次是不是从空库建起来的；`create` 为假时空库算错误。
pub(in super::super) fn ensure_repository_schema(
    connection: &Connection,
    create: bool,
) -> Result<bool, DatabaseOpenError> {
    // 空库不归这里建时先认出来：几个线程同时给空文件换日志模式会互相锁住。
    if !create
        && repository_schema_version(connection)? == 0
        && !sqlite_table_exists(connection, "assets")?
    {
        return Err(DatabaseOpenError::Empty);
    }
    // 在换日志模式以前看：不认识的库一个字节都不能动。
    refuse_newer_database(connection)?;
    configure_repository_connection(connection)?;
    if !repository_schema_needs_migration(connection)? {
        repair_current_schema(connection);
        return Ok(false);
    }
    let version = repository_schema_version(connection)?;
    // 早期的库没有记版本号，读出来也是 0；有没有内容要看素材表在不在。
    if version == 0 && !sqlite_table_exists(connection, "assets")? {
        return upgrade_in_transaction(connection);
    }
    let failed = |step: &str, error: String| {
        crate::app_log!(
            "error",
            "repository.storage",
            "schemaUpgradeFailed",
            "资源库数据库升级失败，旧数据没有改动。",
            serde_json::json!({ "step": step, "fromVersion": version, "error": error })
        );
        DatabaseOpenError::Upgrade(format!("{SCHEMA_UPGRADE_FAILED} ({step}): {error}"))
    };
    backup_database(connection, version).map_err(|error| failed("backup", error))?;
    upgrade_in_transaction(connection).map_err(|error| match error {
        DatabaseOpenError::Newer => error,
        error => failed("migrate", error.into()),
    })?;
    Ok(false)
}

/// 版本已经是当前的库缺了什么就补上：开发中的同一个版本先后加过东西，版本号没有变。
/// 补不上只记日志，库照样能打开。
fn repair_current_schema(connection: &Connection) {
    let outcome = match add_missing_parts(connection) {
        Ok(false) => None,
        Ok(true) => Some(("info", "资源库数据库缺了几列或者索引，已经补上。", None)),
        Err(error) => Some((
            "error",
            "资源库数据库缺的列或者索引没能补上。",
            Some(error.to_string()),
        )),
    };
    if let Some((level, message, error)) = outcome {
        crate::app_log!(
            level,
            "repository.storage",
            "repairColumns",
            message,
            serde_json::json!({ "path": connection.path(), "error": error })
        );
    }
    super::super::search_index::repair_tables(connection);
}

/// 补上开发中后来加的：操作记录的 `contents_json`，元数据和修订的来源，按内容找素材的索引，同步用的两列，操作的分组，后来的几张表。返回这次有没有真的补。
fn add_missing_parts(connection: &Connection) -> Result<bool, rusqlite::Error> {
    let has_contents = |connection: &Connection| {
        connection
            .prepare_cached(
                "SELECT EXISTS (
                   SELECT 1 FROM pragma_table_info('operation_items') WHERE name = 'contents_json'
                 )",
            )?
            .query_row([], |row| row.get::<_, bool>(0))
    };
    let has_index = |connection: &Connection| {
        connection
            .prepare_cached(
                "SELECT EXISTS (
                   SELECT 1 FROM sqlite_master
                   WHERE type = 'index' AND name = 'idx_assets_repo_content'
                 )",
            )?
            .query_row([], |row| row.get::<_, bool>(0))
    };
    let has_tables = |connection: &Connection| {
        connection
            .prepare_cached(
                "SELECT COUNT(*) = 3 FROM sqlite_master WHERE type = 'table'
                 AND name IN ('purged_folders', 'eagle_items', 'trash_purges')",
            )?
            .query_row([], |row| row.get::<_, bool>(0))
    };
    if has_contents(connection)?
        && has_origin_columns(connection)?
        && has_index(connection)?
        && has_sync_columns(connection)?
        && operation::has_group_parts(connection)?
        && has_tables(connection)?
    {
        return Ok(false);
    }
    let transaction =
        Transaction::new_unchecked(connection, rusqlite::TransactionBehavior::Immediate)?;
    // 等锁的时候别的线程可能补好了，所以在事务里再看一次。
    let contents = !has_contents(&transaction)?;
    if contents {
        transaction.execute(
            "ALTER TABLE operation_items ADD COLUMN contents_json TEXT",
            [],
        )?;
    }
    let origins = !has_origin_columns(&transaction)?;
    if origins {
        add_origin_columns(&transaction)?;
    }
    let index = !has_index(&transaction)?;
    if index {
        transaction.execute_batch(ASSET_CONTENT_INDEX_SQL)?;
    }
    let sync = !has_sync_columns(&transaction)?;
    if sync {
        add_sync_columns(&transaction)?;
    }
    let groups = !operation::has_group_parts(&transaction)?;
    if groups {
        operation::add_group_parts(&transaction)?;
    }
    let tables = !has_tables(&transaction)?;
    if tables {
        transaction.execute_batch(LATER_TABLES_SQL)?;
    }
    transaction.commit()?;
    Ok(contents || origins || index || sync || groups || tables)
}

/// 在写事务里升级，返回这次有没有真的动手。拿到写锁以后再看一次版本：别的连接可能刚升完。
fn upgrade_in_transaction(connection: &Connection) -> Result<bool, DatabaseOpenError> {
    let transaction =
        Transaction::new_unchecked(connection, rusqlite::TransactionBehavior::Immediate)?;
    // 等锁的时候可能有更新版本的程序刚升完，那就不能再动。
    refuse_newer_database(&transaction)?;
    let needed = repository_schema_needs_migration(&transaction)?;
    if needed {
        migrate_repository_schema(&transaction)?;
    }
    transaction.commit()?;
    Ok(needed)
}

/// 库的结构版本比这个程序认识的新时拒绝。
pub(in super::super) fn refuse_newer_database(
    connection: &Connection,
) -> Result<(), DatabaseOpenError> {
    let version = repository_schema_version(connection)?;
    if version > REPO_SCHEMA_VERSION {
        return Err(DatabaseOpenError::Newer);
    }
    Ok(())
}

/// 登记一个已有的库以前先看版本。只在读得出版本时把关，别的毛病留给打开时处理。
pub(in super::super) fn refuse_newer_database_file(database: &Path) -> Result<(), String> {
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
    let checked = Connection::open_with_flags(database, flags)
        .map_err(DatabaseOpenError::from)
        .and_then(|connection| refuse_newer_database(&connection));
    match checked {
        Err(error @ DatabaseOpenError::Newer) => Err(error.into()),
        Err(error) => {
            crate::app_log!(
                "warn",
                "repository.storage",
                "readDatabaseVersionFailed",
                "登记资源库以前没读出数据库版本，留给打开时处理。",
                serde_json::json!({
                    "path": database.to_string_lossy(),
                    "error": String::from(error),
                })
            );
            Ok(())
        }
        Ok(()) => Ok(()),
    }
}

/// 把升级前的库整份存到同一文件夹的 `backups/metadata-v<版本>.db`。
///
/// 先写临时文件，落盘后再改名，留下的备份一定是完整的。已经有同版本的备份就不再覆盖：
/// 上次升级没成功时，那一份才是最早的原样。
fn backup_database(connection: &Connection, version: i64) -> Result<(), String> {
    // 本进程一次只做一份备份，这样文件夹里剩下的临时文件都是以前没做完的，可以放心清掉。
    static BACKUP_LOCK: Mutex<()> = Mutex::new(());
    let _guard = BACKUP_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(database) = connection.path().filter(|path| !path.is_empty()) else {
        return Ok(());
    };
    let folder = Path::new(database)
        .parent()
        .ok_or_else(|| "database has no parent directory".to_string())?
        .join("backups");
    fs::create_dir_all(&folder).map_err(io_error)?;
    remove_stale_drafts(&folder);
    let target = folder.join(format!("metadata-v{version}.db"));
    if target.exists() {
        return Ok(());
    }
    let draft = folder.join(format!(
        "metadata-v{version}.{}.{:?}.tmp",
        std::process::id(),
        thread::current().id()
    ));
    let result = connection
        .execute("VACUUM INTO ?1", [draft.to_string_lossy()])
        .map_err(db_error)
        // `VACUUM INTO` 不保证落盘；不先同步就改名，断电后可能留下一份名字对、内容空的备份。
        .and_then(|_| {
            OpenOptions::new()
                .write(true)
                .open(&draft)
                .and_then(|file| file.sync_all())
                .and_then(|()| fs::rename(&draft, &target))
                .map_err(io_error)
        });
    match &result {
        Ok(()) => sync_folder(&folder),
        Err(_) => remove_draft(&draft),
    }
    result
}

/// 清掉上次崩溃时没做完的备份。清不掉只记日志，不影响这次备份。
fn remove_stale_drafts(folder: &Path) {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) => return log_backup_warning("listStaleBackupsFailed", folder, &error),
    };
    for entry in entries {
        match entry {
            Ok(entry) => {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with("metadata-v") && name.ends_with(".tmp") {
                    remove_draft(&entry.path());
                }
            }
            Err(error) => log_backup_warning("listStaleBackupsFailed", folder, &error),
        }
    }
}

fn remove_draft(draft: &Path) {
    match fs::remove_file(draft) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            log_backup_warning("removeBackupDraftFailed", draft, &error);
        }
        _ => {}
    }
}

/// 让改名也落盘。有的文件系统不支持同步目录，失败只记日志；Windows 没有这个操作。
fn sync_folder(folder: &Path) {
    #[cfg(unix)]
    if let Err(error) = File::open(folder).and_then(|folder| folder.sync_all()) {
        log_backup_warning("syncBackupFolderFailed", folder, &error);
    }
    #[cfg(not(unix))]
    let _ = folder;
}

fn log_backup_warning(action: &str, path: &Path, error: &std::io::Error) {
    crate::app_log!(
        "warn",
        "repository.storage",
        action,
        "整理数据库备份文件夹时有一步没做成。",
        serde_json::json!({ "path": path.to_string_lossy(), "error": error.to_string() })
    );
}

pub(in super::super) fn repository_schema_needs_migration(
    connection: &Connection,
) -> Result<bool, rusqlite::Error> {
    if !sqlite_table_exists(connection, "repositories")?
        || !sqlite_table_exists(connection, "assets")?
    {
        return Ok(true);
    }
    Ok(repository_schema_version(connection)? < REPO_SCHEMA_VERSION)
}

/// 库里记的结构版本，没有记过时是 0。
pub(super) fn repository_schema_version(connection: &Connection) -> Result<i64, rusqlite::Error> {
    if !sqlite_table_exists(connection, "schema_version")? {
        return Ok(0);
    }
    Ok(connection
        .query_row(
            "SELECT version FROM schema_version WHERE component = 'repository'",
            [],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(0))
}
