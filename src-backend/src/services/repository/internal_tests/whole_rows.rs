//! 对照用的整行查法：不用索引，把整个库读出来逐条判断、排序、成组。清单和按编号取内容合起来要和它一样。

use super::super::browser::{sort_selected, DirectorySorts};
use super::*;

/// 全部命中的整行内容。
pub(super) fn whole_rows(
    state: &RepositoryState,
    repo_id: &str,
    query: &EntryQuery,
) -> Vec<FileBrowserEntry> {
    let repo = state.load_repository_record(repo_id).expect("repository");
    let connection = state
        .open_repository_connection(repo_id, &repo.summary.path, &repo.backend_record)
        .expect("connection");
    let kinds = AssetKinds::load(state);
    let whole = WholeFolders::load(&connection, repo_id, &kinds).expect("whole folders");
    let mut selected = Candidates::load_among(
        &connection,
        &repo.summary,
        &kinds,
        &whole,
        &query.condition,
        Wanted::Everything,
        None,
    )
    .expect("candidates")
    .matching(&query.condition);
    let sorts = DirectorySorts::load(&connection, repo_id, &query.sort).expect("sorts");
    sort_selected(&mut selected, &sorts);
    let ids = selected
        .iter()
        .map(|item| item.asset.asset_id.clone())
        .collect::<Vec<_>>();
    let mut aliases = load_alias_paths_for_assets(&connection, repo_id, &ids).expect("alias paths");
    let mut entries = selected
        .into_iter()
        .map(FileBrowserEntry::from)
        .collect::<Vec<_>>();
    for (entry, asset_id) in entries.iter_mut().zip(&ids) {
        entry.alias_paths = aliases.remove(asset_id).unwrap_or_default();
    }
    kinds.attach_groups(&mut entries);
    kinds
        .attach_library_gaps(&connection, repo_id, &mut entries)
        .expect("gaps");
    if let Some(limit) = query.limit.filter(|limit| *limit > 0) {
        entries.truncate(limit);
    }
    attach_thumbnail_sizes(&mut entries);
    entries
}

/// 列清单，再把内容全部取回来，组照清单写上。
pub(super) fn listed_entries(
    state: &RepositoryState,
    repo_id: &str,
    query: EntryQuery,
) -> Vec<FileBrowserEntry> {
    let found = state.list_entries(repo_id, query, None).expect("list");
    read_list(state, repo_id, &found.list)
}

/// 取一份清单的全部内容。
pub(super) fn read_list(
    state: &RepositoryState,
    repo_id: &str,
    list: &EntryList,
) -> Vec<FileBrowserEntry> {
    let page = state
        .load_entries(EntryPageRequest {
            repo_id: repo_id.to_string(),
            folder: list.folder.clone(),
            asset_ids: list.rows.iter().map(|row| row.asset_id.clone()).collect(),
        })
        .expect("page");
    let mut entries = page.entries;
    assert_eq!(entries.len(), list.rows.len());
    for (entry, row) in entries.iter_mut().zip(&list.rows) {
        entry.asset_group = list.group_of(row);
    }
    entries
}
