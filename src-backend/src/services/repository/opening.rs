//! 打开一个位置当资源库：新建、导入和挂载动手以前，先把根目录、编号、来源插件都算出来。
//!
//! 提交时查归属和真正执行用的是同一份 [`Opening`]，不会一边看这个编号、另一边登记那个编号。这里只读不写。

use super::*;
use crate::services::plugin_permissions::LibraryOwner;

/// 看过会用到的来源以后让不让打开，不让时交回原因。
pub(crate) type Permit<'a> = &'a dyn Fn(&[LibraryOwner]) -> Result<(), String>;

pub(super) struct Opening {
    pub repo_root: PathBuf,
    pub repo_id: String,
    pub name: String,
    pub backend: RepositoryBackendRecord,
    /// 请求要的来源；导入时文件夹里写着别的就用别的，见 `backend`。
    pub requested: RepositoryBackendRecord,
    /// 文件夹里的元数据。导入照它来，读不懂就不导入；新建不看，会盖掉它。
    pub metadata: Result<Option<RepositoryMetadataFileImport>, String>,
    pub importing: bool,
    pub skip_initial_sync: bool,
    /// 元数据里写着的来源。
    recorded: Option<RepositoryBackendRecord>,
}

impl Opening {
    pub fn creating(
        state: &RepositoryState,
        request: &RepositoryMutationRequest,
    ) -> Result<Self, String> {
        Self::resolve(state, request, false)
    }

    pub fn importing(
        state: &RepositoryState,
        request: &RepositoryMutationRequest,
    ) -> Result<Self, String> {
        Self::resolve(state, request, true)
    }

    /// 挂载：文件夹里有元数据就是导入，没有就是新建。先认来源再规范路径，`xxx://` 的地址不是本机文件夹。
    pub fn attaching(
        state: &RepositoryState,
        request: &RepositoryFolderRequest,
    ) -> Result<Self, String> {
        let path = request.path.trim();
        if path.is_empty() {
            return Err("repository path cannot be empty".to_string());
        }
        let mut opened = RepositoryMutationRequest {
            repo_id: None,
            name: String::new(),
            path: path.to_string(),
            backend_plugin_id: None,
            backend_config: None,
            skip_initial_sync: false,
        };
        let backend = parse_backend_request(&state.root, &opened)?;
        let root = normalize_repository_root_for_backend(&state.root, path, &backend, true)?;
        opened.name = infer_repository_name(&root);
        opened.backend_plugin_id = Some(backend.plugin_id);
        opened.backend_config = Some(backend.config);
        let metadata_dir = metadata_dir(&root);
        let importing = [REPO_METADATA_FILE_NAME, REPO_DB_FILE_NAME]
            .iter()
            .any(|file| metadata_dir.join(file).exists());
        Self::resolve(state, &opened, importing)
    }

