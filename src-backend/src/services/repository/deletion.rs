//! 移除资源库：只去掉登记，或者连元数据、整个文件夹一起删。
//!
//! 删以前先把要删的几处都核对完，有一处不对就一处也不删。路径来自登记表，不当成一定对：资源库文件夹要认得出是
//! 这个资源库的，状态文件夹由 [`repository_state_storage_dir`] 核对。

use super::management::log_repository_management;
use super::*;

pub(super) fn delete_repository(
    state: &RepositoryState,
    request: RepositoryDeleteRequest,
) -> Result<(), String> {
    state.ensure_initialized()?;
    log_repository_management(
        "info",
        "deleteStart",
        "开始删除资源库。",
        serde_json::json!({
            "repoId": request.repo_id.as_str(),
            "mode": format!("{:?}", request.mode),
        }),
    );
    let registry = open_registry_connection(&state.registry_path)?;
    // 照登记着的库内编号核对，不照文件夹里现在写着的：换成了别的资源库的不能删。
    let repo = state.registered_repository(&registry, &request.repo_id)?;
    delete_repository_files(state, &repo, request.mode).inspect_err(|error| {
        log_repository_management(
            "error",
            "deleteFailed",
            "资源库没有删除，登记还在。",
            serde_json::json!({
                "repoId": repo.summary.repo_id.as_str(),
                "path": repo.summary.path.as_str(),
                "error": error,
            }),
        );
    })?;
    registry
        .execute(
            "DELETE FROM repositories WHERE repo_id = ?1",
            [&request.repo_id],
        )
        .map_err(db_error)?;
    gather::forget_library(state, &request.repo_id)?;
    log_repository_management(
        "info",
        "deleteSuccess",
        "资源库删除完成。",
        serde_json::json!({
            "repoId": repo.summary.repo_id.as_str(),
            "path": repo.summary.path.as_str(),
        }),
    );
    Ok(())
}

fn delete_repository_files(
    state: &RepositoryState,
    repo: &RepositoryRecord,
    mode: RepositoryDeleteMode,
) -> Result<(), String> {
    match mode {
        RepositoryDeleteMode::RecordOnly => Ok(()),
        RepositoryDeleteMode::DeleteMetadata => delete_repository_metadata(state, repo),
        RepositoryDeleteMode::DeleteFolder => delete_repository_folder(state, repo),
    }
}

fn delete_repository_metadata(
    state: &RepositoryState,
    repo: &RepositoryRecord,
) -> Result<(), String> {
    let repo_root = PathBuf::from(&repo.summary.path);
    if backend_uses_repository_root_metadata(
        &state.root,
        &repo_root,
        &repo.backend_record.plugin_id,
    ) {
        if !repo_root.is_dir() {
            return Err("repository metadata directory is unavailable because the repository folder is missing".to_string());
        }
        let folders = [
            repository_meta_dir(&repo_root),
            legacy_repository_meta_dir(&repo_root),
        ]
        .into_iter()
        .filter(|folder| fs::symlink_metadata(folder).is_ok())
        .collect::<Vec<_>>();
        // 这个位置上可能换成了别的资源库。至少一个写着这个编号，而且没有写着别的编号的，才删；旧名字那个常常没有元数据文件。
        let library_id = &repo.library.id;
        let others = |folder: &PathBuf| {
            let metadata = read_repository_metadata(folder);
            !matches!(metadata, Ok(None)) && !describes(folder, library_id)
        };
        let check = || match folders.is_empty()
            || holds_repository(&repo_root, library_id) && !folders.iter().any(others)
        {
            true => Ok(()),
            false => Err(refused(&repo_root, "里面的 .momo 认不出是这个资源库的")),
        };
        check()?;
        // 做完以前不让后台再打开库，不然会删到一半失败。停的时候可能等了一阵，停好再核对一次。
        let _root_paused = search_index::pause(&repo_root)?;
        check()?;
        for folder in &folders {
            remove_directory_if_exists(folder)?;
        }
        return Ok(());
    }

    let managed_repo_dir = repository_state_storage_dir(&state.root, &repo.summary.repo_id)?;
    let _managed_paused = search_index::pause(&managed_repo_dir)?;
    remove_directory_if_exists(&managed_repo_dir.join(REPO_META_DIR))?;
    remove_empty_directory(&managed_repo_dir)
}

