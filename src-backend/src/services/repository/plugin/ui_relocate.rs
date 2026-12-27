//! 给插件界面的候选动作改文件名、换文件夹。改之前核对现状，改完交回素材的新编号和新路径。
//!
//! 本地资源库改路径时素材编号不变；别的资源库改完要重新同步，同步按路径认素材，编号会换。

use std::collections::BTreeSet;

use super::ui_call::{active_asset, display_name};
use super::*;

/// 素材现在的编号和路径。
#[derive(Clone, Debug)]
pub(super) struct Place {
    pub(super) asset_id: String,
    pub(super) path: String,
}

pub(super) fn directory_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(directory, _)| directory)
}

/// 移动一个文件到已有的文件夹。
pub(super) fn move_asset(
    operation: &mut Operation<'_>,
    repo_id: &str,
    place: &Place,
    changes: &[PluginUiChange],
) -> Result<Place, String> {
    let state = operation.state();
    let summary = current_asset(state, repo_id, place)?;
    let directory = confirmed(changes, directory_of(&summary.path))?;
    let file = summary.path.rsplit('/').next().unwrap_or(&summary.path);
    let target = if directory.is_empty() {
        file.to_string()
    } else {
        format!("{directory}/{file}")
    };
    browser::move_into(
        operation,
        &FileMoveRequest {
            repo_id: repo_id.to_string(),
            source_paths: vec![summary.path.clone()],
            parent_path: directory,
            expected: vec![expected(&summary)],
        },
        &NeverCancelled,
    )?;
    relocated(state, repo_id, &summary.asset_id, target)
}

/// 一次改几个文件的名字，结果和 `items` 一一对应。名字互相占着时由批量改名排次序。
pub(super) fn rename_assets(
    operation: &mut Operation<'_>,
    repo_id: &str,
    items: &[(&Place, &[PluginUiChange])],
) -> Vec<Result<Place, String>> {
    let state = operation.state();
    let mut targets = BTreeSet::new();
    let planned = items
        .iter()
        .map(|(place, changes)| {
            let summary = current_asset(state, repo_id, place)?;
            let filename = summary.filename.trim();
            let current = display_name(filename, &summary.extension);
            let name = confirmed(changes, current)?;
            // 扩展名照原来的写法接回去。
            let new_name = format!("{name}{}", &filename[current.len()..]);
            validate_listed_entry_name(&new_name)?;
            // 批量改名遇到两个文件要同一个名字会整批拒绝，这里只留先来的那个。
            let target = format!("{}/{new_name}", directory_of(&summary.path)).to_lowercase();
            if !targets.insert(target) {
                return Err(format!("这一组里已经有文件要叫 {new_name}"));
            }
            Ok((summary, new_name))
        })
        .collect::<Vec<Result<_, String>>>();
    let requested = planned
        .iter()
        .flatten()
        .map(|(summary, new_name)| FileRenameItem {
            path: summary.path.clone(),
            new_name: new_name.clone(),
        })
        .collect::<Vec<_>>();
    if requested.is_empty() {
        return planned
            .into_iter()
            .map(|item| item.and_then(|_| Err("没有要改的文件".to_string())))
            .collect();
    }
    let known = planned.iter().flatten();
    let known = known
        .map(|(summary, _)| expected(summary))
        .collect::<Vec<_>>();
    let response = browser::ensure_unchanged(state, repo_id, &known)
        .and_then(|()| browser::rename_into(operation, &requested));
    planned
        .into_iter()
        .map(|item| {
            let (summary, _) = item?;
            let response = response.as_ref().map_err(Clone::clone)?;
            if let Some(renamed) = response
                .renamed
                .iter()
                .find(|renamed| renamed.path == summary.path)
            {
                return relocated(state, repo_id, &summary.asset_id, renamed.new_path.clone());
            }
            let failure = response
                .failures
                .iter()
                .find(|failure| failure.path == summary.path);
            Err(failure.map_or("文件名没有变化".to_string(), |failure| {
                failure.error.clone()
            }))
        })
        .collect()
}

/// 动手时还得是这一件。
fn expected(summary: &AssetSummary) -> ExpectedEntry {
    ExpectedEntry {
        path: summary.path.clone(),
        asset_id: summary.asset_id.clone(),
    }
}

/// 用户确认时看到的旧值和现在一样，才交出新值。
fn confirmed(changes: &[PluginUiChange], current: &str) -> Result<String, String> {
    let [change] = changes else {
        return Err("重命名和移动只能有一处改动".to_string());
    };
    if change.before.as_str() != Some(current) {
        return Err("确认以后又改过，没有动它".to_string());
    }
    let after = change.after.as_str();
    after
        .map(str::to_string)
        .ok_or_else(|| "新的名称或文件夹不是文字".to_string())
}

fn current_asset(
    state: &RepositoryState,
    repo_id: &str,
    place: &Place,
) -> Result<AssetSummary, String> {
    let (repo, mut connection) = open_repository(state, repo_id)?;
    let tx = connection.transaction().map_err(db_error)?;
    active_asset(&tx, &repo.library, &place.asset_id)
        .map_err(db_error)?
        .ok_or_else(|| format!("素材已经不在资源库里：{}", place.path))
}

/// 文件已经在 `path` 上了，查它现在的素材编号。
fn relocated(
    state: &RepositoryState,
    repo_id: &str,
    previous: &str,
    path: String,
) -> Result<Place, String> {
    let (repo, connection) = open_repository(state, repo_id)?;
    let found = connection
        .query_row(
            "SELECT asset_id FROM assets WHERE repo_id = ?1 AND path = ?2 AND status != 'deleted'",
            params![repo.library, path],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(db_error)?;
    let asset_id = found.unwrap_or_else(|| {
        // 文件已经改好，只是索引里还查不到：照样算做成，撤销时会再核对。
        crate::app_log!(
            "warn",
            "plugin.runtime",
            "uiActionUnindexed",
            "插件改动后的文件还没有进索引。",
            serde_json::json!({ "repoId": repo_id, "path": path })
        );
        previous.to_string()
    });
    Ok(Place { asset_id, path })
}
