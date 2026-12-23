//! 资源库数据库升级：先备份，再在一个事务里改结构。
//!
//! 升级失败时事务整个退回，旧库原样留着，并返回带 [`SCHEMA_UPGRADE_FAILED`] 的错误。打开资源库的一方
//! 看到这种错误不能当成「数据库损坏」删掉重建，否则标签、评分这些只存在库里的内容就没了。

use super::migration::{migrate_repository_schema, sqlite_table_exists};
use super::*;

/// 升级失败的错误都以这句开头。
const SCHEMA_UPGRADE_FAILED: &str = "repository schema upgrade failed";

/// 是不是升级失败。
pub(in super::super) fn is_schema_upgrade_error_message(error: &str) -> bool {
    error.starts_with(SCHEMA_UPGRADE_FAILED)
}

/// 确认数据库是当前结构，旧的就地升级。
pub(in super::super) fn ensure_repository_schema_current(
    connection: &Connection,
) -> Result<(), String> {
    configure_repository_connection(connection).map_err(db_error)?;
    if !repository_schema_needs_migration(connection).map_err(db_error)? {
        return Ok(());
    }
    let version = repository_schema_version(connection).map_err(db_error)?;
    if version == 0 {
        // 新建的库没有内容可保。
        return upgrade_in_transaction(connection).map_err(db_error);
    }
    let failed = |step: &str, error: String| {
        crate::app_log!(
            "error",
            "repository.storage",
            "schemaUpgradeFailed",
            "资源库数据库升级失败，旧数据没有改动。",
            serde_json::json!({ "step": step, "fromVersion": version, "error": error })
        );
        format!("{SCHEMA_UPGRADE_FAILED} ({step}): {error}")
    };
    backup_database(connection, version).map_err(|error| failed("backup", error))?;
    upgrade_in_transaction(connection).map_err(|error| failed("migrate", db_error(error)))
}

/// 在写事务里升级。拿到写锁以后再看一次版本：别的连接可能刚升完。
fn upgrade_in_transaction(connection: &Connection) -> Result<(), rusqlite::Error> {
    let transaction =
        Transaction::new_unchecked(connection, rusqlite::TransactionBehavior::Immediate)?;
    if repository_schema_needs_migration(&transaction)? {
        migrate_repository_schema(&transaction)?;
    }
    transaction.commit()
}

/// 把升级前的库整份存到同一文件夹的 `backups/metadata-v<版本>.db`。
///
/// 先写临时文件再改名，留下的备份一定是完整的。已经有同版本的备份就不再覆盖：
/// 上次升级没成功时，那一份才是最早的原样。
fn backup_database(connection: &Connection, version: i64) -> Result<(), String> {
    let Some(database) = connection.path().filter(|path| !path.is_empty()) else {
        return Ok(());
    };
    let folder = Path::new(database)
        .parent()
        .ok_or_else(|| "database has no parent directory".to_string())?
        .join("backups");
    let target = folder.join(format!("metadata-v{version}.db"));
    if target.exists() {
        return Ok(());
    }
    fs::create_dir_all(&folder).map_err(io_error)?;
    let draft = folder.join(format!(
        "metadata-v{version}.{}.{:?}.tmp",
        std::process::id(),
        thread::current().id()
    ));
    let result = connection
        .execute("VACUUM INTO ?1", [draft.to_string_lossy()])
        .map_err(db_error)
        .and_then(|_| fs::rename(&draft, &target).map_err(io_error));
    if result.is_err() {
        if let Err(error) = fs::remove_file(&draft) {
            if error.kind() != std::io::ErrorKind::NotFound {
                eprintln!("没做完的数据库备份删不掉 {}：{error}", draft.display());
            }
        }
    }
    result
}

fn repository_schema_needs_migration(connection: &Connection) -> Result<bool, rusqlite::Error> {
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
