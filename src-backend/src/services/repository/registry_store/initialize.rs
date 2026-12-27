//! 仓库目录初始化、数据播种、身份记录、注册表条目与存储路径准备。

use super::*;

pub(in super::super) fn ensure_backend_path_is_attachable(
    service_root: &Path,
    backend: &RepositoryBackendRecord,
    repo_root: &Path,
) -> Result<(), String> {
    let adapter = RuntimeFileSystemBackendAdapter {
        service_root: service_root.to_path_buf(),
        plugin_id: backend.plugin_id.clone(),
    };
    adapter.ensure_attachable(repo_root, &backend.config)
}

pub(in super::super) fn initialize_repository_directory(
    service_root: &Path,
    repo_root: &Path,
    seed: &RepositorySeed<'_>,
    backend: &RepositoryBackendRecord,
) -> Result<(), String> {
    let adapter = RuntimeFileSystemBackendAdapter {
        service_root: service_root.to_path_buf(),
        plugin_id: backend.plugin_id.clone(),
    };
    adapter.prepare_repository_root(repo_root, &backend.config)?;
    let storage_paths =
        ensure_repository_storage_paths(service_root, seed.repo_id, repo_root, &backend.plugin_id)?;
    let meta_dir = storage_paths.metadata_dir;
    hide_repository_meta_dir(&meta_dir);

    let now = now_rfc3339();
    // 盖在一个已有的资源库上时，创建时间留着，认搬家要用。
    let created_at = read_repository_metadata(&meta_dir)
        .ok()
        .flatten()
        .filter(|metadata| metadata.repo_id == *seed.library_id)
        .and_then(|metadata| metadata.created_at);
    let metadata = RepositoryMetadataFile {
        repo_id: seed.library_id.clone(),
        name: seed.name.to_string(),
        root_path: repo_root.to_string_lossy().to_string(),
        backend_plugin_id: backend.plugin_id.clone(),
        backend_config: backend.config.clone(),
        created_at: created_at.unwrap_or_else(|| now.clone()),
        schema_version: REPO_SCHEMA_VERSION,
    };
    let metadata_json = serde_json::to_string_pretty(&metadata).map_err(json_error)?;
    fs::write(meta_dir.join(REPO_METADATA_FILE_NAME), metadata_json).map_err(io_error)?;

    let connection = open_repository_database_connection(&storage_paths.database_path)?;
    seed_repository_data(&connection, seed, &now)?;

    Ok(())
}

pub(in super::super) fn seed_repository_data(
    connection: &Connection,
    seed: &RepositorySeed<'_>,
    now: &str,
) -> Result<(), String> {
    connection
        .execute(
            r#"
            INSERT OR REPLACE INTO repositories (repo_id, name, root_path, schema_version, created_at, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            "#,
            params![
                seed.library_id,
                seed.name,
                seed.root_path,
                REPO_SCHEMA_VERSION,
                now,
                now
            ],
        )
        .map_err(db_error)?;

    Ok(())
}

pub(in super::super) fn ensure_repository_identity_record(
    connection: &Connection,
    repo: &RepositoryRecord,
) -> Result<(), String> {
    let now = now_rfc3339();
    connection
        .execute(
            r#"
            INSERT INTO repositories (repo_id, name, root_path, schema_version, created_at, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?5)
            ON CONFLICT(repo_id)
            DO UPDATE SET
              name = excluded.name,
              root_path = excluded.root_path,
              schema_version = excluded.schema_version,
              updated_at = excluded.updated_at
            "#,
            params![
                repo.library.id,
                repo.summary.name,
                repo.summary.path,
                REPO_SCHEMA_VERSION,
                now
            ],
        )
        .map_err(db_error)?;
    Ok(())
}

pub(in super::super) fn repository_identity_record_is_current(
    connection: &Connection,
    repo: &RepositoryRecord,
) -> Result<bool, rusqlite::Error> {
    connection
        .query_row(
            r#"
            SELECT name, root_path, schema_version
            FROM repositories
            WHERE repo_id = ?1
            "#,
            [&repo.library.id],
            |row| {
                let name: String = row.get(0)?;
                let root_path: String = row.get(1)?;
                let schema_version: i64 = row.get(2)?;
                Ok(name == repo.summary.name
                    && root_path == repo.summary.path
                    && schema_version == REPO_SCHEMA_VERSION)
            },
        )
        .optional()
        .map(|value| value.unwrap_or(false))
}

/// 要登记的资源库落在登记表的哪一行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum Entry {
    /// 新的一行。
    New,
    /// 登记着的那个搬了家，更新它的位置。
    Moved,
}

