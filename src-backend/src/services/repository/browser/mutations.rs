//! 新建、导入、复制、移动、重命名、删除条目与回收站操作。动文件的都登记成一件操作（见 `operation`）。

use super::*;
use crate::services::repository::operation::{self, occupied};

/// 目录变了以后重读一页交回去。
fn reload(
    state: &RepositoryState,
    repo_id: String,
    directory_path: String,
    include_tree: bool,
    special_location: Option<&str>,
) -> Result<FileBrowserSnapshot, String> {
    load_file_browser(
        state,
        FileBrowserRequest {
            repo_id,
            directory_path: Some(directory_path),
            include_tree: Some(include_tree),
            special_location: special_location.map(str::to_string),
            offset: None,
            limit: None,
            sort: None,
        },
    )
}

/// 一批里有没做成的时报出来：几个、第一个为什么。做成的已经登记好，不退。
pub(in super::super) fn all_done(
    what: &str,
    results: Vec<Result<(), String>>,
) -> Result<(), String> {
    let total = results.len();
    let errors = results
        .into_iter()
        .filter_map(Result::err)
        .collect::<Vec<_>>();
    match (total, &errors[..]) {
        (_, []) => Ok(()),
        (1, [error, ..]) => Err(error.clone()),
        (_, [error, ..]) => Err(format!("有 {} 项没有{what}：{error}", errors.len())),
    }
}

/// 一件事的句子里提到的东西：只有一个时说名字，几个时说几项。
pub(in super::super) fn things(paths: &[String]) -> impl Fn(usize) -> String {
    let only = match paths {
        [path] => Some(operation::entry_name(path).to_string()),
        _ => None,
    };
    move |count| match &only {
        Some(name) => format!("「{name}」"),
        None => format!(" {count} 项"),
    }
}

pub(in super::super) fn create_directory(
    state: &RepositoryState,
    request: FileCreateRequest,
) -> Result<FileBrowserSnapshot, String> {
    state.ensure_initialized()?;
    let repo = state.load_repository_record(&request.repo_id)?;
    let repo_root = PathBuf::from(&repo.summary.path);
    let parent_path = normalize_directory_path(request.parent_path.as_deref().unwrap_or_default())?;
    let name = validate_listed_entry_name(&request.name)?;
    let path = join_relative_path(&parent_path, &name);
    if repository_supports_local_root_access(&repo) {
        let sentence = format!("新建了文件夹「{name}」");
        let mut operation = Operation::begin(
            state,
            &request.repo_id,
            state.desktop_origin(),
            OperationKind::Create,
            move |_| sentence.clone(),
        )?;
        if occupied(&repo_root.join(&path)) {
            return Err(format!("entry already exists: {name}"));
        }
        operation.empty_folder(&path, true)?;
        operation.finish(None)?;
    } else {
        create_backend_directory(&state.root, &repo, &repo_root, &parent_path, &name)?;
        state.sync_repository(SyncRequest {
            repo_id: request.repo_id.clone(),
        })?;
    }
    reload(state, request.repo_id, parent_path, true, None)
}

pub(in super::super) fn create_file(
    state: &RepositoryState,
    request: FileCreateRequest,
) -> Result<FileBrowserSnapshot, String> {
    state.ensure_initialized()?;
    let repo = state.load_repository_record(&request.repo_id)?;
    let repo_root = PathBuf::from(&repo.summary.path);
    let parent_path = normalize_directory_path(request.parent_path.as_deref().unwrap_or_default())?;
    let name = validate_listed_entry_name(&request.name)?;
    let sentence = format!("新建了文件「{name}」");
    let mut operation = Operation::begin(
        state,
        &request.repo_id,
        state.desktop_origin(),
        OperationKind::Create,
        move |_| sentence.clone(),
    )?;
    // 远端来源删不进回收站，新建的撤不了，不登记。
    if repository_supports_local_root_access(&repo) {
        operation.expect(&[Expected::file(join_relative_path(&parent_path, &name))])?;
    }
    create_backend_file(&state.root, &repo, &repo_root, &parent_path, &name)?;
    state.sync_repository(SyncRequest {
        repo_id: request.repo_id.clone(),
    })?;
    operation.settle()?;
    operation.finish(None)?;
    reload(state, request.repo_id, parent_path, false, None)
}

