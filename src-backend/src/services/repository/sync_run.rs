//! 整库同步：扫一遍来源，把和库里不一样的写进去。
//!
//! 算法：
//! 1. 先读库里现在的样子（[`Known`]），再列文件。次序不能反：列的时候有人改了，写入以前核对得出来。
//! 2. 记下增减过文件的文件夹（`sync_neighbours.rs`），再把不见了的和没见过的认一遍搬家（[`find_moves`]），
//!    一个文件夹连同里面的一起写。
//! 3. 逐个文件比，没变的跳过（`sync_unchanged.rs`）。剩下的分批：算哈希、问插件、取颜色都在外面做，
//!    做好了才开一个短事务写这一批。每批各占一次写锁，用户的操作插得进来；中断了，写好的留着，下次接着做。
//! 4. 再标不见了的，最后写文件夹和来源管理的那些。
//!
//! 分段以后，看到的和写进去的中间隔着别人的改动，所以每一行写以前重新读一次：已经不是开头看到的那一行、
//! 文件又不在了（或者标丢失时又在了），都原样留着，收尾以后重新扫一遍，最多 [`MAX_ROUNDS`] 遍。这样刚改的名、
//! 刚贴的标签不会被盖掉，刚移走的不会被当成丢失。列文件的途中有人删了、移了文件夹，来源可能整个报错，也照
//! 有人在改处理。
//!
//! 写锁按时间分段：写到 [`WRITE_SLICE`] 就提交，剩下的下一段接着写。硬盘再慢，别的操作也只等这么久。

use std::cell::{Cell, RefCell};
use std::time::Instant;

use super::*;

/// 一次准备多少个文件，准备好的一起写。
const WRITE_BATCH: usize = 512;

/// 占着写锁写多久就提交一次。
const WRITE_SLICE: Duration = Duration::from_millis(200);

/// 从没完整同步过的资源库还没有东西给人看，一段写多些：分得越细，数据库整理得越勤，总共越慢。
const FIRST_WRITE_BATCH: usize = 8192;
const FIRST_WRITE_SLICE: Duration = Duration::from_secs(1);

/// 列文件的途中有人在改、来源报了错的，等这么久再重新扫。
const LIST_AGAIN_AFTER: Duration = Duration::from_millis(200);

/// 有人同时在改时最多扫几遍，再剩下的交给监听和下一次同步。
pub(super) const MAX_ROUNDS: usize = 3;

/// 两段写入之间至少让出这么久。等写锁的每 10 毫秒看一次，短了插不进来。
const LET_OTHERS_IN: Duration = Duration::from_millis(12);

/// 整库扫描写的事件记的来由。
const SCAN_ORIGIN: &str = "scan";

type Work<'a> = &'a mut dyn FnMut(&Transaction<'_>) -> Result<(), String>;

/// 拿着写锁做一段事。
pub(crate) type Locked<'a> =
    &'a dyn Fn(&mut dyn FnMut() -> Result<(), String>) -> Result<(), String>;

/// 同步从哪里读、往哪里写。
pub(super) trait SyncStore {
    fn read(&self, work: Work<'_>) -> Result<(), String>;
    /// 一段写入，要么全写进去，要么都没有。
    fn write(&self, work: Work<'_>) -> Result<(), String>;
}

/// 每一段各开各的事务，写的那段先拿写锁。每段以前都重新认一次位置上还是不是这个资源库。
pub(super) struct InSteps<'a> {
    state: &'a RepositoryState,
    library: &'a LibraryKey,
    /// 没有的是调用方已经拿着写锁，不用让。
    locked: Option<Locked<'a>>,
    written_at: Cell<Option<Instant>>,
}

impl<'a> InSteps<'a> {
    pub(super) fn new(
        state: &'a RepositoryState,
        library: &'a LibraryKey,
        locked: Option<Locked<'a>>,
    ) -> Self {
        Self {
            state,
            library,
            locked,
            written_at: Cell::new(None),
        }
    }

    fn open(&self) -> Result<Connection, String> {
        let repo = self.state.load_repository_record(self.library.repo_id())?;
        if repo.library != *self.library {
            return Err("这个位置上换成了别的资源库，同步停下了。".to_string());
        }
        self.state.open_repository_connection(&repo)
    }
}

impl SyncStore for InSteps<'_> {
    fn read(&self, work: Work<'_>) -> Result<(), String> {
        let mut connection = self.open()?;
        let tx = connection.transaction().map_err(db_error)?;
        work(&tx)
    }

    fn write(&self, work: Work<'_>) -> Result<(), String> {
        let mut step = || {
            let mut connection = self.open()?;
            let immediate = rusqlite::TransactionBehavior::Immediate;
            let tx = connection
                .transaction_with_behavior(immediate)
                .map_err(db_error)?;
            work(&tx)?;
            tx.commit().map_err(db_error)
        };
        let Some(locked) = self.locked else {
            return step();
        };
        if let Some(at) = self.written_at.get() {
            std::thread::sleep(LET_OTHERS_IN.saturating_sub(at.elapsed()));
        }
        let result = locked(&mut step);
        self.written_at.set(Some(Instant::now()));
        result
    }
}

/// 全在调用方的一个事务里：重建数据库时，要么整个建好，要么没建。
pub(super) struct Within<'a>(pub(super) &'a Transaction<'a>);

impl SyncStore for Within<'_> {
    fn read(&self, work: Work<'_>) -> Result<(), String> {
        work(self.0)
    }

    fn write(&self, work: Work<'_>) -> Result<(), String> {
        work(self.0)
    }
}

