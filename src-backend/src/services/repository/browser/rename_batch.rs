//! 批量重命名文件：一次请求里给多个文件各换一个新名字，成功和失败分开报告。
//!
//! 名字之间互相占着（甲改成乙、乙改成甲）时怎么排、借临时名字，都是 `operation` 的事。

use std::collections::BTreeSet;

use super::*;
use crate::services::repository::operation::folded;

/// 批量重命名，算一件事。只改文件，不改文件夹，也不搬目录。
pub(in super::super) fn rename_entries(
    state: &RepositoryState,
    request: FileBatchRenameRequest,
) -> Result<FileBatchRenameResponse, String> {
    ensure_unchanged(state, &request.repo_id, &request.expected)?;
    let mut operation = Operation::begin(
        state,
        &request.repo_id,
        state.desktop_origin(),
        OperationKind::Rename,
        |count| format!("改了 {count} 项的名字"),
    )?;
    let mut response = rename_into(&mut operation, &request.items)?;
    response.operation_id = operation.finish(None)?;
    Ok(response)
}

/// 批量重命名，记在调用方开的那件事上。
pub(in super::super) fn rename_into(
    operation: &mut Operation<'_>,
    items: &[FileRenameItem],
) -> Result<FileBatchRenameResponse, String> {
    let repo = operation.repo().clone();
    let repo_root = PathBuf::from(&repo.summary.path);
    let mut response = FileBatchRenameResponse {
        repo_id: repo.summary.repo_id.clone(),
        renamed: Vec::new(),
        failures: Vec::new(),
        operation_id: None,
    };
    let (folders, moves): (Vec<_>, Vec<_>) = plan(items)?.into_iter().partition(|(source, _)| {
        repository_supports_local_root_access(&repo) && repo_root.join(source).is_dir()
    });
    for (path, _) in folders {
        let error = format!("{path}: batch rename only renames files");
        response.failures.push(FileRenameFailure { path, error });
    }
    let results = operation.relocate(&moves, &NeverCancelled)?;
    for ((path, new_path), result) in moves.into_iter().zip(results) {
        match result {
            Ok(()) => response.renamed.push(FileRenamed { path, new_path }),
            Err(error) => response.failures.push(FileRenameFailure { path, error }),
        }
    }
    Ok(response)
}

/// 校验请求并给出每个文件的旧路径和新路径。名字不合法、来源重复、两个文件改成同一个名字都整批拒绝，一个也不改。
fn plan(items: &[FileRenameItem]) -> Result<Vec<(String, String)>, String> {
    if items.is_empty() {
        return Err("batch rename requires at least one item".to_string());
    }
    let mut sources = BTreeSet::new();
    let mut targets = BTreeSet::new();
    let mut steps = Vec::new();
    for item in items {
        let source = normalize_entry_path(&item.path)?;
        let target = join_relative_path(&parent_relative_path(&source), item.new_name.trim());
        // 名字没变的不用核对：旧名字可能是别的系统存不下的，不能连累整批。
        if target != source {
            validate_listed_entry_name(&item.new_name)?;
        }
        if !sources.insert(source.clone()) {
            return Err(format!("batch rename lists the same file twice: {source}"));
        }
        if !targets.insert(folded(&target)) {
            return Err(format!(
                "batch rename gives two files the same name: {target}"
            ));
        }
        if source != target {
            steps.push((source, target));
        }
    }
    Ok(steps)
}
