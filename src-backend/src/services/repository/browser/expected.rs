//! 动文件以前核对：调用方说的路径是它看到的那一件，现在还是不是。
//!
//! 列表是一份快照，看着它的时候文件可能改了名、移走了，原来的路径上换成了别的文件。只凭路径动手会删错、带错。

use super::*;

/// 不再是原来那一件的，给出请求里的路径。代表整个文件夹的，那一件还在文件夹里面就算没变。
pub(in super::super) fn changed_paths(
    connection: &Connection,
    repo_id: &LibraryKey,
    expected: &[ExpectedEntry],
) -> Result<Vec<String>, String> {
    if expected.is_empty() {
        return Ok(Vec::new());
    }
    let mut now = connection
        .prepare_cached(
            "SELECT path FROM assets WHERE asset_id = ?1 AND repo_id = ?2 AND status != 'deleted'",
        )
        .map_err(db_error)?;
    let mut changed = Vec::new();
    for ExpectedEntry { path, asset_id } in expected {
        let at = now
            .query_row([asset_id.as_str(), repo_id.as_str()], |row| {
                row.get::<_, String>(0)
            })
            .optional()
            .map_err(db_error)?;
        let same = at.is_some_and(|at| {
            let inside = at.strip_prefix(path.as_str());
            inside.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        });
        if !same {
            changed.push(path.clone());
        }
    }
    Ok(changed)
}

/// 报错里最多写出几个，十万件一起变了也看得完。
const NAMED: usize = 5;

/// 有一件变了就整批都不动，报错里写出前几个和总数。
pub(in super::super) fn ensure_unchanged(
    state: &RepositoryState,
    repo_id: &str,
    expected: &[ExpectedEntry],
) -> Result<(), String> {
    if expected.is_empty() {
        return Ok(());
    }
    let repo = state.load_repository_record(repo_id)?;
    let connection = state.open_repository_connection(&repo)?;
    let changed = changed_paths(&connection, &repo.library, expected)?;
    if changed.is_empty() {
        return Ok(());
    }
    crate::app_log!(
        "warn",
        "repository.files",
        "entriesChanged",
        "选中的文件在列出来以后变了，这次一个也没有动。",
        serde_json::json!({ "repoId": repo_id, "count": changed.len(), "paths": changed[..changed.len().min(NAMED)] })
    );
    let named = changed[..changed.len().min(NAMED)].join("、");
    let more = if changed.len() > NAMED { " 等" } else { "" };
    Err(format!(
        "有 {} 项已经变了（改了名、移走了或者删掉了），这次一个也没有动：{named}{more}",
        changed.len()
    ))
}
