//! 打开一个位置当资源库：新建、导入和挂载动手以前，先把根目录、编号、来源插件都算出来。
//!
//! 提交时查归属和真正执行用的是同一份 [`Opening`]，不会一边看这个编号、另一边登记那个编号。这里只读不写。
//!
//! 编号撞上不是错：按位置和元数据认得出是登记着的哪一个就接着用那一条，认不准的另起一个本机编号，当另一个资源库
//! 加入，规则见 `docs/api-design.md` 的 `POST /repositories`。

use super::*;
use crate::services::plugin_permissions::LibraryOwner;

/// 看过会用到的来源以后让不让打开，不让时交回原因。
pub(crate) type Permit<'a> = &'a dyn Fn(&[LibraryOwner]) -> Result<(), String>;

/// 登记表里有没有它。
#[derive(Debug, Clone)]
pub(super) enum Place {
    /// 没有，新加一条。
    New,
    /// 登记着的一个资源库搬到了这里。
    Moved(Box<RepositoryRecord>),
    /// 这个位置已经登记过。
    Known(Box<RepositoryRecord>),
}

pub(super) struct Opening {
    pub repo_root: PathBuf,
    /// 本机编号。
    pub repo_id: String,
    /// 库内编号，文件夹里写着的；没有写着的和本机编号一样。
    pub library_id: LibraryId,
    pub place: Place,
    /// 这个位置登记着的、现在认不出在这里的那个，登记时挪开收着。
    pub displaces: Option<String>,
    pub name: String,
    pub backend: RepositoryBackendRecord,
    /// 请求要的来源；导入时文件夹里写着别的就用别的，见 `backend`。
    pub requested: RepositoryBackendRecord,
    /// 文件夹里的元数据。读不懂的导入和新建都拒绝，不然会盖掉它写着的编号。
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
        if let Err(error) = &metadata {
            crate::app_log!(
                "warn",
                "repository.management",
                "metadataUnreadable",
                "文件夹里的元数据文件读不懂，没有登记，也没有改动。",
                serde_json::json!({ "path": repo_root.to_string_lossy(), "error": error })
            );
            return Err(error.clone());
        }

        // 元数据文件丢了就看数据库，里面的标签和记录都按那个编号存。
        let (written, recorded_name) = match found {
            Some(metadata) => (Some(metadata.repo_id.clone()), metadata.name.clone()),
            None => recorded_identity(&metadata_dir.join(REPO_DB_FILE_NAME)).unzip(),
        };
        // 先照现在的认一遍，再连挪开了的一起找。
        let records = state.load_repository_records()?;
        let registry = open_registry_connection(&state.registry_path)?;
        let registered = Registered::load(&state.root, &registry)?;
        let place = records
            .iter()
            .find(|record| same_place(Path::new(&record.summary.path), &repo_root));
        // 认不出是登记着的那个：写着别的编号、确实没有数据的才另起，编号一样或读不出来的仍是它，等认得出来。
        let is_other = |record: &&RepositoryRecord| {
            record.away
                && match &written {
                    Some(id) => *id != record.library.id,
                    None => has_no_data(&metadata_dir),
                }
        };
        let displaces = place
            .filter(is_other)
            .map(|record| record.summary.repo_id.clone());
        let place = match place.filter(|_| displaces.is_none()) {
            Some(known) => Place::Known(Box::new(known.clone())),
            None => importing
                .then(|| WrittenLibrary::read(&metadata_dir))
                .flatten()
                .and_then(|written| Some(registered.find(&written, &repo_root)?.clone()))
                .map_or(Place::New, |moved| Place::Moved(Box::new(moved))),
        };
        let repo_id = match (&place, &request.repo_id) {
            (Place::Known(record) | Place::Moved(record), _) => record.summary.repo_id.clone(),
            // 导入时请求里的编号不用。
            (Place::New, Some(asked)) if !importing => {
                check_repository_id(asked)?;
                refuse_taken_id(&registered, asked)?;
                asked.clone()
            }
            (Place::New, _) => new_repository_id(
                &state.root,
                &registry,
                &request.name,
                &request.path,
                &repo_root,
                written.as_ref().map(LibraryId::as_str),
            )?,
        };
        let library_id = match &place {
            Place::Known(record) => record.library.id.clone(),
            _ => written.unwrap_or_else(|| LibraryId::written(&repo_id)),
        };
        let name = recorded_name
            .filter(|_| importing)
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| request.name.clone());
        let backend = recorded
            .clone()
            .filter(|_| importing)
            .unwrap_or_else(|| requested.clone());
        Ok(Self {
            repo_root,
            repo_id,
            library_id,
            place,
            displaces,
            name,
            backend,
            requested,
            metadata,
            importing,
            skip_initial_sync: request.skip_initial_sync,
            recorded,
        })
    }

    /// 问 `permit` 让不让；宿主自己打开的没有 `permit`，不查。
    pub fn permitted(&self, permit: Option<Permit<'_>>) -> Result<(), String> {
        match permit {
            Some(permit) => permit(&self.owners()?),
            None => Ok(()),
        }
    }

    /// 打开它会用到哪些来源插件：请求和元数据写着的，还有会接着用、会搬过来的那条登记归谁。
    pub fn owners(&self) -> Result<Vec<LibraryOwner>, String> {
        self.metadata.as_ref().map_err(String::clone)?;
        let registered = match &self.place {
            Place::Known(record) | Place::Moved(record) => Some(&record.backend_record),
            Place::New => None,
        };
        let sources = [Some(&self.requested), self.recorded.as_ref(), registered];
        Ok(sources
            .into_iter()
            .flatten()
            .map(|backend| backend.plugin_id.clone())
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

/// 请求里写明的编号已经登记给别的资源库时报错。
fn refuse_taken_id(registered: &Registered, asked: &str) -> Result<(), String> {
    let key = repository_id_key(asked);
    let taken = registered
        .here
        .iter()
        .chain(&registered.displaced)
        .find(|record| repository_id_key(&record.summary.repo_id) == key);
    let Some(taken) = taken.map(|record| &record.summary) else {
        return Ok(());
    };
    crate::app_log!(
        "warn",
        "repository.management",
        "registerRefused",
        "请求的编号已经登记给别的资源库，没有登记。",
        serde_json::json!({ "repoId": asked, "registeredPath": taken.path })
    );
    Err(format!(
        "资源库编号「{asked}」已登记给「{}」，它在 {}",
        taken.name, taken.path
    ))
}

/// 元数据在哪。`.momo` 不在时用旧名字的，导入时会把它改名成 `.momo`。
pub(super) fn metadata_dir(repo_root: &Path) -> PathBuf {
    let current = repository_meta_dir(repo_root);
    match current.exists() {
        true => current,
        false => legacy_repository_meta_dir(repo_root),
    }
}

/// 资源库的数据库里写着的编号和名字。没有数据库、读不出来或者不止一个时为空。
fn recorded_identity(database: &Path) -> Option<(LibraryId, String)> {
    if !database.is_file() {
        return None;
    }
    match recorded_libraries(database) {
        Ok(mut rows) if rows.len() == 1 => rows.pop().map(|row| (row.id, row.name)),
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
