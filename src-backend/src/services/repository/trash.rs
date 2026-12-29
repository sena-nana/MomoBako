//! Trash manifest persistence and restore safety helpers.

use super::*;

pub(super) fn load_trash_manifest(repo_root: &Path) -> Result<TrashManifest, String> {
    parse_trash_manifest(&read_trash_manifest(repo_root)?)
}

fn read_trash_manifest(repo_root: &Path) -> Result<String, String> {
    let manifest_path = repository_trash_manifest_path(repo_root);
    if !manifest_path.exists() {
        return Ok(String::new());
    }
    fs::read_to_string(manifest_path).map_err(io_error)
}

fn parse_trash_manifest(raw: &str) -> Result<TrashManifest, String> {
    if raw.trim().is_empty() {
        return Ok(TrashManifest::default());
    }
    serde_json::from_str::<TrashManifest>(raw).map_err(json_error)
}

/// 一件操作里反复要读要改的清单。磁盘上的字和上次一样就用上次读出来的，几千项的清单不用一项一项地重新解析；
/// 别处改过的字不一样，会重读。
#[derive(Default)]
pub(super) struct TrashManifestFile {
    /// `manifest` 是照这些字读出来、写出去的。没写成的不留。
    raw: Option<String>,
    manifest: TrashManifest,
}

impl TrashManifestFile {
    pub(super) fn read(&mut self, repo_root: &Path) -> Result<&TrashManifest, String> {
        let raw = read_trash_manifest(repo_root)?;
        if self.raw.as_ref() != Some(&raw) {
            self.manifest = parse_trash_manifest(&raw)?;
            self.raw = Some(raw);
        }
        Ok(&self.manifest)
    }

    pub(super) fn change(
        &mut self,
        repo_root: &Path,
        change: impl FnOnce(&mut TrashManifest),
    ) -> Result<(), String> {
        self.read(repo_root)?;
        self.raw = None;
        change(&mut self.manifest);
        self.raw = Some(write_trash_manifest(repo_root, &self.manifest)?);
        Ok(())
    }
}

pub(super) fn save_trash_manifest(
    repo_root: &Path,
    manifest: &TrashManifest,
) -> Result<(), String> {
    write_trash_manifest(repo_root, manifest).map(|_| ())
}

/// 写清单，交回写了什么。
fn write_trash_manifest(repo_root: &Path, manifest: &TrashManifest) -> Result<String, String> {
    let meta_dir = repository_meta_dir(repo_root);
    fs::create_dir_all(&meta_dir).map_err(io_error)?;
    let manifest_json = serde_json::to_string_pretty(manifest).map_err(json_error)?;
    fs::write(repository_trash_manifest_path(repo_root), &manifest_json).map_err(io_error)?;
    Ok(manifest_json)
}

/// 回收站清单，原来的位置换成现在该放回的位置：当时的文件夹改了名、挪了位置就跟过去。
pub(super) fn load_trash_manifest_now(
    connection: &Connection,
    repo_id: &LibraryKey,
    repo_root: &Path,
) -> Result<TrashManifest, String> {
    let mut manifest = load_trash_manifest(repo_root)?;
    let folders = folders::recorded_folders(connection, repo_id).map_err(db_error)?;
    for entry in &mut manifest.entries {
        let folder = entry.folder_id.as_ref().and_then(|id| folders.get(id));
        let folder = folder.map(|folder| folder.path.as_str());
        entry.original_path = folders::home_in(folder, &entry.original_path);
    }
    Ok(manifest)
}

/// 回收站里的东西各是从哪里、哪一次删的。
///
/// 删掉整个文件夹以后又新建一个同名的，两边的旧记录路径看上去一样。新的改名时，跟着旧的进了回收站的要
/// 留在原处，等旧的放回来接上。
///
/// 清单和文件夹编号等真有旧记录要分时才读，一次改名或同步里最多读一遍；搬过的文件夹由
/// [`TrashedPlaces::follow`] 跟上。
pub(super) struct TrashedPlaces<'a> {
    repo_id: &'a LibraryKey,
    repo_root: &'a Path,
    listed: Option<ListedPlaces>,
}