/// 登记一个资源库。只新增一行或更新搬了家的那一行，别的资源库不会被顶掉。
pub(in super::super) fn register_repository(
    registry: &Connection,
    repo_root: &Path,
    seed: &RepositorySeed<'_>,
    backend: &RepositoryBackendRecord,
    entry: Entry,
) -> Result<(), String> {
    let sql = match entry {
        Entry::New => {
            r#"
            INSERT INTO repositories (
              repo_id, name, path, backend_plugin_id, backend_config_json, status, created_at,
              updated_at, library_id
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8)
            "#
        }
        Entry::Moved => {
            r#"
            UPDATE repositories SET
              name = ?2, path = ?3, backend_plugin_id = ?4, backend_config_json = ?5, status = ?6,
              updated_at = ?7, library_id = ?8
            WHERE repo_id = ?1
            "#
        }
    };
    registry
        .execute(
            sql,
            params![
                seed.repo_id,
                seed.name,
                repo_root.to_string_lossy().to_string(),
                backend.plugin_id,
                backend.config.to_string(),
                seed.status,
                now_rfc3339(),
                seed.library_id
            ],
        )
        .map_err(db_error)?;
    remember_library(registry, seed.repo_id, seed.library_id, repo_root)
}

/// 记下资源库自己的创建时间，以后认搬家用。文件夹里没有它的元数据时不记。
pub(in super::super) fn remember_library(
    registry: &Connection,
    repo_id: &str,
    library_id: &LibraryId,
    repo_root: &Path,
) -> Result<(), String> {
    let created_at = read_repository_metadata(&repository_meta_dir(repo_root))
        .ok()
        .flatten()
        .filter(|metadata| metadata.repo_id == *library_id)
        .and_then(|metadata| metadata.created_at);
    if let Some(created_at) = created_at {
        registry
            .execute(
                "UPDATE repositories SET library_created_at = ?2
                 WHERE repo_id = ?1 AND library_created_at IS NOT ?2",
                params![repo_id, created_at],
            )
            .map_err(db_error)?;
    }
    Ok(())
}

/// `.momo` 里的元数据文件。没有是 `None`；读不懂的报错，不当成没有。
pub(in super::super) fn read_repository_metadata(
    metadata_dir: &Path,
) -> Result<Option<RepositoryMetadataFileImport>, String> {
    let path = metadata_dir.join(REPO_METADATA_FILE_NAME);
    if !path.exists() {
        return Ok(None);
    }
    let raw = fs::read_to_string(path).map_err(io_error)?;
    serde_json::from_str(&raw).map(Some).map_err(json_error)
}

/// 编号来自文件夹的资源库是不是登记着的哪一个搬来的，是就给出那一个。
///
/// 库内编号一样、原来的本机文件夹看不到了还不够：以前的版本会给不同的资源库起一样的编号，盘没插上时也看不到。要文件夹带着的
/// 元数据认得出就是那个资源库。合得上的不止一个（复制出来的几份都不在了）认不准，当成没搬。
pub(in super::super) fn moved_from<'a>(
    registry: &Connection,
    records: &'a [RepositoryRecord],
    folder: &RepositoryMetadataFileImport,
) -> Result<Option<&'a RepositoryRecord>, String> {
    let mut found = None;
    for record in records {
        let place = Path::new(&record.summary.path);
        let gone = place.is_absolute() && matches!(place.try_exists(), Ok(false));
        if record.library.id != folder.repo_id
            || !gone
            || !same_library(registry, &record.summary.repo_id, place, folder)?
        {
            continue;
        }
        if found.replace(record).is_some() {
            return Ok(None);
        }
    }
    Ok(found)
}

