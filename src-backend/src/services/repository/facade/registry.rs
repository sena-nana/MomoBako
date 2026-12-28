//! 仓库状态的插件列表与管理、缓存和 API 快照，以及仓库记录读取。

use super::*;

/// [`read_record`] 要的列。
const RECORD_COLUMNS: &str =
    "repo_id, name, path, backend_plugin_id, backend_config_json, status, updated_at,
    COALESCE(library_id, repo_id), library_created_at, library_db_created_at, library_volume,
    library_volume_path";

/// 读一条登记。
fn read_record(
    plugins: &PluginCatalog,
    row: &rusqlite::Row<'_>,
) -> Result<RepositoryRecord, rusqlite::Error> {
    let plugin_id = plugins.normalize_plugin_id(&row.get::<_, String>(3)?);
    let path: String = row.get(2)?;
    let stored_status: String = row.get(5)?;
    let backend = backend_summary_from_registry(plugins, &plugin_id);
    let status = repository_runtime_status(&path, &backend, &stored_status);
    let config_json: String = row.get(4)?;
    let config = parse_backend_config_json(&config_json).map_err(to_from_sql_error)?;
    let repo_id: String = row.get(0)?;
    let library_id: LibraryId = row.get(7)?;
    let known = KnownLibrary {
        created_at: row.get(8)?,
        db_created_at: row.get(9)?,
        volume: row.get(10)?,
        volume_path: row.get(11)?,
    };
    Ok(RepositoryRecord {
        summary: RepositorySummary {
            repo_id: repo_id.clone(),
            name: row.get(1)?,
            backend,
            status,
            asset_count: 0,
            updated_at: row.get(6)?,
            local_cache: repository_local_cache_status(&path, &plugin_id),
            authentication: repository_authentication_status(plugins, &plugin_id, &config),
            path,
            library: known.stamp(&library_id),
            synced: false,
        },
        library: LibraryKey::new(library_id, &repo_id),
        known,
        away: false,
        backend_record: RepositoryBackendRecord { plugin_id, config },
    })
}

/// 读整张登记表，`table` 是 `repositories` 或 `displaced_repositories`。
pub(in super::super) fn read_records(
    plugins: &PluginCatalog,
    registry: &Connection,
    table: &str,
) -> Result<Vec<RepositoryRecord>, String> {
    registry
        .prepare(&format!(
            "SELECT {RECORD_COLUMNS} FROM {table} ORDER BY name COLLATE NOCASE"
        ))
        .and_then(|mut query| {
            query
                .query_map([], |row| read_record(plugins, row))?
                .collect::<Result<Vec<_>, _>>()
        })
        .map_err(db_error)
}

impl RepositoryState {
    pub fn list_plugins(&self) -> Result<Vec<PluginManifest>, String> {
        plugin::list_plugins(self)
    }

    /// 通知声明了 `contributes.hostStarted` 的插件：宿主启动好了。
    pub(crate) fn notify_plugins_host_started(&self) -> Result<(), String> {
        plugin::notify_host_started(self)
    }

    /// 返回当前启用插件贡献的播放类型，供原生宿主创建播放列表时选择。
    pub fn list_playlist_players(&self) -> Result<Vec<PlaylistPlayerContribution>, String> {
        Ok(plugin_catalog(&self.root)
            .playlist_players()
            .into_iter()
            .map(|player| PlaylistPlayerContribution {
                player_type_id: player.player_type_id,
                label: player.label,
                file_class: player.file_class,
                supported_extensions: player.supported_extensions,
                supports_seek: player.supports_seek,
                supports_volume: player.supports_volume,
                supports_preview_navigation: player.supports_preview_navigation,
                description: player.description,
            })
            .collect())
    }

    pub fn set_plugin_enabled(
        &self,
        request: PluginEnabledRequest,
    ) -> Result<PluginMutationResponse, String> {
        plugin::set_plugin_enabled(self, request)
    }

    pub fn delete_plugin(&self, plugin_id: String) -> Result<PluginMutationResponse, String> {
        plugin::delete_plugin(self, plugin_id)
    }

    /// 读出启用插件自带的界面文件。内容已按包信封校验过。
    pub fn load_plugin_uis(&self) -> Result<Vec<PluginUiBundle>, String> {
        self.ensure_initialized()?;
        Ok(plugin::load_plugin_uis(&self.root))
    }

    pub fn install_plugin_from_archive(
        &self,
        request: PluginInstallRequest,
    ) -> Result<PluginMutationResponse, String> {
        plugin::install_plugin_from_archive(self, request)
    }

    pub fn get_cache_snapshot(&self, repo_id: &str) -> Result<CacheSnapshot, String> {
        cache_usage::get_cache_snapshot(self, repo_id)
    }