/// 读出来的清单，按现在该放回的位置排好。
#[derive(Default)]
struct ListedPlaces {
    trash_root: PathBuf,
    /// 清单里的各项，越靠后删得越晚。
    entries: Vec<TrashManifestEntry>,
    /// 该放回的位置 → 从那里删掉的是第几项。
    by_home: HashMap<String, Vec<usize>>,
    /// 文件夹编号 → 从它里面删掉的是第几项。
    by_folder: HashMap<String, Vec<usize>>,
    folders: HashMap<String, folders::RecordedFolder>,
}

impl<'a> TrashedPlaces<'a> {
    pub(super) fn new(repo_id: &'a LibraryKey, repo_root: &'a Path) -> Self {
        Self {
            repo_id,
            repo_root,
            listed: None,
        }
    }

    /// 停在 `path` 上的已删除的记录，是不是跟着 `folder`（或它的上级）整个进了回收站的。
    pub(super) fn went_with(
        &mut self,
        connection: &Connection,
        path: &str,
        folder: &str,
    ) -> Result<bool, rusqlite::Error> {
        let listed = match self.listed.take() {
            Some(listed) => listed,
            None => ListedPlaces::read(connection, self.repo_id, self.repo_root)?,
        };
        Ok(self.listed.insert(listed).went_with(path, folder))
    }

    /// 这些编号记着的文件夹改过了：从里面删掉的，该放回的位置跟着变。还没读过的不用管，读的时候就是新的。
    pub(super) fn follow(
        &mut self,
        changed: impl IntoIterator<Item = (String, folders::RecordedFolder)>,
    ) {
        let Some(listed) = &mut self.listed else {
            return;
        };
        for (folder_id, folder) in changed {
            listed.follow(folder_id, folder);
        }
    }
}

impl ListedPlaces {
    fn read(
        connection: &Connection,
        repo_id: &LibraryKey,
        repo_root: &Path,
    ) -> Result<Self, rusqlite::Error> {
        #[cfg(test)]
        test_support::note_trashed_places_read();
        let manifest = load_trash_manifest(repo_root).unwrap_or_else(|error| {
            // 清单坏了也要能改名，只是分不出哪些跟着旧文件夹走了。
            crate::app_log!(
                "error",
                "repository.trash",
                "readManifestFailed",
                "回收站清单读不出来，改名时分不出旧记录是哪一次删的。",
                serde_json::json!({ "repoId": repo_id.repo_id(), "error": error })
            );
            TrashManifest::default()
        });
        if manifest.entries.is_empty() {
            return Ok(Self::default());
        }
        let mut listed = Self {
            trash_root: repository_trash_dir(repo_root),
            entries: manifest.entries,
            folders: folders::recorded_folders(connection, repo_id)?,
            ..Self::default()
        };
        let homes = listed.entries.iter().map(|entry| listed.home(entry));
        for (order, home) in homes.collect::<Vec<_>>().into_iter().enumerate() {
            listed.by_home.entry(home).or_default().push(order);
            if let Some(folder_id) = &listed.entries[order].folder_id {
                let inside = listed.by_folder.entry(folder_id.clone()).or_default();
                inside.push(order);
            }
        }
        Ok(listed)
    }

    /// 这一项现在该放回哪里。
    fn home(&self, entry: &TrashManifestEntry) -> String {
        let folder = entry.folder_id.as_ref().and_then(|id| self.folders.get(id));
        let folder = folder.map(|folder| folder.path.as_str());
        folders::home_in(folder, &entry.original_path)
    }

    fn follow(&mut self, folder_id: String, folder: folders::RecordedFolder) {
        let inside = self.by_folder.get(&folder_id).cloned().unwrap_or_default();
        for order in &inside {
            let home = self.home(&self.entries[*order]);
            if let Some(there) = self.by_home.get_mut(&home) {
                there.retain(|other| other != order);
            }
        }
        self.folders.insert(folder_id, folder);
        for order in inside {
            let home = self.home(&self.entries[order]);
            self.by_home.entry(home).or_default().push(order);
        }
    }

