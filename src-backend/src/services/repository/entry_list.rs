//! 结果清单：一次查询先只给编号、次序和排版要的几项，条目内容按编号另取。
//!
//! 索引能断定命中的素材直接用索引里存好的那几项，不读元数据；拿不准的才逐条判断。索引用不了时整库逐条看，
//! 结果一样。次序和 [`sort_selected`](super::browser::sort_selected) 的相同。

use super::asset_group::{list_groups, GroupSeed};
use super::browser::DirectorySorts;
use super::grouping::fill_entries;
use super::search_index::Scanned;
use super::thumbnail_size::thumbnail_size;
use super::*;

mod row;
#[cfg(test)]
mod tests;

pub(super) use row::ListRow;
use row::Merged;

/// 最多当场量这么多张缩略图；排在后面的等取内容时再量。
const MEASURED: usize = 1_000;
/// 行数不超过这么多时，有没有缩略图逐个问。
const ASKED_ONE_BY_ONE: usize = 5_000;
/// 取内容时一次交给数据库的编号个数。
const PAGE_BATCH: usize = 500;

/// 挑出来、按路径排好的行，和算缺号要用的内容。
struct Listed {
    rows: Vec<ListRow>,
    /// 没有命中、但有组的素材的路径和组内信息。
    others: Vec<(String, GroupSeed)>,
}

/// 执行一次查询，列出全部结果。
pub(super) fn list_entries(
    connection: &Connection,
    repo: &RepositorySummary,
    kinds: &Arc<AssetKinds>,
    query: &EntryQuery,
) -> Result<EntryList, String> {
    // 先补索引，它要写；后面的读全在一个读事务里，次序、版本和各行才是同一刻的。
    catch_up(connection, repo, kinds);
    let _snapshot = connection
        .is_autocommit()
        .then(|| Transaction::new_unchecked(connection, rusqlite::TransactionBehavior::Deferred))
        .transpose()
        .map_err(db_error)?;
    let whole = WholeFolders::load(connection, &repo.repo_id, kinds).map_err(db_error)?;
    let listed = listed(connection, repo, kinds, &whole, &query.condition).map_err(db_error)?;
    let mut rows = listed.rows;
    DirectorySorts::load(connection, &repo.repo_id, &query.sort)?.sort_ordered(&mut rows);

    let members = rows
        .iter_mut()
        .enumerate()
        .filter_map(|(index, row)| Some((index, row.seed.take()?)))
        .collect();
    let grouped = list_groups(
        members,
        |index| rows[index].path.as_str(),
        listed.others,
        &whole,
    );

    let mut list = EntryList {
        revision: revision(connection, repo, kinds),
        folder: scope_folder(&query.condition),
        groups: grouped.groups,
        ..EntryList::default()
    };
    let pictured = pictured(connection, &repo.repo_id, &rows).map_err(db_error)?;
    list.rows.reserve(rows.len());
    for (row, pictured) in rows.into_iter().zip(pictured) {
        let kind = row.kind.as_deref().map(|kind| {
            let known = list.kinds.iter().position(|known| known == kind);
            known.unwrap_or_else(|| {
                list.kinds.push(kind.to_string());
                list.kinds.len() - 1
            })
        });
        list.rows.push(EntryRow {
            pictured,
            asset_id: row.asset_id,
            path: row.path,
            kind,
            aspect: row.aspect.map(|aspect| aspect as f32),
            size_bytes: row.size_bytes,
            collected_at: row.collected_at.unwrap_or(row.modified_at),
            progress: row.progress,
            online: row.online,
            work_folder: row.work_folder,
            group: None,
        });
    }
    for (index, place) in grouped.places {
        list.rows[index].group = Some(place);
    }
    if let Some(limit) = query.limit.filter(|limit| *limit > 0) {
        list.rows.truncate(limit);
        // 组按第一次出现的先后排，截掉的行带走的都在最后。
        let shown = list.rows.iter().filter_map(|row| row.group);
        let last = shown.map(|group| group.index + 1).max();
        list.groups.truncate(last.unwrap_or_default());
    }
    list.total = list.rows.len();
    measure_thumbnails(connection, &repo.repo_id, &mut list.rows).map_err(db_error)?;
    Ok(list)
}

