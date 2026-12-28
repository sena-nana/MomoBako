//! Shared formatting, time, and error helpers for repository services.

use super::*;
use rusqlite::config::DbConfig;

pub(super) const SQLITE_BUSY_TIMEOUT_MS: u64 = 5_000;

pub(super) fn system_time_to_rfc3339(value: SystemTime) -> Result<String, time::error::Format> {
    let datetime: OffsetDateTime = value.into();
    datetime.format(&Rfc3339)
}

/// 列表里的大小文案。
pub fn format_size_label(size_bytes: i64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let size = size_bytes as f64;

    if size >= GB {
        format!("{:.1} GB", size / GB)
    } else if size >= MB {
        format!("{:.1} MB", size / MB)
    } else if size >= KB {
        format!("{:.1} KB", size / KB)
    } else {
        format!("{size_bytes} B")
    }
}

pub(super) fn now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string())
}

fn configure_sqlite_connection_defaults(connection: &Connection) -> Result<(), rusqlite::Error> {
    connection.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS))?;
    connection.pragma_update(None, "foreign_keys", "ON")?;
    connection.pragma_update(None, "synchronous", "NORMAL")?;
    Ok(())
}

fn ensure_sqlite_journal_mode(
    connection: &Connection,
    target_mode: &str,
) -> Result<(), rusqlite::Error> {
    let current_mode: String =
        connection.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
    if current_mode.eq_ignore_ascii_case(target_mode) {
        return Ok(());
    }
    connection.pragma_update(None, "journal_mode", target_mode)?;
    Ok(())
}

pub(super) fn configure_registry_connection(
    connection: &Connection,
) -> Result<(), rusqlite::Error> {
    configure_sqlite_connection_defaults(connection)?;
    match ensure_sqlite_journal_mode(connection, "WAL") {
        Ok(()) => Ok(()),
        Err(error) => {
            if should_fallback_repository_journal_mode(&error) {
                ensure_sqlite_journal_mode(connection, "DELETE")?;
                Ok(())
            } else {
                Err(error)
            }
        }
    }
}

pub(super) fn configure_repository_connection(
    connection: &Connection,
) -> Result<(), rusqlite::Error> {
    configure_sqlite_connection_defaults(connection)?;
    match ensure_sqlite_journal_mode(connection, "WAL") {
        Ok(()) => Ok(()),
        Err(error) => {
            if should_fallback_repository_journal_mode(&error) {
                ensure_sqlite_journal_mode(connection, "DELETE")?;
                Ok(())
            } else {
                Err(error)
            }
        }
    }
}

pub(super) fn should_fallback_repository_journal_mode(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::SqliteFailure(sqlite_error, _)
            if sqlite_error.code == rusqlite::ffi::ErrorCode::FileLockingProtocolFailed
    ) || error.to_string().contains("locking protocol")
}

#[cfg(test)]
pub(super) fn is_database_locked_error(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::SqliteFailure(sqlite_error, _)
            if sqlite_error.code == rusqlite::ffi::ErrorCode::DatabaseBusy
                || sqlite_error.code == rusqlite::ffi::ErrorCode::DatabaseLocked
    ) || is_database_locked_error_message(&error.to_string())
}

#[cfg(test)]
pub(super) fn is_database_locked_error_message(error: &str) -> bool {
    let normalized = error.to_ascii_lowercase();
    normalized.contains("database is locked")
        || normalized.contains("database table is locked")
        || normalized.contains("database is busy")
}

/// 文件通知只说有人打开、读过，内容没变。宿主处理通知时自己也要读资源库文件夹，听了这种就停不下来。
pub(crate) fn only_read(kind: &notify::EventKind) -> bool {
    use notify::event::{AccessKind, AccessMode, EventKind};
    matches!(kind, EventKind::Access(access) if *access != AccessKind::Close(AccessMode::Write))
}

pub(super) fn open_registry_connection(registry_path: &Path) -> Result<Connection, String> {
    let connection = Connection::open(registry_path).map_err(db_error)?;
    configure_registry_connection(&connection).map_err(db_error)?;
    Ok(connection)
}

pub(super) fn open_repository_database_connection(
    database_path: &Path,
) -> Result<Connection, String> {
    // 等正在进行的重建做完，不然会打开一个只建了一半、失败后还会被删掉的库。
    let lock = storage_lock(database_path);
    let _shared = lock.read().unwrap_or_else(|poisoned| poisoned.into_inner());
    open_repository_database(database_path, true)
        .map(|(connection, _)| connection)
        .map_err(String::from)
}

/// 打开资源库数据库，结构旧的先升级。第二项是这次是不是从空库建起来的；错误保留 SQLite 的错误码。
///
/// `create` 为假时不往空库里建表，返回 [`DatabaseOpenError::Empty`]。
pub(super) fn open_repository_database(
    database_path: &Path,
    create: bool,
) -> Result<(Connection, bool), DatabaseOpenError> {
    let connection = Connection::open(database_path)?;
    #[cfg(test)]
    test_support::apply_test_page_limit(&connection)?;
    match ensure_repository_schema(&connection, create) {
        Ok(created) => Ok((connection, created)),
        Err(error) => {
            // 关连接时 SQLite 会合并并删掉 WAL。库坏了要整套留底，让它别动。
            if error.is_damaged() {
                connection.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
            }
            Err(error)
        }
    }
}

pub(super) fn db_error(error: rusqlite::Error) -> String {
    format!("database error: {error}")
}

pub(super) fn io_error(error: std::io::Error) -> String {
    format!("io error: {error}")
}

pub(super) fn is_skippable_filesystem_error(error: &std::io::Error) -> bool {
    matches!(error.kind(), std::io::ErrorKind::PermissionDenied)
}

pub(super) fn path_error(error: std::path::StripPrefixError) -> String {
    format!("path error: {error}")
}

pub(super) fn json_error(error: serde_json::Error) -> String {
    format!("json error: {error}")
}

pub(super) fn time_error(error: time::error::Format) -> String {
    format!("time error: {error}")
}

pub(super) fn safe_prefix(value: &str, max_chars: usize) -> &str {
    let end = value
        .char_indices()
        .nth(max_chars)
        .map(|(index, _)| index)
        .unwrap_or(value.len());
    &value[..end]
}
