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
    let metadata = RepositoryMetadataFile {
        repo_id: seed.repo_id.to_string(),
        name: seed.name.to_string(),
        root_path: repo_root.to_string_lossy().to_string(),
        backend_plugin_id: backend.plugin_id.clone(),
        backend_config: backend.config.clone(),
        created_at: now.clone(),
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
                seed.repo_id,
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
                repo.summary.repo_id,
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
            [&repo.summary.repo_id],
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

/// 登记一个资源库。已经登记过的只更新它自己那一行，不会动到别的资源库。
pub(in super::super) fn register_repository(
    registry: &Connection,
    repo_root: &Path,
    seed: &RepositorySeed<'_>,
    backend: &RepositoryBackendRecord,
) -> Result<(), String> {
    check_repository_id(seed.repo_id)?;
    refuse_registered_elsewhere(registry, seed.repo_id, repo_root)?;
    registry
        .execute(
            r#"
            INSERT INTO repositories (
              repo_id, name, path, backend_plugin_id, backend_config_json, status, created_at, updated_at
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)
            ON CONFLICT(repo_id) DO UPDATE SET
              name = excluded.name,
              path = excluded.path,
              backend_plugin_id = excluded.backend_plugin_id,
              backend_config_json = excluded.backend_config_json,
              status = excluded.status,
              updated_at = excluded.updated_at
            "#,
            params![
                seed.repo_id,
                seed.name,
                repo_root.to_string_lossy().to_string(),
                backend.plugin_id,
                backend.config.to_string(),
                seed.status,
                now_rfc3339()
            ],
        )
        .map_err(db_error)?;
    Ok(())
}

/// 编号或位置已经登记给别的资源库时报错。
///
/// 同一个编号、同一个位置是重新打开，照常更新。编号一样、原来的本机文件夹已经不在的是搬了家，更新位置；原来的还在，
/// 说明这一份是复制出来的，两份不能共用一条登记。编号不分大小写，有的系统上它们是同一个状态文件夹。
pub(in super::super) fn refuse_registered_elsewhere(
    registry: &Connection,
    repo_id: &str,
    repo_root: &Path,
) -> Result<(), String> {
    let mut rows = registry
        .prepare("SELECT repo_id, name, path FROM repositories")
        .map_err(db_error)?;
    let rows = rows
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(db_error)?;
    for row in rows {
        let (id, name, path) = row.map_err(db_error)?;
        let place = Path::new(&path);
        let same_path = same_place(place, repo_root);
        let moved = || place.is_absolute() && matches!(place.try_exists(), Ok(false));
        if id == repo_id && (same_path || moved()) {
            continue;
        }
        let error = if same_path {
            format!("路径已登记给资源库「{name}」：{path}。要换一个编号先移除那条登记")
        } else if repository_id_key(&id) == repository_id_key(repo_id) {
            format!("资源库编号「{repo_id}」已登记给「{name}」，它在 {path}")
        } else {
            continue;
        };
        crate::app_log!(
            "warn",
            "repository.management",
            "registerRefused",
            "编号或路径已经登记给别的资源库，没有登记。",
            serde_json::json!({
                "repoId": repo_id,
                "path": repo_root.to_string_lossy(),
                "registeredRepoId": id,
                "registeredPath": path,
            })
        );
        return Err(error);
    }
    Ok(())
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
    repo_id: &str,
    name: &str,
    repo_root: &Path,
    backend_plugin_id: &str,
    backend_config: &serde_json::Value,
    created_at: Option<String>,
) -> Result<(), String> {
    fs::create_dir_all(metadata_dir).map_err(io_error)?;
    let metadata = RepositoryMetadataFile {
        repo_id: repo_id.to_string(),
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
