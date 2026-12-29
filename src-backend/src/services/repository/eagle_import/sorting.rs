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

/// 写文件夹说明和合集，交回这次用到了几个合集。认不清来历的那几件记进 `warnings`。
pub(super) fn write_folders(
    operation: &mut Operation<'_>,
    plan: &ConversionPlan,
    placed: &[Placed],
    duplicates: &[GatherDuplicate],
    warnings: &mut Vec<EagleLibraryImportWarning>,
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
    let ours = Ours::of(plan);
    for one in duplicates {
        if let Some(asset_id) = &one.asset_id {
            let first = plan.assets[one.index].memberships.first();
            let astray = first.filter(|first| {
                !first.folder_id.is_empty()
                    && first.target_relative_dir != parent_relative_path(&one.path)
            });
            let settled = match astray {
                None => true,
                Some(first) => match ours.origin(connection, asset_id).map_err(db_error)? {
                    Origin::Ours => true,
                    Origin::Elsewhere => false,
                    Origin::Unsure => {
                        warnings.push(unsure(&plan.assets[one.index], &one.path, first));
                        true
                    }
                },
            };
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

/// 库里已经有的一件，是从哪来的。
enum Origin {
    /// 以前从这个 Eagle 资源库收进来的。它现在不在原来的文件夹里是用户自己搬走的，不替他补。
    Ours,
    /// 别处来的：另一个 Eagle 资源库，或者本来就在库里。
    Elsewhere,
    /// 只知道是从 Eagle 来的，分不清是不是这一个。
    Unsure,
}

/// 这个 Eagle 资源库里全部素材的编号和时间，用来认出库里哪几件是从它来的。
struct Ours<'p> {
    ids: HashSet<&'p str>,
    /// 收进 Eagle 的时间、文件的创建时间，都照导入时写下的样子。
    imported: HashSet<&'p str>,
    created: HashSet<&'p str>,
}

impl<'p> Ours<'p> {
    fn of(plan: &'p ConversionPlan) -> Self {
        let times = |key: &str| {
            let assets = plan.assets.iter();
            let times = assets.filter_map(|asset| asset.preserved_metadata.get(key)?.as_str());
            times.collect()
        };
        let ids = plan.assets.iter();
        Self {
            ids: ids.map(|asset| asset.eagle_asset_id.as_str()).collect(),
            imported: times("addedToLibraryAt"),
            created: times("fileCreatedAt"),
        }
    }

    /// 先看留下的编号。更早的版本没留编号，只写了来源标记和那边的两个时间：对不上的不是这个资源库的；
    /// 收进 Eagle 的时间对得上就是；只有创建时间对得上的，另一个资源库里的同一个文件也是这样，分不清。
    fn origin(&self, connection: &Connection, asset_id: &str) -> Result<Origin, rusqlite::Error> {
        let item = connection
            .prepare_cached("SELECT eagle_item_id FROM eagle_items WHERE asset_id = ?1")?
            .query_row([asset_id], |row| row.get::<_, String>(0))
            .optional()?;
        if let Some(item) = item {
            return Ok(match self.ids.contains(item.as_str()) {
                true => Origin::Ours,
                false => Origin::Elsewhere,
            });
        }
        let known = connection
            .prepare_cached(
                "SELECT key, value_json FROM metadata WHERE asset_id = ?1
                 AND key IN ('collectedBy', 'addedToLibraryAt', 'fileCreatedAt')",
            )?
            .query_map([asset_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<HashMap<_, _>, _>>()?;
        let text = |key: &str| serde_json::from_str::<String>(known.get(key)?).ok();
        if text("collectedBy").as_deref() != Some("eagle") {
            return Ok(Origin::Elsewhere);
        }
        let among = |times: &HashSet<&str>, key: &str| {
            text(key).is_some_and(|time| times.contains(time.as_str()))
        };
        Ok(if !self.imported.is_empty() {
            match among(&self.imported, "addedToLibraryAt") {
                true => Origin::Ours,
                false => Origin::Elsewhere,
            }
        } else if self.created.is_empty() || among(&self.created, "fileCreatedAt") {
            Origin::Unsure
        } else {
            Origin::Elsewhere
        })
    }
}

/// 分不清来历的那一件，在导入结果里说清楚没替它做什么。
fn unsure(asset: &AssetPlan, path: &str, first: &AssetMembership) -> EagleLibraryImportWarning {
    let folder = last_level(&first.target_relative_dir);
    warning("uncertainSource")
        .with_asset_id(&asset.eagle_asset_id)
        .with_folder_id(&first.folder_id)
        .with_reason(&format!(
            "库里的「{path}」是以前从 Eagle 收进来的，分不清是不是这个资源库的，没有替它放进合集「{folder}」"
        ))
        .into()
}

/// 一条文件夹路径的最后一级。
fn last_level(folder: &str) -> &str {
    folder.rsplit('/').next().unwrap_or(folder)
}

/// 它自己或者里面哪一层要做成合集。
fn holds_members(node: &FolderNode, members: &HashMap<&str, Vec<String>>) -> bool {
    members.contains_key(node.id.as_str())
        || node
            .children
            .iter()
            .any(|child| holds_members(child, members))
}