/// 文件夹里带着的元数据说的是不是登记着的这个资源库，库内编号已经一样。
///
/// 比创建时间：每个资源库建的时候写进元数据，搬家和复制都不变。登记时还没记过创建时间的，看元数据写着的位置是不是
/// 登记的那里。两样都没有就当成不是。
fn same_library(
    registry: &Connection,
    repo_id: &str,
    registered: &Path,
    folder: &RepositoryMetadataFileImport,
) -> Result<bool, String> {
    let created_at = registry
        .query_row(
            "SELECT library_created_at FROM repositories WHERE repo_id = ?1",
            [repo_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .map_err(db_error)?;
    if let (Some(known), Some(written)) = (&created_at, &folder.created_at) {
        return Ok(known == written);
    }
    let written = folder.root_path.as_deref().map(Path::new);
    Ok(created_at.is_none() && written.is_some_and(|path| same_place(path, registered)))
}

/// 只读解析资源库元数据目录与数据库路径，不触发迁移或建目录。
pub(in super::super) fn resolve_repository_storage_paths(
    service_root: &Path,
    repo_id: &str,
    repo_root: &Path,
    backend_plugin_id: &str,
) -> Result<RepositoryStoragePaths, String> {
    let metadata_dir =
        if backend_uses_repository_root_metadata(service_root, repo_root, backend_plugin_id) {
            repository_meta_dir(repo_root)
        } else {
            repository_state_storage_dir(service_root, repo_id)?.join(REPO_META_DIR)
        };
    Ok(RepositoryStoragePaths {
        database_path: metadata_dir.join(REPO_DB_FILE_NAME),
        metadata_dir,
    })
}

pub(in super::super) fn ensure_repository_storage_paths(
    service_root: &Path,
    repo_id: &str,
    repo_root: &Path,
    backend_plugin_id: &str,
) -> Result<RepositoryStoragePaths, String> {
    let metadata_dir =
        if backend_uses_repository_root_metadata(service_root, repo_root, backend_plugin_id) {
            migrate_legacy_meta_dir_if_needed(repo_root, backend_plugin_id)?;
            let metadata_dir = repository_meta_dir(repo_root);
            if repo_root.exists() {
                ensure_repository_metadata_dirs(&metadata_dir)?;
                hide_repository_meta_dir(&metadata_dir);
            }
            metadata_dir
        } else {
            let service_repo_dir = repository_state_storage_dir(service_root, repo_id)?;
            if !service_repo_dir.exists() && !service_repo_dir.ends_with(repo_id) {
                crate::app_log!(
                    "warn",
                    "repository.storage",
                    "stateFolderRenamed",
                    "资源库编号当不了文件夹名，状态文件夹换了名字，索引重新建。",
                    serde_json::json!({
                        "repoId": repo_id,
                        "path": service_repo_dir.to_string_lossy(),
                    })
                );
            }
            fs::create_dir_all(&service_repo_dir).map_err(io_error)?;
            let metadata_dir = service_repo_dir.join(REPO_META_DIR);
            ensure_repository_metadata_dirs(&metadata_dir)?;
            metadata_dir
        };
    Ok(RepositoryStoragePaths {
        database_path: metadata_dir.join(REPO_DB_FILE_NAME),
        metadata_dir,
    })
}

pub(in super::super) fn ensure_repository_metadata_dirs(metadata_dir: &Path) -> Result<(), String> {
    fs::create_dir_all(metadata_dir).map_err(io_error)?;
    for subdir in ["cache", "thumbnails", "logs", "indexes", REPO_TRASH_DIR] {
        fs::create_dir_all(metadata_dir.join(subdir)).map_err(io_error)?;
    }
    Ok(())
}

pub(in super::super) fn write_repository_metadata(
    metadata_dir: &Path,
    library_id: &LibraryId,
    name: &str,
    repo_root: &Path,
    backend_plugin_id: &str,
    backend_config: &serde_json::Value,
    created_at: Option<String>,
) -> Result<(), String> {
    fs::create_dir_all(metadata_dir).map_err(io_error)?;
    let metadata = RepositoryMetadataFile {
        repo_id: library_id.clone(),
        name: name.to_string(),
        root_path: repo_root.to_string_lossy().to_string(),
        backend_plugin_id: backend_plugin_id.to_string(),
        backend_config: backend_config.clone(),
        created_at: created_at.unwrap_or_else(now_rfc3339),
        schema_version: REPO_SCHEMA_VERSION,
    };
    let metadata_json = serde_json::to_string_pretty(&metadata).map_err(json_error)?;
    fs::write(metadata_dir.join(REPO_METADATA_FILE_NAME), metadata_json).map_err(io_error)
}
