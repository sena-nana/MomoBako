//! 文件都放好以后：更新索引，写来历和标签，并到已有的那件上，来源里删掉的放进回收站。

use super::*;

impl Commit<'_> {
    /// 更新索引，让操作记录认下写好的那些，查出每一项的素材编号。
    pub(super) fn index(
        &mut self,
        operation: &mut Operation<'_>,
        plan: &mut Plan,
    ) -> Result<Vec<Placed>, String> {
        if self.placed.is_empty() && plan.folders.is_empty() {
            return Ok(Vec::new());
        }
        let mut changed = plan.folders.iter().cloned().collect::<BTreeSet<_>>();
        let mut files = Vec::new();
        for at in &self.placed {
            let Some(parcel) = plan.parcel(*at) else {
                continue;
            };
            changed.extend(parcel.target.clone());
            files.extend(files_in(parcel));
            for companion in &parcel.companions {
                changed.extend(companion.target.clone());
                files.extend(companion.target.clone());
            }
        }
        // 是用户刚挑过要不要都留的，不再问要不要合成硬链接。
        // 取的时候算过的哈希一起交过去，没再变的不用拿着写锁又读一遍。
        let settled = self
            .placed
            .iter()
            .filter_map(|at| match plan.taken.get(*at) {
                Some(Taken::Parcel(parcel)) => Some(parcel),
                _ => None,
            })
            .flat_map(|parcel| known_contents(parcel))
            .collect::<HashMap<_, _>>();
        self.state
            .sync_gathered_paths(&plan.repo_id, &changed, &settled)?;
        crash_point("gather-indexed");
        operation.settle()?;
        let ids = self.state.asset_ids_at(&plan.repo_id, &files)?;
        let mut placed = Vec::with_capacity(self.placed.len());
        let mut links = Vec::new();
        for at in &self.placed {
            let Some(parcel) = plan.parcel(*at) else {
                continue;
            };
            let Some(path) = parcel.target.clone() else {
                continue;
            };
            for (file, target) in parcel.files.iter().zip(files_in(parcel)) {
                if let Some(from) = &parcel.copied_from {
                    let from = join_relative_path(from, &file.path);
                    links.push(link(from.trim_end_matches('/'), target, file.linked));
                }
            }
            let companions = parcel.companions.iter();
            links.extend(
                companions
                    .clone()
                    .filter_map(|one| Some(link(&path, one.target.clone()?, one.linked))),
            );
            placed.push(Placed {
                index: parcel.index,
                is_folder: parcel.is_folder,
                asset_ids: files_in(parcel)
                    .iter()
                    .filter_map(|file| ids.get(file).cloned())
                    .collect(),
                companions: companions
                    .filter_map(|one| one.target.clone())
                    .map(|target| (target.clone(), ids.get(&target).cloned()))
                    .collect(),
                path,
            });
        }
        self.state
            .record_hardlink_copy_outcomes(&plan.repo_id, links)?;
        Ok(placed)
    }

    /// 给新收进来的写来历和标签，同一件放在几处的每一处都写。它们是新的，撤销时跟着文件一起走，不另外登记。
    /// 库内复制的不是收来的，不写。
    pub(super) fn describe_new(
        &mut self,
        operation: &mut Operation<'_>,
        plan: &mut Plan,
        placed: &[Placed],
    ) -> Result<(), String> {
        if plan.collector.kind == OperationKind::Copy || placed.is_empty() {
            return Ok(());
        }
        let source = plan.collector.code.clone();
        let collected_at = plan.collected_at.clone();
        let library_key = operation.repo().library.clone();
        let tx = operation.connection().transaction().map_err(db_error)?;
        for (entry, at) in placed.iter().zip(&self.placed) {
            let Some(parcel) = plan.parcel(*at) else {
                continue;
            };
            // 几处是同一件要等收集口的主人来记，这时还不会互相带上。
            let companions = entry.companions.iter().filter_map(|(_, id)| id.as_ref());
            for asset_id in entry.asset_ids.iter().chain(companions) {
                // 接着用旧的那件的编号，来历和标签它都有。
                let old = parcel.instead_of.as_ref();
                if old.is_some_and(|old| old.asset_id == *asset_id) {
                    continue;
                }
                let current =
                    load_metadata_map_from_transaction(&tx, asset_id).map_err(db_error)?;
                let patch = origin::for_new(
                    &current,
                    &parcel.metadata,
                    &parcel.tags,
                    &source,
                    &collected_at,
                );
                write_metadata_for_asset_in_transaction(
                    &tx,
                    &library_key,
                    asset_id,
                    &patch,
                    &parcel.origins,
                    &source,
                )
                .map_err(db_error)?;
            }
        }
        tx.commit().map_err(db_error)
    }

    /// 挪动要换掉的，把标签和来历并过去。
    pub(super) fn merge(
        &mut self,
        operation: &mut Operation<'_>,
        plan: &Plan,
        placed: &[Placed],
        response: &mut GatherResponse,
    ) -> Result<(), String> {
        if !self.moves.is_empty() {
            let results = operation.relocate(&self.moves, &NeverCancelled)?;
            for ((from, to), result) in self.moves.iter().zip(results) {
                let Err(reason) = result else { continue };
                // 没挪成的还在原处。
                for merge in &mut self.merges {
                    if let Target::Library(existing) = &mut merge.into {
                        if existing.path == *to {
                            existing.path = from.clone();
                            merge.replaced = false;
                        }
                    }
                }
                log(
                    "warn",
                    "replaceFailed",
                    "旧的那件没能挪过来。",
                    serde_json::json!({ "repoId": plan.repo_id, "reason": reason }),
                );
            }
        }
        // 库里已有的那件不归别的程序管，它们只能补来历和标签。
        let only_origin = plan.collector.origin.is_other_program();
        for mut merge in self.merges.drain(..) {
            if only_origin {
                merge.metadata.retain(|key, _| origin::is_origin(key));
            }
            // 拿文件名顶上的标题只给新来的用，已有的那件空着标题是用户清掉的。
            let named_by_file = |key: &str| {
                let by = merge.origins.get(key);
                by.is_some_and(|by| by == FILENAME_ORIGIN)
            };
            merge.metadata.retain(|key, _| !named_by_file(key));
            let existing = match merge.into {
                Target::Library(existing) => existing,
                Target::Earlier(at) => {
                    let entry = self.placed.iter().position(|placed| *placed == at);
                    let Some(entry) = entry.and_then(|entry| placed.get(entry)) else {
                        let failure = Failure::passing("importRejected", "和它一样的那件没放成");
                        response
                            .failed
                            .push(failed(merge.index, merge.name, failure));
                        continue;
                    };
                    Existing {
                        path: entry.path.clone(),
                        asset_id: entry.asset_ids.first().cloned(),
                    }
                }
            };
            let mut merged = false;
            if let Some(asset_id) = &existing.asset_id {
                let revision = operation.fill_asset(
                    asset_id,
                    &plan.collector.code,
                    &merge.origins,
                    |now| origin::for_existing(now, &merge.metadata, &merge.tags),
                )?;
                merged = revision.is_some();
            }
            // 文件夹没有放标签和来历的地方，要说一声没有并。
            let unmerged = existing.asset_id.is_none()
                && !(merge.metadata.is_empty() && merge.tags.is_empty());
            let thumbnail_path = match &existing.asset_id {
                Some(asset_id) => operation
                    .connection()
                    .query_row(
                        "SELECT thumbnail_path FROM assets WHERE asset_id = ?1",
                        [asset_id],
                        |row| row.get::<_, Option<String>>(0),
                    )
                    .optional()
                    .map_err(db_error)?
                    .flatten(),
                None => None,
            };
            response.duplicates.push(GatherDuplicate {
                thumbnail_path,
                index: merge.index,
                name: merge.name,
                path: existing.path,
                is_folder: existing.asset_id.is_none(),
                asset_id: existing.asset_id,
                merged,
                unmerged,
                replaced: merge.replaced,
            });
        }
        Ok(())
    }

    /// 来源里已经删掉的，收进来以后直接放进回收站。
    pub(super) fn discard(
        &self,
        operation: &mut Operation<'_>,
        plan: &mut Plan,
    ) -> Result<(), String> {
        let mut paths = Vec::new();
        for at in &self.placed {
            let Some(parcel) = plan.parcel(*at).filter(|parcel| parcel.trashed) else {
                continue;
            };
            paths.extend(parcel.target.clone());
            paths.extend(
                parcel
                    .companions
                    .iter()
                    .filter_map(|one| one.target.clone()),
            );
        }
        if paths.is_empty() {
            return Ok(());
        }
        let results = operation.trash(&paths, &NeverCancelled)?;
        browser::all_done("放进回收站", results)
    }
}
