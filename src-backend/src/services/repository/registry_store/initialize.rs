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

/// 要登记的资源库是怎么来的，决定编号撞上时怎么认、怎么说。
#[derive(Clone, Copy)]
pub(in super::super) enum Arrival<'a> {
    Created,
    /// 编号来自文件夹。里面是它带着的元数据文件，丢了时为空。
    Imported(Option<&'a RepositoryMetadataFileImport>),
}

/// 登记一个资源库。已经登记过的只更新它自己那一行，不会动到别的资源库。
pub(in super::super) fn register_repository(
    registry: &Connection,
    repo_root: &Path,
    seed: &RepositorySeed<'_>,
    backend: &RepositoryBackendRecord,
    arrival: Arrival<'_>,
) -> Result<(), String> {
    refuse_registered_elsewhere(registry, seed.repo_id, repo_root, arrival)?;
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
    remember_library(registry, seed.repo_id, repo_root)
}

/// 记下资源库自己的创建时间，以后认搬家用。文件夹里没有它的元数据时不记。
pub(in super::super) fn remember_library(
    registry: &Connection,
    repo_id: &str,
    repo_root: &Path,
) -> Result<(), String> {
    let created_at = read_repository_metadata(&repository_meta_dir(repo_root))
        .ok()
        .flatten()
        .filter(|metadata| metadata.repo_id == repo_id)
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

/// 编号或位置已经登记给别的资源库时报错。
///
/// 同一个编号、同一个位置是重新打开，照常更新。编号一样、原来的本机文件夹看不到了，只有文件夹带着的元数据认得出就是那个资源库才
/// 当成搬了家，更新位置：以前的版本会给不同的资源库起一样的编号，盘没插上时也看不到，不能只凭编号顶掉。新建的和
/// 元数据文件丢了的不算搬家。编号不分大小写，有的系统上它们是同一个状态文件夹。
pub(in super::super) fn refuse_registered_elsewhere(
    registry: &Connection,
    repo_id: &str,
    repo_root: &Path,
    arrival: Arrival<'_>,
) -> Result<(), String> {
    for (id, name, path) in registered_places(registry)? {
        let place = Path::new(&path);
        let same_path = same_place(place, repo_root);
        let gone = place.is_absolute() && matches!(place.try_exists(), Ok(false));
        if id == repo_id && same_path {
            continue;
        }
        let error = if same_path {
            format!("路径已登记给资源库「{name}」：{path}。要换一个编号先移除那条登记")
        } else if repository_id_key(&id) != repository_id_key(repo_id) {
            continue;
        } else if let Arrival::Imported(folder) = arrival {
            if let Some(folder) = folder {
                if id == repo_id && gone && same_library(registry, &id, place, folder)? {
                    continue;
                }
            }
            let taken =
                format!("这个文件夹的资源库编号「{repo_id}」已登记给「{name}」，它在 {path}");
            let both = "两个编号一样，不能同时打开：要用这个，先对「{name}」选「只删除记录」（文件和 .momo 都留着）；要两个都\
                 用，把这个文件夹里的 .momo 挪到别处再添加，它会当成新的资源库，标签和评分不会带过来"
                .replace("{name}", &name);
            match gone {
                // 重定向也要靠元数据文件认。
                _ if folder.is_none() => format!(
                    "{taken}。这个文件夹的元数据文件丢了，认不出是不是它，也不能重定向过来，只能先只删除记录再添加。{both}"
                ),
                true => format!(
                    "{taken}，现在看不到那里，也认不准这个文件夹是不是它。是它搬过来的，打开「{name}」用「重定向」选这个\
                     文件夹。不是的话，{both}"
                ),
                false => format!("{taken}。{both}"),
            }
        } else {
            format!("资源库编号「{repo_id}」已登记给「{name}」，它在 {path}")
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
                "registeredGone": gone,
            })
        );
        return Err(error);
    }
    Ok(())
}

/// 文件夹里带着的元数据说的是不是登记着的这个资源库，编号已经一样。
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
