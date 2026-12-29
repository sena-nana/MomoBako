//! Eagle 的文件夹：说明、图标、颜色写给同名的文件夹；一件素材在好几个文件夹里的，第一个是它在磁盘上的位置，
//! 另外几个做成一样名字、一样层次的合集。都记进导入那一次操作，撤销时一起走。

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
    let placed = placed
        .iter()
        .filter_map(|one| Some((one.index, one.asset_ids.first()?)));
    let known = duplicates
        .iter()
        .filter_map(|one| Some((one.index, one.asset_id.as_ref()?)));
    let mut landed = placed.chain(known).collect::<Vec<_>>();
    // 合集里先收集的在前。
    landed.sort_by_key(|(index, _)| {
        let added = plan.assets[*index]
            .preserved_metadata
            .get("addedToLibraryAt");
        let added = added.and_then(serde_json::Value::as_str);
        (added.map(str::to_string), *index)
    });
    let mut members = HashMap::<&str, Vec<String>>::new();
    for (index, asset_id) in landed {
        for place in plan.assets[index].memberships.iter().skip(1) {
            let inside = members.entry(place.folder_id.as_str()).or_default();
            inside.push(asset_id.clone());
        }
    }
    operation.change_records(|tx, touched| {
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

/// 它自己或者里面哪一层要做成合集。
fn holds_members(node: &FolderNode, members: &HashMap<&str, Vec<String>>) -> bool {
    members.contains_key(node.id.as_str())
        || node
            .children
            .iter()
            .any(|child| holds_members(child, members))
}