/// 把外部文件或目录导入资源库的一个文件夹。目标里已有同名条目时按 `skip_existing` 整批拒绝或跳过它，
/// 跳过的写进结果的 `skipped_entries`；已有的文件都不覆盖。
pub(in super::super) fn import_entries_cancellable(
    state: &RepositoryState,
    request: FileImportRequest,
    cancellation: &dyn CancellationCheck,
) -> Result<FileImportResponse, String> {
    let mut operation = Operation::begin(
        state,
        &request.repo_id,
        state.desktop_origin(),
        OperationKind::Import,
        |count| format!("收进来 {count} 项"),
    )?;
    let response = import_into(
        &mut operation,
        request.parent_path.as_deref(),
        &ImportSource::named_as_is(request.source_paths),
        request.skip_existing,
        cancellation,
    )?;
    operation.finish(None)?;
    Ok(response)
}

/// 导入，记在调用方开的那件事上。
pub(in super::super) fn import_into(
    operation: &mut Operation<'_>,
    parent_path: Option<&str>,
    sources: &[ImportSource],
    skip_existing: bool,
    cancellation: &dyn CancellationCheck,
) -> Result<FileImportResponse, String> {
    cancellation.checkpoint()?;
    let state = operation.state();
    let repo = operation.repo().clone();
    let repo_id = &repo.summary.repo_id;
    ensure_repository_supports_local_write_access(&repo, "importing files")?;

    let repo_root = PathBuf::from(&repo.summary.path);
    let (parent_path, target_dir) = resolve_file_copy_target(&repo_root, parent_path, sources)?;

    let ExternalImportPlan {
        entries: import_plan,
        skipped,
    } = validate_external_import_entries(sources, &repo_root, &target_dir, skip_existing)?;
    let include_tree = import_plan.iter().any(|entry| entry.is_directory);
    operation.expect(&expected_targets(&import_plan))?;
    let outcomes = match copy_external_entries_parallel(import_plan, true, cancellation) {
        Ok(outcomes) => outcomes,
        Err(error) => {
            state.sync_repository(SyncRequest {
                repo_id: repo_id.clone(),
            })?;
            operation.settle()?;
            return Err(error);
        }
    };
    let snapshot =
        state.finish_file_copy_operation(repo_id, parent_path, include_tree, outcomes)?;
    operation.settle()?;
    cancellation.checkpoint()?;
    Ok(FileImportResponse {
        snapshot,
        skipped_entries: skipped,
    })
}

pub(in super::super) fn copy_entries_cancellable(
    state: &RepositoryState,
    request: FileCopyRequest,
    cancellation: &dyn CancellationCheck,
) -> Result<FileBrowserSnapshot, String> {
    cancellation.checkpoint()?;
    state.ensure_initialized()?;
    let repo = state.load_repository_record(&request.repo_id)?;
    ensure_repository_supports_local_write_access(&repo, "copying files")?;

    let repo_root = PathBuf::from(&repo.summary.path);
    let (parent_path, target_dir) = resolve_file_copy_target(
        &repo_root,
        request.parent_path.as_deref(),
        &request.source_paths,
    )?;

    let copy_plan =
        validate_repository_copy_entries(&request.source_paths, &repo_root, &target_dir)?;
    let include_tree = copy_plan.iter().any(|entry| entry.is_directory);
    let what = things(&request.source_paths);
    let place = place_name(&parent_path);
    let mut operation = Operation::begin(
        state,
        &request.repo_id,
        state.desktop_origin(),
        OperationKind::Copy,
        move |count| format!("把{}复制到{place}", what(count)),
    )?;
    operation.expect(&expected_targets(&copy_plan))?;
    let hardlink_preferred =
        request.mode.as_deref().unwrap_or("hardlinkPreferred") == "hardlinkPreferred";
    let outcomes = match copy_external_entries_parallel(copy_plan, hardlink_preferred, cancellation)
    {
        Ok(outcomes) => outcomes,
        Err(error) => {
            state.sync_repository(SyncRequest {
                repo_id: request.repo_id.clone(),
            })?;
            operation.settle()?;
            return Err(error);
        }
    };
    let snapshot =
        state.finish_file_copy_operation(&request.repo_id, parent_path, include_tree, outcomes)?;
    operation.settle()?;
    operation.finish(None)?;
    cancellation.checkpoint()?;
    Ok(snapshot)
}