    fn resolve(
        state: &RepositoryState,
        request: &RepositoryMutationRequest,
        importing: bool,
    ) -> Result<Self, String> {
        state.ensure_initialized()?;
        let requested = parse_backend_request(&state.root, request)?;
        let repo_root = normalize_repository_root_for_backend(
            &state.root,
            &request.path,
            &requested,
            importing,
        )?;
        let metadata_dir = metadata_dir(&repo_root);
        let metadata = read_repository_metadata(&metadata_dir);
        let found = metadata.as_ref().ok().and_then(Option::as_ref);
        let recorded =
            found.and_then(|metadata| import_backend_record(&state.root, metadata, &repo_root));
        if let (true, Err(error)) = (importing, &metadata) {
            return Err(error.clone());
        }

        // 元数据文件丢了就看数据库，里面的标签和记录都按那个编号存。
        let (recorded_id, recorded_name) = match found {
            Some(metadata) => (Some(metadata.repo_id.clone()), metadata.name.clone()),
            None => recorded_identity(&metadata_dir.join(REPO_DB_FILE_NAME)).unzip(),
        };
        // 导入照文件夹里写着的编号来，请求里的不用；新建只认请求。
        let repo_id = match (importing, &recorded_id, &request.repo_id) {
            (true, Some(recorded), _) => {
                check_recorded_id(recorded)?;
                recorded.clone()
            }
            (false, _, Some(asked)) => {
                check_repository_id(asked)?;
                asked.clone()
            }
            _ => new_repository_id(
                &state.root,
                &open_registry_connection(&state.registry_path)?,
                &request.name,
                &request.path,
                &repo_root,
                recorded_id.as_deref(),
            )?,
        };
        // 元数据文件丢了，名字、来源和配置照登记表里它自己那一条，不能按路径重新猜。
        let registered = match importing && found.is_none() {
            true => state.load_repository_records()?.into_iter().find(|record| {
                record.summary.repo_id == repo_id
                    && same_place(Path::new(&record.summary.path), &repo_root)
            }),
            false => None,
        };
        let name = registered
            .as_ref()
            .map(|record| record.summary.name.clone())
            .or(recorded_name.filter(|_| importing))
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| request.name.clone());
        let backend = registered
            .map(|record| record.backend_record)
            .or_else(|| recorded.clone().filter(|_| importing))
            .unwrap_or_else(|| requested.clone());
        Ok(Self {
            repo_root,
            repo_id,
            name,
            backend,
            requested,
            metadata,
            importing,
            skip_initial_sync: request.skip_initial_sync,
            recorded,
        })
    }

    pub fn arrival(&self) -> Arrival<'_> {
        match self.importing {
            true => Arrival::Imported(self.metadata.as_ref().ok().and_then(Option::as_ref)),
            false => Arrival::Created,
        }
    }

    /// 问 `permit` 让不让；宿主自己打开的没有 `permit`，不查。
    pub fn permitted(
        &self,
        state: &RepositoryState,
        permit: Option<Permit<'_>>,
    ) -> Result<(), String> {
        match permit {
            Some(permit) => permit(&self.owners(state)?),
            None => Ok(()),
        }
    }

    /// 打开它会用到哪些来源插件：请求和元数据写着的，还有同一个编号或同一个位置已经登记的资源库归谁。
    pub fn owners(&self, state: &RepositoryState) -> Result<Vec<LibraryOwner>, String> {
        let metadata = self.metadata.as_ref().map_err(String::clone)?;
        let mut ids = vec![repository_id_key(&self.repo_id)];
        ids.extend(metadata.iter().map(|one| repository_id_key(&one.repo_id)));
        let registered = state.load_repository_records()?.into_iter();
        let registered = registered.filter(|record| {
            ids.contains(&repository_id_key(&record.summary.repo_id))
                || same_place(Path::new(&record.summary.path), &self.repo_root)
        });
        let sources = [Some(&self.requested), self.recorded.as_ref()];
        Ok(sources
            .into_iter()
            .flatten()
            .map(|backend| backend.plugin_id.clone())
            .chain(registered.map(|record| record.backend_record.plugin_id))
            .map(owner_of)
            .collect())
    }
}

/// 本机文件系统由宿主自己提供，没有凭据，单独认出来。
pub(super) fn owner_of(plugin_id: String) -> LibraryOwner {
    match plugin_id == LOCAL_FILESYSTEM_PLUGIN_ID {
        true => LibraryOwner::Local,
        false => LibraryOwner::Plugin(plugin_id),
    }
}

/// 元数据在哪。`.momo` 不在时用旧名字的，导入时会把它改名成 `.momo`。
fn metadata_dir(repo_root: &Path) -> PathBuf {
    let current = repository_meta_dir(repo_root);
    match current.exists() {
        true => current,
        false => legacy_repository_meta_dir(repo_root),
    }
}

/// 资源库的数据库里写着的编号和名字。没有数据库、读不出来或者不止一个时为空。
fn recorded_identity(database: &Path) -> Option<(String, String)> {
    if !database.is_file() {
        return None;
    }
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
    let ids = Connection::open_with_flags(database, flags).and_then(|connection| {
        connection
            .prepare("SELECT repo_id, name FROM repositories LIMIT 2")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()
    });
    match ids {
        Ok(mut ids) if ids.len() == 1 => ids.pop(),
        other => {
            crate::app_log!(
                "warn",
                "repository.management",
                "recordedIdUnknown",
                "没有元数据文件，数据库里也认不出资源库编号，重新起一个。",
                serde_json::json!({
                    "path": database.to_string_lossy(),
                    "error": other.err().map(|error| error.to_string()),
                })
            );
            None
        }
    }
}
