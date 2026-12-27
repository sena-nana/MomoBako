//! 资源库归哪个来源插件管。任务网关靠它判断插件能不能拿这个资源库提交任务。

use super::*;
use crate::services::plugin_permissions::{LibraryOwner, LibraryOwners};

impl LibraryOwners for RepositoryState {
    fn of_library(&self, repo_id: &str) -> Result<LibraryOwner, String> {
        let record = self.load_repository_record(repo_id)?;
        Ok(owner(record.backend_record.plugin_id))
    }

    /// 算法：新建和导入各自从请求、路径和文件夹里的元数据认来源插件，这里不分是哪一种，会用到的全部交回。
    /// 编号已经登记过的，登记会被改写，那个资源库现在归谁也算。
    fn of_opening(&self, request: &RepositoryMutationRequest) -> Result<Vec<LibraryOwner>, String> {
        self.ensure_initialized()?;
        let backend = parse_backend_request(&self.root, request)?;
        let root =
            normalize_repository_root_for_backend(&self.root, &request.path, &backend, false)?;
        let mut owners = vec![owner(backend.plugin_id)];
        let id = request.repo_id.clone();
        let mut ids = vec![id.unwrap_or_else(|| new_repository_id(&request.name, &request.path))];
        for folder in [
            repository_meta_dir(&root),
            legacy_repository_meta_dir(&root),
        ] {
            let path = folder.join(REPO_METADATA_FILE_NAME);
            if !path.exists() {
                continue;
            }
            let raw = fs::read_to_string(&path).map_err(io_error)?;
            let metadata =
                serde_json::from_str::<RepositoryMetadataFileImport>(&raw).map_err(json_error)?;
            let recorded = import_backend_record(&self.root, &metadata, &root);
            owners.extend(recorded.map(|backend| owner(backend.plugin_id)));
            ids.push(metadata.repo_id);
        }
        for record in self.load_repository_records()? {
            if ids.contains(&record.summary.repo_id) {
                owners.push(owner(record.backend_record.plugin_id));
            }
        }
        Ok(owners)
    }

    fn of_folder(&self, request: &RepositoryFolderRequest) -> Result<Vec<LibraryOwner>, String> {
        let path = request.path.trim();
        // 名字和挂载时起得一样，才认得出已经登记过的编号。
        let root = canonicalize_local_path(Path::new(path))?;
        self.of_opening(&RepositoryMutationRequest {
            repo_id: None,
            name: infer_repository_name(&root),
            path: path.to_string(),
            backend_plugin_id: None,
            backend_config: None,
            skip_initial_sync: false,
        })
    }
}

/// 本机文件系统由宿主自己提供，没有凭据，单独认出来。
fn owner(plugin_id: String) -> LibraryOwner {
    match plugin_id == LOCAL_FILESYSTEM_PLUGIN_ID {
        true => LibraryOwner::Local,
        false => LibraryOwner::Plugin(plugin_id),
    }
}