impl dyn SyncStore + '_ {
    fn reading<T>(
        &self,
        mut work: impl FnMut(&Transaction<'_>) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut answer = None;
        self.read(&mut |tx| {
            answer = Some(work(tx)?);
            Ok(())
        })?;
        answer.ok_or_else(|| "sync step did not run".to_string())
    }

    fn writing<T>(
        &self,
        mut work: impl FnMut(&Transaction<'_>) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut answer = None;
        self.write(&mut |tx| {
            answer = Some(work(tx)?);
            Ok(())
        })?;
        answer.ok_or_else(|| "sync step did not run".to_string())
    }
}

/// 整库同步。`wanted_again` 在扫完一遍以后问：又有人要同步的话再来一遍。`held` 交回还留着没写的搬家：
/// 做完了是最后一遍的，没做完是断掉以前留下的那些。
pub(super) fn sync_repository_files(
    service_root: &Path,
    repo: &RepositoryRecord,
    store: &dyn SyncStore,
    cancellation: &dyn CancellationCheck,
    wanted_again: &dyn Fn() -> bool,
    held: &mut HeldMoves,
) -> Result<SyncResult, String> {
    let mirror_keys = source_metadata_mirror_keys(service_root, &repo.backend_record.plugin_id);
    let run = SyncRun::new(
        service_root,
        repo,
        store,
        cancellation,
        SCAN_ORIGIN,
        mirror_keys,
    );
    let mut rounds = 0;
    loop {
        rounds += 1;
        run.contested.set(0);
        run.listing_failed.set(false);
        let samples = match run.round(held) {
            Ok(samples) => samples,
            Err(error) if run.listing_failed.get() && rounds < MAX_ROUNDS => {
                crate::app_log!(
                    "warn",
                    "repository.sync",
                    "listAgain",
                    "列文件时出错，资源库还在，可能有人正在移动或删除，重新扫一遍。",
                    serde_json::json!({
                        "repoId": repo.summary.repo_id, "round": rounds, "error": error,
                    })
                );
                std::thread::sleep(LIST_AGAIN_AFTER);
                cancellation.checkpoint()?;
                continue;
            }
            Err(error) => return Err(error),
        };
        let contested = run.contested.get();
        let again = contested > 0 && rounds < MAX_ROUNDS;
        let result = run.total.borrow();
        run.log(
            "syncComplete",
            "资源库同步写入完成。",
            serde_json::json!({
                "round": rounds,
                "scannedFiles": result.scanned_files,
                "createdAssets": result.created_assets,
                "updatedAssets": result.updated_assets,
                "unchangedAssets": result.unchanged_assets,
                "deletedAssets": result.deleted_assets,
                "createdEvents": result.created_events,
                "hardlinkCandidates": result.hardlink_candidates,
                "changed": result.changed,
                "changedMeanwhile": contested,
                "samplePaths": samples,
            }),
        );
        drop(result);
        if !wanted_again() && !again {
            return Ok(run.total.into_inner());
        }
    }
}

/// 一次同步。整库的和监听报来几条路径的都用它比、用它写。
pub(super) struct SyncRun<'a> {
    service_root: &'a Path,
    repo: &'a RepositoryRecord,
    repo_root: PathBuf,
    disk: Disk,
    store: &'a dyn SyncStore,
    cancellation: &'a dyn CancellationCheck,
    /// 事件里记的来由。
    origin: &'static str,
    mirror_keys: Vec<String>,
    /// 一次准备多少个文件。
    batch: Cell<usize>,
    /// 占着写锁写多久。
    pub(super) slice: Cell<Duration>,
    /// 写到第几段了。
    slices: Cell<usize>,
    /// 这一遍是列文件时出的错，再扫一遍也许就好。
    pub(super) listing_failed: Cell<bool>,
    /// 这一遍里碰上别人同时在改、先留着的。
    contested: Cell<usize>,
    total: RefCell<SyncResult>,
}

