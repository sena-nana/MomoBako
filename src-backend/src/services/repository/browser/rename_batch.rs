//! 批量重命名文件：一次请求里给多个文件各换一个新名字，逐个执行，成功和失败分开报告。
//!
//! 名字之间可能互相占着（甲改成乙、乙改成甲），所以先排好执行次序，成环的借一个临时名字过渡。

use std::collections::BTreeSet;

use super::*;

/// 过渡用的临时名字的前缀。
const TEMPORARY_PREFIX: &str = ".momobako-rename-";

/// 一次改名：从哪条路径改成同目录下的哪个名字。
struct Step {
    source: String,
    target: String,
    name: String,
}

/// 批量重命名。只改文件，不改文件夹，也不搬目录。
///
/// 算法：目标名字没有被本批其余文件占着的先改，改完让出自己的旧名字，再轮到等它的那些；
/// 转了一圈没有进展就是成环，把其中一个先改成临时名字打开环。某个文件没改成时它仍占着旧名字，
/// 等着那个名字的文件由文件系统后端按「已经存在」拒绝，不会覆盖。
pub(in super::super) fn rename_entries(
    state: &RepositoryState,
    request: FileBatchRenameRequest,
) -> Result<FileBatchRenameResponse, String> {
    state.ensure_initialized()?;
    let repo = state.load_repository_record(&request.repo_id)?;
    let mut pending = plan(&request.items)?;
    let mut response = FileBatchRenameResponse {
        repo_id: request.repo_id.clone(),
        renamed: Vec::new(),
        failures: Vec::new(),
    };
    let mut connection = state.open_repository_connection(
        &repo.summary.repo_id,
        &repo.summary.path,
        &repo.backend_record,
    )?;
    let mut occupied = pending
        .iter()
        .map(|step| folded(&step.source))
        .collect::<BTreeSet<_>>();
    // 借了临时名字的文件：临时路径 → 原来的路径。
    let mut parked = BTreeMap::<String, String>::new();
    let mut waited = 0;
    while let Some(step) = pending.pop_front() {
        let own = folded(&step.source);
        // 只改大小写时，不分大小写的文件系统会当作目标已经存在，直接借临时名字。
        let case_only = folded(&step.target) == own;
        if case_only || occupied.contains(&folded(&step.target)) {
            waited += 1;
            if !case_only && waited <= pending.len() {
                pending.push_back(step);
                continue;
            }
            // 剩下的互相等着：这一个先让开。
            waited = 0;
            let temporary = format!("{TEMPORARY_PREFIX}{}-{}", parked.len(), step.name);
            match rename_one(state, &repo, &mut connection, &step.source, &temporary) {
                Ok(path) => {
                    occupied.remove(&own);
                    parked.insert(path.clone(), step.source);
                    pending.push_back(Step {
                        source: path,
                        ..step
                    });
                }
                Err(error) => {
                    // 让不开：它继续占着旧名字，等它的那些会各自报错。
                    occupied.remove(&own);
                    fail(&mut response, step.source, error);
                }
            }
            continue;
        }
        waited = 0;
        let original = parked
            .remove(&step.source)
            .unwrap_or_else(|| step.source.clone());
        match rename_one(state, &repo, &mut connection, &step.source, &step.name) {
            Ok(new_path) => response.renamed.push(FileRenamed {
                path: original,
                new_path,
            }),
            Err(error) => {
                if original != step.source {
                    restore(state, &repo, &mut connection, &step.source, &original);
                }
                fail(&mut response, original, error);
            }
        }
        occupied.remove(&own);
    }
    if !repository_supports_local_root_access(&repo) && !response.renamed.is_empty() {
        let _ = state.sync_repository(SyncRequest {
            repo_id: request.repo_id,
        })?;
    }
    Ok(response)
}

/// 校验请求并排成待办。名字不合法、来源重复、两个文件改成同一个名字都整批拒绝，一个也不改。
fn plan(items: &[FileRenameItem]) -> Result<VecDeque<Step>, String> {
    if items.is_empty() {
        return Err("batch rename requires at least one item".to_string());
    }
    let mut sources = BTreeSet::new();
    let mut targets = BTreeSet::new();
    let mut steps = VecDeque::new();
    for item in items {
        let source = normalize_entry_path(&item.path)?;
        let name = validate_listed_entry_name(&item.new_name)?;
        let target = join_relative_path(&parent_relative_path(&source), &name);
        if !sources.insert(source.clone()) {
            return Err(format!("batch rename lists the same file twice: {source}"));
        }
        if !targets.insert(folded(&target)) {
            return Err(format!(
                "batch rename gives two files the same name: {target}"
            ));
        }
        if source != target {
            steps.push_back(Step {
                source,
                target,
                name,
            });
        }
    }
    Ok(steps)
}

/// 改一个文件的名字，本地资源库同时改素材记录。返回新路径。
fn rename_one(
    state: &RepositoryState,
    repo: &RepositoryRecord,
    connection: &mut Connection,
    source: &str,
    name: &str,
) -> Result<String, String> {
    let repo_root = PathBuf::from(&repo.summary.path);
    let target = join_relative_path(&parent_relative_path(source), name);
    if repository_supports_local_root_access(repo) && repo_root.join(source).is_dir() {
        return Err(format!("{source}: batch rename only renames files"));
    }
    let renamed = rename_backend_entry(&state.root, repo, &repo_root, source, name)?;
    if repository_supports_local_root_access(repo) {
        let tx = connection.transaction().map_err(db_error)?;
        rename_file_asset_record(
            &tx,
            &repo.summary.repo_id,
            source,
            &asset_store::AssetLocation {
                path: &target,
                filename: name,
                extension: &renamed.extension.unwrap_or_default(),
                modified_at: Some(&renamed.modified_at.unwrap_or_else(now_rfc3339)),
            },
            source,
        )
        .map_err(db_error)?;
        tx.commit().map_err(db_error)?;
    }
    Ok(target)
}

/// 借了临时名字却没改成的文件，换回原来的名字。
fn restore(
    state: &RepositoryState,
    repo: &RepositoryRecord,
    connection: &mut Connection,
    temporary: &str,
    original: &str,
) {
    let name = original.rsplit('/').next().unwrap_or(original);
    if let Err(error) = rename_one(state, repo, connection, temporary, name) {
        eprintln!("batch rename could not restore {temporary} to {original}: {error}");
    }
}

fn fail(response: &mut FileBatchRenameResponse, path: String, error: String) {
    eprintln!("batch rename failed for {path}: {error}");
    response.failures.push(FileRenameFailure { path, error });
}

/// 比名字用小写：Windows 和 macOS 的文件系统不分大小写。
fn folded(path: &str) -> String {
    path.to_lowercase()
}
