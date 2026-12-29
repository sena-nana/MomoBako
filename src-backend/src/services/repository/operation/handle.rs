//! 做一件事的句柄：登记、执行、收尾。用法见 `operation.rs` 开头。

use super::*;

/// 句子怎么写，参数是做成了几项。
pub(super) type Describe<'a> = Box<dyn Fn(usize) -> String + 'a>;

/// 要写进资源库的一项，都是相对路径。
#[derive(Debug, Clone)]
pub(in super::super) struct Expected {
    path: String,
    is_folder: bool,
}

impl Expected {
    pub(in super::super) fn new(path: impl Into<String>, is_folder: bool) -> Self {
        Self {
            path: path.into(),
            is_folder,
        }
    }

    pub(in super::super) fn file(path: impl Into<String>) -> Self {
        Self::new(path, false)
    }

    /// 要写 `paths` 这些文件时，真正新添的是哪几项：路上有还不存在的文件夹，就是最外面那个文件夹。
    pub(in super::super) fn outermost_new<'p>(
        root: &Path,
        paths: impl Iterator<Item = (&'p str, bool)>,
    ) -> Vec<Self> {
        let mut found = BTreeMap::<String, bool>::new();
        for (path, is_folder) in paths {
            let mut end = 0;
            while end < path.len() {
                let next = path[end..].find('/').map_or(path.len(), |at| end + at);
                let part = &path[..next];
                if !occupied(&root.join(part)) {
                    found.insert(part.to_string(), next < path.len() || is_folder);
                    break;
                }
                end = next + 1;
            }
        }
        found
            .into_iter()
            .map(|(path, is_folder)| Self { path, is_folder })
            .collect()
    }
}

/// 正在做的一件事。
pub(in super::super) struct Operation<'a> {
    state: &'a RepositoryState,
    pub(super) site: Site<'a>,
    pub(super) connection: Connection,
    pub(super) header: Header,
    pub(super) describe: Describe<'a>,
    /// 库里已经有这一件了。
    pub(super) recorded: bool,
    /// 接着做的一件事以前已经登记了几项；它们不读进来，`items` 只有这一次的。
    earlier: usize,
    pub(super) items: Vec<Item>,
    /// 说好要写到哪几处 → 第几项。
    added: HashMap<String, usize>,
    /// 改过元数据的素材 → 第几项。
    edited: HashMap<String, usize>,
    /// 往第几项的文件夹里放好了哪些，还没核对。
    placed: HashMap<usize, Contents>,
    _lock: OperationLock,
    closed: bool,
}

impl<'a> Operation<'a> {
    /// 开始一件事。先收拾上次断掉的，再往下做；真正登记要等第一项。
    pub(in super::super) fn begin(
        state: &'a RepositoryState,
        repo_id: &str,
        origin: Origin,
        kind: OperationKind,
        describe: impl Fn(usize) -> String + 'a,
    ) -> Result<Self, String> {
        let (repo, mut connection) = open_repository(state, repo_id)?;
        let lock = OperationLock::acquire(state, &repo)?;
        recover::recover(state, &repo, &mut connection)?;
        let now = now_rfc3339();
        let header = Header {
            operation_id: format!("operation-{}", unique_suffix(repo_id)),
            library_id: repo.library.id.clone(),
            kind,
            summary: String::new(),
            note: None,
            detail: None,
            actor: origin.actor,
            session_id: origin.session_id,
            state: OperationState::Running,
            undone_sequence: None,
            created_at: now.clone(),
            updated_at: now,
        };
        Self::holding(state, &repo, connection, lock, header, Box::new(describe))
    }

