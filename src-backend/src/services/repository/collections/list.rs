//! 读合集：清单、件数和缩略图，一批素材各在哪几个合集里。

use super::*;

/// 一个合集最多给几张缩略图。
const SAMPLES: usize = 3;

/// 全部合集，按显示的次序：每个后面跟着它里面的。
pub(in super::super) fn list_collections(
    state: &RepositoryState,
    repo_id: &str,
) -> Result<Vec<Collection>, String> {
    let (repo, connection) = open_repository(state, repo_id)?;
    let mut collections = load_collections(&connection, &repo.library)?;
    attach_samples(state, &repo, &connection, &mut collections)?;
    Ok(collections)
}

/// 全部合集，还没有缩略图。
pub(super) fn load_collections(
    connection: &Connection,
    library: &LibraryKey,
) -> Result<Vec<Collection>, String> {
    let rows = connection
        .prepare_cached(
            "SELECT collection_id, parent_id, name, icon, color, note, manual_order, sort_order,
                    (SELECT COUNT(*) FROM placements p JOIN assets a ON a.asset_id = p.asset_id
                     WHERE p.repo_id = c.repo_id AND p.container_kind = 'collection'
                       AND p.container_id = c.collection_id AND a.status != 'deleted')
             FROM collections c WHERE repo_id = ?1 ORDER BY sort_order, created_at, collection_id",
        )
        .and_then(|mut statement| {
            statement
                .query_map([library], |row| {
                    Ok(Collection {
                        collection_id: row.get(0)?,
                        parent_id: row.get(1)?,
                        name: row.get(2)?,
                        icon: row.get(3)?,
                        color: row.get(4)?,
                        note: row.get(5)?,
                        manual_order: row.get(6)?,
                        sort_order: row.get(7)?,
                        count: row.get::<_, u32>(8)? as usize,
                        samples: Vec::new(),
                    })
                })?
                .collect::<Result<Vec<_>, _>>()
        })
        .map_err(db_error)?;
    let known = rows.iter().map(|row| row.collection_id.clone());
    let known = known.collect::<HashSet<_>>();
    let mut inside = HashMap::<Option<String>, Vec<Collection>>::new();
    for row in rows {
        // 上级不在了的放到最外层，不能看不见。
        let parent = row.parent_id.clone().filter(|id| known.contains(id));
        inside.entry(parent).or_default().push(row);
    }
    let mut waiting = inside.remove(&None).unwrap_or_default();
    waiting.reverse();
    let mut listed = Vec::with_capacity(known.len());
    while let Some(collection) = waiting.pop() {
        let children = inside.remove(&Some(collection.collection_id.clone()));
        waiting.extend(children.into_iter().flatten().rev());
        listed.push(collection);
    }
    Ok(listed)
}

/// 每个合集排在最前的几张缩略图。
fn attach_samples(
    state: &RepositoryState,
    repo: &RepositoryRecord,
    connection: &Connection,
    collections: &mut [Collection],
) -> Result<(), String> {
    let members = connection
        .prepare_cached(
            "SELECT container_id, path FROM (
               SELECT p.container_id, a.path, ROW_NUMBER() OVER (
                 PARTITION BY p.container_id ORDER BY p.rank IS NULL, p.rank, p.added_at, a.asset_id
               ) AS place
               FROM placements p JOIN assets a ON a.asset_id = p.asset_id
               WHERE p.repo_id = ?1 AND p.container_kind = 'collection' AND a.status != 'deleted'
                 AND (a.thumbnail_path IS NOT NULL OR EXISTS (
                   SELECT 1 FROM entry_thumbnails t
                   WHERE t.repo_id = a.repo_id AND t.path = a.path AND t.kind = 'file'))
             ) WHERE place <= ?2 ORDER BY container_id, place",
        )
        .and_then(|mut statement| {
            statement
                .query_map(params![repo.library, SAMPLES as i64], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()
        })
        .map_err(db_error)?;
    let paths = members.iter().map(|(_, path)| path.clone());
    let paths = paths.collect::<Vec<_>>();
    let pictures = file_thumbnails(state, repo, connection, &paths)?;
    let mut samples = HashMap::<String, Vec<String>>::new();
    for (collection_id, path) in members {
        if let Some((picture, _)) = pictures.get(&path) {
            samples
                .entry(collection_id)
                .or_default()
                .push(picture.clone());
        }
    }
    for collection in collections {
        collection.samples = samples
            .remove(&collection.collection_id)
            .unwrap_or_default();
    }
    Ok(())
}

