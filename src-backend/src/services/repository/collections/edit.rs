//! 新建、修改、删掉合集，和放进、拿出素材。每一次是一件能撤销的事。

use super::*;
use crate::services::repository::operation::unique_suffix;

/// 同一层里挨着的两个之间留的空，往中间插时只改一行。
const GAP: i64 = 1024;

/// 去掉头尾空白，空的是没有。
fn cleaned(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// 库里的一个合集。
fn find<'c>(collections: &'c [Collection], id: &str) -> Result<&'c Collection, String> {
    let mut found = collections.iter();
    found
        .find(|collection| collection.collection_id == id)
        .ok_or_else(|| "合集已经不在了".to_string())
}

/// 新建或修改一个合集，交回改完的样子。
pub(in super::super) fn save_collection(
    state: &RepositoryState,
    request: CollectionSaveRequest,
) -> Result<Collection, String> {
    let name = request.name.as_deref().map(cleaned);
    if name == Some(None) || (name.is_none() && request.collection_id.is_none()) {
        return Err("合集要有一个名字".to_string());
    }
    let name = name.flatten();
    let (repo, connection) = open_repository(state, &request.repo_id)?;
    let known = load_collections(&connection, &repo.library)?;
    drop(connection);
    let old = match &request.collection_id {
        Some(id) => Some(find(&known, id)?.clone()),
        None => None,
    };
    let mut wanted = old.clone().unwrap_or_else(|| Collection {
        collection_id: format!("collection-{}", unique_suffix(&request.repo_id)),
        // 放进来的先后就是头一份次序。
        manual_order: true,
        ..Collection::default()
    });
    if let Some(name) = name {
        wanted.name = name;
    }
    if let Some(parent) = &request.parent_id {
        wanted.parent_id = cleaned(parent);
    }
    for (given, field) in [
        (&request.icon, &mut wanted.icon),
        (&request.color, &mut wanted.color),
        (&request.note, &mut wanted.note),
    ] {
        if let Some(given) = given {
            *field = cleaned(given);
        }
    }
    let sentence = sentence(old.as_ref(), &wanted);
    let origin = state.desktop_origin();
    let kind = OperationKind::Collection;
    let mut operation = Operation::begin(state, &request.repo_id, origin, kind, move |_| {
        sentence.clone()
    })?;
    operation.change_records(|tx, touched| {
        let library = touched.site().library();
        touched.touch(tx, &COLLECTION, &wanted.collection_id)?;
        if let Some(parent) = &wanted.parent_id {
            refuse_parent(library, tx, &wanted.collection_id, parent)?;
        }
        let stays = old
            .as_ref()
            .is_some_and(|old| old.parent_id == wanted.parent_id);
        if request.position.is_some() || !stays {
            wanted.sort_order = make_room(tx, touched, &wanted, request.position)?;
        }
        store(library, tx, &wanted).map_err(db_error)
    })?;
    operation.finish(None)?;
    let (repo, connection) = open_repository(state, &request.repo_id)?;
    let collections = load_collections(&connection, &repo.library)?;
    find(&collections, &wanted.collection_id).cloned()
}

/// 记录里的那句话：只改了名字的说改成什么，其余说改了哪个。
fn sentence(old: Option<&Collection>, new: &Collection) -> String {
    let name = &new.name;
    let Some(old) = old else {
        return format!("新建了合集「{name}」");
    };
    if old.name != *name {
        return format!("合集「{}」改名为「{name}」", old.name);
    }
    if old.parent_id != new.parent_id {
        return format!("挪了合集「{name}」");
    }
    if old.note != new.note {
        return format!("改了合集「{name}」的说明");
    }
    if (&old.icon, &old.color) != (&new.icon, &new.color) {
        return format!("换了合集「{name}」的图标");
    }
    format!("挪了合集「{name}」")
}

/// 没有这个编号的合集时新建一个，排在同一层最后；已经有的一点不动，用户可能改过。
pub(in super::super) fn ensure_collection(
    tx: &Transaction<'_>,
    touched: &mut Touched<'_>,
    mut wanted: Collection,
) -> Result<(), String> {
    let library = touched.site().library();
    let there = exists(
        tx,
        "SELECT 1 FROM collections WHERE collection_id = ?1",
        &[&wanted.collection_id],
    )?;
    if there {
        return Ok(());
    }
    touched.touch(tx, &COLLECTION, &wanted.collection_id)?;
    wanted.sort_order = make_room(tx, touched, &wanted, None)?;
    store(library, tx, &wanted).map_err(db_error)
}

