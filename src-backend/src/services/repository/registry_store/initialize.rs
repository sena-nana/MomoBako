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
    // 盖在一个已有的资源库上时，创建时间留着，认它要用。真是新建的两份元数据写一样的时间。
    let created_at = kept_created_at(&meta_dir, seed.library_id, &KnownLibrary::default())
        .unwrap_or_else(|| now.clone());
    let metadata = RepositoryMetadataFile {
        repo_id: seed.library_id.clone(),
        name: seed.name.to_string(),
        root_path: repo_root.to_string_lossy().to_string(),
        backend_plugin_id: backend.plugin_id.clone(),
        backend_config: backend.config.clone(),
        created_at: Some(created_at.clone()),
        schema_version: REPO_SCHEMA_VERSION,
    };
    let metadata_json = serde_json::to_string_pretty(&metadata).map_err(json_error)?;
    fs::write(meta_dir.join(REPO_METADATA_FILE_NAME), metadata_json).map_err(io_error)?;

    let connection = open_repository_database_connection(&storage_paths.database_path)?;
    seed_repository_data(&connection, seed, &created_at)?;

    Ok(())
}

pub(in super::super) fn seed_repository_data(
    connection: &Connection,
    seed: &RepositorySeed<'_>,
    created_at: &str,
) -> Result<(), String> {
    write_identity_record(
        connection,
        seed.library_id,
        seed.name,
        seed.root_path,
        created_at,
    )
}

/// 写下这个库的身份记录。已经有的只改名字、位置和版本，创建时间留着。
///
/// 位置不能重复。同步盘先送到 `repository.json` 时，这个数据库还是原来那个资源库的，它那一行占着这个位置：让出位置，
/// 行和里面的记录都不动。
fn write_identity_record(
    connection: &Connection,
    library_id: &LibraryId,
    name: &str,
    root_path: &str,
    created_at: &str,
) -> Result<(), String> {
    let moved = connection
        .execute(
            "UPDATE repositories SET root_path = repo_id || char(10) || root_path
             WHERE root_path = ?2 AND repo_id != ?1",
            params![library_id, root_path],
        )
        .map_err(db_error)?;
    if moved > 0 {
        crate::app_log!(
            "warn",
            "repository.storage",
            "identityPlaceTaken",
            "数据库里这个位置记给了别的编号，让出来给现在这个资源库。",
            serde_json::json!({ "libraryId": library_id.as_str(), "path": root_path })
        );
    }
    connection
        .execute(
            r#"
            INSERT INTO repositories (repo_id, name, root_path, schema_version, created_at, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(repo_id)
            DO UPDATE SET
              name = excluded.name,
              root_path = excluded.root_path,
              schema_version = excluded.schema_version,
              updated_at = excluded.updated_at
            "#,
            params![
                library_id,
                name,
                root_path,
                REPO_SCHEMA_VERSION,
                created_at,
                now_rfc3339()
            ],
        )
        .map_err(db_error)?;
    Ok(())
}

pub(in super::super) fn ensure_repository_identity_record(
    connection: &Connection,
    repo: &RepositoryRecord,
    storage: &RepositoryStoragePaths,
) -> Result<(), String> {
    // 重建时照原来的创建时间写，不然下次会认成换了资源库。
    let metadata_dir = storage.metadata_dir.as_path();
    let created_at = kept_db_created_at(metadata_dir, &repo.library.id, &repo.known);
    write_identity_record(
        connection,
        &repo.library.id,
        &repo.summary.name,
        &repo.summary.path,
        &created_at.unwrap_or_else(now_rfc3339),
    )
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
              updated_at, library_id, library_volume, library_volume_path
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8, ?9, ?10)
            "#
        }
        Entry::Moved => {
            r#"
            UPDATE repositories SET
              name = ?2, path = ?3, backend_plugin_id = ?4, backend_config_json = ?5, status = ?6,
              updated_at = ?7, library_id = ?8, library_volume = ?9, library_volume_path = ?10
            WHERE repo_id = ?1
            "#
        }
    };
    // 登记的就是现在这个文件夹，盘当场记下，里面的元数据还没送全也认得出是它。
    let (volume, inside) = place_on_volume(repo_root);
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
                seed.library_id,
                volume,
                inside
            ],
        )
        .map(|_| ())
        .map_err(db_error)
}

/// 记下资源库自己的创建时间和所在的盘，以后认它用，规则见 [`KnownLibrary::learned`]。交回记下的。
pub(in super::super) fn remember_library(
    service_root: &Path,
    registry: &Connection,
    repo: &RepositoryRecord,
) -> Result<KnownLibrary, String> {
    let (repo_id, root) = (&repo.summary.repo_id, Path::new(&repo.summary.path));
    let plugin_id = &repo.backend_record.plugin_id;
    let storage = resolve_repository_storage_paths(service_root, repo_id, root, plugin_id)?;
    let known = repo
        .known
        .learned(&repo.library.id, &storage.metadata_dir, root);
    if known != repo.known {
        // 只记还是它的：读到现在，这条登记可能已经指到别处、别的线程也可能记过了。
        registry
            .execute(
                "UPDATE repositories SET library_created_at = ?3, library_db_created_at = ?4,
                   library_volume = ?5, library_volume_path = ?6
                 WHERE repo_id = ?1 AND path = ?2 AND library_created_at IS ?7
                   AND library_db_created_at IS ?8",
                params![
                    repo_id,
                    repo.summary.path,
                    known.created_at,
                    known.db_created_at,
                    known.volume,
                    known.volume_path,
                    repo.known.created_at,
                    repo.known.db_created_at
                ],
            )
            .map_err(db_error)?;
    }
    Ok(known)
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
        created_at,
        schema_version: REPO_SCHEMA_VERSION,
    };
    let metadata_json = serde_json::to_string_pretty(&metadata).map_err(json_error)?;
    fs::write(metadata_dir.join(REPO_METADATA_FILE_NAME), metadata_json).map_err(io_error)
}