    /// 接着写一件没做完的事，之后做的和以前的算同一件，一次撤掉。记录已经不在了时是空的。
    ///
    /// 那句话还是原来的。在它登记的几项之外再加，以前的不读进来：可能有十万项。
    pub(in super::super) fn reopen(
        state: &'a RepositoryState,
        repo_id: &str,
        operation_id: &str,
    ) -> Result<Option<Self>, String> {
        let (repo, mut connection) = open_repository(state, repo_id)?;
        let lock = OperationLock::acquire(state, &repo)?;
        recover::recover(state, &repo, &mut connection)?;
        let found = find_headers(
            &connection,
            "repo_id = ?1 AND operation_id = ?2",
            &[&repo.library, &operation_id],
        );
        let Some(mut header) = found.map_err(db_error)?.pop() else {
            return Ok(None);
        };
        // 先记「正在做」，断在半路的一步下次才知道要接着做完。
        header.state = OperationState::Running;
        save_header(&connection, &header)?;
        let earlier = next_position(&connection, operation_id)?;
        let summary = header.summary.clone();
        let describe = Box::new(move |_| summary.clone());
        let mut operation = Self::holding(state, &repo, connection, lock, header, describe)?;
        operation.recorded = true;
        operation.earlier = earlier;
        Ok(Some(operation))
    }

    fn holding(
        state: &'a RepositoryState,
        repo: &RepositoryRecord,
        connection: Connection,
        lock: OperationLock,
        header: Header,
        describe: Describe<'a>,
    ) -> Result<Self, String> {
        Ok(Self {
            state,
            site: Site::new(&state.root, repo)?,
            connection,
            header,
            describe,
            recorded: false,
            earlier: 0,
            items: Vec::new(),
            added: HashMap::new(),
            edited: HashMap::new(),
            placed: HashMap::new(),
            _lock: lock,
            closed: false,
        })
    }

    /// 下一项登记成第几项。
    pub(super) fn next_position(&self) -> usize {
        self.earlier + self.items.len()
    }

    /// 这种事自己要留的一句，整理计划放模板。
    pub(in super::super) fn with_detail(mut self, detail: &str) -> Self {
        self.header.detail = Some(detail.to_string());
        self
    }

    pub(in super::super) fn id(&self) -> &str {
        &self.header.operation_id
    }

    pub(in super::super) fn repo(&self) -> &RepositoryRecord {
        &self.site.repo
    }

