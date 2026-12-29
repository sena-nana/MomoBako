//! Eagle 的文件夹：说明、图标、颜色写给同名的文件夹；一件素材在好几个文件夹里的，第一个是它在磁盘上的位置，
//! 另外几个（库里早就有、放在别处的那件，第一个也算）做成一样名字、一样层次的合集。都记进导入那一次操作，撤销时一起走。

use super::super::collections::{add_members, ensure_collection, Container};
use super::super::*;
use super::gather::Placed;
use super::plan::*;

/// 同一个资源库里再导一次，还是同一个合集。
fn collection_id(library: &LibraryKey, eagle_folder_id: &str) -> String {
    let digest = sha256_hex(&[
        library.as_bytes(),
        b"eagle-folder",
        eagle_folder_id.as_bytes(),
    ]);
    format!("collection-{}", safe_prefix(&digest, 32))
}

/// 写文件夹说明和合集，交回这次用到了几个合集。
pub(super) fn write_folders(
    operation: &mut Operation<'_>,
    plan: &ConversionPlan,
    placed: &[Placed],
    duplicates: &[GatherDuplicate],
) -> Result<usize, String> {
    let connection: &Connection = operation.connection();
    let placed = placed
        .iter()
        .filter_map(|one| Some((one.index, one.asset_ids.first()?)));
    let placed = placed.collect::<Vec<_>>();
    // 第三个是磁盘上已经有的位置，做合集时从它后面那个开始。
    let mut landed = placed
        .iter()
        .map(|(index, id)| (*index, *id, 1))
        .collect::<Vec<_>>();
    let ours = plan
        .assets
        .iter()
        .map(|asset| asset.eagle_asset_id.as_str());
    let ours = ours.collect::<HashSet<_>>();
    for one in duplicates {
        if let Some(asset_id) = &one.asset_id {
            let first = plan.assets[one.index].memberships.first();
            let settled = first.is_none_or(|first| {
                first.folder_id.is_empty()
                    || first.target_relative_dir == parent_relative_path(&one.path)
            });
            let settled = settled || came_from(connection, asset_id, &ours).map_err(db_error)?;
            landed.push((one.index, asset_id, usize::from(settled)));
        }
    }
    // 合集里先收集的在前。
    landed.sort_by_key(|(index, ..)| {
        let added = plan.assets[*index]
            .preserved_metadata
            .get("addedToLibraryAt");
        let added = added.and_then(serde_json::Value::as_str);
        (added.map(str::to_string), *index)
    });
    let mut members = HashMap::<&str, Vec<String>>::new();
    for (index, asset_id, settled) in landed {
        for place in plan.assets[index].memberships.iter().skip(settled) {
            let inside = members.entry(place.folder_id.as_str()).or_default();
            inside.push(asset_id.clone());
        }
    }
    operation.change_records(|tx, touched| {
        for (index, asset_id) in &placed {
            tx.prepare_cached(
                "INSERT OR REPLACE INTO eagle_items (asset_id, eagle_item_id) VALUES (?1, ?2)",
            )
            .and_then(|mut one| {
                one.execute([asset_id.as_str(), &plan.assets[*index].eagle_asset_id])
            })
            .map_err(db_error)?;
        }
        for folder in flatten_folder_nodes(&plan.folder_nodes) {
            folder_info::fill(
                tx,
                touched,
                &folder.path,
                [
                    ("note", &folder.note),
                    ("icon", &folder.icon),
                    ("color", &folder.color),
                ],
            )?;
        }
        let library = touched.site().library();
        let mut used = 0;
        let mut waiting = Vec::new();
        waiting.extend(plan.folder_nodes.iter().rev().map(|node| (node, None)));
        while let Some((node, parent_id)) = waiting.pop() {
            if !holds_members(node, &members) {
                continue;
            }
            let id = collection_id(library, &node.id);
            let wanted = Collection {
                collection_id: id.clone(),
                parent_id,
                name: node.name.clone(),
                icon: node.icon.clone(),
                color: node.color.clone(),
                note: node.note.clone(),
                manual_order: true,
                ..Collection::default()
            };
            ensure_collection(tx, touched, wanted)?;
            if let Some(inside) = members.get(node.id.as_str()) {
                add_members(library, tx, touched, &Container::collection(&id), inside)?;
            }
            used += 1;
            let children = node.children.iter().rev();
            waiting.extend(children.map(|child| (child, Some(id.clone()))));
        }
        Ok(used)
    })
}

/// 库里这一件是不是以前从这个 Eagle 资源库收进来的（`ours` 是它的全部素材编号）。是的话，它现在不在原来的
/// 文件夹里是用户自己搬走的，不替他补。没有留下编号的老素材认来源标记。
fn came_from(
    connection: &Connection,
    asset_id: &str,
    ours: &HashSet<&str>,
) -> Result<bool, rusqlite::Error> {
    let item = connection
        .prepare_cached("SELECT eagle_item_id FROM eagle_items WHERE asset_id = ?1")?
        .query_row([asset_id], |row| row.get::<_, String>(0))
        .optional()?;
    match item {
        Some(item) => Ok(ours.contains(item.as_str())),
        None => connection
            .prepare_cached(
                "SELECT 1 FROM metadata
                 WHERE asset_id = ?1 AND key = 'collectedBy' AND value_json = '\"eagle\"'",
            )?
            .exists([asset_id]),
    }
}

/// 它自己或者里面哪一层要做成合集。
fn holds_members(node: &FolderNode, members: &HashMap<&str, Vec<String>>) -> bool {
    members.contains_key(node.id.as_str())
        || node
            .children
            .iter()
            .any(|child| holds_members(child, members))
}
