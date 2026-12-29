//! 文件现在在哪、怎么搬、搬完怎么记进资源库。
//!
//! 本地资源库直接看磁盘。远端来源只能问插件：改名和移动交给它做，资源库索引等做完一起同步。

use std::cell::RefCell;

use super::*;

/// 一个资源库所在的地方。
pub(in super::super) struct Site<'a> {
    pub(in super::super) service_root: &'a Path,
    pub repo: RepositoryRecord,
    pub root: PathBuf,
    /// 解开链接以后的根目录，核对目标在不在资源库里面。远端来源没有。
    canonical_root: Option<PathBuf>,
    trash: RefCell<TrashManifestFile>,
}

/// 一项记了「在做」以后，文件到底在哪。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Whereabouts {
    /// 还没移，或者找不到了，由后面的步骤去报。
    Waiting,
    /// 已经在终点，只差记录。
    Arrived,
}

impl<'a> Site<'a> {
    pub(super) fn new(service_root: &'a Path, repo: &RepositoryRecord) -> Result<Self, String> {
        let root = PathBuf::from(&repo.summary.path);
        let canonical_root = repository_supports_local_root_access(repo)
            .then(|| root.canonicalize().map_err(io_error))
            .transpose()?;
        Ok(Self {
            service_root,
            repo: repo.clone(),
            root,
            canonical_root,
            trash: RefCell::default(),
        })
    }

    pub(super) fn is_local(&self) -> bool {
        self.canonical_root.is_some()
    }

    pub(in super::super) fn library(&self) -> &LibraryKey {
        &self.repo.library
    }

    pub(super) fn absolute(&self, place: &Place) -> PathBuf {
        match place {
            Place::Path { path, .. } => self.root.join(path),
            Place::Trash { path, .. } => repository_trash_dir(&self.root).join(path),
            Place::Revision { .. } | Place::Record { .. } => PathBuf::new(),
        }
    }

    /// 这个位置上有没有东西。
    pub(super) fn holds(&self, place: &Place) -> bool {
        match place {
            Place::Trash { path, .. } if path.is_empty() => false,
            Place::Path { path, .. } if !self.is_local() => {
                stat_backend_entry(self.service_root, &self.repo, &self.root, path).is_ok()
            }
            _ => occupied(&self.absolute(place)),
        }
    }

    /// 按实际情况判断，本地的连名字的大小写也要对得上。
    ///
    /// 算法：起点还有文件、终点没有，是没移。起点没有、终点有：记过「在做」的就是移到了（动手前核对过终点是
    /// 空的）；没记过的，终点那个文件的内容要对得上素材记录才算。两边都有：终点对得上而起点对不上才算移到了，
    /// 其余当没移，之后会因为终点被占报冲突，两个文件都不动。文件夹没有内容可对，只认前两种。
    pub(super) fn whereabouts(
        &self,
        connection: &Connection,
        item: &Item,
        from: &Place,
        to: &Place,
    ) -> Result<Whereabouts, String> {
        if matches!(to, Place::Trash { path, .. } if path.is_empty()) {
            return Ok(Whereabouts::Waiting);
        }
        let here = |place: &Place| match self.is_local() {
            true => occupied_as_spelled(&self.absolute(place)),
            false => self.holds(place),
        };
        if !here(to) {
            return Ok(Whereabouts::Waiting);
        }
        let source_here = here(from);
        let started = matches!(item.state, ItemState::Moving | ItemState::Undoing);
        if !source_here && started {
            return Ok(Whereabouts::Arrived);
        }
        if !self.is_local() || item.what != What::File {
            return Ok(Whereabouts::Waiting);
        }
        let matches = |place| self.matches_record(connection, item, place);
        // 没开始移、起点也还在，就是没移，不用读文件内容。
        let arrived = if source_here {
            started && matches(to)? && !matches(from)?
        } else {
            matches(to)?
        };
        Ok(if arrived {
            Whereabouts::Arrived
        } else {
            Whereabouts::Waiting
        })
    }