    /// 算法：从 `path` 往上每一级找从那里删掉的，回收站里真有这一样东西的才算，几次都有的认最近一次。那一次
    /// 删的是 `folder` 或它的上级，就是；删的是里面的某一样，就看那一样当时所在的文件夹后来有没有跟着进去。
    fn went_with(&self, path: &str, folder: &str) -> bool {
        let levels =
            std::iter::successors(Some(path), |path| path.rfind('/').map(|end| &path[..end]));
        let last = levels
            .filter_map(|home| Some((home, relative_suffix(path, home)?, self.by_home.get(home)?)))
            .flat_map(|(home, inside, orders)| {
                orders
                    .iter()
                    .filter(move |order| {
                        let there = join_relative_path(&self.entries[**order].trash_path, &inside);
                        operation::occupied(&self.trash_root.join(there))
                    })
                    .map(move |order| (*order, home))
            })
            .max_by_key(|(order, _)| *order);
        let Some((order, home)) = last else {
            return false;
        };
        if trash_path_matches_or_descends(folder, home) {
            return true;
        }
        let parent = self.entries[order].folder_id.as_ref();
        let parent = parent.and_then(|id| self.folders.get(id));
        parent.is_some_and(|parent| parent.missing && self.went_with(&parent.path, folder))
    }
}

pub(super) fn trash_path_matches_or_descends(path: &str, ancestor: &str) -> bool {
    path == ancestor || path.starts_with(&format!("{ancestor}/"))
}

/// `path` 在 `ancestor` 里面的那一段，就是它自己时为空，不在里面时没有。`ancestor` 为空是最外层，什么都在里面。
pub(super) fn relative_suffix(path: &str, ancestor: &str) -> Option<String> {
    if path == ancestor {
        Some(String::new())
    } else if ancestor.is_empty() {
        Some(path.to_string())
    } else {
        path.strip_prefix(&format!("{ancestor}/"))
            .map(ToString::to_string)
    }
}

pub(super) fn find_trash_manifest_entry<'a>(
    manifest: &'a TrashManifest,
    trash_path: &str,
) -> Option<&'a TrashManifestEntry> {
    manifest
        .entries
        .iter()
        .filter(|entry| trash_path_matches_or_descends(trash_path, &entry.trash_path))
        .max_by_key(|entry| entry.trash_path.len())
}

pub(super) fn original_path_for_trash_path(entry: &TrashManifestEntry, trash_path: &str) -> String {
    match relative_suffix(trash_path, &entry.trash_path) {
        Some(suffix) if suffix.is_empty() => entry.original_path.clone(),
        Some(suffix) => join_relative_path(&entry.original_path, &suffix),
        None => entry.original_path.clone(),
    }
}

pub(super) fn remove_manifest_paths(manifest: &mut TrashManifest, trash_path: &str) {
    manifest
        .entries
        .retain(|entry| !trash_path_matches_or_descends(&entry.trash_path, trash_path));
}

pub(super) fn prune_empty_trash_parents(
    trash_root: &Path,
    restored_trash_path: &str,
) -> Result<(), String> {
    let mut current = parent_relative_path(restored_trash_path);
    while !current.is_empty() {
        let dir = resolve_trash_relative_path(trash_root, &current)?;
        if dir.exists() && dir.is_dir() && fs::read_dir(&dir).map_err(io_error)?.next().is_none() {
            fs::remove_dir(&dir).map_err(io_error)?;
            current = parent_relative_path(&current);
        } else {
            break;
        }
    }
    Ok(())
}

/// 东西已经不在回收站里的，清单也去掉。
fn drop_missing_manifest_entries(repo_root: &Path) -> Result<(), String> {
    let trash_root = repository_trash_dir(repo_root);
    let mut manifest = load_trash_manifest(repo_root)?;
    let before = manifest.entries.len();
    manifest
        .entries
        .retain(|entry| trash_root.join(&entry.trash_path).exists());
    if manifest.entries.len() == before {
        return Ok(());
    }
    save_trash_manifest(repo_root, &manifest)
}

/// 从回收站放回去怎么放。
#[derive(Default)]
pub(super) struct RestorePlan {
    /// 要搬的每一项：回收站里的路径和原来的路径。
    pub(super) moves: Vec<(String, String)>,
    /// 原处已有同名文件夹、合并进去的文件夹，回收站里的路径，外层在前。里面的搬完就只剩空壳。
    merged: Vec<String>,
}

