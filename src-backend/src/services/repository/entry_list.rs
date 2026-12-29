//! 结果清单：一次查询先只给编号、次序和排版要的几项，条目内容按编号另取。
//!
//! 索引能断定命中的素材直接用索引里存好的那几项，不读元数据；拿不准的才逐条判断。索引用不了时整库逐条看，
//! 结果一样。次序和 [`sort_selected`](super::browser::sort_selected) 的相同。

use super::asset_group::{list_groups, GroupSeed};
use super::browser::DirectorySorts;
use super::collections::OrderPlace;
use super::grouping::fill_entries;
use super::progress::is_progress_key;
use super::search_index::{Revisions, Scanned};
use super::thumbnail_size::thumbnail_size;
use super::*;

#[cfg(test)]
mod collection_tests;
mod row;
#[cfg(test)]
mod tests;

use row::Merged;
pub(super) use row::{ListRow, SortValue};

/// 最多当场量这么多张缩略图；排在后面的等取内容时再量。
const MEASURED: usize = 1_000;
/// 量缩略图最多花这么久，盘慢的时候不能让整份清单等着。
const MEASURE_TIME: Duration = Duration::from_millis(40);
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

/// 整个库的每一行，当成一件的文件夹里面的不在。先补索引，补完用索引，用不了时逐条看。
pub(super) fn list_everything(
    connection: &Connection,
    repo: &RepositoryRecord,
    kinds: &Arc<AssetKinds>,
    whole: &WholeFolders,
) -> Result<Vec<ListRow>, rusqlite::Error> {
    catch_up(connection, repo, kinds);
    let every = Condition::All(AllOf { all: Vec::new() });
    Ok(listed(connection, repo, kinds, whole, &every, None)?.rows)
}

/// 执行一次查询，列出全部结果。`seed` 是重列时传回来的随机种子。
pub(super) fn list_entries(
    connection: &Connection,
    repo: &RepositoryRecord,
    kinds: &Arc<AssetKinds>,
    query: &EntryQuery,
    seed: Option<u64>,
) -> Result<EntryList, String> {
    // 先补索引，它要写；后面的读全在一个读事务里，次序、版本和各行才是同一刻的。
    catch_up(connection, repo, kinds);
    let snapshot = connection
        .is_autocommit()
        .then(|| Transaction::new_unchecked(connection, rusqlite::TransactionBehavior::Deferred))
        .transpose()
        .map_err(db_error)?;
    let mut list = read_list(connection, repo, kinds, query, seed)?;
    let unmeasured = unmeasured(connection, &repo.library, &list.rows).map_err(db_error)?;
    drop(snapshot);
    // 读图片文件可能很慢，不能占着读事务。
    let deadline = std::time::Instant::now() + MEASURE_TIME;
    for (index, path) in unmeasured {
        if std::time::Instant::now() >= deadline {
            break;
        }
        list.rows[index].aspect =
            thumbnail_size(&path).map(|(width, height)| width as f32 / height as f32);
    }
    Ok(list)
}