    /// 这个位置上的文件是不是这一项的素材，按库里记着的大小和哈希认。
    pub(super) fn matches_record(
        &self,
        connection: &Connection,
        item: &Item,
        place: &Place,
    ) -> Result<bool, String> {
        let record = connection
            .query_row(
                "SELECT size_bytes, hash FROM assets WHERE asset_id = ?1",
                [&item.target],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?)),
            )
            .optional()
            .map_err(db_error)?;
        Ok(record
            .is_some_and(|(size, hash)| same_content(&self.absolute(place), size, hash.as_deref())))
    }

    /// 动手以前核对：`from` 上的还是当时那一个。变过的说明原因，不动它。
    pub(super) fn check_unchanged(
        &self,
        connection: &Connection,
        item: &Item,
        from: &Place,
    ) -> Result<(), String> {
        if let Place::Trash {
            stamp, folder_id, ..
        } = from
        {
            let folder_id = folder_id.as_deref();
            return self.check_in_trash(connection, item, from, stamp.as_ref(), folder_id);
        }
        if !self.holds(from) {
            return Err(SOURCE_GONE.to_string());
        }
        let Place::Path { path, stamp } = from else {
            return Ok(());
        };
        if !self.is_local() {
            return Ok(());
        }
        let current = match item.what {
            _ if item.target.is_empty() => true,
            What::Folder => folder_id_at(connection, self.library(), path)
                .map_err(db_error)?
                .is_none_or(|id| id == item.target),
            _ => asset_path(connection, &item.target)?.as_deref() == Some(path),
        };
        if !current {
            return Err("文件之后又被移动或改名了，没有动它".to_string());
        }
        // 收进来、放回来的要去回收站，里面后来改过的内容不能跟着没了。
        if let Some(stamp) = stamp {
            if file_stamp(&self.absolute(from))? != *stamp {
                return Err("内容之后又改过，没有动它".to_string());
            }
        }
        Ok(())
    }

    /// 回收站里这个位置上的还是当时放进去的那一个，而且素材记录也还是「已删除」。
    ///
    /// 记录要核对：文件从回收站放回、改了名以后，记录跟着它走了，不能再拿来配另一个文件。还标着已删除的
    /// 停在哪条路径上不要紧：原来的文件夹改名会带着它走，原来的位置给了别的文件时它会让开。
    fn check_in_trash(
        &self,
        connection: &Connection,
        item: &Item,
        place: &Place,
        stamp: Option<&Stamp>,
        folder_id: Option<&str>,
    ) -> Result<(), String> {
        let home = self.home_now(connection, folder_id, item.home().unwrap_or_default())?;
        let record = match item.what {
            What::File => asset_record(connection, &item.target)?,
            _ => None,
        };
        let live = record.as_ref().is_some_and(|(_, deleted)| !deleted);
        if !self.holds(place) {
            let returned =
                live || (item.what == What::Folder && self.holds(&Place::path(home.as_str())));
            return Err(if returned { LEFT_TRASH } else { GONE_FOR_GOOD }.to_string());
        }
        let absolute = self.absolute(place);
        let same = match (item.what, stamp) {
            (What::Folder, _) => absolute.is_dir(),
            (_, Some(stamp)) => file_stamp(&absolute).is_ok_and(|now| now == *stamp),
            _ => true,
        };
        if !same {
            return Err("回收站里的已经不是当时那一个，没有动它".to_string());
        }
        match record {
            Some((path, false)) if path == home => Err(TARGET_TAKEN.to_string()),
            Some((_, false)) => Err("它的记录后来到了别处，没有动它".to_string()),
            _ => Ok(()),
        }
    }

    /// 从 `original` 进了回收站的，现在该放回哪里，见 [`folders::home_now`]。
    pub(super) fn home_now(
        &self,
        connection: &Connection,
        folder_id: Option<&str>,
        original: &str,
    ) -> Result<String, String> {
        folders::home_now(connection, self.library(), folder_id, original).map_err(db_error)
    }

    /// 路上的文件夹可能被换成指到别处的链接。
    pub(super) fn ensure_inside(&self, target: &Path) -> Result<(), String> {
        let Some(root) = &self.canonical_root else {
            return Ok(());
        };
        let folder = target.parent().ok_or("目标文件夹不见了")?;
        match folder.canonicalize() {
            Ok(folder) if folder.starts_with(root) => Ok(()),
            Ok(_) => Err("目标文件夹指到资源库外面，不能往里移动".to_string()),
            Err(error) => Err(format!("目标文件夹不见了：{error}")),
        }
    }

    /// 把东西从一处搬到另一处，终点已经有东西时失败。
    pub(super) fn relocate(&self, from: &Place, to: &Place) -> Result<(), String> {
        if self.is_local() {
            let target = self.absolute(to);
            self.ensure_inside(&target)?;
            return rename_without_replacing(&self.absolute(from), &target).map_err(|error| {
                match error.kind() {
                    std::io::ErrorKind::AlreadyExists => TARGET_TAKEN.to_string(),
                    std::io::ErrorKind::NotFound => "文件或目标文件夹不见了".to_string(),
                    _ => format!("移动失败：{error}"),
                }
            });
        }
        let (Some(from), Some(to)) = (from.library_path(), to.library_path()) else {
            return Err("这种来源的回收站不归资源库管，退不回来".to_string());
        };
        let (service, repo, root) = (self.service_root, &self.repo, &self.root);
        let name = to.rsplit('/').next().unwrap_or(to);
        let folder = parent_relative_path(from);
        let renamed = join_relative_path(&folder, name);
        if renamed != from {
            rename_backend_entry(service, repo, root, from, name)?;
        }
        if folder != parent_relative_path(to) {
            move_backend_entry(service, repo, root, &renamed, &parent_relative_path(to))?;
        }
        Ok(())
    }

    /// 文件已经在 `to` 了，把资源库里的记录跟过去。标签、播放集、进度、历史和硬链接组都认素材编号，
    /// 不用另外改。远端来源做完一起同步，这里不记。
    pub(super) fn record(
        &self,
        tx: &Transaction<'_>,
        item: &Item,
        from: &Place,
        to: &Place,
    ) -> Result<(), String> {
        if !self.is_local() {
            return Ok(());
        }
        let repo_id = self.library();
        match (item.what, from, to) {
            (What::File, _, Place::Path { path, .. }) => {
                self.record_file(tx, &item.target, from, path)?;
            }
            (What::File, Place::Path { path, .. }, _) => {
                mark_file_asset_deleted(tx, repo_id, path).map_err(db_error)?;
            }
            (What::Folder, Place::Path { path: from, .. }, Place::Path { path: to, .. }) => {
                rename_directory_asset_records(tx, repo_id, &self.root, from, to)
                    .map_err(db_error)?;
                write_folder_record(tx, repo_id, &self.root, to)?;
            }
            (What::Folder, Place::Path { path, .. }, _) => {
                mark_directory_assets_deleted(tx, repo_id, path).map_err(db_error)?;
                forget_directory_tree(tx, repo_id, path).map_err(db_error)?;
            }
            // 从回收站回来的文件夹，里面有什么由随后的同步认回来。
            _ => {}
        }
        self.note_in_trash(item, from, to)
    }

    /// 从回收站放回的文件夹落了地才有编号，原来的编号也可能已经给了后来的同名文件夹：记下现在的，再动它时
    /// 靠它认是不是同一个。
    pub(super) fn note_returned_folder(
        &self,
        tx: &Transaction<'_>,
        item: &mut Item,
        from: &Place,
        to: &Place,
    ) -> Result<(), String> {
        if let (What::Folder, Place::Trash { .. }, Place::Path { path, .. }) = (item.what, from, to)
        {
            item.target = self.target_at(tx, path, true)?;
        }
        Ok(())
    }

    fn record_file(
        &self,
        tx: &Transaction<'_>,
        asset_id: &str,
        from: &Place,
        to: &str,
    ) -> Result<(), String> {
        let absolute = self.root.join(to);
        let (_, modified_at) = file_stamp(&absolute)?;
        let extension = Path::new(to)
            .extension()
            .map(|value| value.to_string_lossy().to_string())
            .unwrap_or_default();
        let location = asset_store::AssetLocation {
            path: to,
            filename: to.rsplit('/').next().unwrap_or(to),
            extension: &extension,
            modified_at: Some(&modified_at),
        };
        let recorded = match from {
            // 进回收站以后原来的位置可能又来了别的文件，旧记录挪到了别处，按素材编号找。
            Place::Trash { .. } => asset_path(tx, asset_id)?,
            _ => from.library_path().map(str::to_string),
        };
        if let Some(recorded) = recorded {
            let known =
                asset_id.is_empty() || asset_path(tx, asset_id)?.as_deref() == Some(&recorded);
            if known {
                rename_file_asset_record(tx, self.library(), &recorded, &location, &recorded)
                    .map_err(db_error)?;
            }
        }
        // 断电以后先跑过一次同步的，或者进过回收站的，这个素材已经被记成删除。
        asset_store::confirm_asset_present(tx, asset_id, to, &absolute.to_string_lossy())
            .map_err(db_error)
    }

    /// 进出回收站时改回收站的清单。重复做结果一样，断在中间可以再来一次。
    pub(super) fn note_in_trash(
        &self,
        item: &Item,
        from: &Place,
        to: &Place,
    ) -> Result<(), String> {
        let trash_root = repository_trash_dir(&self.root);
        if let Place::Trash { path, .. } = from {
            let mut trash = self.trash.borrow_mut();
            trash.change(&self.root, |manifest| remove_manifest_paths(manifest, path))?;
            prune_empty_trash_parents(&trash_root, path)?;
        }
        if let (
            Place::Trash {
                path, folder_id, ..
            },
            Some(original),
        ) = (to, from.library_path())
        {
            let entry = TrashManifestEntry {
                original_path: original.to_string(),
                trash_path: path.clone(),
                folder_id: folder_id.clone(),
                deleted_at: now_rfc3339(),
                kind: match item.what {
                    What::File => "file",
                    _ => "directory",
                }
                .to_string(),
            };
            self.trash.borrow_mut().change(&self.root, |manifest| {
                remove_manifest_paths(manifest, path);
                manifest.entries.push(entry);
            })?;
        }
        Ok(())
    }

    /// 给要进回收站的 `from` 定一个没用过的位置，并记下它现在的样子和所在的文件夹，拿出来以前核对。
    pub(super) fn free_trash_place(
        &self,
        connection: &Connection,
        item: &Item,
        from: &Place,
    ) -> Result<Place, String> {
        let trash_root = repository_trash_dir(&self.root);
        fs::create_dir_all(&trash_root).map_err(io_error)?;
        let original = from.library_path().unwrap_or_default();
        let mut trash = self.trash.borrow_mut();
        let target = unique_trash_target_path(&trash_root, trash.read(&self.root)?, original)?;
        Ok(Place::Trash {
            path: trash_relative_path_for_target(&trash_root, &target)?,
            stamp: self.stamp_of(item.what, from),
            folder_id: Some(self.target_at(connection, &parent_relative_path(original), true)?)
                .filter(|id| !id.is_empty()),
        })
    }

    /// 文件的大小和修改时间；文件夹没有，靠不重复的位置认。
    pub(super) fn stamp_of(&self, what: What, place: &Place) -> Option<Stamp> {
        match what {
            // 断掉的链接读不出来，不核对。
            What::File => file_stamp(&self.absolute(place)).ok(),
            _ => None,
        }
    }

    /// 这条路径现在的素材编号或文件夹编号，没有索引过的是空的。
    pub(super) fn target_at(
        &self,
        connection: &Connection,
        path: &str,
        is_folder: bool,
    ) -> Result<String, String> {
        let found = if is_folder && self.is_local() {
            ensure_folder_id(connection, self.library(), path)
        } else {
            asset_id_at(connection, self.library(), path)
        };
        Ok(found.map_err(db_error)?.unwrap_or_default())
    }
}

fn asset_path(connection: &Connection, asset_id: &str) -> Result<Option<String>, String> {
    Ok(asset_record(connection, asset_id)?.map(|(path, _)| path))
}

/// 素材记录在哪条路径上、是不是标着已删除。没有索引过的没有。
pub(super) fn asset_record(
    connection: &Connection,
    asset_id: &str,
) -> Result<Option<(String, bool)>, String> {
    connection
        .prepare_cached("SELECT path, status = 'deleted' FROM assets WHERE asset_id = ?1")
        .and_then(|mut statement| {
            statement
                .query_row([asset_id], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()
        })
        .map_err(db_error)
}

/// 新文件夹写进目录索引，文件夹树不用等下一次同步。
pub(super) fn write_folder_record(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    root: &Path,
    folder: &str,
) -> Result<(), String> {
    upsert_changed_directory_records(
        tx,
        root,
        repo_id,
        &[],
        &std::collections::BTreeSet::from([folder.to_string()]),
        &std::collections::BTreeSet::new(),
    )
    .map_err(db_error)
}