fn delete_repository_folder(
    state: &RepositoryState,
    repo: &RepositoryRecord,
) -> Result<(), String> {
    let repo_root = PathBuf::from(&repo.summary.path);
    if !repo_root.is_dir() {
        return Err("repository folder is not available for deletion".to_string());
    }
    let storage_dir = repository_state_storage_dir(&state.root, &repo.summary.repo_id)?;
    let real_root = canonicalize_local_path(&repo_root)?;
    let others = state
        .load_repository_records()?
        .into_iter()
        .filter(|other| other.summary.repo_id != repo.summary.repo_id)
        .map(|other| PathBuf::from(other.summary.path));
    if is_link(&repo_root) || !holds_repository(&real_root, &repo.library.id) {
        return Err(refused(&repo_root, "认不出是这个资源库的文件夹"));
    }
    let kept = Kept {
        home: std::env::home_dir().map(|home| real_path(&home)),
        service: real_path(&state.root),
        libraries: others.map(|path| real_path(&path)).collect(),
    };
    if let Some(reason) = kept.held_by(&real_root) {
        return Err(refused(&repo_root, reason));
    }
    // 做完以前不让后台再打开库，不然会删到一半失败。
    let _root_paused = search_index::pause(&repo_root)?;
    let _storage_paused = search_index::pause(&storage_dir)?;
    // 停的时候可能等了一阵，盘会换、文件夹会挪，动手前再认一次。
    if canonicalize_local_path(&repo_root)? != real_root
        || !holds_repository(&real_root, &repo.library.id)
    {
        return Err(refused(&repo_root, "认不出是这个资源库的文件夹"));
    }
    fs::remove_dir_all(&real_root).map_err(io_error)?;
    remove_directory_if_exists(&storage_dir)
}

fn refused(path: &Path, reason: &str) -> String {
    format!(
        "没有删除 {}：{reason}。可以只移除登记，再自己处理文件夹",
        path.display()
    )
}

/// 删文件夹时不能一起删掉的地方，都是真实路径。
struct Kept {
    home: Option<PathBuf>,
    service: PathBuf,
    libraries: Vec<PathBuf>,
}

impl Kept {
    /// 删 `root` 会碰到哪一处；都碰不到时为空。
    fn held_by(&self, root: &Path) -> Option<&'static str> {
        if root.parent().is_none() {
            return Some("这是整个磁盘");
        }
        if self
            .home
            .as_deref()
            .is_some_and(|home| place_holds(root, home))
        {
            return Some("用户主目录在里面");
        }
        if place_holds(root, &self.service) || place_holds(&self.service, root) {
            return Some("它和这个程序自己的数据在一起");
        }
        let library = self
            .libraries
            .iter()
            .any(|library| place_holds(root, library));
        library.then_some("里面还有别的资源库")
    }
}

/// 文件夹里的元数据写的是不是这个资源库。
fn holds_repository(root: &Path, library_id: &LibraryId) -> bool {
    [repository_meta_dir(root), legacy_repository_meta_dir(root)]
        .iter()
        .any(|folder| describes(folder, library_id))
}

/// 这个元数据文件夹写的是不是这个资源库。读不出来的不算。
fn describes(metadata_dir: &Path, library_id: &LibraryId) -> bool {
    read_repository_metadata(metadata_dir)
        .ok()
        .flatten()
        .is_some_and(|metadata| metadata.repo_id == *library_id)
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|info| info.file_type().is_symlink())
}

/// 删一个宿主自己的文件夹。是链接的不删，它指着的不是我们的。
fn remove_directory_if_exists(path: &Path) -> Result<(), String> {
    if is_link(path) {
        return Err(format!("是链接，没有删除：{}", path.display()));
    }
    if path.exists() {
        fs::remove_dir_all(path).map_err(io_error)?;
    }
    Ok(())
}

/// 空了就删，里面还有东西的留着。
fn remove_empty_directory(path: &Path) -> Result<(), String> {
    let empty = path.is_dir() && fs::read_dir(path).map_err(io_error)?.next().is_none();
    match empty {
        true => fs::remove_dir(path).map_err(io_error),
        false => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_with_something_else_inside_is_kept() {
        let kept = Kept {
            home: Some(PathBuf::from("/home/me")),
            service: PathBuf::from("/srv/momo"),
            libraries: vec![PathBuf::from("/data/all/one"), PathBuf::from("dav://x/y")],
        };
        for root in [
            "/",
            "/home",
            "/home/me",
            "/srv",
            "/srv/momo",
            "/srv/momo/repositories",
            "/data",
            "/data/all",
            "/data/all/one",
        ] {
            assert!(kept.held_by(Path::new(root)).is_some(), "{root}");
        }
        for root in [
            "/home/me/music",
            "/data/all/one/inner",
            "/data/al",
            "/srv/momo2",
        ] {
            assert_eq!(kept.held_by(Path::new(root)), None, "{root}");
        }
    }
}
