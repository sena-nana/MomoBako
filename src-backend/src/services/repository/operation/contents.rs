//! 收进来、复制来、从回收站放回的整个文件夹里当时有什么。
//!
//! 撤这几种事要收走整个文件夹，可是用户后来可能往里放了别的、改过里面的文件。收完时把里面的文件和
//! 大小、修改时间记下来，撤之前比一遍：一点没变就整个移进回收站；变过就把这一项拆成里面的一个个文件，
//! 照平常的规矩只收没变过的，留下的说明原因，搬空了的文件夹再收。

use super::*;

/// 文件夹里的每一样，按路径排，上级在前。文件带大小和修改时间，文件夹是空的。路径从这个文件夹算起。
pub(super) type Contents = BTreeMap<String, Option<Stamp>>;

/// 系统自己写进文件夹的，不算用户放的。
const SYSTEM_FILES: [&str; 3] = [".DS_Store", "Thumbs.db", "desktop.ini"];

pub(super) fn is_system_file(name: &str) -> bool {
    SYSTEM_FILES.contains(&name)
}

/// 去掉一个空文件夹。只剩系统自己写的那几个文件也算空的，一起去掉；有别的东西就一样也不动，报错。
pub(super) fn remove_bare_folder(folder: &Path) -> std::io::Result<()> {
    // 换成了指到别处的链接时，不能去动那边的东西。
    if !fs::symlink_metadata(folder)?.is_dir() {
        return Err(std::io::ErrorKind::NotADirectory.into());
    }
    let mut leftovers = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let system = is_system_file(&entry.file_name().to_string_lossy());
        if !system || entry.file_type()?.is_dir() {
            return Err(std::io::ErrorKind::DirectoryNotEmpty.into());
        }
        leftovers.push(entry.path());
    }
    for leftover in leftovers {
        fs::remove_file(leftover)?;
    }
    fs::remove_dir(folder)
}

/// 现在里面有什么。指到别处的链接不跟进去；读不了的文件夹只记它自己，里面的不看。
pub(super) fn contents_of(folder: &Path) -> Contents {
    contents_read_by(folder, &|folder| fs::read_dir(folder)?.collect())
}

/// 列一个文件夹里的东西。
type ReadFolder<'a> = &'a dyn Fn(&Path) -> std::io::Result<Vec<fs::DirEntry>>;

fn contents_read_by(folder: &Path, read: ReadFolder<'_>) -> Contents {
    fn walk(folder: &Path, prefix: &str, read: ReadFolder<'_>, found: &mut Contents) {
        let entries = read(folder).unwrap_or_else(|error| {
            crate::app_log!(
                "warn",
                "repository.operation",
                "folderUnreadable",
                "有一个文件夹读不了，只记下它自己。",
                serde_json::json!({
                    "path": folder.to_string_lossy(), "error": error.to_string(),
                })
            );
            Vec::new()
        });
        for entry in entries {
            let name = entry.file_name().to_string_lossy().to_string();
            if is_system_file(&name) {
                continue;
            }
            let path = join_relative_path(prefix, &name);
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                walk(&entry.path(), &path, read, found);
                found.insert(path, None);
            } else {
                // 断掉的链接读不出来，记成空的，前后一样就算没变。
                found.insert(path, Some(file_stamp(&entry.path()).unwrap_or_default()));
            }
        }
    }
    let mut found = Contents::new();
    walk(folder, "", read, &mut found);
    found
}

pub(super) fn save_contents(
    connection: &Connection,
    item: &Item,
    contents: &Contents,
) -> Result<(), String> {
    let text = serde_json::to_string(contents).map_err(json_error)?;
    write_contents(connection, item, &text).map_err(db_error)
}