/// 一批里准备好了要写的一个文件。
struct Ready<'a> {
    file: &'a DiscoveredFile,
    /// 默认值这次以后算补齐到哪里。
    stamp: String,
    /// 只记一笔问过了，素材本身没有要写的。
    stamp_only: bool,
    palette: Vec<String>,
    skip_hardlink: bool,
}

impl<'a> SyncRun<'a> {
    pub(super) fn new(
        service_root: &'a Path,
        repo: &'a RepositoryRecord,
        store: &'a dyn SyncStore,
        cancellation: &'a dyn CancellationCheck,
        origin: &'static str,
        mirror_keys: Vec<String>,
    ) -> Self {
        Self {
            service_root,
            repo,
            repo_root: PathBuf::from(&repo.summary.path),
            disk: Disk::of(repo),
            store,
            cancellation,
            origin,
            mirror_keys,
            batch: Cell::new(WRITE_BATCH),
            slice: Cell::new(WRITE_SLICE),
            slices: Cell::new(0),
            listing_failed: Cell::new(false),
            contested: Cell::new(0),
            total: RefCell::new(SyncResult {
                repo_id: repo.summary.repo_id.clone(),
                ..SyncResult::default()
            }),
        }
    }

    pub(super) fn load_known(&self, tx: &Transaction<'_>) -> Result<Known, rusqlite::Error> {
        Known::load(tx, self.repo, &self.mirror_keys)
    }

    /// 到现在为止的结果，`scanned` 是这一遍扫到的文件数。
    pub(super) fn finish(&self, scanned: usize) -> SyncResult {
        let mut total = self.total.borrow_mut();
        total.scanned_files = scanned as i64;
        total.unchanged_assets =
            (total.scanned_files - total.created_assets - total.updated_assets).max(0);
        total.clone()
    }

    fn log(&self, action: &str, message: &str, context: serde_json::Value) {
        write_sync_log(&self.repo.summary.repo_id, "info", action, message, context);
    }

    fn contest(&self) {
        self.contested.set(self.contested.get() + 1);
    }