/// 写一个合集，没有时新建。
fn store(
    library: &LibraryKey,
    tx: &Transaction<'_>,
    collection: &Collection,
) -> Result<(), rusqlite::Error> {
    tx.prepare_cached(
        "INSERT INTO collections (
           collection_id, repo_id, parent_id, name, icon, color, note, manual_order, sort_order,
           created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)
         ON CONFLICT(collection_id) DO UPDATE SET
           parent_id = excluded.parent_id, name = excluded.name, icon = excluded.icon,
           color = excluded.color, note = excluded.note, manual_order = excluded.manual_order,
           sort_order = excluded.sort_order, updated_at = excluded.updated_at",
    )?
    .execute(params![
        collection.collection_id,
        library,
        collection.parent_id,
        collection.name,
        collection.icon,
        collection.color,
        collection.note,
        collection.manual_order,
        collection.sort_order,
        now_rfc3339(),
    ])
    .map(|_| ())
}

/// `collection` 在同一层排第 `position`（没有就是最后）时的次序数。挨着的两个之间没有空了，整层重新隔开。
fn make_room(
    tx: &Transaction<'_>,
    touched: &mut Touched<'_>,
    collection: &Collection,
    position: Option<usize>,
) -> Result<i64, String> {
    let library = touched.site().library();
    let siblings = tx
        .prepare_cached(
            "SELECT collection_id, sort_order FROM collections
             WHERE repo_id = ?1 AND parent_id IS ?2 AND collection_id != ?3
             ORDER BY sort_order, created_at, collection_id",
        )
        .and_then(|mut statement| {
            statement
                .query_map(
                    params![library, collection.parent_id, collection.collection_id],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
                )?
                .collect::<Result<Vec<_>, _>>()
        })
        .map_err(db_error)?;
    let at = position.unwrap_or(siblings.len()).min(siblings.len());
    let before = at.checked_sub(1).map(|index| siblings[index].1);
    let after = siblings.get(at).map(|sibling| sibling.1);
    match (before, after) {
        (None, None) => return Ok(0),
        (Some(before), None) => return Ok(before + GAP),
        (None, Some(after)) => return Ok(after - GAP),
        (Some(before), Some(after)) if after - before > 1 => return Ok((before + after) / 2),
        _ => {}
    }
    for (index, (id, _)) in siblings.iter().enumerate() {
        let place = index + usize::from(index >= at);
        touched.touch(tx, &COLLECTION, id)?;
        tx.execute(
            "UPDATE collections SET sort_order = ?2, updated_at = ?3 WHERE collection_id = ?1",
            params![id, place as i64 * GAP, now_rfc3339()],
        )
        .map_err(db_error)?;
    }
    Ok(at as i64 * GAP)
}

/// 删掉一个合集和它里面的合集。素材一件不动。
pub(in super::super) fn delete_collection(
    state: &RepositoryState,
    repo_id: &str,
    collection_id: &str,
) -> Result<(), String> {
    let (repo, connection) = open_repository(state, repo_id)?;
    let known = load_collections(&connection, &repo.library)?;
    drop(connection);
    let name = find(&known, collection_id)?.name.clone();
    // 清单里每个后面跟着它里面的，所以里面的那些是接在它后面的一段。
    let mut inside = HashSet::from([collection_id]);
    for collection in &known {
        let parent = collection.parent_id.as_deref();
        if parent.is_some_and(|parent| inside.contains(parent)) {
            inside.insert(&collection.collection_id);
        }
    }
    let sentence = match inside.len() {
        1 => format!("删了合集「{name}」"),
        count => format!("删了合集「{name}」和里面的 {} 个", count - 1),
    };
    let origin = state.desktop_origin();
    let kind = OperationKind::Collection;
    let mut operation = Operation::begin(state, repo_id, origin, kind, move |_| sentence.clone())?;
    operation.change_records(|tx, touched| {
        let library = touched.site().library();
        // 先删最里面的：撤销倒着来，上级先回来。
        let removed = known.iter().rev();
        for id in removed.map(|collection| collection.collection_id.as_str()) {
            if !inside.contains(id) {
                continue;
            }
            let container = Container::collection(id);
            for asset_id in placed_assets(library, tx, &container)? {
                touched.touch(tx, &PLACEMENT, &container.placement(&asset_id))?;
            }
            touched.touch(tx, &COLLECTION, id)?;
            tx.execute(
                "DELETE FROM placements
                 WHERE repo_id = ?1 AND container_kind = 'collection' AND container_id = ?2",
                params![library, id],
            )
            .and_then(|_| tx.execute("DELETE FROM collections WHERE collection_id = ?1", [id]))
            .map_err(db_error)?;
        }
        Ok(())
    })?;
    operation.finish(None).map(|_| ())
}