/// 这批素材在哪几个合集里，各有几件。一件也没有的合集不给。
pub(in super::super) fn asset_collections(
    state: &RepositoryState,
    request: AssetCollectionsRequest,
) -> Result<Vec<AssetCollection>, String> {
    let (repo, connection) = open_repository(state, &request.repo_id)?;
    let ids = serde_json::to_string(&request.asset_ids).map_err(json_error)?;
    let counts = connection
        .prepare_cached(
            "SELECT container_id, COUNT(*) FROM placements
             WHERE repo_id = ?1 AND container_kind = 'collection'
               AND asset_id IN (SELECT value FROM json_each(?2))
             GROUP BY container_id ORDER BY container_id",
        )
        .and_then(|mut statement| {
            statement
                .query_map(params![repo.library, ids], |row| {
                    Ok(AssetCollection {
                        collection_id: row.get(0)?,
                        count: row.get::<_, u32>(1)? as usize,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()
        });
    counts.map_err(db_error)
}

/// 合集里的素材，编号 → 路径。合集不在了时出错，不能当成空的。
pub(in super::super) fn members(
    connection: &Connection,
    library: &LibraryKey,
    collection_id: &str,
) -> Result<HashMap<String, String>, String> {
    if !exists(
        connection,
        "SELECT 1 FROM collections WHERE repo_id = ?1 AND collection_id = ?2",
        &[&library, &collection_id],
    )? {
        return Err("合集已经不在了".to_string());
    }
    connection
        .prepare_cached(
            "SELECT p.asset_id, a.path FROM placements p JOIN assets a ON a.asset_id = p.asset_id
             WHERE p.repo_id = ?1 AND p.container_kind = 'collection' AND p.container_id = ?2",
        )
        .and_then(|mut statement| {
            statement
                .query_map(params![library, collection_id], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?
                .collect()
        })
        .map_err(db_error)
}

/// 排次序的一个地方，和哪些素材算在这里。
pub(in super::super) struct OrderPlace<'p> {
    pub(super) container: Container<'p>,
    /// 文件夹里只排直接放着的；合集里的都算。
    pub(super) folder: Option<DirectlyIn<'p>>,
}

impl<'p> OrderPlace<'p> {
    pub(in super::super) fn collection(id: &'p str) -> Self {
        Self {
            container: Container::collection(id),
            folder: None,
        }
    }

    /// `directory` 是编号为 `id` 的文件夹现在的路径。
    pub(in super::super) fn folder(
        id: &'p str,
        directory: &'p str,
        whole: &'p WholeFolders,
    ) -> Self {
        Self {
            container: Container::folder(id),
            folder: Some(whole.directly_in(directory)),
        }
    }

    /// 这条路径上的素材归不归这里排。
    pub(super) fn holds(&self, path: &str) -> bool {
        let mut folder = self.folder.iter();
        folder.all(|folder| folder.holds(path))
    }
}

/// 这里排过次序的素材，按次序：编号和路径。搬进下一层的不算，搬回来还在原处。
pub(in super::super) fn places(
    connection: &Connection,
    library: &LibraryKey,
    place: &OrderPlace<'_>,
) -> Result<Vec<(String, String)>, rusqlite::Error> {
    let container = &place.container;
    let mut placed = connection
        .prepare_cached(
            "SELECT p.asset_id, a.path FROM placements p JOIN assets a ON a.asset_id = p.asset_id
             WHERE p.repo_id = ?1 AND p.container_kind = ?2 AND p.container_id = ?3
               AND p.rank IS NOT NULL
             ORDER BY p.rank, p.asset_id",
        )?
        .query_map(
            params![library, container.kind.as_str(), container.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?
        .collect::<Result<Vec<(String, String)>, _>>()?;
    placed.retain(|(_, path)| place.holds(path));
    Ok(placed)
}
