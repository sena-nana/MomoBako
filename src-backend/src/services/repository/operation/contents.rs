//! 收进来的整个文件夹里当时有什么。
//!
//! 撤「收进来」「复制」要收走整个文件夹，可是用户后来可能往里放了别的、改过里面的文件。收完时把里面的文件和
//! 大小、修改时间记下来，撤之前比一遍：一点没变就整个移进回收站；变过就把这一项拆成里面的一个个文件，
//! 照平常的规矩只收没变过的，留下的说明原因，搬空了的文件夹再收。

use super::*;

/// 文件夹里的每一样，按路径排，上级在前。文件带大小和修改时间，文件夹是空的。路径从这个文件夹算起。
pub(super) type Contents = BTreeMap<String, Option<Stamp>>;

/// 系统自己写进文件夹的，不算用户放的。
const SYSTEM_FILES: [&str; 3] = [".DS_Store", "Thumbs.db", "desktop.ini"];

/// 现在里面有什么。指到别处的链接不跟进去。
pub(super) fn contents_of(folder: &Path) -> Result<Contents, String> {
    fn walk(folder: &Path, prefix: &str, found: &mut Contents) -> std::io::Result<()> {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().to_string();
            if SYSTEM_FILES.contains(&name.as_str()) {
                continue;
            }
            let path = join_relative_path(prefix, &name);
            if entry.file_type()?.is_dir() {
                walk(&entry.path(), &path, found)?;
                found.insert(path, None);
            } else {
                // 断掉的链接读不出来，记成空的，前后一样就算没变。
                found.insert(path, Some(file_stamp(&entry.path()).unwrap_or_default()));
            }
        }
        Ok(())
    }
    let mut found = Contents::new();
    walk(folder, "", &mut found).map_err(io_error)?;
    Ok(found)
}

pub(super) fn save_contents(
    connection: &Connection,
    item: &Item,
    contents: Option<&Contents>,
) -> Result<(), String> {
    let text = contents
        .map(serde_json::to_string)
        .transpose()
        .map_err(json_error)?;
    connection
        .prepare_cached(
            "UPDATE operation_items SET contents_json = ?3
             WHERE operation_id = ?1 AND position = ?2",
        )
        .and_then(|mut statement| {
            statement.execute(params![item.operation_id, item.position, text])
        })
        .map(|_| ())
        .map_err(db_error)
}

pub(super) fn load_contents(
    connection: &Connection,
    item: &Item,
) -> Result<Option<Contents>, String> {
    let text = connection
        .prepare_cached(
            "SELECT contents_json FROM operation_items
             WHERE operation_id = ?1 AND position = ?2",
        )
        .and_then(|mut statement| {
            statement.query_row(params![item.operation_id, item.position], |row| {
                row.get::<_, Option<String>>(0)
            })
        })
        .map_err(db_error)?;
    text.map(|text| serde_json::from_str(&text))
        .transpose()
        .map_err(json_error)
}

/// 退回以前，把后来变过的文件夹拆开：原来那一项变成「新建的文件夹」，里面当时有的每一样各成一项接在后面。
/// 以后撤销、重做、断电恢复都按拆开的走。
pub(super) fn split_changed_folders(
    site: &Site<'_>,
    tx: &Transaction<'_>,
    items: &mut Vec<Item>,
) -> Result<(), String> {
    for index in 0..items.len() {
        let mut folder = items[index].clone();
        if folder.what != What::Folder || folder.state != ItemState::Done {
            continue;
        }
        let Some(place) = folder.after.clone() else {
            continue;
        };
        let (Some(path), Some(recorded)) = (place.library_path(), load_contents(tx, &folder)?)
        else {
            continue;
        };
        if site.check_unchanged(tx, &folder, &place).is_err() {
            // 整个被移走或删掉了，退的时候会说明，不拆。
            continue;
        }
        let now = contents_of(&site.absolute(&place))?;
        if now == recorded {
            continue;
        }
        let added = now
            .iter()
            .filter(|(path, stamp)| stamp.is_some() && !recorded.contains_key(*path))
            .count();
        let mut inside = Vec::with_capacity(recorded.len());
        for (relative, stamp) in recorded {
            let path = join_relative_path(path, &relative);
            let (what, target) = match stamp {
                Some(_) => (What::File, site.target_at(tx, &path, false)?),
                None => (What::EmptyFolder, String::new()),
            };
            let mut item = Item::new(what, target, None, Some(Place::Path { path, stamp }));
            item.operation_id = folder.operation_id.clone();
            item.position = (items.len() + inside.len()) as i64;
            item.state = ItemState::Done;
            insert_item(tx, &item).map_err(db_error)?;
            inside.push(item);
        }
        log_operation(
            "info",
            "folderSplit",
            "收进来的文件夹后来变过，只收回没变的。",
            site.repo_id(),
            serde_json::json!({
                "operationId": folder.operation_id, "path": path,
                "recorded": inside.len(), "added": added,
            }),
        );
        folder.what = What::EmptyFolder;
        folder.target = String::new();
        folder.before = None;
        folder.error = (added > 0).then(|| format!("后来放进去的 {added} 项留着没有动"));
        save_item(tx, &folder).map_err(db_error)?;
        save_contents(tx, &folder, None)?;
        items[index] = folder;
        items.append(&mut inside);
    }
    Ok(())
}
