//! 内容一样的：大小和内容哈希都一样、不在回收站里的素材分成组。

use super::analysis::{self, MAIN_PLACE};
use super::dismissed::Dismissed;
use super::merge::managed_by;
use super::part_of::Sets;
use super::picture::{describe, Described};
use super::*;

const RATING: &str = "rating";

/// 每组的素材编号挨在一起。
///
/// 只认真的内容哈希：线上条目和还没算过内容的来源用别的写法。空文件都长一个样，不算。
fn same_sql() -> String {
    format!(
        "SELECT hash, size_bytes, asset_id FROM assets
         WHERE repo_id = ?1 AND hash LIKE 'sha256:%' AND size_bytes > 0
           AND status != 'deleted' AND is_virtual = 0 AND {MAIN_PLACE}
         ORDER BY hash, size_bytes"
    )
}

impl RepositoryState {
    /// 不看这个资源库了：读引用的停下，记着的清掉。
    pub fn forget_references(&self, repo_id: &str) {
        references::forget(repo_id);
    }

    /// 内容一样的有哪几组，占得多的在前。定过「都留着」的不在里面。
    pub fn list_same(&self, repo_id: &str) -> Result<SameFiles, String> {
        self.ensure_initialized()?;
        let repo = self.load_repository_record(repo_id)?;
        let connection = self.open_repository_connection(&repo)?;
        let found = same_content(&connection, &repo.library).map_err(db_error)?;
        let dismissed = Dismissed::load(&connection, &repo.library, DuplicateKind::Same)?;
        let found = found.into_iter();
        let found: Vec<_> = found
            .filter(|(key, ids)| {
                let members: Vec<_> = ids.iter().map(|id| (id.as_str(), key.as_str())).collect();
                !dismissed.settles(&members)
            })
            .collect();
        let ids: Vec<_> = found.iter().flat_map(|(_, ids)| ids.clone()).collect();
        let mut described = describe(self, &repo, &connection, &ids)?;
        let mut collections = collections_of(&connection, &repo.library, &ids).map_err(db_error)?;
        let root = Path::new(&repo.summary.path);
        let mut same = SameFiles {
            managed_by: managed_by(&repo),
            ..SameFiles::default()
        };
        let mut freed = Vec::with_capacity(found.len());
        for (key, ids) in found {
            let copies = ids.iter().filter_map(|id| described.remove(id)).collect();
            if let Some((mut group, files)) = arrange_copies(key, copies, root) {
                for copy in &mut group.copies {
                    let mine = collections.remove(&copy.picture.asset_id);
                    copy.collections = mine.unwrap_or_default();
                }
                same.groups.push(group);
                freed.push(files as i64 - 1);
            }
        }
        let kinds = AssetKinds::load(self);
        if !same.groups.is_empty() {
            let copies = same.groups.iter().flat_map(|group| &group.copies);
            let paths: Vec<_> = copies.map(|copy| copy.picture.path.as_str()).collect();
            let sets = Sets::load(self, &repo, &connection, &kinds, &paths).map_err(db_error)?;
            same.reading = !sets.complete;
            same.unseen = sets.unseen.clone();
            for (group, files) in same.groups.iter_mut().zip(freed) {
                sets.mark(group.copies.iter_mut().map(|copy| &mut copy.picture));
                // 会拆散别的东西的由用户逐组定，不算在全部并好里；有没看全的时哪一组都说不准。
                if same.unseen.is_none() && group.torn_from(&group.kept).is_none() {
                    same.freeable += group.size_bytes * files;
                }
            }
        }
        same.groups.sort_by(|one, two| {
            let taken = |group: &SameGroup| group.size_bytes * group.copies.len() as i64;
            (taken(two).cmp(&taken(one))).then_with(|| one.key.cmp(&two.key))
        });
        analysis::start(&connection, &repo, false);
        match grouped::ready(&connection, &repo, &kinds, Closeness::Very)? {
            Some(known) => {
                same.similar_count = Some(known.groups.len());
                same.similar_pending = known.pending;
            }
            None => {
                let (pending, _) = analysis::count(&connection, &repo).map_err(db_error)?;
                same.similar_pending = pending;
                grouped::start(&connection, &repo, &kinds, Closeness::Very, pending);
            }
        }
        Ok(same)
    }
}