fn read_list(
    connection: &Connection,
    repo: &RepositoryRecord,
    kinds: &Arc<AssetKinds>,
    query: &EntryQuery,
    seed: Option<u64>,
) -> Result<EntryList, String> {
    let mut whole = WholeFolders::load(connection, &repo.library, kinds).map_err(db_error)?;
    let only = members_of(connection, repo, query.collection_id.as_deref(), &mut whole)?;
    let folder = scope_folder(&query.condition);
    let listed = listed(
        connection,
        repo,
        kinds,
        &whole,
        &query.condition,
        only.as_ref(),
    )
    .map_err(db_error)?;
    let mut rows = listed.rows;
    // 手动次序是哪个地方的：合集的，或者条件限在的那个文件夹的。
    let folder_id = match only.is_none() && within_folder(&query.condition) {
        true => {
            folder_info::known_folder_id(connection, &repo.library, &folder).map_err(db_error)?
        }
        false => None,
    };
    let place = match &query.collection_id {
        Some(id) => Some(OrderPlace::collection(id)),
        None => {
            let id = folder_id.as_deref();
            id.map(|id| OrderPlace::folder(id, &folder, &whole))
        }
    };
    let sorts = DirectorySorts::load_for(
        connection,
        &repo.library,
        &query.sort,
        &rows,
        seed,
        place.as_ref(),
    )?;
    drop(place);
    let order = sorts.order(&rows);

    let members = order
        .iter()
        .enumerate()
        .filter_map(|(index, at)| Some((index, rows[*at].seed.take()?)))
        .collect();
    // 归组只用算，趁它算的时候查哪些有缩略图。
    let (grouped, pictured) = std::thread::scope(|scope| {
        let grouped = scope.spawn(|| {
            list_groups(
                members,
                |index| rows[order[index]].path.as_str(),
                listed.others,
                &whole,
            )
        });
        let pictured = pictured(connection, &repo.library, &rows);
        let grouped = grouped
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        (grouped, pictured)
    });
    let pictured = pictured.map_err(db_error)?;

    let revisions = revisions(connection, repo, kinds);
    let follows = sorts.follow_progress() || follows_progress(&query.condition);
    let mut list = EntryList {
        revision: revisions.content,
        progress_revision: revisions.progress.filter(|_| follows),
        seed: sorts.seed(),
        folder,
        groups: grouped.groups,
        ..EntryList::default()
    };
    list.rows.reserve(rows.len());
    for at in order {
        let row = &mut rows[at];
        let kind = row.kind.as_deref().map(|kind| {
            let known = list.kinds.iter().position(|known| known == kind);
            known.unwrap_or_else(|| {
                list.kinds.push(kind.to_string());
                list.kinds.len() - 1
            })
        });
        list.rows.push(EntryRow {
            pictured: pictured[at],
            asset_id: std::mem::take(&mut row.asset_id),
            path: std::mem::take(&mut row.path),
            kind,
            aspect: row.aspect.map(|aspect| aspect as f32),
            size_bytes: row.size_bytes,
            collected_at: std::mem::take(&mut row.collected_at),
            progress: row.progress,
            online: row.online,
            work_folder: row.work_folder.take(),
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
    Ok(list)
}

/// 合集里的素材编号，不是看合集时没有。它们里面藏在整件文件夹里的也要单独列。
pub(super) fn members_of(
    connection: &Connection,
    repo: &RepositoryRecord,
    collection_id: Option<&str>,
    whole: &mut WholeFolders,
) -> Result<Option<HashSet<String>>, String> {
    let Some(collection_id) = collection_id else {
        return Ok(None);
    };
    let members = collections::members(connection, &repo.library, collection_id)?;
    let (ids, paths): (HashSet<_>, Vec<_>) = members.into_iter().unzip();
    whole.set_apart(paths);
    Ok(Some(ids))
}

/// 条件里有没有用到播放和阅读进度。全文搜索不算：没有人拿它找进度。
fn follows_progress(condition: &Condition) -> bool {
    let mut follows = false;
    condition.each_field(&mut |leaf| {
        follows |= leaf.field.starts_with("progress.") || is_progress_key(&leaf.field);
    });
    follows
}

/// 补索引。补不上只记日志，照样整库看。
fn catch_up(connection: &Connection, repo: &RepositoryRecord, kinds: &Arc<AssetKinds>) {
    if let Err(error) = search_index::catch_up(connection, &repo.library, kinds) {
        search_index::log_failure("catchUpFailed", &repo.library, &error);
    }
}

/// 现在的版本；索引出错时当成说不准。
fn revisions(connection: &Connection, repo: &RepositoryRecord, kinds: &AssetKinds) -> Revisions {
    search_index::revisions(connection, kinds).unwrap_or_else(|error| {
        search_index::log_failure("revisionFailed", &repo.library, &error);
        Revisions::default()
    })
}

/// 命中的行，按路径排好。`members` 是合集里的素材，别的都算没命中。先用索引，用不了或者出错时整库逐条看。
fn listed(
    connection: &Connection,
    repo: &RepositoryRecord,
    kinds: &Arc<AssetKinds>,
    whole: &WholeFolders,
    condition: &Condition,
    members: Option<&HashSet<String>>,
) -> Result<Listed, rusqlite::Error> {
    let indexed = || -> Result<Option<Listed>, rusqlite::Error> {
        let Some(narrowed) = search_index::narrow_list(
            connection,
            repo,
            kinds,
            condition,
            members,
            whole.lead_ids(),
        )?
        else {
            return Ok(None);
        };
        let only = Some(narrowed.doubtful.as_slice());
        let (single, mut others) =
            judged(connection, repo, kinds, whole, condition, members, only)?;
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
        Err(error) => search_index::log_failure("listFailed", &repo.library, &error),
    }
    let (single, others) = judged(connection, repo, kinds, whole, condition, members, None)?;
    let rows = Merged::new(single).finish();
    Ok(Listed { rows, others })
}

/// 读出这些素材（`None` 是整个库）逐条判断。返回命中的行，和没命中但有组的。
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn judged(
    connection: &Connection,
    repo: &RepositoryRecord,
    kinds: &Arc<AssetKinds>,
    whole: &WholeFolders,
    condition: &Condition,
    members: Option<&HashSet<String>>,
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
        let listed = members.is_none_or(|members| members.contains(&item.asset.asset_id));
        if listed && candidates.verdict(condition, item) == Verdict::Yes {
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
    repo_id: &LibraryKey,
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

/// 不知道原图宽高、要量缩略图的行，和缩略图在哪。只挑排在最前的 [`MEASURED`] 张，十万张逐个读文件头要好几秒。
fn unmeasured(
    connection: &Connection,
    repo_id: &LibraryKey,
    rows: &[EntryRow],
) -> Result<Vec<(usize, String)>, rusqlite::Error> {
    let mut stored = connection.prepare_cached(
        "SELECT COALESCE(
           (SELECT thumbnail_path FROM entry_thumbnails
            WHERE repo_id = ?1 AND path = ?3 AND kind = 'file'),
           (SELECT thumbnail_path FROM assets WHERE asset_id = ?2))",
    )?;
    let unknown = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row.pictured && row.aspect.is_none())
        .take(MEASURED);
    let mut found = Vec::new();
    for (index, row) in unknown {
        let path = stored.query_row([repo_id.as_str(), &row.asset_id, &row.path], |found| {
            found.get::<_, Option<String>>(0)
        })?;
        found.extend(path.map(|path| (index, path)));
    }
    Ok(found)
}

/// 按编号取条目内容，次序和请求的一样。已经删掉的、藏在整件文件夹里面的不给。
pub(super) fn load_entries(
    state: &RepositoryState,
    request: EntryPageRequest,
) -> Result<EntryPage, String> {
    state.ensure_initialized()?;
    let repo = state.load_repository_record(&request.repo_id)?;
    let repo_id = &repo.library;
    let connection = state.open_repository_connection(&repo)?;
    let kinds = AssetKinds::load(state);
    let folder = normalize_directory_path(&request.folder)?;
    catch_up(&connection, &repo, &kinds);
    // 版本要在内容以前读：中途又改了的话版本是旧的，下一次还会发现。
    let revisions = revisions(&connection, &repo, &kinds);
    let mut whole = WholeFolders::load(&connection, repo_id, &kinds).map_err(db_error)?;
    if let Some(collection_id) = &request.collection_id {
        members_of(&connection, &repo, Some(collection_id), &mut whole)?;
    }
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
        folder: request.folder,
        revision: revisions.content,
        progress_revision: revisions.progress,
        entries,
    })
}
