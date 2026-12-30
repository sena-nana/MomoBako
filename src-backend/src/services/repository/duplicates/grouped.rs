//! 分好的组先留着。十万张分一次要好几秒，所以「一样的」那页要的组数只看留着的，没有就先不说，放在后台去分。
//!
//! 留着的还算不算数，先比一个便宜的版本号：搜索索引数着内容改过几次，再加看过几张、定过哪些。版本号变了不等于要重分
//! （改个标签也会变），把要比的东西都读一遍，真的不一样才分。图还没看完时每看一批都不一样，那时候隔一会儿才分一次，
//! 中间定过的、合成组的照样马上不列。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::{LazyLock, PoisonError};
use std::time::Instant;

use super::analysis;
use super::dismissed::Dismissed;
use super::near::group_similar;
use super::similar::{candidates, combined, Candidate};
use super::*;
use crate::services::repository::background::Working;
use crate::services::repository::search_index;

/// 这种活的名字，一个库同时只有一个线程在分。
const JOB: &str = "similar-groups";
/// 图没看完时，两次分组之间至少隔这么久；上一次分得久的，隔它的这么多倍。
const APART: Duration = Duration::from_secs(5);
const APART_TIMES: u32 = 10;

/// 一组：素材编号和分组时的内容，第一个最大。
pub(super) type Members = Vec<(String, String)>;

/// 一个库的一档。
#[derive(Clone)]
pub(super) struct Grouped {
    pub(super) groups: Arc<Vec<Members>>,
    /// 分的时候还有几张没看过，一共几张。
    pub(super) pending: usize,
    pub(super) total: usize,
    version: Option<Version>,
    /// 要比的东西的摘要。
    mark: u64,
    at: Instant,
    took: Duration,
}

/// 便宜的版本号。一样就是要比的东西一点没变。
#[derive(Clone, PartialEq)]
struct Version {
    content: String,
    /// 看过的行数和最后一行的编号：重看一张会换一行。
    looked: (i64, i64),
    covers: i64,
    pictureless: i64,
    dismissed: u64,
}

static GROUPED: LazyLock<Mutex<HashMap<(PathBuf, Closeness), Grouped>>> =
    LazyLock::new(Mutex::default);

fn kept() -> std::sync::MutexGuard<'static, HashMap<(PathBuf, Closeness), Grouped>> {
    GROUPED.lock().unwrap_or_else(PoisonError::into_inner)
}

fn place(repo: &RepositoryRecord, closeness: Closeness) -> (PathBuf, Closeness) {
    (PathBuf::from(&repo.summary.path), closeness)
}