    pub fn get_api_design_snapshot(&self) -> Result<ApiDesignSnapshot, String> {
        plugin::get_api_design_snapshot(self)
    }

    /// 要用到资源库里面的东西时读这个：位置上认不出是它的报错。
    pub(in super::super) fn load_repository_record(
        &self,
        repo_id: &str,
    ) -> Result<RepositoryRecord, String> {
        let repo = self.load_repository_entry(repo_id)?;
        repo.refuse_away()?;
        Ok(repo)
    }

    /// 只看登记，位置上现在认不出是它的也交回。
    pub(in super::super) fn load_repository_entry(
        &self,
        repo_id: &str,
    ) -> Result<RepositoryRecord, String> {
        let registry = open_registry_connection(&self.registry_path)?;
        let read = || self.record_in(&registry, "repositories", repo_id);
        if let Some(mut repo) = read()? {
            match repo.settle(&self.root) {
                None | Some(Found::Same) => {
                    repo.learn(&self.root, &registry);
                    return Ok(repo);
                }
                Some(Found::Lost | Found::Unknown) => {
                    self.track_away(&repo);
                    return Ok(repo);
                }
                Some(Found::Another(_)) => {}
            }
        }
        // 位置上换了资源库，或者它挪开以后可能已经回来了：照现在的重新认一遍。
        records_in_place(self)?
            .into_iter()
            .find(|repo| repo.summary.repo_id == repo_id)
            .ok_or_else(|| not_in_place(&registry, repo_id))
    }

    /// 照登记表里记着的读，不看文件夹里现在写着什么，挪开了的也算。删除以前核对用。
    pub(in super::super) fn registered_repository(
        &self,
        registry: &Connection,
        repo_id: &str,
    ) -> Result<RepositoryRecord, String> {
        for table in ["repositories", "displaced_repositories"] {
            if let Some(repo) = self.record_in(registry, table, repo_id)? {
                return Ok(repo);
            }
        }
        Err(format!("repository not found: {repo_id}"))
    }

    fn record_in(
        &self,
        registry: &Connection,
        table: &str,
        repo_id: &str,
    ) -> Result<Option<RepositoryRecord>, String> {
        let plugins = plugin_catalog(&self.root);
        registry
            .query_row(
                &format!("SELECT {RECORD_COLUMNS} FROM {table} WHERE repo_id = ?1"),
                [repo_id],
                |row| read_record(&plugins, row),
            )
            .optional()
            .map_err(db_error)
    }

    pub(in super::super) fn load_repository_records(
        &self,
    ) -> Result<Vec<RepositoryRecord>, String> {
        self.ensure_initialized()?;
        records_in_place(self)
    }

    pub(in super::super) fn find_existing_repository_for_backend(
        &self,
        backend: &RepositoryBackendRecord,
    ) -> Result<Option<RepositorySummary>, String> {
        if backend.plugin_id != NETEASE_CLOUD_MUSIC_PLUGIN_ID {
            return Ok(None);
        }
        let account_id = backend
            .config
            .get("accountId")
            .and_then(normalized_netease_account_id);
        let Some(account_id) = account_id else {
            return Ok(None);
        };
        Ok(self
            .load_repository_records()?
            .into_iter()
            .find(|record| {
                record.backend_record.plugin_id == NETEASE_CLOUD_MUSIC_PLUGIN_ID
                    && record
                        .backend_record
                        .config
                        .get("accountId")
                        .and_then(normalized_netease_account_id)
                        .as_deref()
                        == Some(account_id.as_str())
            })
            .map(|record| record.summary))
    }

    pub(in super::super) fn repository_backend_in_use(
        &self,
        plugin_id: &str,
    ) -> Result<bool, String> {
        let registry = open_registry_connection(&self.registry_path)?;
        let plugin_registry = plugin_catalog(&self.root);
        let mut stmt = registry
            .prepare("SELECT backend_plugin_id FROM repositories")
            .map_err(db_error)?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(db_error)?;

        for row in rows {
            let stored_plugin_id = row.map_err(db_error)?;
            if plugin_registry.normalize_plugin_id(&stored_plugin_id) == plugin_id {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(in super::super) fn repository_thumbnail_root(
        &self,
        repo: &RepositoryRecord,
    ) -> Result<PathBuf, String> {
        repo.refuse_away()?;
        let repo_root = Path::new(&repo.summary.path);
        let storage_paths = ensure_repository_storage_paths(
            &self.root,
            &repo.summary.repo_id,
            repo_root,
            &repo.backend_record.plugin_id,
        )?;
        Ok(storage_paths.metadata_dir.join("thumbnails"))
    }
}
