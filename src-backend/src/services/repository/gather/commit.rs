//! 进库：拿着写锁，把取好的一次放进资源库，算一件事。
//!
//! 先核对暂存里的还是取来时那份、查重、定名字，写下计划；再向操作记录说好要写到哪，逐项改名过去，绝不覆盖；
//! 最后更新索引，写来历和标签，并到已有的那件上。计划写好以后断在哪一步，照着它再走一遍就能接上：暂存里没有、
//! 目标位置上有的是放过了的，只补来历；暂存里还有的重新查重、定名。

use std::{cell::Cell, collections::BTreeSet, rc::Rc};

use super::*;
use duplicates::{Existing, Library};
use naming::Names;
use rules::Rules;
use staging::Companion;
use take::Already;

mod settle;

/// 谁收的、怎么说。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(in super::super) struct Collector {
    pub(in super::super) origin: Origin,
    pub(in super::super) kind: OperationKind,
    /// 写进素材的 `collectedBy`。
    pub(in super::super) code: String,
    pub(in super::super) sentence: Sentence,
    pub(in super::super) note: Option<String>,
}

/// 「最近做过的事」里的一句：`{before} 3 项{after}`，只有一件又知道名字时用 `single` 代替数字。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(in super::super) struct Sentence {
    pub(in super::super) before: String,
    pub(in super::super) single: Option<String>,
    pub(in super::super) after: String,
}

impl Sentence {
    pub(in super::super) fn counted(before: impl Into<String>) -> Self {
        Self {
            before: before.into(),
            ..Self::default()
        }
    }

    fn tell(&self, count: usize) -> String {
        let Self {
            before,
            single,
            after,
        } = self;
        match single {
            _ if count == 0 => format!("{before}的库里都有了，标签和来历并了过去"),
            Some(name) => format!("{before}「{name}」{after}"),
            None => format!("{before} {count} 项{after}"),
        }
    }
}

/// 进库计划，断电以后照着它接着放。
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Plan {
    repo_id: String,
    on_duplicate: DuplicateChoice,
    collector: Collector,
    collected_at: String,
    folders: Vec<String>,
    keep_twins: bool,
    notes: Option<watch::Notes>,
    taken: Vec<Taken>,
}

impl Plan {
    pub(super) fn new(job: &Job<'_>, taken: Vec<Taken>) -> Self {
        let mut notes = job.notes.clone();
        if let Some(notes) = &mut notes {
            notes.keep(&taken.iter().map(Taken::index).collect());
        }
        Self {
            notes,
            repo_id: job.repo_id.clone(),
            on_duplicate: job.on_duplicate,
            collector: job.collector.clone(),
            collected_at: now_rfc3339(),
            folders: job.folders.clone(),
            keep_twins: job.keep_twins,
            taken,
        }
    }

    pub(super) fn len(&self) -> usize {
        self.taken.len()
    }

    /// 放好以后、暂存删掉以前，把从盯着的文件夹收的记进收过的。
    pub(super) fn note(
        &self,
        state: &RepositoryState,
        response: &GatherResponse,
    ) -> Result<(), String> {
        match &self.notes {
            Some(notes) => watch::note_collected(state, notes, response),
            None => Ok(()),
        }
    }

    /// 第几项，一定是取来的。
    fn parcel(&mut self, at: usize) -> Option<&mut Parcel> {
        match self.taken.get_mut(at) {
            Some(Taken::Parcel(parcel)) => Some(parcel),
            _ => None,
        }
    }
}

/// 放好的一项。
pub(in super::super) struct Placed {
    pub(in super::super) index: usize,
    pub(in super::super) path: String,
    pub(in super::super) is_folder: bool,
    /// 里面每个文件的素材编号；自己就是文件时只有它自己。
    pub(in super::super) asset_ids: Vec<String>,
    /// 同一份内容的另外几处，路径和素材编号。
    pub(in super::super) companions: Vec<(String, Option<String>)>,
}