/// 合并掉的文件夹搬空以后，连同回收站清单里的那一项一起清掉。还有没搬成的就留着。
pub(super) fn clear_merged_folders(repo_root: &Path, plan: &RestorePlan) -> Result<(), String> {
    let trash_root = repository_trash_dir(repo_root);
    for folder in plan.merged.iter().rev() {
        let path = resolve_trash_relative_path(&trash_root, folder)?;
        // 最后一项搬走时，空了的上级已经跟着清过。
        if path.exists() && fs::read_dir(&path).map_err(io_error)?.next().is_none() {
            fs::remove_dir(&path).map_err(io_error)?;
            prune_empty_trash_parents(&trash_root, folder)?;
        }
    }
    drop_missing_manifest_entries(repo_root)
}

/// 要放回去的每一项。原来的文件夹改了名、挪了位置的，放到它现在的位置。给了 `only` 就只放那一项，它可以是删掉的文件夹里面的。
///
/// 原来的位置已经有同名文件夹时合并进去：把它拆成里面的一项一项。有一个文件的位置被占就整批不动。
pub(super) fn trash_restore_plan(
    connection: &Connection,
    repo_id: &LibraryKey,
    repo_root: &Path,
    only: Option<&str>,
) -> Result<RestorePlan, String> {
    let trash_root = repository_trash_dir(repo_root);
    let manifest = load_trash_manifest_now(connection, repo_id, repo_root)?;
    let mut wanted = match only {
        Some(trash_path) => {
            if !resolve_trash_relative_path(&trash_root, trash_path)?.exists() {
                return Err(format!("trash entry not found: {trash_path}"));
            }
            let entry = find_trash_manifest_entry(&manifest, trash_path)
                .ok_or_else(|| format!("trash metadata not found: {trash_path}"))?;
            vec![(
                trash_path.to_string(),
                original_path_for_trash_path(entry, trash_path),
            )]
        }
        None => manifest
            .entries
            .iter()
            .map(|entry| (entry.trash_path.clone(), entry.original_path.clone()))
            .collect(),
    };
    wanted.sort();
    // 整个文件夹要放回去时，里面单独记过的不用再放一遍。
    let mut whole = Vec::<String>::new();
    wanted.retain(|(trash_path, _)| {
        let inside = whole
            .iter()
            .any(|folder| trash_path_matches_or_descends(trash_path, folder));
        if !inside {
            whole.push(trash_path.clone());
        }
        !inside
    });
    let mut plan = RestorePlan::default();
    for (trash_path, original) in wanted {
        plan_restore(repo_root, &trash_root, trash_path, original, &mut plan)?;
    }
    // 先放外层的文件夹，再放以前从它里面单独删掉的；反过来外层的位置就被占了。
    plan.moves.sort_by(|(_, left), (_, right)| left.cmp(right));
    Ok(plan)
}

