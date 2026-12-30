//! 定过「都留着」「不是一回事」的：两两一对记着，连同当时各是什么内容。
//!
//! 一组里每一对都定过才不出现，后来多了一份、其中一份换了内容，整组又会出来问一遍。

use super::analysis::CONTENT_KEY;
use super::*;
use crate::services::repository::operation::{Named, RecordKind, Row, Site};

impl DuplicateKind {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Same => "same",
            Self::Similar => "similar",
        }
    }
}

/// 一件素材和排在它后面的哪些定过，`id` 是 `<same|similar>/<素材编号>`，内容是另一件的编号 → 当时两件的内容。
pub(in super::super) static DISMISSED: RecordKind = RecordKind {
    name: "dismissed",
    // 各对互不相干，后来没了的一对跳过。
    sparse: true,
    read: |site, connection, id| {
        let (kind, asset_id) = split(id)?;
        connection
            .prepare_cached(
                "SELECT asset_b, content_key FROM duplicate_dismissed
                 WHERE repo_id = ?1 AND kind = ?2 AND asset_a = ?3",
            )
            .and_then(|mut statement| {
                statement
                    .query_map(params![site.library(), kind, asset_id], |row| {
                        Ok((row.get(0)?, row.get::<_, String>(1)?.into()))
                    })?
                    .collect::<Result<Row, _>>()
            })
            .map(Some)
            .map_err(db_error)
    },
    write,
    named: |_, connection, id, _| Named::asset(connection, split(id)?.1),
};

fn split(id: &str) -> Result<(&str, &str), String> {
    id.split_once('/')
        .ok_or_else(|| format!("操作记录里少了素材编号：{id}"))
}

/// 只写变了的几对。
fn write(
    site: &Site<'_>,
    tx: &Transaction<'_>,
    id: &str,
    before: Option<&Row>,
    after: Option<&Row>,
) -> Result<(), String> {
    let (kind, asset_id) = split(id)?;
    let none = Row::new();
    let (before, after) = (before.unwrap_or(&none), after.unwrap_or(&none));
    for other in before.keys().filter(|other| !after.contains_key(*other)) {
        tx.prepare_cached(
            "DELETE FROM duplicate_dismissed
             WHERE repo_id = ?1 AND kind = ?2 AND asset_a = ?3 AND asset_b = ?4",
        )
        .and_then(|mut statement| statement.execute(params![site.library(), kind, asset_id, other]))
        .map_err(db_error)?;
    }
    for (other, content) in after {
        if before.get(other) == Some(content) {
            continue;
        }
        tx.prepare_cached(
            "INSERT INTO duplicate_dismissed (repo_id, kind, asset_a, asset_b, content_key)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(repo_id, kind, asset_a, asset_b)
             DO UPDATE SET content_key = excluded.content_key",
        )
        .and_then(|mut statement| {
            let content = content.as_str().unwrap_or_default();
            statement.execute(params![site.library(), kind, asset_id, other, content])
        })
        .map_err(db_error)?;
    }
    Ok(())
}

/// 一对的内容，次序和编号的一样。
fn pair_key(a: &str, b: &str) -> String {
    format!("{a}|{b}")
}

/// 一种重复里定过的全部。
pub(super) struct Dismissed {
    /// 一对里编号在前的，到在后的和当时的内容。
    pairs: HashMap<String, HashMap<String, String>>,
    /// 定过的里面有它的。
    members: HashSet<String>,
}

impl Dismissed {
    pub(super) fn load(
        connection: &Connection,
        repo_id: &LibraryKey,
        kind: DuplicateKind,
    ) -> Result<Self, String> {
        let mut pairs = HashMap::<_, HashMap<_, _>>::new();
        let mut read = || {
            let mut statement = connection.prepare_cached(
                "SELECT asset_a, asset_b, content_key FROM duplicate_dismissed
                 WHERE repo_id = ?1 AND kind = ?2",
            )?;
            let mut rows = statement.query(params![repo_id, kind.as_str()])?;
            while let Some(row) = rows.next()? {
                pairs
                    .entry(row.get(0)?)
                    .or_default()
                    .insert(row.get(1)?, row.get(2)?);
            }
            Ok(())
        };
        read().map_err(db_error)?;
        let members = pairs.iter();
        let members = members.flat_map(|(a, others)| others.keys().chain([a]));
        let members = members.cloned().collect();
        Ok(Self { pairs, members })
    }