fn expected_targets(plan: &[FileImportPlanEntry]) -> Vec<Expected> {
    plan.iter()
        .map(|entry| Expected::new(&entry.target_relative_path, entry.is_directory))
        .collect()
}

/// 句子里怎么叫一个文件夹。
fn place_name(folder: &str) -> String {
    match folder {
        "" => "资源库最外层".to_string(),
        _ => format!("「{}」", operation::entry_name(folder)),
    }
}

pub(in super::super) fn move_entries_cancellable(
    state: &RepositoryState,
    request: FileMoveRequest,
    cancellation: &dyn CancellationCheck,
) -> Result<FileBrowserSnapshot, String> {
    let what = things(&request.source_paths);
    let place = place_name(&normalize_directory_path(&request.parent_path)?);
    let mut operation = Operation::begin(
        state,
        &request.repo_id,
        state.desktop_origin(),
        OperationKind::Move,
        move |count| format!("把{}移到{place}", what(count)),
    )?;
    let moved = move_into(&mut operation, &request, cancellation);
    operation.finish(None)?;
    let (parent_path, include_tree) = moved?;
    cancellation.checkpoint()?;
    reload(state, request.repo_id, parent_path, include_tree, None)
}

/// 移动，记在调用方开的那件事上。交回目标文件夹和有没有移文件夹。
pub(in super::super) fn move_into(
    operation: &mut Operation<'_>,
    request: &FileMoveRequest,
    cancellation: &dyn CancellationCheck,
) -> Result<(String, bool), String> {
    cancellation.checkpoint()?;
    let repo = operation.repo().clone();
    if !backend_has_capability(&repo.summary.backend, "write") {
        return Err("moving files is not available for this repository backend".to_string());
    }
    let repo_root = PathBuf::from(&repo.summary.path);
    let parent_path = normalize_directory_path(&request.parent_path)?;
    if request.source_paths.is_empty() {
        return Err("no source files were provided".to_string());
    }
    if !repository_supports_local_root_access(&repo) {
        let mut include_tree = false;
        let mut moves = Vec::new();
        for source_path in &request.source_paths {
            let source_path = normalize_entry_path(source_path)?;
            let entry =
                stat_backend_entry(&operation.state().root, &repo, &repo_root, &source_path)?;
            include_tree |= matches!(entry.kind, FileSystemEntryKind::Directory);
            let target = join_relative_path(&parent_path, operation::entry_name(&source_path));
            moves.push((source_path, target));
        }
        all_done("移动", operation.relocate(&moves, cancellation)?)?;
        return Ok((parent_path, include_tree));
    }
    let target_dir = resolve_repository_relative_path(&repo_root, &parent_path)?;
    if !target_dir.exists() || !target_dir.is_dir() {
        return Err(format!("directory not found: {parent_path}"));
    }
    let plan = validate_repository_move_entries(&request.source_paths, &repo_root, &target_dir)?;
    let include_tree = plan.iter().any(|entry| entry.is_directory);
    let moves = plan
        .into_iter()
        .map(|entry| (entry.source_relative_path, entry.target_relative_path))
        .collect::<Vec<_>>();
    all_done("移动", operation.relocate(&moves, cancellation)?)?;
    Ok((parent_path, include_tree))
}