/// 补索引。补不上只记日志，照样整库看。
fn catch_up(connection: &Connection, repo: &RepositorySummary, kinds: &Arc<AssetKinds>) {
    if let Err(error) = search_index::catch_up(connection, &repo.repo_id, kinds) {
        search_index::log_failure("catchUpFailed", &repo.repo_id, &error);
    }
}

/// 现在的版本；索引出错时当成说不准。
fn revision(
    connection: &Connection,
    repo: &RepositorySummary,
    kinds: &AssetKinds,
) -> Option<String> {
    search_index::revision(connection, kinds).unwrap_or_else(|error| {
        search_index::log_failure("revisionFailed", &repo.repo_id, &error);
        None
    })
}

/// 命中的行，按路径排好。先用索引，用不了或者出错时整库逐条看。
fn listed(
    connection: &Connection,
    repo: &RepositorySummary,
    kinds: &Arc<AssetKinds>,
    whole: &WholeFolders,
    condition: &Condition,
) -> Result<Listed, rusqlite::Error> {
    let indexed = || -> Result<Option<Listed>, rusqlite::Error> {
        let Some(narrowed) =
            search_index::narrow_list(connection, repo, kinds, condition, whole.lead_ids())?
        else {
            return Ok(None);
        };
        let only = Some(narrowed.doubtful.as_slice());
        let (single, mut others) = judged(connection, repo, kinds, whole, condition, only)?;
        let scope = scope_folder(condition);
        let mut merged = Merged::new(single);
        search_index::scan_rows(connection, kinds, &narrowed, |scanned| match scanned {
            Scanned::Hit(key, row) if !whole.hides(&row.path, &scope) => merged.push(key, row),
            Scanned::Hit(..) => {}
            Scanned::Other(path, seed) => others.push((path, seed)),
        })?;
        let rows = merged.finish();
        Ok(Some(Listed { rows, others }))
    };
    match indexed() {
        Ok(Some(listed)) => return Ok(listed),
        Ok(None) => {}
        Err(error) => search_index::log_failure("listFailed", &repo.repo_id, &error),
    }
    let (single, others) = judged(connection, repo, kinds, whole, condition, None)?;
    let rows = Merged::new(single).finish();
    Ok(Listed { rows, others })
}

/// 读出这些素材（`None` 是整个库）逐条判断。返回命中的行，和没命中但有组的。
#[allow(clippy::type_complexity)]
fn judged(
    connection: &Connection,
    repo: &RepositorySummary,
    kinds: &Arc<AssetKinds>,
    whole: &WholeFolders,
    condition: &Condition,
    only: Option<&[String]>,
) -> Result<(Vec<ListRow>, Vec<(String, GroupSeed)>), rusqlite::Error> {
    if only.is_some_and(<[String]>::is_empty) {
        return Ok(Default::default());
    }
    let wanted = Wanted::Everything;
    let candidates =
        Candidates::load_among(connection, repo, kinds, whole, condition, wanted, only)?;
    let mut rows = Vec::new();
    let mut others = Vec::new();
    for item in &candidates.items {
        if candidates.verdict(condition, item) == Verdict::Yes {
            rows.push(ListRow::of(&candidates.subject(item), kinds));
            continue;
        }
        let path = &item.asset.path;
        if let Some(seed) = kinds.group_seed(path, item.kind.as_deref(), &item.metadata) {
            others.push((path.clone(), seed));
        }
    }
    Ok((rows, others))
}