/// 拿着写锁调用。没有一项放进库里就出错时，计划作废；放了一部分才出错的，留着计划下次接着做。
pub(super) fn commit(
    state: &RepositoryState,
    staging: &Staging,
    plan: &mut Plan,
    after: &mut After<'_>,
    response: &mut GatherResponse,
) -> Result<(), String> {
    let counted = Rc::new(Cell::new(plan.len()));
    let sentence = plan.collector.sentence.clone();
    let mut operation = Operation::begin(
        state,
        &plan.repo_id,
        plan.collector.origin.clone(),
        plan.collector.kind,
        {
            let counted = counted.clone();
            move |_| sentence.tell(counted.get())
        },
    )?;
    let root = PathBuf::from(&operation.repo().summary.path);
    let mut commit = Commit {
        state,
        staging,
        names: Names::new(&root),
        root: &root,
        placed: Vec::new(),
        merges: Vec::new(),
        moves: Vec::new(),
        superseded: Vec::new(),
        started: false,
    };
    let result = commit.run(&mut operation, plan, after, response);
    let started = commit.started;
    if let Err(error) = result {
        if !started {
            staging.drop_plan();
        }
        log(
            "error",
            "commitFailed",
            "收进来的东西没能全部放进资源库。",
            serde_json::json!({ "repoId": plan.repo_id, "started": started, "error": error }),
        );
        return Err(error);
    }
    counted.set(
        response.collected.len()
            + response
                .duplicates
                .iter()
                .filter(|one| one.replaced)
                .count(),
    );
    let known = response
        .duplicates
        .iter()
        .filter(|one| !one.replaced)
        .count();
    let known = (known > 0 && counted.get() > 0).then(|| format!("还有 {known} 项库里有了"));
    let notes = [plan.collector.note.clone(), known];
    let note = notes.into_iter().flatten().collect::<Vec<_>>().join("，");
    response.operation_id = operation.finish(Some(note).filter(|note| !note.is_empty()))?;
    Ok(())
}

/// 要并到库里那件上的一项。
struct Merge {
    index: usize,
    name: String,
    into: Target,
    metadata: BTreeMap<String, serde_json::Value>,
    tags: Vec<String>,
    /// 哪些字段不是用户的，是谁填的。
    origins: Origins,
    replaced: bool,
}

/// 并到哪件上。
enum Target {
    Library(Existing),
    /// 这一批里前面的第几项。
    Earlier(usize),
}

struct Commit<'c> {
    state: &'c RepositoryState,
    staging: &'c Staging,
    root: &'c Path,
    names: Names<'c>,
    /// 放好的：计划里的第几项，要不要算在这次收的里面。
    placed: Vec<usize>,
    merges: Vec<Merge>,
    /// 换掉旧的：从哪挪到哪。
    moves: Vec<(String, String)>,
    /// 先进回收站、给新的让位置的：在哪，第几项接着用。
    superseded: Vec<(String, usize)>,
    /// 库里已经多了东西。
    started: bool,
}