    /// 逐个写，写够一段时间就提交，剩下的另开一段。
    pub(super) fn write_in_slices<T>(
        &self,
        items: &[T],
        mut each: impl FnMut(&Transaction<'_>, &T) -> Result<(), rusqlite::Error>,
    ) -> Result<(), String> {
        let mut next = 0;
        while next < items.len() {
            self.cancellation.checkpoint()?;
            next = self.store.writing(|tx| {
                self.slices.set(self.slices.get() + 1);
                let started = Instant::now();
                let mut at = next;
                while at < items.len() {
                    each(tx, &items[at]).map_err(db_error)?;
                    at += 1;
                    if started.elapsed() >= self.slice.get() {
                        break;
                    }
                }
                Ok(at)
            })?;
        }
        Ok(())
    }

    /// 问来源要文件。本机的资源库还在、来源却报错的，多半是列到一半有人删了或移走了什么，记下来好再扫一遍；
    /// 宿主自己拒绝的（没有权限、进程坏了）再问也一样。分批的列表途中丢了的，什么来源都从头再列。用户取消了的
    /// 不算列文件出错，当场停下。
    pub(super) fn listing<T>(&self, answer: Result<T, String>) -> Result<T, String> {
        if answer.is_err() {
            self.cancellation.checkpoint()?;
        }
        answer.inspect_err(|error| {
            let moving =
                self.disk.is_there() && !crate::services::plugin_error::is_host_error(error);
            self.listing_failed.set(moving || is_page_lost(error));
        })
    }

    /// 扫一遍，写进去。返回日志里举例用的几条路径。
    fn round(&self, held: &mut HeldMoves) -> Result<Vec<String>, String> {
        let repo_id = &self.repo.library;
        self.cancellation.checkpoint()?;
        self.store
            .writing(|tx| operation::settle_interrupted_steps(tx, self.service_root, self.repo))?;
        self.log(
            "scanStart",
            "开始扫描资源库文件。",
            serde_json::json!({
                "repoPath": self.repo.summary.path.as_str(),
                "backendPluginId": self.repo.backend_record.plugin_id.as_str(),
            }),
        );
        let (mut known, folders, source) = self.store.reading(|tx| {
            if !was_synced(tx, repo_id)? {
                self.batch.set(FIRST_WRITE_BATCH);
                self.slice.set(FIRST_WRITE_SLICE);
            } else {
                self.batch.set(WRITE_BATCH);
                self.slice.set(WRITE_SLICE);
            }
            let read = || {
                Ok((
                    self.load_known(tx)?,
                    load_directory_records(tx, repo_id)?,
                    SourceTables::read(tx, repo_id)?,
                ))
            };
            read().map_err(db_error)
        })?;
        let mut files = self.listing(list_backend_files(
            self.service_root,
            self.repo,
            &self.repo_root,
            self.cancellation,
        ))?;
        self.cancellation.checkpoint()?;
        self.log(
            "scanFilesDiscovered",
            "资源库文件扫描完成。",
            serde_json::json!({
                "scannedFiles": files.len(),
                "samplePaths": sync_file_sample_paths(&files),
            }),
        );
        let tree = self.listing(list_backend_tree(
            self.service_root,
            self.repo,
            &self.repo_root,
            self.cancellation,
        ))?;
        self.cancellation.checkpoint()?;
        let directories = build_directory_records_from_tree(&self.repo_root, &tree, &files)?;
        let source_state = self.listing(describe_backend_repository_state(
            self.service_root,
            self.repo,
            &self.repo_root,
            self.cancellation,
        ))?;
        self.cancellation.checkpoint()?;

        self.note_disturbed(&files, &known)?;
        let moved = self.adopt(&mut files, &mut known, held)?;
        let held = &*held;
        // 增减都记好了、文件也都在磁盘上了才读记号，后面问插件时看得见旁边现在的样子。
        known.reask = self
            .store
            .reading(|tx| load_noted_folders(tx, repo_id).map_err(db_error))?;
        // 整个文件夹搬了家的，文件夹记录刚才跟着改过。
        let folders = if moved.is_empty() {
            folders
        } else {
            self.store
                .reading(|tx| load_directory_records(tx, repo_id).map_err(db_error))?
        };
        self.write_changed(&mut files, &known, &moved, held, &|_| false)?;
        self.mark_missing(&known, &Scanned::new(&files), held)?;
        let folders = (&folders[..], &directories[..]);
        self.finish_round(&files, folders, &known.reask, held, &source, source_state)?;
        self.finish(files.len());
        Ok(sync_file_sample_paths(&files))
    }

    /// 同一个文件夹里增减过文件的，在增减写进库以前先记下，断在哪里都不会漏。
    fn note_disturbed(&self, files: &[DiscoveredFile], known: &Known) -> Result<(), String> {
        let found = Scanned::new(files);
        let gone = |path: &str| !found.contains(path) && self.disk.lost(path, &found);
        let disturbed = disturbed_folders(files, &known.existing, gone);
        let disturbed = disturbed.into_iter().collect::<Vec<_>>();
        self.write_in_slices(&disturbed, |tx, folder| {
            note_folder(tx, &self.repo.library, folder)
        })
    }

    /// 认出在程序外搬了家的，按文件夹分段写。
    ///
    /// 要比内容的先在外面把哈希算好，占着写锁时不读文件。写以前再核对一遍：旧位置上又有了文件、新位置上的
    /// 没了、记录换过的，整组留到下一遍（[`HeldMoves`]），文件夹只搬一半就认不出来了。只是贴了标签、改了
    /// 评分的照搬，这些跟着素材编号走。
    /// 返回刚写好的，现在的路径。
    fn adopt(
        &self,
        files: &mut [DiscoveredFile],
        known: &mut Known,
        held: &mut HeldMoves,
    ) -> Result<HashSet<String>, String> {
        // 认完、写完了才换掉以前留着的，断在中间的两边都算。
        let mut now = HeldMoves::default();
        hash_arrivals(files, &known.existing, self.cancellation)?;
        let mut adopted = HashSet::new();
        if !may_have_moved(files, &known.existing) {
            *held = now;
            return Ok(adopted);
        }
        let files = &*files;
        let found = Scanned::new(files);
        let moves = self.store.reading(|tx| {
            let lost = |path: &str, _: &_| self.disk.lost(path, &found);
            find_moves(tx, self.repo, files, &known.existing, lost).map_err(db_error)
        })?;
        let paths = files.iter().map(|file| file.relative_path.as_str());
        let paths = paths.collect::<HashSet<_>>();
        // 回收站的位置一段读一次：两段之间可能又有人删了、放回了文件夹。
        let mut trashed = (self.slices.get(), None);
        self.write_in_slices(&moves.into_groups(), |tx, group| {
            let slice = self.slices.get();
            if trashed.0 != slice {
                trashed = (slice, None);
            }
            let places = || TrashedPlaces::new(&self.repo.library, &self.repo_root);
            let fresh = |path: &str| {
                let row = load_existing_asset_record(tx, &self.repo.library, path)?;
                Ok::<_, rusqlite::Error>(same_row(known.existing.get(path), row.as_ref()))
            };
            let same = |path: &str| {
                let row = load_existing_asset_record(tx, &self.repo.library, path)?;
                Ok::<_, rusqlite::Error>(same_asset(known.existing.get(path), row.as_ref()))
            };
            for (source, file) in &group.files {
                let moved = !is_gone(file) && self.disk.lost(source, &found);
                if !moved || !same(source)? || !fresh(&file.relative_path)? {
                    self.contest();
                    now.hold(group);
                    held.hold(group);
                    return Ok(());
                }
            }
            let moved = {
                let trashed = trashed.1.get_or_insert_with(places);
                carry_moved(tx, self.repo, group, &paths, trashed, &mut known.existing)?
            };
            self.total.borrow_mut().changed = true;
            adopted.extend(moved);
            Ok(())
        })?;
        *held = now;
        if !held.is_empty() {
            self.log(
                "movesHeld",
                "认出了搬家，但是有人同时在改，先留着。",
                held.summary(),
            );
        }
        Ok(adopted)
    }

    /// 逐个比，把和库里不一样的分批写进去。`moved` 是刚认出搬了家的，现在的路径，`held` 里的不写；`settled` 说一个文件和别的内容一样时
    /// 不用再记下来问要不要合成硬链接。
    pub(super) fn write_changed(
        &self,
        files: &mut [DiscoveredFile],
        known: &Known,
        moved: &HashSet<String>,
        held: &HeldMoves,
        settled: &dyn Fn(&str) -> bool,
    ) -> Result<(), String> {
        let sources = DefaultSources::load(self.service_root);
        let waiting = files
            .iter()
            .enumerate()
            .filter(|(_, file)| !held.arrives_at(&file.relative_path))
            .filter_map(|(index, file)| {
                let moved = moved.contains(&file.relative_path);
                match known.need(file, moved, &sources) {
                    Need::Nothing => None,
                    Need::Ask(settled) => Some((index, Some(settled))),
                    Need::Write => Some((index, None)),
                }
            })
            .collect::<Vec<_>>();
        // 监听一批批报来的不记，免得淹掉日志。
        if self.origin == SCAN_ORIGIN {
            self.log(
                "writeIndexStart",
                "开始写入资源索引。",
                serde_json::json!({ "scannedFiles": files.len(), "waiting": waiting.len() }),
            );
        }
        for batch in waiting.chunks(self.batch.get()) {
            self.cancellation.checkpoint()?;
            self.write_batch(files, batch, known, &sources, settled)?;
        }
        Ok(())
    }

    /// 准备一批，再写进去。没有要写的不占写锁。
    fn write_batch(
        &self,
        files: &mut [DiscoveredFile],
        batch: &[(usize, Option<std::collections::BTreeSet<String>>)],
        known: &Known,
        sources: &DefaultSources,
        settled_content: &dyn Fn(&str) -> bool,
    ) -> Result<(), String> {
        let mut plan = RereadPlan::for_providers(self.service_root);
        let mut chosen = Vec::with_capacity(batch.len());
        for (index, settled) in batch {
            self.cancellation.checkpoint()?;
            let file = &mut files[*index];
            let looked = match known.existing.get(&file.relative_path) {
                Some(record) => plan
                    .look(file, record, known.owed.get(&record.asset_id))
                    .map_err(db_error),
                None if file.is_virtual => Ok(()),
                None => file.content_hash().map(|hash| file.known_hash = Some(hash)),
            };
            if let Err(error) = looked {
                // 列出来以后又被移走或删掉的，不算同步失败。
                if !is_gone(file) {
                    return Err(error);
                }
                self.contest();
                continue;
            }
            chosen.push((*index, settled));
        }

        let files = &*files;
        let ids = chosen
            .iter()
            .filter_map(|(index, _)| known.existing.get(&files[*index].relative_path))
            .map(|record| record.asset_id.clone())
            .collect::<Vec<_>>();
        let (mut metadata, seeded) = self.store.reading(|tx| {
            plan.load_origins(tx, &known.existing).map_err(db_error)?;
            let metadata = load_known_metadata(tx, &ids).map_err(db_error)?;
            let seeded = load_host_seeded(tx, &ids).map_err(db_error)?;
            Ok((metadata, seeded))
        })?;
        let metadata_by_path = chosen
            .iter()
            .filter_map(|(index, _)| {
                let path = &files[*index].relative_path;
                let record = known.existing.get(path)?;
                Some((path.clone(), metadata.remove(&record.asset_id)?))
            })
            .collect::<BTreeMap<_, _>>();
        let asked = chosen
            .iter()
            .map(|(index, settled)| (&files[*index], settled.as_ref()))
            .collect::<Vec<_>>();
        let answers = metadata_defaults_for_files(
            self.service_root,
            &asked,
            &metadata_by_path,
            &self.mirror_keys,
            &plan,
            self.cancellation,
        )?;

        let mut ready = Vec::with_capacity(asked.len());
        for (file, settled) in asked {
            self.cancellation.checkpoint()?;
            let path = &file.relative_path;
            let record = known.existing.get(path);
            let answer = answers.get(path);
            let gave = |plugin: &str| answer.is_some_and(|answer| answer.settled.contains(plugin));
            // 文件变了的，以前答过的都不算数了。
            let kept = record.filter(|_| settled.is_some());
            let kept = kept.and_then(|record| known.standing(file, record));
            let stamp = sources.stamp(kept.as_deref(), gave);
            let stamp_only = settled.is_some()
                && record.is_some_and(|record| {
                    let owed = known.owed.get(&record.asset_id);
                    seeded.contains(&record.asset_id)
                        && !answer_adds(file, metadata_by_path.get(path), owed, answer)
                });
            let recorded = record.and_then(|record| record.defaults_from.as_deref());
            if stamp_only && recorded == Some(stamp.as_str()) {
                continue;
            }
            let palette = match record {
                _ if stamp_only => Vec::new(),
                Some(_) => plan.update_of(path, &answers).take_palette(file),
                None => palette_of(file),
            };
            ready.push(Ready {
                file,
                stamp,
                stamp_only,
                palette,
                skip_hardlink: settled_content(path),
            });
        }
        // 占写锁以前先都看一眼磁盘，慢的盘上拿到锁以后再看就快了。
        ready.retain(|item| {
            let gone = is_gone(item.file);
            if gone {
                self.contest();
            }
            !gone
        });
        let now = now_rfc3339();
        self.write_in_slices(&ready, |tx, item| {
            self.apply(tx, item, known, &plan, &answers, &now)
        })
    }

    /// 写一个文件。和开头看到的不一样的留着不动。
    fn apply(
        &self,
        tx: &Transaction<'_>,
        item: &Ready<'_>,
        known: &Known,
        plan: &RereadPlan,
        answers: &BTreeMap<String, FileDefaults>,
        now: &str,
    ) -> Result<(), rusqlite::Error> {
        let path = &item.file.relative_path;
        let row = load_existing_asset_record(tx, &self.repo.library, path)?;
        if !same_row(known.existing.get(path), row.as_ref()) || is_gone(item.file) {
            self.contest();
            return Ok(());
        }
        if item.stamp_only {
            if let Some(row) = &row {
                asset_store::note_defaults(tx, &row.asset_id, &item.stamp)?;
            }
            return Ok(());
        }
        let mut update = plan.update_of(path, answers);
        update.palette = &item.palette;
        update.stamp = &item.stamp;
        let result = upsert_discovered_asset(
            tx,
            self.repo,
            item.file,
            row,
            item.skip_hardlink,
            update,
            &self.mirror_keys,
            now,
            self.origin,
        )?;
        let mut total = self.total.borrow_mut();
        total.created_assets += result.created_assets;
        total.updated_assets += result.updated_assets;
        total.created_events += result.created_events;
        total.changed = true;
        Ok(())
    }

    /// 库里有、这次没扫到的标成不见了。又在磁盘上的，和开头看到的不是同一行的，等着搬家的，都不标。
    fn mark_missing(
        &self,
        known: &Known,
        found: &Scanned<'_>,
        held: &HeldMoves,
    ) -> Result<(), String> {
        let lost = |path: &str| {
            let lost = self.disk.lost(path, found);
            if !lost {
                self.contest();
            }
            lost
        };
        let missing = known
            .existing
            .iter()
            .filter(|(path, record)| record.status != "deleted" && !found.contains(path))
            .filter(|(path, _)| !held.leaves(path) && lost(path))
            .collect::<Vec<_>>();
        self.write_in_slices(&missing, |tx, (path, record)| {
            let row = load_existing_asset_record(tx, &self.repo.library, path)?;
            if !same_row(Some(record), row.as_ref()) {
                self.contest();
                return Ok(());
            }
            if !lost(path) {
                return Ok(());
            }
            let id = &record.asset_id;
            mark_scanned_asset_missing(tx, self.repo, id, path, &now_rfc3339(), self.origin)?;
            let mut total = self.total.borrow_mut();
            total.deleted_assets += 1;
            total.created_events += 1;
            total.changed = true;
            Ok(())
        })
    }

    /// 文件夹、互为别名的素材、来源管理的那些和网易云目录缓存，不一样才写。`asked` 是这一遍把里面都重新问过
    /// 一遍的文件夹，有文件先留着没写的不划掉。`held` 里的文件夹不动；有等着搬的不算完整同步过一次。
    fn finish_round(
        &self,
        files: &[DiscoveredFile],
        (folders, directories): (&[DirectoryRecord], &[DirectoryRecord]),
        asked: &HashMap<String, String>,
        held: &HeldMoves,
        source: &SourceTables,
        source_state: Option<SourceRepositoryStateSnapshot>,
    ) -> Result<(), String> {
        self.cancellation.checkpoint()?;
        let repo_id = &self.repo.library;
        let asked = Some(asked).filter(|_| self.contested.get() == 0);
        let mut changes =
            FolderChanges::between(folders, directories, |path| self.disk.has_folder(path));
        changes.leave(|path| held.holds_folder(path));
        let candidates = self.store.writing(|tx| {
            let now = now_rfc3339();
            let mut changed = false;
            let is_dir = |path: &str, listed: bool| {
                self.disk.is_local().then(|| match listed {
                    true => self.disk.has_folder(path),
                    false => self.disk.lists_folder(path),
                })
            };
            if let Some(state) = &source_state {
                let folders = &state.folder_info_by_path;
                changed |= folder_info::follow_source(tx, repo_id, folders).map_err(db_error)?;
            }
            let folders = changes.apply(tx, repo_id, is_dir).map_err(db_error)?;
            changed |= folders.changed;
            (0..folders.contested).for_each(|_| self.contest());

            let mut rewrite = || {
                let shared = files.iter().any(|file| file.shared_asset_id.is_some());
                if shared {
                    changed |= rewrite_if_different(tx, repo_id, &RELATION_TABLES, || {
                        rebuild_source_shared_asset_relations(tx, repo_id, files, &now)
                    })?;
                }
                if let Some(state) = &source_state {
                    // 用户改不到来源给的那几列，不用管中途有没有改过。
                    let columns = [folder_info::SOURCE_COLUMNS];
                    changed |= rewrite_if_different(tx, repo_id, &columns, || {
                        folder_info::replace_source(tx, repo_id, &state.folder_info_by_path)
                    })?;
                    if SourceTables::read(tx, repo_id)? == *source {
                        changed |= rewrite_if_different(tx, repo_id, &STATE_TABLES, || {
                            replace_source_repository_state(tx, repo_id, state)
                        })?;
                    } else {
                        self.contest();
                    }
                }
                refresh_netease_directory_cache(tx, repo_id, files)?;
                if let Some(asked) = asked {
                    settle_folders(tx, repo_id, asked)?;
                }
                if held.is_empty() {
                    note_first_sync(tx, repo_id, &now)?;
                }
                Ok(count_pending_hardlink_candidates(tx, repo_id).unwrap_or(0))
            };
            let candidates = rewrite().map_err(db_error)?;
            if changed {
                self.total.borrow_mut().changed = true;
            }
            Ok(candidates)
        })?;
        self.total.borrow_mut().hardlink_candidates = candidates;
        Ok(())
    }
}

/// 扫到以后又不在磁盘上了。看不清的（没有权限之类）不算。
fn is_gone(file: &DiscoveredFile) -> bool {
    let path = file.absolute_path.as_deref().filter(|_| !file.is_virtual);
    path.is_some_and(|path| matches!(path.try_exists(), Ok(false)))
}

/// 还是开头看到的那一行：没有换过素材、改过名、动过元数据。封面不算，后台随时在补。
fn same_row(seen: Option<&ExistingAssetRecord>, now: Option<&ExistingAssetRecord>) -> bool {
    match (seen, now) {
        (None, None) => true,
        (Some(seen), Some(now)) => {
            seen.asset_id == now.asset_id
                && seen.version == now.version
                && seen.status == now.status
                && seen.missing_since == now.missing_since
                && seen.size_bytes == now.size_bytes
                && seen.modified_at == now.modified_at
                && seen.hash == now.hash
        }
        _ => false,
    }
}

/// 还是同一个素材、同一份内容。元数据改过不要紧。
fn same_asset(seen: Option<&ExistingAssetRecord>, now: Option<&ExistingAssetRecord>) -> bool {
    match (seen, now) {
        (Some(seen), Some(now)) => {
            (&seen.asset_id, &seen.hash, &seen.status) == (&now.asset_id, &now.hash, &now.status)
        }
        _ => false,
    }
}

/// 整库同步有没有完整做完过一次。
pub(super) fn was_synced(connection: &Connection, repo_id: &LibraryKey) -> Result<bool, String> {
    connection
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM repositories
             WHERE repo_id = ?1 AND first_synced_at IS NOT NULL)",
            [repo_id],
            |row| row.get(0),
        )
        .map_err(db_error)
}

/// 第一次完整同步做完了，之后打开时可以先显示上次的内容。
fn note_first_sync(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    now: &str,
) -> Result<(), rusqlite::Error> {
    tx.execute(
        "UPDATE repositories SET first_synced_at = ?2 WHERE repo_id = ?1 AND first_synced_at IS NULL",
        params![repo_id, now],
    )?;
    Ok(())
}