    pub(in super::super) fn state(&self) -> &'a RepositoryState {
        self.state
    }

    pub(in super::super) fn connection(&mut self) -> &mut Connection {
        &mut self.connection
    }

    /// 登记几项，等磁盘确认写好了才返回：之后不管断在哪，都知道原来要做什么。
    fn register(&mut self, items: Vec<Item>) -> Result<std::ops::Range<usize>, String> {
        self.register_with(items, |_| Ok(()))
    }

    /// 接下来就要写来源的几项：记成「在做」。没写成时用 [`Self::retract`] 收回。
    pub(super) fn announce(
        &mut self,
        mut items: Vec<Item>,
        note: impl FnOnce(&Transaction<'_>) -> Result<(), String>,
    ) -> Result<std::ops::Range<usize>, String> {
        for item in &mut items {
            item.state = ItemState::Moving;
        }
        self.register_with(items, note)
    }

    /// 从第 `start` 项起都没做成，去掉登记，像没有开始过。
    pub(super) fn retract(&mut self, start: usize) -> Result<(), String> {
        let position = (self.earlier + start) as i64;
        self.connection
            .execute(
                "DELETE FROM operation_items WHERE operation_id = ?1 AND position >= ?2",
                params![self.header.operation_id, position],
            )
            .map_err(db_error)?;
        self.items.truncate(start);
        self.edited.retain(|_, index| *index < start);
        Ok(())
    }

    fn register_with(
        &mut self,
        mut items: Vec<Item>,
        note: impl FnOnce(&Transaction<'_>) -> Result<(), String>,
    ) -> Result<std::ops::Range<usize>, String> {
        let start = self.items.len();
        let position = self.next_position();
        for (offset, item) in items.iter_mut().enumerate() {
            item.operation_id = self.header.operation_id.clone();
            item.position = (position + offset) as i64;
        }
        let end = start + items.len();
        if items.is_empty() {
            return Ok(start..end);
        }
        if !self.recorded {
            self.header.summary = (self.describe)(counted(items.iter()));
        }
        set_durable(&self.connection, true)?;
        let saved = (|| {
            let tx = self.connection.transaction().map_err(db_error)?;
            if !self.recorded {
                insert_header(&tx, &self.header).map_err(db_error)?;
            }
            for item in &items {
                insert_item(&tx, item).map_err(db_error)?;
            }
            note(&tx)?;
            tx.commit().map_err(db_error)
        })();
        set_durable(&self.connection, false)?;
        saved?;
        self.recorded = true;
        for (offset, item) in items.iter().enumerate() {
            if let (true, Some(path)) = (item.is_new_entry(), item.home()) {
                self.added.insert(path.to_string(), start + offset);
            }
        }
        self.items.append(&mut items);
        Ok(start..end)
    }

    /// 登记并照步骤做。单步失败记在那一步上；取消时停下，剩下的还没有定论。
    pub(in super::super) fn perform(
        &mut self,
        steps: Vec<Item>,
        cancellation: &dyn CancellationCheck,
        emit: run::Emit<'_>,
    ) -> Result<&[Item], String> {
        let range = self.register(steps)?;
        let mut items = self.items[range.clone()].to_vec();
        let outcome = Runner::new(
            &self.site,
            &mut self.connection,
            &mut items,
            false,
            cancellation,
            emit,
        )
        .and_then(|mut runner| runner.forward());
        self.items.splice(range.clone(), items);
        outcome?;
        Ok(&self.items[range])
    }

    /// 把一批移动排成步骤，路径都是资源库里的。
    pub(in super::super) fn arrange_moves(
        &mut self,
        moves: &[(String, String)],
    ) -> Result<Vec<Item>, String> {
        let mut planned = Vec::with_capacity(moves.len());
        for (from, to) in moves {
            let is_folder = match self.site.is_local() {
                true => self.site.root.join(from).is_dir(),
                false => stat_backend_entry(
                    self.site.service_root,
                    &self.site.repo,
                    &self.site.root,
                    from,
                )
                .is_ok_and(|entry| matches!(entry.kind, FileSystemEntryKind::Directory)),
            };
            planned.push(Relocation {
                is_folder,
                target: self.site.target_at(&self.connection, from, is_folder)?,
                from: from.clone(),
                to: to.clone(),
            });
        }
        // 借用的临时名字里带的那一段，一件事里分几批也不重复。
        let id = &self.header.operation_id;
        let batch = format!("{}{}", &id[id.len() - 8..], self.items.len());
        let root = self.site.is_local().then_some(self.site.root.as_path());
        Ok(arrange(root, &batch, planned))
    }

    /// 移动或改名一批。交回每一个的结果，和 `moves` 一一对应。
    pub(in super::super) fn relocate(
        &mut self,
        moves: &[(String, String)],
        cancellation: &dyn CancellationCheck,
    ) -> Result<Vec<Result<(), String>>, String> {
        let steps = self.arrange_moves(moves)?;
        let done = self.perform(steps, cancellation, &mut |_, _| Ok(()))?;
        let results = journeys(done)
            .into_iter()
            .map(|journey| (journey.from.to_string(), journey.outcome()))
            .collect::<HashMap<_, _>>();
        let results = moves
            .iter()
            .map(|(from, _)| {
                results
                    .get(from)
                    .cloned()
                    .unwrap_or_else(|| Err("没有移动".to_string()))
            })
            .collect();
        self.sync_if_needed()?;
        Ok(results)
    }

    /// 放进回收站。交回每一个的结果，和 `paths` 一一对应。只有本地资源库有这个回收站。
    pub(in super::super) fn trash(
        &mut self,
        paths: &[String],
        cancellation: &dyn CancellationCheck,
    ) -> Result<Vec<Result<(), String>>, String> {
        let mut steps = Vec::with_capacity(paths.len());
        for path in paths {
            let is_folder = self.site.root.join(path).is_dir();
            steps.push(Item::new(
                if is_folder { What::Folder } else { What::File },
                self.site.target_at(&self.connection, path, is_folder)?,
                Some(Place::path(path)),
                Some(Place::trash()),
            ));
        }
        self.each(steps, cancellation)
    }

    /// 从回收站放回去，每一对是回收站里的路径和原来的路径。
    pub(in super::super) fn restore(
        &mut self,
        entries: &[(String, String)],
        cancellation: &dyn CancellationCheck,
    ) -> Result<Vec<Result<(), String>>, String> {
        let mut steps = Vec::with_capacity(entries.len());
        let places = entries.iter().map(|(place, _)| place.as_str()).collect();
        let assets = assets_put_in_trash(&self.connection, self.site.library(), &places)?;
        for (trash_path, original) in entries {
            // 终点按文件夹现在的位置算好了，不用再认文件夹。
            let mut place = Place::Trash {
                path: trash_path.clone(),
                stamp: None,
                folder_id: None,
            };
            let is_folder = self.site.absolute(&place).is_dir();
            let what = if is_folder { What::Folder } else { What::File };
            // 位置和样子都对得上，才是记着的那个素材。
            let mut known = None;
            if let Place::Trash { stamp, .. } = &mut place {
                *stamp = file_stamp(&repository_trash_dir(&self.site.root).join(trash_path)).ok();
                let recorded = assets.get(trash_path);
                known = recorded.filter(|(_, then)| then == stamp).map(|(id, _)| id);
            }
            let target = match is_folder {
                true => String::new(),
                false => self.trashed_asset(known, original)?,
            };
            steps.push(Item::new(
                what,
                target,
                Some(place),
                Some(Place::path(original)),
            ));
        }
        self.each(steps, cancellation)
    }

    /// 要放回 `original` 的文件是哪个素材。`known` 是进回收站时记下的；没有记过的（以前删的、跟着文件夹
    /// 一起删的）看原来那条路径上标着已删除的记录。记录已经给了别处的文件时是空的，当新来的。
    fn trashed_asset(&mut self, known: Option<&String>, original: &str) -> Result<String, String> {
        let there = self.site.target_at(&self.connection, original, false)?;
        let asset_id = known.unwrap_or(&there);
        let deleted = |asset_id: &str| {
            place::asset_record(&self.connection, asset_id)
                .map(|record| record.is_some_and(|(_, deleted)| deleted))
        };
        if deleted(asset_id)? {
            return Ok(asset_id.clone());
        }
        if *asset_id != there && deleted(&there)? {
            // 停在那里的是另一个文件的旧记录，同步会按路径把它配给放回去的这个，先让开。
            let tx = self.connection.transaction().map_err(db_error)?;
            displace_record_at(&tx, self.site.library(), original).map_err(db_error)?;
            tx.commit().map_err(db_error)?;
        }
        Ok(String::new())
    }

    /// 每一步各管各的一批。
    fn each(
        &mut self,
        steps: Vec<Item>,
        cancellation: &dyn CancellationCheck,
    ) -> Result<Vec<Result<(), String>>, String> {
        let done = self.perform(steps, cancellation, &mut |_, _| Ok(()))?;
        let results = done
            .iter()
            .map(|item| match item.state {
                ItemState::Done => Ok(()),
                _ => Err(item.error.clone().unwrap_or_else(|| "没有做成".to_string())),
            })
            .collect();
        self.sync_if_needed()?;
        Ok(results)
    }

    /// 新建一个文件夹，或者去掉一个空的（`create` 为假）。
    pub(in super::super) fn empty_folder(
        &mut self,
        path: &str,
        create: bool,
    ) -> Result<(), String> {
        let place = Some(Place::path(path));
        let (before, after) = if create { (None, place) } else { (place, None) };
        let step = Item::new(What::EmptyFolder, "", before, after);
        self.each(vec![step], &NeverCancelled)?
            .pop()
            .unwrap_or(Ok(()))
    }

    /// 说好接下来要往哪几处写东西。已经有东西的位置不接受：撤销时会把别人的文件收走。
    /// 写在这件事自己新添的文件夹里的不用再记，撤的时候跟着文件夹一起走。
    pub(in super::super) fn expect(&mut self, entries: &[Expected]) -> Result<(), String> {
        let entries = entries
            .iter()
            .filter(|entry| {
                let inside = self.added_at(&entry.path);
                !inside.is_some_and(|index| self.items[index].what == What::Folder)
            })
            .collect::<Vec<_>>();
        for entry in &entries {
            if self.site.holds(&Place::path(&entry.path)) {
                return Err(format!("{TARGET_TAKEN}：{}", entry.path));
            }
        }
        let items = entries
            .iter()
            .map(|entry| {
                let what = if entry.is_folder {
                    What::Folder
                } else {
                    What::File
                };
                Item::new(what, "", None, Some(Place::path(&entry.path)))
            })
            .collect();
        self.register(items).map(|_| ())
    }

    /// 说好要写的一处没写成，那里现在是别人放的东西：划掉，撤销时不碰它。
    pub(in super::super) fn withdraw(&mut self, path: &str) -> Result<(), String> {
        let Some(index) = self.added.remove(path) else {
            return Ok(());
        };
        let item = &mut self.items[index];
        item.state = ItemState::Skipped;
        save_item(&self.connection, item).map_err(db_error)
    }

    /// 这条路径是说好要写的第几项：它自己，或者它在里面的那个文件夹。
    fn added_at(&self, path: &str) -> Option<usize> {
        std::iter::successors(Some(path), |path| path.rfind('/').map(|end| &path[..end]))
            .find_map(|path| self.added.get(path).copied())
    }

    /// 一样东西放好了：当场记下大小和修改时间，之后用户再改，撤的时候认得出来。文件夹连里面的一起记。
    ///
    /// 放在这次新添的文件夹里的，攒到个数翻倍才写一次库，一万个文件也只写十几次；中间断了，没写进去的
    /// 按打开时的样子补。
    pub(in super::super) fn placed(&mut self, path: &str) -> Result<(), String> {
        let Some(index) = self.added_at(path) else {
            return Ok(());
        };
        let absolute = self.site.root.join(path);
        let is_folder = absolute.is_dir();
        let item = &mut self.items[index];
        let folder = item.home().unwrap_or_default();
        let relative = relative_suffix(path, folder).unwrap_or_default();
        if !relative.is_empty() && is_system_file(entry_name(&relative)) {
            return Ok(());
        }
        if relative.is_empty() && !is_folder {
            item.after = Some(Place::Path {
                path: path.to_string(),
                stamp: Some(file_stamp(&absolute)?),
            });
            return save_item(&self.connection, item).map_err(db_error);
        }
        let contents = self.placed.entry(index).or_default();
        let before = contents.len();
        // 路上的文件夹也是这次建的。
        for (end, _) in relative.match_indices('/') {
            contents.insert(relative[..end].to_string(), None);
        }
        if is_folder {
            let inside = contents_of(&absolute).into_iter();
            contents
                .extend(inside.map(|(name, stamp)| (join_relative_path(&relative, &name), stamp)));
            if !relative.is_empty() {
                contents.insert(relative, None);
            }
        } else {
            contents.insert(relative, Some(file_stamp(&absolute)?));
        }
        if contents.len().leading_zeros() < before.leading_zeros() {
            save_contents(&self.connection, item, contents)?;
        }
        Ok(())
    }

    /// 核对说好的那些写成了没有。同步索引以后做，才记得下素材编号；没做的收尾时照样会核对。
    pub(in super::super) fn settle(&mut self) -> Result<(), String> {
        for index in 0..self.items.len() {
            let item = &mut self.items[index];
            if item.state != ItemState::Pending || !item.is_new_entry() {
                continue;
            }
            let written = item
                .after
                .as_ref()
                .is_some_and(|place| self.site.holds(place));
            if written {
                let placed = self.placed.remove(&index);
                note_added(&self.site, &self.connection, item, placed)?;
            } else {
                item.state = ItemState::Skipped;
                save_item(&self.connection, item).map_err(db_error)?;
            }
        }
        Ok(())
    }

    /// 在一个事务里改一个素材的元数据、写回来源，并记下写了哪几条修订。没有写修订就不算一项。
    pub(in super::super) fn change_metadata<T>(
        &mut self,
        asset_id: &str,
        source: &str,
        change: impl FnOnce(&Transaction<'_>) -> Result<T, String>,
    ) -> Result<T, String> {
        if !self.recorded {
            self.header.summary = (self.describe)(1);
        }
        let ledger = Ledger {
            header: &self.header,
            items: &self.items,
            earlier: self.earlier,
            edited: &self.edited,
            recorded: self.recorded,
        };
        let (result, item) = revision::change_metadata(
            self.site.service_root,
            &self.site.repo,
            &mut self.connection,
            asset_id,
            source,
            |tx| {
                let mark = metadata::latest_revision_mark(tx)?;
                let result = change(tx)?;
                let item = ledger.record(tx, &[asset_id], mark)?;
                Ok((result, item))
            },
        )?;
        self.keep(item);
        Ok(result)
    }

    /// 挂载的资源库里改一个素材的标签：先把原来的和要改成的标签记成「在做」，再写来源、提交。
    ///
    /// 断在来源写好、这边还没提交时，下次照着登记的做完，撤销也找得回原来的标签。`note` 和登记写在同一个事务里。
    pub(in super::super) fn change_tags_in_source<T>(
        &mut self,
        asset_id: &str,
        source: &str,
        (before, after): (&[String], &[String]),
        note: impl FnOnce(&Transaction<'_>) -> Result<(), String>,
        change: impl FnOnce(&Transaction<'_>) -> Result<T, String>,
    ) -> Result<T, String> {
        let place = |tags: &[String]| Some(metadata::tags_place(tags));
        let item = Item::new(What::Metadata, asset_id, place(before), place(after));
        let start = self.announce(vec![item], note)?.start;
        let earlier = self.edited.insert(asset_id.to_string(), start);
        let result = self.change_metadata(asset_id, source, change);
        if self.items[start].state == ItemState::Moving {
            self.retract(start)?;
            self.edited
                .extend(earlier.map(|index| (asset_id.to_string(), index)));
        }
        result
    }

    /// 在一个事务里改好几个素材的元数据，不写回来源，每个素材记一项。
    pub(in super::super) fn change_many<T>(
        &mut self,
        asset_ids: &[String],
        change: impl FnOnce(&Transaction<'_>) -> Result<T, String>,
    ) -> Result<T, String> {
        if !self.recorded {
            self.header.summary = (self.describe)(asset_ids.len());
        }
        let ledger = Ledger {
            header: &self.header,
            items: &self.items,
            earlier: self.earlier,
            edited: &self.edited,
            recorded: self.recorded,
        };
        let tx = self.connection.transaction().map_err(db_error)?;
        let mark = metadata::latest_revision_mark(&tx)?;
        let result = change(&tx)?;
        let ids = asset_ids.iter().map(String::as_str).collect::<Vec<_>>();
        let items = ledger.record(&tx, &ids, mark)?;
        tx.commit().map_err(db_error)?;
        self.keep(items);
        Ok(result)
    }

    /// 事务提交以后，把记好的几项放进手里这份。
    fn keep(&mut self, items: Vec<Item>) {
        for item in items {
            self.recorded = true;
            let index = item.position as usize - self.earlier;
            self.edited.insert(item.target.clone(), index);
            match self.items.get_mut(index) {
                Some(known) => *known = item,
                None => self.items.push(item),
            }
        }
    }

    /// 按现在的元数据算出补丁写进一个素材，见 [`revision::patch_in_transaction`]。
    pub(in super::super) fn patch_asset(
        &mut self,
        asset_id: &str,
        source: &str,
        patch: impl FnOnce(
            &BTreeMap<String, serde_json::Value>,
            &AssetSummary,
        ) -> BTreeMap<String, serde_json::Value>,
    ) -> Result<Option<String>, String> {
        let library = self.site.library().clone();
        self.change_metadata(asset_id, source, |tx| {
            revision::patch_in_transaction(tx, &library, asset_id, source, None, patch)
        })
    }

    /// 和 [`Self::patch_asset`] 一样，补丁里的字段是谁填的看 `origins`，没写的是用户的。
    pub(in super::super) fn fill_asset(
        &mut self,
        asset_id: &str,
        source: &str,
        origins: &Origins,
        patch: impl FnOnce(&BTreeMap<String, serde_json::Value>) -> BTreeMap<String, serde_json::Value>,
    ) -> Result<Option<String>, String> {
        let library = self.site.library().clone();
        self.change_metadata(asset_id, source, |tx| {
            let patch = |current: &_, _: &AssetSummary| patch(current);
            revision::patch_in_transaction(tx, &library, asset_id, source, Some(origins), patch)
        })
    }

    /// 动过整个文件夹、没有索引过的文件或远端来源的，索引要重新扫一遍才对得上。
    fn sync_if_needed(&mut self) -> Result<(), String> {
        if undo::needs_sync(&self.site, &self.items) {
            self.state.sync_repository(SyncRequest {
                repo_id: self.site.repo.summary.repo_id.clone(),
            })?;
        }
        Ok(())
    }

    /// 停在半路，留着以后接着做或退回。只有整理计划这样停，要问用户。
    pub(in super::super) fn leave_unfinished(mut self) {
        self.closed = true;
    }

    /// 做完了。交回登记的编号，一项也没做成时是空的，也不留记录。
    pub(in super::super) fn finish(
        mut self,
        note: Option<String>,
    ) -> Result<Option<String>, String> {
        self.header.note = note;
        self.close()
    }

    /// 收尾。写没写成都看磁盘，不靠前面有没有 `settle`：文件写好了、随后同步出错的也要能撤。
    fn close(&mut self) -> Result<Option<String>, String> {
        self.closed = true;
        if !self.recorded {
            return Ok(None);
        }
        self.settle()?;
        for item in &mut self.items {
            // 取消了、没轮到的。
            if item.state == ItemState::Pending {
                item.state = ItemState::Skipped;
                save_item(&self.connection, item).map_err(db_error)?;
            }
        }
        let operation_id = &self.header.operation_id;
        let done = self
            .items
            .iter()
            .filter(|item| item.state == ItemState::Done || item.is_stuck());
        if self.earlier == 0 && done.clone().next().is_none() {
            delete_operation(&self.connection, operation_id).map_err(db_error)?;
            return Ok(None);
        }
        self.header.summary = (self.describe)(counted(done));
        // 有一步移了却没能记下，这件事就还没完，下次照磁盘补记以后再收。
        self.header.state = match self.items.iter().any(Item::is_stuck) {
            true => OperationState::Running,
            false => OperationState::Done,
        };
        save_header(&self.connection, &self.header)?;
        prune(&self.connection, self.site.library())?;
        Ok(Some(operation_id.clone()))
    }
}

impl Drop for Operation<'_> {
    /// 半路出错返回的也收尾：做成的照样能撤。崩溃时不收，留给下次恢复。
    fn drop(&mut self) {
        if self.closed || thread::panicking() {
            return;
        }
        if let Err(error) = self.close() {
            log_operation(
                "error",
                "closeFailed",
                "一件事没能收尾，下次动这个资源库时再收。",
                &self.site.repo.summary.repo_id,
                serde_json::json!({ "operationId": self.header.operation_id, "error": error }),
            );
        }
    }
}

/// 元数据和登记写在同一个事务里：要么都有，要么都没有。
struct Ledger<'l> {
    header: &'l Header,
    items: &'l [Item],
    earlier: usize,
    edited: &'l HashMap<String, usize>,
    recorded: bool,
}

impl Ledger<'_> {
    /// 把 `mark` 以后这些素材写下的修订登记上。同一个素材改了几次算一项，后面的接在它上面。
    fn record(
        &self,
        tx: &Transaction<'_>,
        asset_ids: &[&str],
        mark: i64,
    ) -> Result<Vec<Item>, String> {
        let mut recorded = self.recorded;
        let mut next = self.earlier + self.items.len();
        let mut items = Vec::new();
        for asset_id in asset_ids {
            let Some((first, last)) = metadata::revisions_since(tx, asset_id, mark)? else {
                continue;
            };
            let last = Some(Place::Revision { id: last });
            if let Some(known) = self.edited.get(*asset_id) {
                let mut item = self.items[*known].clone();
                if item.state == ItemState::Moving {
                    // 登记时只记了标签，换成修订号。
                    item.before = Some(Place::Revision { id: first });
                    item.state = ItemState::Done;
                }
                item.after = last;
                save_item(tx, &item).map_err(db_error)?;
                items.push(item);
                continue;
            }
            let first = Some(Place::Revision { id: first });
            let mut item = Item::new(What::Metadata, *asset_id, first, last);
            item.operation_id = self.header.operation_id.clone();
            item.position = next as i64;
            item.state = ItemState::Done;
            if !recorded {
                insert_header(tx, self.header).map_err(db_error)?;
                recorded = true;
            }
            insert_item(tx, &item).map_err(db_error)?;
            next += 1;
            items.push(item);
        }
        Ok(items)
    }
}

/// 这几步在用户眼里是几项。借名字的、路上建的文件夹不算；只有空文件夹时它自己算。
pub(super) fn counted<'i>(items: impl Iterator<Item = &'i Item> + Clone) -> usize {
    let entries = items
        .clone()
        .filter(|item| item.is_entry() && !item.borrows_name())
        .count();
    let fields = items
        .clone()
        .filter(|item| item.what == What::Metadata)
        .count();
    // 库里的记录是跟着别的改的，只有它们时才算；放进、拿出合集的一件素材算一项，顺带改的不算。
    let records = items.clone().filter(|item| item.what == What::Record);
    let placed = records.clone().filter(|item| records::is_placement(item));
    [
        entries + fields,
        placed.count(),
        records.count(),
        items.count(),
    ]
    .into_iter()
    .find(|count| *count > 0)
    .unwrap_or(0)
}

/// 一个文件从头到尾走的几步。借了临时名字的有两步，其余一步。
pub(in super::super) struct Journey<'i> {
    /// 最开始在哪。
    pub from: &'i str,
    pub steps: Vec<&'i Item>,
}