impl Commit<'_> {
    fn run(
        &mut self,
        operation: &mut Operation<'_>,
        plan: &mut Plan,
        after: &mut After<'_>,
        response: &mut GatherResponse,
    ) -> Result<(), String> {
        let library_key = operation.repo().library.clone();
        let rules = Rules::load(operation.connection(), &library_key)?;
        let to_place = self.decide(operation, plan, &rules, response)?;
        if !to_place.is_empty() || !plan.folders.is_empty() {
            self.staging.save_plan(plan)?;
            crash_point("gather-planned");
            self.place(operation, plan, &to_place, response)?;
        }
        let placed = self.index(operation, plan)?;
        self.describe_new(operation, plan, &placed)?;
        self.merge(operation, plan, &placed, response)?;
        if let Some(after) = after {
            after(operation, &placed, &response.duplicates)?;
        }
        self.discard(operation, plan)?;
        for entry in placed {
            response.collected.push(GatheredEntry {
                index: entry.index,
                asset_id: entry
                    .asset_ids
                    .first()
                    .filter(|_| !entry.is_folder)
                    .cloned(),
                path: entry.path,
                is_folder: entry.is_folder,
            });
        }
        response.collected.sort_by_key(|entry| entry.index);
        response.duplicates.sort_by_key(|entry| entry.index);
        response.failed.sort_by_key(|entry| entry.index);
        Ok(())
    }

    /// 每一项是放进去、并过去还是挪过来，放的定好名字。交回要放的是第几项。
    fn decide(
        &mut self,
        operation: &mut Operation<'_>,
        plan: &mut Plan,
        rules: &Rules,
        response: &mut GatherResponse,
    ) -> Result<Vec<usize>, String> {
        let repo_id = plan.repo_id.clone();
        let library_key = operation.repo().library.clone();
        let (choice, keep_twins) = (plan.on_duplicate, plan.keep_twins);
        let renames = tags::pointers(operation.connection(), &library_key).map_err(db_error)?;
        let mut to_place = Vec::new();
        // 这一批里已经见过的内容 → 第几项。
        let mut seen = HashMap::<(u64, String), usize>::new();
        for at in 0..plan.taken.len() {
            let parcel = match &mut plan.taken[at] {
                Taken::Parcel(parcel) => parcel,
                Taken::Already(already) => {
                    let already = already.clone();
                    self.settle_already(&repo_id, already, choice)?;
                    continue;
                }
            };
            for tag in rules.tags_for(&parcel.parent) {
                if !parcel.tags.contains(tag) {
                    parcel.tags.push(tag.clone());
                }
            }
            // 程序写进来的旧名字换成并过去的那个。
            if let Some(tags) = renames.tags(&parcel.tags) {
                parcel.tags = tags;
            }
            renames.metadata(&mut parcel.metadata);
            if let Some(target) = &parcel.target {
                // 上次断掉的：放过的只补来历；后来出了库的不再放一遍，它也算收过。
                if !operation::occupied(&self.staging.path(&parcel.staged)) {
                    if operation::occupied(&self.root.join(target)) {
                        self.placed.push(at);
                        self.started = true;
                    } else if parcel.compare {
                        // 挪到库里别处去的，来历和标签补到那一件上。
                        let library = Library {
                            connection: operation.connection(),
                            repo_id: &library_key,
                            root: self.root,
                        };
                        let moved = library.find(parcel)?;
                        self.merges.extend(moved.map(|existing| Merge {
                            index: parcel.index,
                            name: parcel.name.clone(),
                            into: Target::Library(existing),
                            metadata: parcel.metadata.clone(),
                            tags: parcel.tags.clone(),
                            origins: parcel.origins.clone(),
                            replaced: false,
                        }));
                    }
                    continue;
                }
            }
            if !is_unchanged(self.staging, parcel) {
                let failure = Failure::passing("sourceChanged", "文件还在变，等它写完再收");
                response
                    .failed
                    .push(failed(parcel.index, parcel.name.clone(), failure));
                continue;
            }
            if let Some(old) = &parcel.instead_of {
                if let Some(path) = old.current_path(operation.connection(), self.root)? {
                    parcel.target = Some(path.clone());
                    self.superseded.push((path, at));
                    to_place.push(at);
                    continue;
                }
            }
            if parcel.compare && choice != DuplicateChoice::KeepBoth {
                let library = Library {
                    connection: operation.connection(),
                    repo_id: &library_key,
                    root: self.root,
                };
                let known = library.find(parcel)?;
                let content = parcel.files.first().filter(|file| file.size > 0);
                let content = content
                    .filter(|_| !parcel.is_folder && !keep_twins)
                    .map(|file| (file.size, file.hash.clone()));
                let into = known.map(Target::Library).or_else(|| {
                    let earlier = seen.get(content.as_ref()?)?;
                    Some(Target::Earlier(*earlier))
                });
                if let Some(into) = into {
                    let mut merge = Merge {
                        index: parcel.index,
                        name: parcel.name.clone(),
                        into,
                        metadata: parcel.metadata.clone(),
                        tags: parcel.tags.clone(),
                        origins: parcel.origins.clone(),
                        replaced: false,
                    };
                    if choice == DuplicateChoice::Replace {
                        let (parent, name) = (parcel.parent.clone(), parcel.name.clone());
                        self.replace(&mut merge, &parent, &name);
                    }
                    self.merges.push(merge);
                    continue;
                }
                if let Some(content) = content {
                    seen.insert(content, at);
                }
            }
            let target = self
                .names
                .claim(&parcel.parent, &parcel.name, parcel.is_folder);
            parcel.target = Some(target);
            for companion in &mut parcel.companions {
                let target = self.names.claim(&companion.parent, &companion.name, false);
                companion.target = Some(target);
            }
            to_place.push(at);
        }
        Ok(to_place)
    }

    /// 本来就在库里的：它自己就是已有的那件，没有什么可并的。
    fn settle_already(
        &mut self,
        repo_id: &str,
        already: Already,
        choice: DuplicateChoice,
    ) -> Result<(), String> {
        let ids = self
            .state
            .asset_ids_at(repo_id, std::slice::from_ref(&already.path))?;
        let mut merge = Merge {
            index: already.index,
            name: already.name.clone(),
            into: Target::Library(Existing {
                asset_id: ids.get(&already.path).cloned(),
                path: already.path,
            }),
            metadata: BTreeMap::new(),
            tags: Vec::new(),
            origins: Origins::new(),
            replaced: false,
        };
        if choice == DuplicateChoice::Replace {
            self.replace(&mut merge, &already.parent, &already.name);
        }
        self.merges.push(merge);
        Ok(())
    }

    /// 换掉旧的：内容一样，把旧的挪到新的位置、改成新的名字，它的编号和记录都还在。已经在那儿的不用挪。
    fn replace(&mut self, merge: &mut Merge, parent: &str, name: &str) {
        let Target::Library(existing) = &mut merge.into else {
            return;
        };
        merge.replaced = true;
        let wanted = join_relative_path(parent, name);
        if operation::folded(&existing.path) == operation::folded(&wanted) {
            return;
        }
        if let Some((_, to)) = self.moves.iter().find(|(from, _)| *from == existing.path) {
            existing.path = to.clone();
            return;
        }
        let is_folder = existing.asset_id.is_none();
        let to = self.names.claim(parent, name, is_folder);
        self.moves.push((existing.path.clone(), to.clone()));
        existing.path = to;
    }

    /// 说好写到哪，再逐项改名过去。一项放不成不影响别的。
    fn place(
        &mut self,
        operation: &mut Operation<'_>,
        plan: &mut Plan,
        to_place: &[usize],
        response: &mut GatherResponse,
    ) -> Result<(), String> {
        self.make_way(operation, plan)?;
        let folders = plan.folders.iter().map(|folder| (folder.clone(), true));
        let mut targets = folders.collect::<Vec<_>>();
        for at in to_place {
            let Some(parcel) = plan.parcel(*at) else {
                continue;
            };
            targets.extend(
                parcel
                    .target
                    .clone()
                    .map(|target| (target, parcel.is_folder)),
            );
            let companions = parcel.companions.iter();
            targets.extend(companions.filter_map(|one| Some((one.target.clone()?, false))));
        }
        let targets = targets
            .iter()
            .map(|(path, is_folder)| (path.as_str(), *is_folder));
        operation.expect(&Expected::outermost_new(self.root, targets))?;
        for folder in &plan.folders {
            fs::create_dir_all(self.root.join(folder)).map_err(io_error)?;
            self.started = true;
            operation.placed(folder)?;
        }
        for at in to_place {
            let mut renamed = false;
            let Some(parcel) = plan.parcel(*at) else {
                continue;
            };
            match self.put(operation, parcel, &mut renamed) {
                Ok(()) => {
                    self.placed.push(*at);
                    self.started = true;
                }
                Err(error) => {
                    let failure = Failure::passing("importRejected", error);
                    response
                        .failed
                        .push(failed(parcel.index, parcel.name.clone(), failure));
                }
            }
            if renamed {
                self.staging.save_plan(plan)?;
            }
            crash_point("gather-placed");
        }
        Ok(())
    }

    /// 要换掉的先进回收站，撤的时候跟着回来。没挪开的，新的另起一个名字。
    fn make_way(&mut self, operation: &mut Operation<'_>, plan: &mut Plan) -> Result<(), String> {
        let superseded = std::mem::take(&mut self.superseded);
        if superseded.is_empty() {
            return Ok(());
        }
        let paths = superseded.iter().map(|(path, _)| path.clone());
        let results = operation.trash(&paths.collect::<Vec<_>>(), &NeverCancelled)?;
        self.started = true;
        crash_point("gather-made-way");
        let mut renamed = false;
        for ((path, at), result) in superseded.into_iter().zip(results) {
            let Err(reason) = result else { continue };
            log(
                "warn",
                "supersededLeft",
                "旧的那件没能挪进回收站，新的另放一份。",
                serde_json::json!({ "path": path, "reason": reason }),
            );
            let Some(parcel) = plan.parcel(at) else {
                continue;
            };
            let target = self.names.claim(&parcel.parent, &parcel.name, false);
            parcel.target = Some(target);
            renamed = true;
        }
        if renamed {
            self.staging.save_plan(plan)?;
        }
        Ok(())
    }

    fn put(
        &mut self,
        operation: &mut Operation<'_>,
        parcel: &mut Parcel,
        renamed: &mut bool,
    ) -> Result<(), String> {
        let Some(target) = parcel.target.clone() else {
            return Err("还没有定名字".to_string());
        };
        let slot = Slot {
            staged: &parcel.staged,
            parent: &parcel.parent,
            name: &parcel.name,
            is_folder: parcel.is_folder,
        };
        let placed = self.put_one(operation, slot, target.clone())?;
        *renamed |= placed != target;
        parcel.target = Some(placed);
        for companion in &mut parcel.companions {
            let Companion {
                staged,
                parent,
                name,
                target,
                ..
            } = companion;
            let Some(wanted) = target.clone() else {
                continue;
            };
            let slot = Slot {
                staged,
                parent,
                name,
                is_folder: false,
            };
            // 主要的那份已经放好了，少了另外一处也算收进来了。
            let placed = self.put_one(operation, slot, wanted.clone());
            *target = placed
                .inspect_err(|error| {
                    log(
                        "warn",
                        "companionFailed",
                        "同一份内容的另一处没放成。",
                        serde_json::json!({ "path": wanted, "error": error }),
                    );
                })
                .ok();
            *renamed |= *target != Some(wanted);
        }
        Ok(())
    }

    /// 改名过去。定好名字以后别的程序刚好放了同名的，换个序号再来，不碰它的。
    fn put_one(
        &mut self,
        operation: &mut Operation<'_>,
        slot: Slot<'_>,
        mut target: String,
    ) -> Result<String, String> {
        let staged = self.staging.path(slot.staged);
        for _ in 0..8 {
            let to = self.root.join(&target);
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent).map_err(io_error)?;
            }
            #[cfg(test)]
            test_support::gather_placing(&to);
            match move_in(&staged, &to) {
                Ok(()) => {
                    operation::flush_folders(&staged, &to);
                    // 后面还有很多件要放，这期间用户改了它，撤的时候要认得出来。
                    if let Err(error) = operation.placed(&target) {
                        log(
                            "warn",
                            "placedNotNoted",
                            "放好的一件没能当场记下大小和时间，收尾时再记。",
                            serde_json::json!({ "path": target, "error": error }),
                        );
                    }
                    return Ok(target);
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    operation.withdraw(&target)?;
                    target = self.names.claim(slot.parent, slot.name, slot.is_folder);
                    operation.expect(&[Expected::new(&target, slot.is_folder)])?;
                }
                Err(error) => return Err(io_error(error)),
            }
        }
        Err("这个名字一直被别的程序占着".to_string())
    }
}

