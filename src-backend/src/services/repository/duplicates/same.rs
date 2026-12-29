//! 内容一样的：大小和内容哈希都一样、不在回收站里的素材分成组。

use super::picture::{describe, Described};
use super::*;

/// 收进资源库的时间。来源或导入时写明的优先于登记的时间。
const ADDED_AT: &str = "addedToLibraryAt";
const RATING: &str = "rating";

/// 每组的素材编号挨在一起。
///
/// 只认真的内容哈希：线上条目和还没算过内容的来源用别的写法。空文件都长一个样，不算。挂载的来源把一件素材列在几个
/// 文件夹里的，磁盘上只有一个文件，只看主要的那处。
const SAME_SQL: &str = r#"
    SELECT hash, size_bytes, asset_id FROM assets
    WHERE repo_id = ?1 AND hash LIKE 'sha256:%' AND size_bytes > 0
      AND status != 'deleted' AND is_virtual = 0
      AND NOT EXISTS (
        SELECT 1 FROM asset_alias_members member
        JOIN asset_alias_groups shared ON shared.alias_group_id = member.alias_group_id
        WHERE member.repo_id = assets.repo_id AND member.asset_id = assets.asset_id
          AND member.role = 'alias' AND shared.source = ?2
      )
    ORDER BY hash, size_bytes
"#;

impl RepositoryState {
    /// 内容一样的有哪几组，占得多的在前。
    pub fn list_same(&self, repo_id: &str) -> Result<SameFiles, String> {
        self.ensure_initialized()?;
        let repo = self.load_repository_record(repo_id)?;
        let connection = self.open_repository_connection(&repo)?;
        let found = same_content(&connection, &repo.library).map_err(db_error)?;
        let ids: Vec<_> = found.iter().flat_map(|(_, ids)| ids.clone()).collect();
        let mut described = describe(self, &repo, &connection, &ids)?;
        let root = Path::new(&repo.summary.path);
        let mut same = SameFiles::default();
        for (key, ids) in found {
            let copies = ids.iter().filter_map(|id| described.remove(id)).collect();
            if let Some((group, files)) = arrange_copies(key, copies, root) {
                same.freeable += group.size_bytes * (files as i64 - 1);
                same.groups.push(group);
            }
        }
        same.groups.sort_by(|one, two| {
            let taken = |group: &SameGroup| group.size_bytes * group.copies.len() as i64;
            (taken(two).cmp(&taken(one))).then_with(|| one.key.cmp(&two.key))
        });
        Ok(same)
    }
}

/// 有两份以上的内容，和它们的素材编号。
fn same_content(
    connection: &Connection,
    repo_id: &LibraryKey,
) -> Result<Vec<(String, Vec<String>)>, rusqlite::Error> {
    let mut statement = connection.prepare(SAME_SQL)?;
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

/// 排好一组，要留的排第一，另外交回磁盘上其实有几个文件。
fn arrange_copies(key: String, copies: Vec<Described>, root: &Path) -> Option<(SameGroup, usize)> {
    let mut copies: Vec<_> = copies
        .into_iter()
        .map(|copy| {
            let stated = copy.metadata.get(ADDED_AT).and_then(|value| value.as_str());
            let added = stated.unwrap_or(&copy.created_at).to_string();
            let rating = copy.metadata.get(RATING).and_then(|value| value.as_f64());
            // 读不出是哪个文件的（刚被移走）当成单独的一个。
            let file = disk_file_of(&root.join(&copy.picture.path));
            (copy.picture, added, rating, file)
        })
        .collect();
    // 时间的写法不一定一样（时区、小数位数），认得出的按真的先后比。
    copies.sort_by_cached_key(|(picture, added, ..)| {
        let moment = OffsetDateTime::parse(added, &Rfc3339).ok();
        let length = picture.path.chars().count();
        (moment.is_none(), moment, length, picture.path.clone())
    });
    let (kept, _, _, kept_file) = copies.first().filter(|_| copies.len() > 1)?;
    let (kept, kept_file, size_bytes) = (kept.asset_id.clone(), *kept_file, kept.size_bytes);
    let known: Vec<_> = copies.iter().filter_map(|(.., file)| *file).collect();
    let files = copies.len() - known.len() + known.iter().collect::<HashSet<_>>().len();
    let copies = copies
        .into_iter()
        .map(|(picture, added, rating, file)| SameCopy {
            same_file: picture.asset_id != kept && file.is_some() && file == kept_file,
            picture,
            added_at: Some(added),
            rating,
        })
        .collect();
    let group = SameGroup {
        key,
        size_bytes,
        kept,
        copies,
    };
    Some((group, files))
}