impl Journey<'_> {
    pub(in super::super) fn error(&self) -> Option<String> {
        self.steps.iter().find_map(|step| step.error.clone())
    }

    /// 最后停在哪一步上：退回时没退成的。
    pub(in super::super) fn stuck(&self) -> Option<&Item> {
        self.steps
            .iter()
            .find(|step| matches!(step.state, ItemState::Done | ItemState::Undoing))
            .copied()
    }

    /// 朝这个方向走成了的，从哪到了哪。
    pub(in super::super) fn moved(&self, direction: Direction) -> Option<FileRenamed> {
        let renamed = |path: &str, new_path: &str| FileRenamed {
            path: path.to_string(),
            new_path: new_path.to_string(),
        };
        match direction {
            Direction::Forward => {
                let last = self.steps.last()?;
                let arrived = last.state == ItemState::Done && self.error().is_none();
                arrived.then(|| last.paths().map(|(_, to)| renamed(self.from, to)))?
            }
            Direction::Back if self.stuck().is_some() => None,
            Direction::Back => {
                let mut steps = self.steps.iter().rev();
                let returned = steps.find(|step| step.state == ItemState::Undone)?;
                returned.paths().map(|(_, to)| renamed(to, self.from))
            }
        }
    }

    fn outcome(&self) -> Result<(), String> {
        let done = self
            .steps
            .last()
            .is_some_and(|step| step.state == ItemState::Done);
        match self.error() {
            Some(error) => Err(error),
            None if done => Ok(()),
            None => Err("没有移动".to_string()),
        }
    }
}

/// 把库里的移动按文件归在一起，按第一步的先后排。同一个文件的几步靠临时名字接上。
pub(in super::super) fn journeys(items: &[Item]) -> Vec<Journey<'_>> {
    let mut journeys = Vec::<Journey<'_>>::new();
    // 停在临时名字上的那个文件 → 第几个。
    let mut parked = HashMap::<&str, usize>::new();
    for item in items {
        let Some((from, to)) = item.paths().filter(|_| item.is_entry()) else {
            continue;
        };
        let index = match parked.remove(from) {
            Some(index) => {
                journeys[index].steps.push(item);
                index
            }
            None => {
                // 接手的那一步没做成，停在临时名字上的改了别的名字：按素材认。
                let earlier = journeys.iter().position(|journey| {
                    is_temporary(from)
                        && !item.target.is_empty()
                        && journey.steps[0].target == item.target
                });
                if let Some(index) = earlier {
                    journeys[index].steps.push(item);
                    continue;
                }
                journeys.push(Journey {
                    from,
                    steps: vec![item],
                });
                journeys.len() - 1
            }
        };
        if is_temporary(to) {
            parked.insert(to, index);
        }
    }
    journeys
}