/// 这些素材各在哪几个合集里，按合集的次序。
fn collections_of(
    connection: &Connection,
    repo_id: &LibraryKey,
    asset_ids: &[String],
) -> Result<HashMap<String, Vec<CollectionName>>, rusqlite::Error> {
    let mut found = HashMap::<_, Vec<_>>::new();
    let mut statement = connection.prepare(
        "SELECT placements.asset_id, collections.collection_id, collections.name FROM placements
         JOIN collections ON collections.collection_id = placements.container_id
         WHERE placements.repo_id = ?1 AND placements.container_kind = 'collection'
           AND placements.asset_id IN (SELECT value FROM json_each(?2))
         ORDER BY collections.sort_order, collections.name",
    )?;
    let ids = serde_json::json!(asset_ids).to_string();
    let mut rows = statement.query(params![repo_id, ids])?;
    while let Some(row) = rows.next()? {
        let name = CollectionName {
            collection_id: row.get(1)?,
            name: row.get(2)?,
        };
        found
            .entry(row.get::<_, String>(0)?)
            .or_default()
            .push(name);
    }
    Ok(found)
}

/// 有两份以上的内容，和它们的素材编号。
fn same_content(
    connection: &Connection,
    repo_id: &LibraryKey,
) -> Result<Vec<(String, Vec<String>)>, rusqlite::Error> {
    let mut statement = connection.prepare(&same_sql())?;
    let rows = statement.query_map(params![repo_id, SHARED_BY_SOURCE], |row| {
        Ok(((row.get(0)?, row.get(1)?), row.get(2)?))
    })?;
    let mut groups: Vec<((String, i64), Vec<String>)> = Vec::new();
    for row in rows {
        let (content, asset_id): ((String, i64), String) = row?;
        match groups.last_mut() {
            Some((last, ids)) if *last == content => ids.push(asset_id),
            _ => {
                // 只有一份的不留，十万件里绝大多数是这样。
                groups.pop_if(|(_, ids)| ids.len() < 2);
                groups.push((content, vec![asset_id]));
            }
        }
    }
    groups.pop_if(|(_, ids)| ids.len() < 2);
    Ok(groups
        .into_iter()
        .map(|((hash, size), ids)| (format!("{hash}:{size}"), ids))
        .collect())
}

/// 这个位置是不是经过符号链接才到的：它自己是链接，或者路上有一层文件夹是。指着的真文件在别处，不是另一份。
pub(super) fn is_reached_by_link(root: &Path, path: &str) -> bool {
    let ends = path.match_indices('/').map(|(at, _)| at);
    ends.chain([path.len()]).any(|end| {
        fs::symlink_metadata(root.join(&path[..end])).is_ok_and(|info| info.is_symlink())
    })
}

/// 谁该留下：最早收的，一样早的取路径最短的。时间的写法不一定一样（时区、小数位数），认得出的按真的先后比。
pub(super) fn collected_order(
    added: &str,
    path: &str,
) -> (bool, Option<OffsetDateTime>, usize, String) {
    let moment = OffsetDateTime::parse(added, &Rfc3339).ok();
    let length = path.chars().count();
    (moment.is_none(), moment, length, path.to_string())
}

/// 排好一组，要留的排第一，另外交回磁盘上其实有几个文件。
fn arrange_copies(key: String, copies: Vec<Described>, root: &Path) -> Option<(SameGroup, usize)> {
    let mut copies: Vec<_> = copies
        .into_iter()
        .filter(|copy| !is_reached_by_link(root, &copy.picture.path))
        .map(|copy| {
            let added = copy.added_at().to_string();
            let rating = copy.metadata.get(RATING).and_then(|value| value.as_f64());
            // 读不出是哪个文件的（刚被移走）当成单独的一个。
            let file = disk_file_of(&root.join(&copy.picture.path));
            (copy.picture, added, rating, file)
        })
        .collect();
    copies.sort_by_cached_key(|(picture, added, ..)| collected_order(added, &picture.path));
    let (kept, added, ..) = copies.first().filter(|_| copies.len() > 1)?;
    let moment = |added: &str| OffsetDateTime::parse(added, &Rfc3339).ok();
    let mut others = copies[1..].iter().map(|(_, other, ..)| moment(other));
    let first = moment(added);
    let kept_is_earliest =
        first.is_some() && others.all(|other| other.is_some_and(|other| first < Some(other)));
    let (kept, size_bytes) = (kept.asset_id.clone(), kept.size_bytes);
    let mut numbers = HashMap::new();
    let mut files = 0;
    let copies = copies
        .into_iter()
        .map(|(picture, added, rating, file)| {
            let known = file.and_then(|file| numbers.get(&file).copied());
            let disk_file = known.unwrap_or_else(|| {
                numbers.extend(file.map(|file| (file, files)));
                files += 1;
                files - 1
            });
            SameCopy {
                picture,
                disk_file,
                added_at: Some(added),
                rating,
                collections: Vec::new(),
            }
        })
        .collect();
    let group = SameGroup {
        key,
        size_bytes,
        kept,
        kept_is_earliest,
        copies,
    };
    Some((group, files))
}