    /// 这几件（编号和内容）是不是每一对都定过，而且内容都没变。
    pub(super) fn settles(&self, members: &[(&str, &str)]) -> bool {
        if self.pairs.is_empty() {
            return false;
        }
        let mut members = members.to_vec();
        members.sort_unstable();
        members.iter().enumerate().all(|(at, (a, content))| {
            let later = &members[at + 1..];
            let known = self.pairs.get(*a);
            later.is_empty()
                || known.is_some_and(|known| {
                    later.iter().all(|(b, other)| {
                        known
                            .get(*b)
                            .is_some_and(|then| *then == pair_key(content, other))
                    })
                })
        })
    }

    /// 这一对（编号和内容）是不是定过，而且内容都没变。
    pub(super) fn settles_pair(&self, one: (&str, &str), two: (&str, &str)) -> bool {
        self.settles(&[one, two])
    }

    /// 有没有哪一对定过的里面有它。
    pub(super) fn touches(&self, asset_id: &str) -> bool {
        self.members.contains(asset_id)
    }

    /// 定过的变了这个就变。
    pub(super) fn mark(&self, hasher: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        let mut pairs: Vec<_> = self
            .pairs
            .iter()
            .flat_map(|(a, others)| others.iter().map(move |(b, content)| (a, b, content)))
            .collect();
        pairs.sort_unstable();
        pairs.hash(hasher);
    }
}

impl RepositoryState {
    /// 用户看到的这几件都留着，以后不再列在一起。交回登记的编号，早就定过的没有。
    pub fn keep_all_duplicates(&self, request: KeepAllRequest) -> Result<Option<String>, String> {
        self.ensure_initialized()?;
        // 按编号排好了，一对里谁在前面是定的。
        let asset_ids: Vec<_> = request.seen.keys().cloned().collect();
        if asset_ids.len() < 2 {
            return Err("至少要两件才能说都留着".to_string());
        }
        let count = asset_ids.len();
        let sentence = match request.kind {
            DuplicateKind::Same => format!("一样的 {count} 份都留着"),
            DuplicateKind::Similar => format!("看着像的 {count} 张不是一回事"),
        };
        let origin = self.desktop_origin();
        let kind = OperationKind::Duplicate;
        let mut operation = Operation::begin(self, &request.repo_id, origin, kind, move |_| {
            sentence.clone()
        })?;
        operation.change_records(|tx, touched| {
            let library = touched.site().library();
            as_seen(tx, library, &request.seen)?;
            let contents: Vec<_> = request.seen.values().collect();
            for (at, (asset_id, content)) in asset_ids.iter().zip(&contents).enumerate() {
                let id = format!("{}/{asset_id}", request.kind.as_str());
                let others = asset_ids.iter().zip(&contents).skip(at + 1);
                let pairs: Row = others
                    .map(|(other, theirs)| (other.clone(), pair_key(content, theirs).into()))
                    .collect();
                if pairs.is_empty() {
                    continue;
                }
                touched.touch(tx, &DISMISSED, &id)?;
                let known = (DISMISSED.read)(touched.site(), tx, &id)?.unwrap_or_default();
                let mut wanted = known.clone();
                wanted.extend(pairs);
                (DISMISSED.write)(touched.site(), tx, &id, Some(&known), Some(&wanted))?;
            }
            Ok(())
        })?;
        operation.finish(None)
    }
}

/// 用户看到的这几件现在还是列出来时的样子。有一件换过、没了就报错，说得出是哪一件。
pub(super) fn as_seen(
    connection: &Connection,
    repo_id: &LibraryKey,
    seen: &BTreeMap<String, String>,
) -> Result<(), String> {
    for (asset_id, content) in seen {
        if content_of(connection, repo_id, asset_id)? != *content {
            let path: String = connection
                .query_row(
                    "SELECT path FROM assets WHERE asset_id = ?1",
                    [asset_id],
                    |row| row.get(0),
                )
                .map_err(db_error)?;
            return Err(format!("「{path}」列出来以后又改过，这几件都没有动"));
        }
    }
    Ok(())
}

/// 一件素材现在的内容，见 [`CONTENT_KEY`]。回收站里的、没有了的报错。
pub(super) fn content_of(
    connection: &Connection,
    repo_id: &LibraryKey,
    asset_id: &str,
) -> Result<String, String> {
    connection
        .prepare_cached(&format!(
            "SELECT {CONTENT_KEY} FROM assets
             WHERE repo_id = ?1 AND asset_id = ?2 AND status != 'deleted'"
        ))
        .and_then(|mut statement| {
            statement
                .query_row(params![repo_id, asset_id], |row| row.get(0))
                .optional()
        })
        .map_err(db_error)?
        .ok_or_else(|| "素材已经不在资源库里".to_string())
}