/// 哪些文件有缩略图：生成的按编号记在素材上，自定义的按路径另放。
fn pictured(
    connection: &Connection,
    repo_id: &str,
    rows: &[ListRow],
) -> Result<Vec<bool>, rusqlite::Error> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let set = |sql: &str| -> Result<HashSet<String>, rusqlite::Error> {
        connection
            .prepare_cached(sql)?
            .query_map([repo_id], |row| row.get(0))?
            .collect()
    };
    let custom = set("SELECT path FROM entry_thumbnails WHERE repo_id = ?1 AND kind = 'file'")?;
    // 行不多时逐个问，比把整个库的编号读出来快。
    if rows.len() <= ASKED_ONE_BY_ONE {
        let mut has = connection.prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM assets
                            WHERE asset_id = ?1 AND thumbnail_path IS NOT NULL)",
        )?;
        return rows
            .iter()
            .map(|row| {
                Ok(custom.contains(&row.path)
                    || has.query_row([&row.asset_id], |found| found.get(0))?)
            })
            .collect();
    }
    let without = set("SELECT asset_id FROM assets
         WHERE repo_id = ?1 AND thumbnail_path IS NULL AND status != 'deleted'")?;
    Ok(rows
        .iter()
        .map(|row| !without.contains(&row.asset_id) || custom.contains(&row.path))
        .collect())
}

/// 不知道原图宽高的，量缩略图。只量排在最前的 [`MEASURED`] 张，十万张逐个读文件头要好几秒。
fn measure_thumbnails(
    connection: &Connection,
    repo_id: &str,
    rows: &mut [EntryRow],
) -> Result<(), rusqlite::Error> {
    let mut unknown = rows
        .iter_mut()
        .filter(|row| row.pictured && row.aspect.is_none())
        .take(MEASURED)
        .collect::<Vec<_>>();
    if unknown.is_empty() {
        return Ok(());
    }
    let mut stored = connection.prepare_cached(
        "SELECT COALESCE(
           (SELECT thumbnail_path FROM entry_thumbnails
            WHERE repo_id = ?1 AND path = ?3 AND kind = 'file'),
           (SELECT thumbnail_path FROM assets WHERE asset_id = ?2))",
    )?;
    for row in &mut unknown {
        let path = stored.query_row([repo_id, &row.asset_id, &row.path], |found| {
            found.get::<_, Option<String>>(0)
        })?;
        row.aspect = path
            .and_then(|path| thumbnail_size(&path))
            .map(|(width, height)| width as f32 / height as f32);
    }
    Ok(())
}

/// 按编号取条目内容，次序和请求的一样。已经删掉的、藏在整件文件夹里面的不给。
pub(super) fn load_entries(
    state: &RepositoryState,
    request: EntryPageRequest,
) -> Result<EntryPage, String> {
    state.ensure_initialized()?;
    let repo = state.load_repository_record(&request.repo_id)?;
    let repo_id = &repo.summary.repo_id;
    let connection =
        state.open_repository_connection(repo_id, &repo.summary.path, &repo.backend_record)?;
    let kinds = AssetKinds::load(state);
    let folder = normalize_directory_path(&request.folder)?;
    catch_up(&connection, &repo.summary, &kinds);
    // 版本要在内容以前读：中途又改了的话版本是旧的，下一次还会发现。
    let revision = revision(&connection, &repo.summary, &kinds);
    let whole = WholeFolders::load(&connection, repo_id, &kinds).map_err(db_error)?;
    let mut entries = Vec::with_capacity(request.asset_ids.len());
    for ids in request.asset_ids.chunks(PAGE_BATCH) {
        let mut found = load_scope_assets(&connection, repo_id, &whole, &folder, Some(ids))
            .map_err(db_error)?
            .into_iter()
            .map(|asset| (asset.asset_id.clone(), FileBrowserEntry::from(asset)))
            .collect::<HashMap<_, _>>();
        let page = ids.iter().filter_map(|id| found.remove(id)).collect();
        entries.extend(fill_entries(state, &repo, &connection, &kinds, page)?);
    }
    Ok(EntryPage {
        repo_id: request.repo_id,
        revision,
        entries,
    })
}