fn plan_restore(
    repo_root: &Path,
    trash_root: &Path,
    trash_path: String,
    original: String,
    plan: &mut RestorePlan,
) -> Result<(), String> {
    let source = resolve_trash_relative_path(trash_root, &trash_path)?;
    if !source.exists() {
        return Ok(());
    }
    let target = resolve_repository_relative_path(repo_root, &original)?;
    if !target.exists() {
        plan.moves.push((trash_path, original));
        return Ok(());
    }
    if !(source.is_dir() && target.is_dir()) {
        return Err(format!("target already exists: {original}"));
    }
    plan.merged.push(trash_path.clone());
    for entry in fs::read_dir(&source).map_err(io_error)? {
        let name = entry
            .map_err(io_error)?
            .file_name()
            .to_string_lossy()
            .to_string();
        plan_restore(
            repo_root,
            trash_root,
            join_relative_path(&trash_path, &name),
            join_relative_path(&original, &name),
            plan,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 文件夹一个接一个搬走，边搬边跟上的，和每搬一个重新读一遍的一样。
    #[test]
    fn following_moves_matches_reading_again() {
        let root = std::env::temp_dir().join(format!("momobako-places-{}", std::process::id()));
        let connection = Connection::open_in_memory().expect("库");
        connection
            .execute_batch(REPOSITORY_SCHEMA_SQL)
            .expect("建表");
        connection
            .execute_batch(
                "PRAGMA foreign_keys = OFF;
                 INSERT INTO folder_ids (folder_id, repo_id, path, last_seen_at, missing_since) VALUES
                 ('外', 'r', 'a', '1', NULL), ('内', 'r', 'a/in', '1', NULL),
                 ('旧内', 'r', 'a/in', '1', '2'), ('没了', 'r', 'a/in/gone', '1', '2'),
                 ('占着', 'r', 'b/in', '1', NULL), ('无关', 'r', 'a_', '1', NULL);",
            )
            .expect("编号");
        let entries = [
            ("a/x", Some("外")),
            ("a/in/x", Some("内")),
            ("a/in/x", Some("旧内")),
            ("a/in/gone", Some("内")),
            ("a/in/gone/y", Some("没了")),
            ("b/in/x", Some("占着")),
            ("a_/x", Some("无关")),
            ("a/x", None),
        ];
        let entries = entries.iter().enumerate().map(|(order, (path, folder))| {
            let there = root.join(".momo/trash").join(order.to_string());
            fs::create_dir_all(there).expect("回收站");
            TrashManifestEntry {
                original_path: path.to_string(),
                trash_path: order.to_string(),
                folder_id: folder.map(str::to_string),
                deleted_at: "1".to_string(),
                kind: "directory".to_string(),
            }
        });
        let entries = entries.collect();
        save_trash_manifest(&root, &TrashManifest { entries }).expect("清单");

        let state = |listed: &ListedPlaces| {
            let mut homes = BTreeMap::new();
            for (home, orders) in &listed.by_home {
                let mut orders = orders.clone();
                orders.sort_unstable();
                if !orders.is_empty() {
                    homes.insert(home.clone(), orders);
                }
            }
            let folders = listed.folders.iter();
            let folders =
                folders.map(|(id, folder)| (id.clone(), (folder.path.clone(), folder.missing)));
            (homes, folders.collect::<BTreeMap<_, _>>())
        };
        let library = LibraryKey::unregistered(LibraryId::written("r"));
        let mut places = TrashedPlaces::new(&library, &root);
        places.went_with(&connection, "a/x", "a").expect("先读出来");
        for (source, target) in [("a/in", "c/in2"), ("a", "b"), ("c/in2", "b/in")] {
            folders::relocate_folder(&connection, &library, source, target, &mut places)
                .expect("搬");
            let again = ListedPlaces::read(&connection, &library, &root).expect("重读");
            let followed = places.listed.as_ref().expect("读过");
            assert_eq!(state(followed), state(&again), "{source} → {target}");
        }
        fs::remove_dir_all(root).expect("cleanup");
    }

    /// 反复改的那份清单：别处改过的跟上，不拿旧的盖掉。
    #[test]
    fn a_manifest_changed_elsewhere_is_read_again() {
        let root = super::super::test_support::unique_temp_dir("trash-manifest-file");
        let entry = |path: &str| TrashManifestEntry {
            original_path: path.to_string(),
            trash_path: path.to_string(),
            folder_id: None,
            deleted_at: "1".to_string(),
            kind: "file".to_string(),
        };
        let mut file = TrashManifestFile::default();
        let add = |path: &str| {
            let entry = entry(path);
            |manifest: &mut TrashManifest| manifest.entries.push(entry)
        };
        file.change(&root, add("甲")).expect("写");
        let mut other = load_trash_manifest(&root).expect("读");
        other.entries = vec![entry("乙")];
        save_trash_manifest(&root, &other).expect("别处写");
        file.change(&root, add("丙")).expect("再写");
        let listed = load_trash_manifest(&root).expect("读").entries;
        let paths: Vec<_> = listed.iter().map(|entry| &*entry.original_path).collect();
        assert_eq!(paths, ["乙", "丙"]);
        fs::remove_dir_all(root).expect("cleanup");
    }
}