/// 整个文件夹存里面有什么；拆开以后，它和拆出来的每一项都存它是第几项，数几项时认得是同一项。
fn write_contents(connection: &Connection, item: &Item, text: &str) -> Result<(), rusqlite::Error> {
    connection
        .prepare_cached(
            "UPDATE operation_items SET contents_json = ?3
             WHERE operation_id = ?1 AND position = ?2",
        )
        .and_then(|mut statement| {
            statement.execute(params![item.operation_id, item.position, text])
        })
        .map(|_| ())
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
///
/// 这件事自己随后又放进回收站的（Eagle 里已经删掉的）不算变过：退的时候先放回来，再跟着文件夹一起走。要拆开时它
/// 就留在回收站里，不放回来。
pub(super) fn split_changed_folders(
    site: &Site<'_>,
    tx: &Transaction<'_>,
    items: &mut Vec<Item>,
) -> Result<(), String> {
    // 每一项现在在哪。从回收站一起放回的，文件夹里可能还有以前单独删掉的另外几项，不算后来放进去的。
    let places = items
        .iter()
        .enumerate()
        .filter(|(_, item)| item.is_entry() && item.state == ItemState::Done)
        .filter_map(|(index, item)| {
            let path = item.after.as_ref()?.library_path()?;
            Some((path.to_string(), index))
        })
        .collect::<BTreeMap<_, _>>();
    let mut discarded = BTreeMap::new();
    for (index, item) in items.iter().enumerate() {
        if let (What::File, ItemState::Done, Some(from), Some(Place::Trash { stamp, .. })) =
            (item.what, item.state, &item.before, &item.after)
        {
            if let Some(path) = from.library_path() {
                discarded.insert(path.to_string(), (index, stamp.clone()));
            }
        }
    }
    // 里面的几项都排在文件夹后面，从后往前算，外层的才用得上里层的。
    let mut expected = HashMap::<usize, Contents>::new();
    for index in (0..items.len()).rev() {
        let origin = items[index].position.to_string();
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
        let mut whole = recorded.clone();
        let (from, to) = folders::below(path);
        for (inner, index) in places.range(from.clone()..to.clone()) {
            let relative = inner[path.len() + 1..].to_string();
            for (deeper, stamp) in expected.get(index).into_iter().flatten() {
                whole.insert(join_relative_path(&relative, deeper), stamp.clone());
            }
            let stamp = match &items[*index].after {
                Some(Place::Path { stamp, .. }) => stamp.clone(),
                _ => None,
            };
            whole.insert(relative, stamp);
        }
        let mut now = contents_of(&site.absolute(&place));
        let mut thrown = HashMap::new();
        for (inner, (at, stamp)) in discarded.range(from..to) {
            let relative = inner[path.len() + 1..].to_string();
            // 原处后来有了别的文件的，照现在的算。
            if !now.contains_key(&relative) {
                now.insert(relative.clone(), stamp.clone());
                thrown.insert(relative, *at);
            }
        }
        let same = now == whole;
        let added = now
            .iter()
            .filter(|(path, stamp)| stamp.is_some() && !whole.contains_key(*path))
            .count();
        expected.insert(index, whole);
        if same {
            continue;
        }
        let mut inside = Vec::with_capacity(recorded.len());
        for (relative, stamp) in recorded {
            if let Some(at) = thrown.get(&relative) {
                items[*at].state = ItemState::Skipped;
                save_item(tx, &items[*at]).map_err(db_error)?;
                continue;
            }
            let path = join_relative_path(path, &relative);
            let (what, target) = match stamp {
                Some(_) => (What::File, site.target_at(tx, &path, false)?),
                None => (What::EmptyFolder, String::new()),
            };
            let mut item = Item::new(what, target, None, Some(Place::Path { path, stamp }));
            item.operation_id = folder.operation_id.clone();
            item.position = (items.len() + inside.len()) as i64;
            item.state = ItemState::Done;
            insert_item(tx, &item)
                .and_then(|()| write_contents(tx, &item, &origin))
                .map_err(db_error)?;
            inside.push(item);
        }
        log_operation(
            "info",
            "folderSplit",
            "放进来的文件夹后来变过，只收回没变的。",
            site.library().repo_id(),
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
        write_contents(tx, &folder, &origin).map_err(db_error)?;
        items[index] = folder;
        items.append(&mut inside);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 读不了的子文件夹只记它自己，别的照记；最外层读不了是空的。
    #[test]
    fn an_unreadable_folder_is_recorded_without_its_contents() {
        let root = test_support::unique_temp_dir("operation-contents");
        fs::create_dir_all(root.join("锁着/里")).expect("folder");
        fs::write(root.join("锁着/看不到.txt"), "一").expect("file");
        fs::write(root.join("看得到.txt"), "二").expect("file");
        let locked = |name: &'static str| {
            move |folder: &Path| {
                if folder.ends_with(name) {
                    return Err(std::io::ErrorKind::PermissionDenied.into());
                }
                fs::read_dir(folder)?.collect()
            }
        };
        let contents = contents_read_by(&root, &locked("锁着"));
        assert_eq!(contents.keys().collect::<Vec<_>>(), ["看得到.txt", "锁着"]);
        assert_eq!(contents["锁着"], None);
        assert!(contents["看得到.txt"].is_some());
        assert_eq!(contents_of(&root).len(), 4);
        assert!(contents_of(&root.join("没有")).is_empty());
        fs::remove_dir_all(root).expect("cleanup");
    }
}