/// 现在的版本号；索引还没补完、说不准时没有。
fn version(
    connection: &Connection,
    repo: &RepositoryRecord,
    kinds: &Arc<AssetKinds>,
    dismissed: &Dismissed,
) -> Option<Version> {
    let read = || -> Result<Option<Version>, rusqlite::Error> {
        search_index::catch_up(connection, &repo.library, kinds)?;
        let Some(content) = search_index::revisions(connection, kinds)?.content else {
            return Ok(None);
        };
        let looked = connection.query_row(
            "SELECT COUNT(*), COALESCE(MAX(rowid), 0) FROM analysis",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let count = |sql: &str| connection.query_row(sql, [&repo.library], |row| row.get(0));
        let mut hasher = DefaultHasher::new();
        dismissed.mark(&mut hasher);
        Ok(Some(Version {
            content,
            looked,
            covers: count(
                "SELECT COUNT(*) FROM entry_thumbnails WHERE repo_id = ?1 AND custom != 0",
            )?,
            pictureless: count(
                "SELECT COUNT(*) FROM assets
                 WHERE repo_id = ?1 AND thumbnail_path IS NULL AND status != 'deleted'",
            )?,
            dismissed: hasher.finish(),
        }))
    };
    read().unwrap_or_else(|error| {
        search_index::log_failure("revisionFailed", &repo.library, &error);
        None
    })
}

/// 留着的还算数时交回来，不读指纹。
pub(super) fn ready(
    connection: &Connection,
    repo: &RepositoryRecord,
    kinds: &Arc<AssetKinds>,
    closeness: Closeness,
) -> Result<Option<Grouped>, String> {
    let known = kept().get(&place(repo, closeness)).cloned();
    let Some(known) = known.filter(|known| known.version.is_some()) else {
        return Ok(None);
    };
    let dismissed = Dismissed::load(connection, &repo.library, DuplicateKind::Similar)?;
    Ok((version(connection, repo, kinds, &dismissed) == known.version).then_some(known))
}

/// 现在有哪几组：没变就用留着的，变了重分。图还没看完时刚分过的先用着。
pub(super) fn groups(
    connection: &Connection,
    repo: &RepositoryRecord,
    kinds: &Arc<AssetKinds>,
    closeness: Closeness,
) -> Result<Grouped, String> {
    let place = place(repo, closeness);
    let dismissed = Dismissed::load(connection, &repo.library, DuplicateKind::Similar)?;
    // 先看版本号再读内容：中间又变了的，下次版本号对不上会再看一遍。
    let version = version(connection, repo, kinds, &dismissed);
    let known = kept().get(&place).cloned();
    if let Some(known) = known.clone() {
        if version.is_some() && known.version == version {
            return Ok(known);
        }
    }
    let combined = combined(connection, &repo.library).map_err(db_error)?;
    if let Some(mut known) = known.clone().filter(Grouped::is_recent) {
        let (pending, total) = analysis::count(connection, repo).map_err(db_error)?;
        if pending > 0 {
            let still = known.groups.iter().cloned();
            let still = still.filter_map(|group| to_ask(group, &combined, &dismissed));
            known.groups = Arc::new(still.collect());
            (known.pending, known.total) = (pending, total);
            return Ok(known);
        }
    }
    let (looked, total) = analysis::load(connection, repo).map_err(db_error)?;
    let pending = total - looked.len();
    let pictures = candidates(connection, repo, looked)?;
    let mark = mark_of(&pictures, &dismissed, &combined);
    let began = Instant::now();
    let same = known.filter(|known| known.mark == mark);
    let (groups, took) = match same {
        Some(known) => (known.groups, known.took),
        None => {
            let groups = Arc::new(group_up(pictures, closeness, &combined, &dismissed));
            (groups, began.elapsed())
        }
    };
    let grouped = Grouped {
        groups,
        pending,
        total,
        version,
        mark,
        at: Instant::now(),
        took,
    };
    kept().insert(place, grouped.clone());
    Ok(grouped)
}

impl Grouped {
    fn is_recent(&self) -> bool {
        self.at.elapsed() < APART.max(self.took * APART_TIMES)
    }
}

/// 在后台分好，等下一次问。已经在分、图没看完又刚分过、或者有操作要独占这个库时什么也不做。
pub(super) fn start(
    connection: &Connection,
    repo: &RepositoryRecord,
    kinds: &Arc<AssetKinds>,
    closeness: Closeness,
    pending: usize,
) {
    let recent = kept()
        .get(&place(repo, closeness))
        .is_some_and(Grouped::is_recent);
    if pending > 0 && recent {
        return;
    }
    let Some(path) = connection.path().filter(|path| !path.is_empty()) else {
        return;
    };
    let Some(working) = Working::claim(Path::new(path), JOB) else {
        return;
    };
    let (repo, kinds) = (repo.clone(), kinds.clone());
    working.spawn(move |working| {
        let work = || -> Result<(), String> {
            // 库可能刚被移走，不能顺手建一个空的。
            let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE;
            let connection =
                Connection::open_with_flags(&working.database, flags).map_err(db_error)?;
            configure_repository_connection(&connection).map_err(db_error)?;
            groups(&connection, &repo, &kinds, closeness).map(|_| ())
        };
        if let Err(error) = work() {
            crate::app_log!(
                "warn",
                "repository.duplicates",
                "groupFailed",
                "后台没能把看着像的分好，下次问时再分。",
                serde_json::json!({ "repoId": repo.library.repo_id(), "error": error })
            );
        }
    });
}

fn mark_of(
    pictures: &[Candidate],
    dismissed: &Dismissed,
    combined: &BTreeMap<String, String>,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    for picture in pictures {
        (&picture.asset_id, &picture.content_key).hash(&mut hasher);
    }
    dismissed.mark(&mut hasher);
    combined.hash(&mut hasher);
    hasher.finish()
}

fn group_up(
    pictures: Vec<Candidate>,
    closeness: Closeness,
    combined: &BTreeMap<String, String>,
    dismissed: &Dismissed,
) -> Vec<Members> {
    let (names, prints): (Members, Vec<_>) = pictures
        .into_iter()
        .map(|picture| ((picture.asset_id, picture.content_key), picture.fingerprint))
        .unzip();
    let members =
        |group: &[usize]| -> Members { group.iter().map(|at| names[*at].clone()).collect() };
    let settled = |group: &[usize]| to_ask(members(group), combined, dismissed).is_none();
    let found = group_similar(&prints, closeness, settled, || false).unwrap_or_default();
    found
        .iter()
        .filter_map(|group| to_ask(members(group), combined, dismissed))
        .collect()
}

/// 还要问用户的一组：第一张，和跟它还没定过的。都合在一起、或者定过「不是一回事」了就没有。
///
/// 画出来的几张会一起处理，所以定过的不列：和第一张定过的不要，剩下的几张自己之间定过的也不同时列，
/// 等先列的处理完再轮到。
fn to_ask(
    group: Members,
    combined: &BTreeMap<String, String>,
    dismissed: &Dismissed,
) -> Option<Members> {
    let settled = |(one, one_content): &(String, String), (two, two_content): &(String, String)| {
        let together = combined.get(one);
        (together.is_some() && combined.get(two) == together)
            || dismissed.settles_pair((one, one_content), (two, two_content))
    };
    // 十万张里定过的没几张，别的不用两两比。
    let (mut asked, mut touched) = (Members::new(), Members::new());
    for member in group {
        let touchy = combined.contains_key(&member.0) || dismissed.touches(&member.0);
        if touchy {
            if touched.iter().any(|known| settled(known, &member)) {
                continue;
            }
            touched.push(member.clone());
        }
        asked.push(member);
    }
    (asked.len() > 1).then_some(asked)
}