/// 要放的一处。
struct Slot<'s> {
    staged: &'s str,
    parent: &'s str,
    name: &'s str,
    is_folder: bool,
}

/// 这一项里每个文件在库里的路径，和 `files` 一一对应。
fn files_in(parcel: &Parcel) -> Vec<String> {
    let Some(target) = &parcel.target else {
        return Vec::new();
    };
    let path = |file: &staging::StagedFile| match file.path.as_str() {
        "" => target.clone(),
        path => join_relative_path(target, path),
    };
    parcel.files.iter().map(path).collect()
}

/// 这一项和它的另外几处各是什么内容。
fn known_contents(parcel: &Parcel) -> Vec<(String, KnownContent)> {
    let known = |file: &staging::StagedFile| KnownContent {
        size_bytes: file.stamp.0,
        modified_at: file.stamp.1.clone(),
        hash: file.hash.clone(),
    };
    let own = files_in(parcel)
        .into_iter()
        .zip(parcel.files.iter().map(known));
    let others = parcel.companions.iter().filter_map(|one| {
        let file = parcel.files.first()?;
        Some((one.target.clone()?, known(file)))
    });
    own.chain(others).collect()
}

fn link(source: &str, target: String, linked: bool) -> HardlinkCopyOutcome {
    HardlinkCopyOutcome {
        source_path: Some(source.to_string()),
        target_path: target,
        link_state: if linked { "linked" } else { "copiedFallback" }.to_string(),
    }
}