pub(in super::super) fn rename_entry(
    state: &RepositoryState,
    request: FileRenameRequest,
) -> Result<FileBrowserSnapshot, String> {
    let source_path = normalize_entry_path(&request.path)?;
    let new_name = validate_listed_entry_name(&request.new_name)?;
    let parent_path = parent_relative_path(&source_path);
    let target_path = join_relative_path(&parent_path, &new_name);
    let sentence = format!("改了「{new_name}」的名字");
    let mut operation = Operation::begin(
        state,
        &request.repo_id,
        state.desktop_origin(),
        OperationKind::Rename,
        move |_| sentence.clone(),
    )?;
    let repo = operation.repo().clone();
    let entry = stat_backend_entry(
        &state.root,
        &repo,
        Path::new(&repo.summary.path),
        &source_path,
    )?;
    let is_directory = matches!(entry.kind, FileSystemEntryKind::Directory);
    if source_path != target_path {
        let note = format!("原来叫 {}", operation::entry_name(&source_path));
        let renamed = operation.relocate(&[(source_path, target_path)], &NeverCancelled)?;
        operation.finish(Some(note))?;
        all_done("改名", renamed)?;
    }
    reload(state, request.repo_id, parent_path, is_directory, None)
}

/// 删除一批，算一件事：放进回收站、把文件夹里的移到上一级，或者从回收站里彻底删掉（这个撤不了，不登记）。
pub(in super::super) fn delete_entries(
    state: &RepositoryState,
    repo_id: &str,
    paths: &[String],
    mode: Option<&str>,
    cancellation: &dyn CancellationCheck,
) -> Result<FileBrowserSnapshot, String> {
    state.ensure_initialized()?;
    let last = paths
        .last()
        .ok_or("no paths were provided for batch deletion")?;
    if mode == Some("permanentDelete") {
        return delete_from_trash(state, repo_id, paths, cancellation);
    }
    let paths = paths
        .iter()
        .map(|path| normalize_entry_path(path))
        .collect::<Result<Vec<_>, _>>()?;
    let parent_path = parent_relative_path(&normalize_entry_path(last)?);
    let repo = state.load_repository_record(repo_id)?;
    let repo_root = PathBuf::from(&repo.summary.path);
    let folders = paths
        .iter()
        .map(|path| {
            stat_backend_entry(&state.root, &repo, &repo_root, path)
                .map(|entry| matches!(entry.kind, FileSystemEntryKind::Directory))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let include_tree = folders.contains(&true);
    let flatten = mode == Some("moveToParent");
    if !repository_supports_local_root_access(&repo) {
        if flatten {
            return Err("moveToParent 仅支持本地目录资源库".to_string());
        }
        // 远端来源删掉以后归它自己的回收站管，这里退不回来，不登记。
        for (path, is_folder) in paths.iter().zip(folders) {
            cancellation.checkpoint()?;
            delete_backend_entry(&state.root, &repo, &repo_root, path, is_folder)?;
        }
        state.sync_repository(SyncRequest {
            repo_id: repo_id.to_string(),
        })?;
        return reload(state, repo_id.to_string(), parent_path, include_tree, None);
    }
    if flatten && include_tree {
        // 选中里夹着的文件没有上一级可去，和以前一样进回收站。
        let (folders, files): (Vec<_>, Vec<_>) = paths
            .into_iter()
            .zip(folders)
            .partition(|(_, is_folder)| *is_folder);
        let names = |entries: Vec<(String, bool)>| {
            entries
                .into_iter()
                .map(|(path, _)| path)
                .collect::<Vec<_>>()
        };
        flatten_folders(
            state,
            repo_id,
            &repo_root,
            &names(folders),
            &names(files),
            cancellation,
        )?;
    } else {
        trash_entries(state, repo_id, &paths, cancellation)?;
    }
    reload(state, repo_id.to_string(), parent_path, include_tree, None)
}

fn trash_entries(
    state: &RepositoryState,
    repo_id: &str,
    paths: &[String],
    cancellation: &dyn CancellationCheck,
) -> Result<(), String> {
    let what = things(paths);
    let mut operation = Operation::begin(
        state,
        repo_id,
        state.desktop_origin(),
        OperationKind::Trash,
        move |count| format!("删了{}到回收站", what(count)),
    )?;
    let deleted = operation.trash(paths, cancellation);
    operation.finish(None)?;
    all_done("删除", deleted?)
}

/// 去掉一层文件夹，里面的移到上一级；一起选中的文件进回收站。算一件事。
fn flatten_folders(
    state: &RepositoryState,
    repo_id: &str,
    repo_root: &Path,
    folders: &[String],
    files: &[String],
    cancellation: &dyn CancellationCheck,
) -> Result<(), String> {
    let mut sentence = match folders {
        [folder] => format!("去掉了文件夹「{}」", operation::entry_name(folder)),
        _ => format!("去掉了 {} 个文件夹", folders.len()),
    };
    if !files.is_empty() {
        sentence += &format!("，删了{}到回收站", things(files)(files.len()));
    }
    let mut operation = Operation::begin(
        state,
        repo_id,
        state.desktop_origin(),
        OperationKind::Move,
        move |_| sentence.clone(),
    )?;
    let done = folders
        .iter()
        .try_for_each(|folder| {
            let moves = contents_to_parent(repo_root, folder)?;
            all_done("移动", operation.relocate(&moves, cancellation)?)?;
            operation.empty_folder(folder, false)
        })
        .and_then(|()| match files {
            [] => Ok(()),
            _ => all_done("删除", operation.trash(files, cancellation)?),
        });
    operation.finish(Some("里面的移到了上一级".to_string()))?;
    done
}

/// 从回收站里彻底删掉。
fn delete_from_trash(
    state: &RepositoryState,
    repo_id: &str,
    paths: &[String],
    cancellation: &dyn CancellationCheck,
) -> Result<FileBrowserSnapshot, String> {
    let (repo, connection) = open_repository(state, repo_id)?;
    let repo_root = PathBuf::from(&repo.summary.path);
    let local = repository_supports_local_root_access(&repo);
    if !local && !repository_has_source_trash_entries(&connection, repo_id).map_err(db_error)? {
        return Err(format!(
            "permanent trash delete is only supported for repositories with local write access, got: {}",
            repo.summary.backend.plugin_id
        ));
    }
    let mut parent_path = String::new();
    for path in paths {
        cancellation.checkpoint()?;
        let trash_path = normalize_trash_relative_path(path, false)?;
        parent_path = parent_relative_path(&trash_path);
        if local {
            delete_trash_entry(&repo_root, &trash_path)?;
            continue;
        }
        let record = load_source_trash_entry(&connection, repo_id, &trash_path)
            .map_err(db_error)?
            .ok_or_else(|| format!("trash entry not found: {trash_path}"))?;
        let is_folder = record.kind == "directory";
        delete_backend_entry(&state.root, &repo, &repo_root, &trash_path, is_folder)?;
    }
    if !local {
        state.sync_repository(SyncRequest {
            repo_id: repo_id.to_string(),
        })?;
    }
    reload(
        state,
        repo_id.to_string(),
        parent_path,
        false,
        Some("trash"),
    )
}

/// 从回收站放回一项（`only`）或全部，算一件事。
fn restore_from_trash(
    state: &RepositoryState,
    repo_id: &str,
    repo_root: &Path,
    only: Option<&str>,
) -> Result<(), String> {
    let (_, connection) = open_repository(state, repo_id)?;
    let plan = trash_restore_plan(&connection, repo_id, repo_root, only)?;
    let entries = &plan.moves;
    if !entries.is_empty() {
        let what = things(&match only {
            Some(_) => vec![entries[0].1.clone()],
            None => entries
                .iter()
                .map(|(_, original)| original.clone())
                .collect(),
        });
        let mut operation = Operation::begin(
            state,
            repo_id,
            state.desktop_origin(),
            OperationKind::Restore,
            move |count| format!("从回收站放回{}", what(count)),
        )?;
        let restored = operation.restore(entries, &NeverCancelled);
        operation.finish(None)?;
        all_done("放回", restored?)?;
    }
    clear_merged_folders(repo_root, &plan)
}

pub(in super::super) fn mutate_trash(
    state: &RepositoryState,
    request: TrashMutationRequest,
) -> Result<FileBrowserSnapshot, String> {
    state.ensure_initialized()?;
    let repo = state.load_repository_record(&request.repo_id)?;
    let repo_root = PathBuf::from(&repo.summary.path);
    let connection = state.open_repository_connection(
        &repo.summary.repo_id,
        &repo.summary.path,
        &repo.backend_record,
    )?;
    let source_trash_supported = if repository_supports_local_root_access(&repo) {
        false
    } else {
        repository_has_source_trash_entries(&connection, &request.repo_id).map_err(db_error)?
    };

    if repository_supports_local_root_access(&repo) {
        match request.action.as_str() {
            "restore" => {
                let trash_path = request
                    .path
                    .as_deref()
                    .ok_or_else(|| "trash restore requires a path".to_string())
                    .and_then(|path| normalize_trash_relative_path(path, false))?;
                restore_from_trash(state, &request.repo_id, &repo_root, Some(&trash_path))?;
                return reload(state, request.repo_id, String::new(), false, Some("trash"));
            }
            "restoreAll" => {
                restore_from_trash(state, &request.repo_id, &repo_root, None)?;
                return reload(state, request.repo_id, String::new(), false, Some("trash"));
            }
            "empty" => {
                empty_trash(&repo_root)?;
            }
            value => return Err(format!("unsupported trash action: {value}")),
        }
    } else {
        if !source_trash_supported {
            return Err(format!(
                "trash operations are not available for backend: {}",
                repo.summary.backend.plugin_id
            ));
        }
        let source_entries =
            load_source_trash_entries(&connection, &request.repo_id).map_err(db_error)?;
        match request.action.as_str() {
            "restore" => {
                let trash_path = request
                    .path
                    .as_deref()
                    .ok_or_else(|| "trash restore requires a path".to_string())
                    .and_then(|path| normalize_trash_relative_path(path, false))?;
                let record = source_entries
                    .iter()
                    .find(|entry| entry.trash_path == trash_path)
                    .ok_or_else(|| format!("trash entry not found: {trash_path}"))?;
                move_backend_entry(
                    &state.root,
                    &repo,
                    &repo_root,
                    &trash_path,
                    &parent_relative_path(&record.original_path),
                )?;
            }
            "restoreAll" => {
                let mut restore_entries = source_entries.clone();
                restore_entries.sort_by(|left, right| left.original_path.cmp(&right.original_path));
                for entry in restore_entries {
                    move_backend_entry(
                        &state.root,
                        &repo,
                        &repo_root,
                        &entry.trash_path,
                        &parent_relative_path(&entry.original_path),
                    )?;
                }
            }
            "empty" => {
                let mut delete_entries = source_entries.clone();
                delete_entries.sort_by(|left, right| right.trash_path.cmp(&left.trash_path));
                for entry in delete_entries {
                    delete_backend_entry(
                        &state.root,
                        &repo,
                        &repo_root,
                        &entry.trash_path,
                        entry.kind == "directory",
                    )?;
                }
            }
            value => return Err(format!("unsupported trash action: {value}")),
        }
    }

    let _ = state.sync_repository(SyncRequest {
        repo_id: request.repo_id.clone(),
    })?;

    reload(state, request.repo_id, String::new(), false, Some("trash"))
}