/// 在这个合集或文件夹里记着的全部素材。
fn placed_assets(
    library: &LibraryKey,
    connection: &Connection,
    container: &Container<'_>,
) -> Result<Vec<String>, String> {
    connection
        .prepare_cached(
            "SELECT asset_id FROM placements
             WHERE repo_id = ?1 AND container_kind = ?2 AND container_id = ?3 ORDER BY rank",
        )
        .and_then(|mut statement| {
            statement
                .query_map(
                    params![library, container.kind.as_str(), container.id],
                    |row| row.get(0),
                )?
                .collect()
        })
        .map_err(db_error)
}

/// 放进、拿出一批素材。新放进的排在最后。
pub(in super::super) fn set_collection_members(
    state: &RepositoryState,
    request: CollectionMembersRequest,
) -> Result<CollectionMembersResponse, String> {
    let (repo, connection) = open_repository(state, &request.repo_id)?;
    let known = load_collections(&connection, &repo.library)?;
    let name = find(&known, &request.collection_id)?.name.clone();
    drop(connection);
    let (adds, removes) = (!request.add.is_empty(), !request.remove.is_empty());
    let sentence = move |count| match (adds, removes) {
        (true, false) => format!("把 {count} 项放进合集「{name}」"),
        (false, true) => format!("从合集「{name}」拿出 {count} 项"),
        _ => format!("改了合集「{name}」里的 {count} 项"),
    };
    let origin = state.desktop_origin();
    let kind = OperationKind::Collection;
    let mut operation = Operation::begin(state, &request.repo_id, origin, kind, sentence)?;
    let response = operation.change_records(|tx, touched| {
        let library = touched.site().library();
        let container = Container::collection(&request.collection_id);
        let removed = remove_members(library, tx, touched, &container, &request.remove)?;
        let added = add_members(library, tx, touched, &container, &request.add)?;
        Ok(CollectionMembersResponse { added, removed })
    })?;
    operation.finish(None)?;
    Ok(response)
}

fn remove_members(
    library: &LibraryKey,
    tx: &Transaction<'_>,
    touched: &mut Touched<'_>,
    container: &Container<'_>,
    asset_ids: &[String],
) -> Result<usize, String> {
    let mut removed = 0;
    for asset_id in asset_ids {
        touched.touch(tx, &PLACEMENT, &container.placement(asset_id))?;
        removed += tx
            .prepare_cached(
                "DELETE FROM placements WHERE repo_id = ?1 AND container_kind = 'collection'
                   AND container_id = ?2 AND asset_id = ?3",
            )
            .and_then(|mut statement| statement.execute(params![library, container.id, asset_id]))
            .map_err(db_error)?;
    }
    Ok(removed)
}

/// 把素材接在合集最后面，已经在里面的不动。交回真的放进去几件。查重、导入合集时也用。
pub(in super::super) fn add_members(
    library: &LibraryKey,
    tx: &Transaction<'_>,
    touched: &mut Touched<'_>,
    container: &Container<'_>,
    asset_ids: &[String],
) -> Result<usize, String> {
    let mut known = placed_assets(library, tx, container)?;
    let mut inside = known.drain(..).collect::<HashSet<_>>();
    let mut fresh = Vec::new();
    for asset_id in asset_ids {
        // 重复给的、已经在里面的、资源库里没有的都不放。
        let there = exists(
            tx,
            "SELECT 1 FROM assets WHERE repo_id = ?1 AND asset_id = ?2",
            &[&library, asset_id],
        )?;
        if there && inside.insert(asset_id.clone()) {
            fresh.push(asset_id);
        } else if !there {
            log_unknown(library, asset_id);
        }
    }
    let last = tx
        .query_row(
            "SELECT MAX(rank) FROM placements
             WHERE repo_id = ?1 AND container_kind = 'collection' AND container_id = ?2",
            params![library, container.id],
            |row| row.get::<_, Option<String>>(0),
        )
        .map_err(db_error)?;
    let ranks = rank::between(last.as_deref(), None, fresh.len()).unwrap_or_default();
    let now = now_rfc3339();
    for (asset_id, rank) in fresh.iter().zip(ranks) {
        touched.touch(tx, &PLACEMENT, &container.placement(asset_id))?;
        tx.prepare_cached(
            "INSERT INTO placements (repo_id, container_kind, container_id, asset_id, rank, added_at)
             VALUES (?1, 'collection', ?2, ?3, ?4, ?5)",
        )
        .and_then(|mut statement| {
            statement.execute(params![library, container.id, asset_id, rank, now])
        })
        .map_err(db_error)?;
    }
    Ok(fresh.len())
}

fn log_unknown(library: &LibraryKey, asset_id: &str) {
    crate::app_log!(
        "warn",
        "repository.collections",
        "unknownAsset",
        "要放进合集的素材已经不在资源库里，跳过它。",
        serde_json::json!({ "repoId": library.repo_id(), "assetId": asset_id })
    );
}