/// 暂存里的还是取来时那份。硬链接来的，用户在这中间改了原文件，它也跟着变了，哈希就不对了。
fn is_unchanged(staging: &Staging, parcel: &Parcel) -> bool {
    let staged = staging.path(&parcel.staged);
    parcel.files.iter().all(|file| {
        let path = match file.path.as_str() {
            "" => staged.clone(),
            path => staged.join(path),
        };
        operation::file_stamp(&path).is_ok_and(|stamp| stamp == file.stamp)
    })
}

/// 从暂存移进库里，目标有东西就失败。库里的这个文件夹挂在别的盘上时改不了名，先复制到它旁边再改名。
fn move_in(staged: &Path, to: &Path) -> std::io::Result<()> {
    match operation::rename_without_replacing(staged, to) {
        Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {}
        result => return result,
    }
    let name = to.file_name().unwrap_or_default().to_string_lossy();
    let id = operation::unique_suffix(&name);
    let beside = to.with_file_name(format!(".momobako-part-{}", safe_prefix(&id, 16)));
    let moved =
        copy_over(staged, &beside).and_then(|()| operation::rename_without_replacing(&beside, to));
    let used = if moved.is_ok() { staged } else { &beside };
    let removed = match used.is_dir() {
        true => fs::remove_dir_all(used),
        false => fs::remove_file(used),
    };
    if let Err(error) = removed {
        log(
            "warn",
            "copyLeft",
            "跨盘复制用过的文件没能删掉。",
            serde_json::json!({ "error": error.to_string() }),
        );
    }
    moved
}

fn copy_over(from: &Path, to: &Path) -> std::io::Result<()> {
    if from.is_dir() {
        fs::create_dir(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_over(&entry.path(), &to.join(entry.file_name()))?;
        }
        return Ok(());
    }
    let mut output = File::create_new(to)?;
    std::io::copy(&mut File::open(from)?, &mut output)?;
    web_mark::carry_web_mark(from, to);
    output.set_modified(fs::metadata(from)?.modified()?)?;
    output.sync_all()
}

/// 测试里模拟断电的位置。
fn crash_point(point: &str) {
    #[cfg(test)]
    test_support::operation_crash_point(point);
    #[cfg(not(test))]
    let _ = point;
}
