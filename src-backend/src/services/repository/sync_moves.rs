//! 认出在程序外改了名或换了位置的文件。
//!
//! 扫描只看得到「旧路径没了、新路径多出来」。照删除加新增处理的话，标签、评分、历史都留在旧记录上，
//! 所以先按大小和内容哈希对一遍：恰好一对一就当作搬家，素材编号不变；认不准的一律不认。
//!
//! 1. 不见了的文件和没见过的文件，只在大小相同时才读内容算哈希。
//! 2. 同一份内容只有一个旧的、一个新的，就是它搬过去了。
//! 3. 一个文件夹里过半的文件都到了同一个没见过的文件夹，就是整个文件夹搬了：编号跟过去，
//!    里面剩下的按相对路径认，小文件和重复的文件也就不会丢。

use super::*;

/// 比这小的文件内容一样也说明不了是同一个（空文件、`desktop.ini` 之类）。
const SMALLEST_TELLING_SIZE: i64 = 4096;

/// 改名的两半可能分两批报来：同步标成不见以后，这么久以内仍参与认搬家。
const MISSING_GRACE: time::Duration = time::Duration::minutes(10);

type Existing = BTreeMap<String, ExistingAssetRecord>;

/// 是不是有可能搬了家：既有没见过的，又有不见了的。没有就不用占写锁。
pub(super) fn may_have_moved(files: &[DiscoveredFile], existing: &Existing) -> bool {
    !gone_sizes(files, existing).is_empty() && files.iter().any(|file| is_arrival(file, existing))
}

/// 和不见了的素材一样大的新文件，先把哈希算好，写库时不用再读文件。
pub(super) fn hash_arrivals(
    files: &mut [DiscoveredFile],
    existing: &Existing,
    cancellation: &dyn CancellationCheck,
) -> Result<(), String> {
    let sizes = gone_sizes(files, existing);
    if sizes.is_empty() {
        return Ok(());
    }
    for file in files {
        if file.known_hash.is_none()
            && sizes.contains(&file.size_bytes)
            && is_arrival(file, existing)
        {
            cancellation.checkpoint()?;
            file.known_hash = arrived_hash(file);
        }
    }
    Ok(())
}

/// 那条路径上没有活着的记录。
fn is_arrival(file: &DiscoveredFile, existing: &Existing) -> bool {
    let record = existing.get(&file.relative_path);
    !file.is_virtual && record.is_none_or(|record| record.status == "deleted")
}

fn gone_sizes(files: &[DiscoveredFile], existing: &Existing) -> HashSet<i64> {
    let found = files
        .iter()
        .map(|file| file.relative_path.as_str())
        .collect::<HashSet<_>>();
    existing
        .iter()
        .filter(|(path, record)| {
            !record.is_virtual
                && !found.contains(path.as_str())
                && (record.status != "deleted" || lately_missing(record))
        })
        .map(|(_, record)| record.size_bytes)
        .collect()
}

/// 刚被同步标成不见的，也许只是改名的前一半。
fn lately_missing(record: &ExistingAssetRecord) -> bool {
    record
        .missing_since
        .as_deref()
        .and_then(parse_rfc3339_timestamp)
        .is_some_and(|at| OffsetDateTime::now_utc() - at <= MISSING_GRACE)
}

/// 认出来的搬家：文件从哪条旧路径到了哪里，和整个搬走的文件夹。
pub(super) struct Moves<'a> {
    files: BTreeMap<String, &'a DiscoveredFile>,
    folders: Vec<(String, String)>,
}

/// 一起写的几样：一个文件夹连同里面的，或者单独一个文件。文件夹写到一半就认不出是整个搬走的，不能拆开。
#[derive(Default)]
pub(super) struct MoveGroup<'a> {
    pub(super) files: Vec<(String, &'a DiscoveredFile)>,
    folders: Vec<(String, String)>,
}

/// 认出来了、这一遍先不写的搬家。旧的不标不见，新的不当成新来的，两边的文件夹记录和编号也都不动：改了哪一样，
/// 下一遍就认不出是整个搬走的了。
#[derive(Default)]
pub(super) struct HeldMoves {
    sources: HashSet<String>,
    targets: HashSet<String>,
    /// 旧的和新的文件夹，里面的都算。
    folders: HashSet<String>,
    /// 上面这些各自在哪些文件夹里，一直到最外层。
    above: HashSet<String>,
    /// 日志里写的：搬走的文件夹，和前几个文件。
    moved_folders: Vec<(String, String)>,
    samples: Vec<[String; 2]>,
}

/// 日志里最多举几个搬家的文件。
const LOGGED_MOVES: usize = 12;

impl HeldMoves {
    pub(super) fn hold(&mut self, group: &MoveGroup<'_>) {
        for (source, file) in &group.files {
            self.sources.insert(source.clone());
            self.targets.insert(file.relative_path.clone());
            self.note_above([source, &file.relative_path]);
            if self.samples.len() < LOGGED_MOVES {
                let sample = [source.clone(), file.relative_path.clone()];
                self.samples.push(sample);
            }
        }
        for (source, target) in &group.folders {
            self.folders.extend([source.clone(), target.clone()]);
            self.note_above([source, target]);
            self.moved_folders.push((source.clone(), target.clone()));
        }
    }

    #[cfg(test)]
    pub(super) fn of_file(source: &str, target: &str) -> Self {
        let mut held = Self::default();
        held.sources.insert(source.to_string());
        held.targets.insert(target.to_string());
        held.note_above([source, target]);
        held
    }

    fn note_above(&mut self, paths: [&str; 2]) {
        for path in paths {
            let above = Path::new(path).ancestors().skip(1);
            let above = above
                .filter_map(Path::to_str)
                .filter(|path| !path.is_empty());
            self.above.extend(above.map(str::to_string));
        }
    }

    /// 写进日志的样子：多少个、哪些文件夹、前几个文件。
    pub(super) fn summary(&self) -> serde_json::Value {
        serde_json::json!({
            "files": self.sources.len(),
            "folders": self.moved_folders,
            "samples": self.samples,
        })
    }

    /// 监听报来的这条路径是不是碰着了等着搬的：就是它们、在它们里面，或者是装着它们的文件夹。
    pub(super) fn touches(&self, path: &str) -> bool {
        self.leaves(path) || self.arrives_at(path) || self.above.contains(path)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.sources.is_empty() && self.folders.is_empty()
    }

    /// 这个文件是搬家的目的地，不能当成新文件收。
    pub(super) fn arrives_at(&self, path: &str) -> bool {
        self.targets.contains(path)
    }

    /// 库里这条路径上的素材在等着搬走，不能标成不见。
    pub(super) fn leaves(&self, path: &str) -> bool {
        self.sources.contains(path) || self.holds_folder(path)
    }

    /// 这个文件夹是等着搬的那些里的，或者在它们里面。
    pub(super) fn holds_folder(&self, path: &str) -> bool {
        let mut above = Path::new(path).ancestors().filter_map(Path::to_str);
        !self.folders.is_empty() && above.any(|folder| self.folders.contains(folder))
    }
}

/// 只认不写。`is_missing` 说库里一条路径上的文件是不是确实没了。
pub(super) fn find_moves<'a>(
    tx: &Transaction<'_>,
    repo: &RepositoryRecord,
    files: &'a [DiscoveredFile],
    existing: &Existing,
    is_missing: impl Fn(&str, &ExistingAssetRecord) -> bool,
) -> Result<Moves<'a>, rusqlite::Error> {
    let none = Moves {
        files: BTreeMap::new(),
        folders: Vec::new(),
    };
    let mut hashes = ArrivedHashes::default();
    // 那条路径上只剩删掉的记录、内容又不一样的，也是新来的，不是删掉的那个回来了。
    let mut arrived = Vec::new();
    for file in files.iter().filter(|file| is_arrival(file, existing)) {
        let returned = existing.get(&file.relative_path).is_some_and(|record| {
            record.size_bytes == file.size_bytes && hashes.of(file) == record.hash.as_deref()
        });
        if !returned {
            arrived.push(file);
        }
    }
    if arrived.is_empty() {
        return Ok(none);
    }
    let found = files
        .iter()
        .map(|file| file.relative_path.as_str())
        .collect::<HashSet<_>>();
    let gone = existing
        .iter()
        .filter(|(path, record)| {
            !record.is_virtual
                && !found.contains(path.as_str())
                && record.hash.as_deref().is_some_and(is_content_hash)
                && (record.status != "deleted" || lately_missing(record))
                && is_missing(path, record)
        })
        .map(|(path, record)| (path.clone(), record.clone()))
        .collect::<Existing>();
    if gone.is_empty() {
        return Ok(none);
    }

    let mut files = pair_by_content(&gone, &arrived, &mut hashes);
    let folders = moved_folders(tx, repo, &gone, &arrived, &mut hashes, &mut files)?;
    Ok(Moves { files, folders })
}

impl<'a> Moves<'a> {
    /// 按最外面的文件夹分开，不在搬走的文件夹里的各自一份。
    pub(super) fn into_groups(self) -> Vec<MoveGroup<'a>> {
        let sources = self.folders.iter().map(|(source, _)| source.as_str());
        let sources = sources.collect::<HashSet<_>>();
        let outermost = |path: &str| {
            let above = Path::new(path).ancestors().filter_map(Path::to_str);
            let moved = above.filter(|folder| sources.contains(folder));
            moved.last().map(str::to_string)
        };
        let mut groups = BTreeMap::<String, MoveGroup<'a>>::new();
        for (source, file) in self.files {
            let group = outermost(&source).unwrap_or_else(|| source.clone());
            groups.entry(group).or_default().files.push((source, file));
        }
        for (source, target) in &self.folders {
            let group = outermost(source).unwrap_or_else(|| source.clone());
            let group = groups.entry(group).or_default();
            group.folders.push((source.clone(), target.clone()));
        }
        groups.into_values().collect()
    }
}

/// 把一组搬了家的素材记录换到新路径，`existing` 跟着更新，返回搬过去的那些路径。`found` 是这次扫到的。
pub(super) fn carry_moved(
    tx: &Transaction<'_>,
    repo: &RepositoryRecord,
    group: &MoveGroup<'_>,
    found: &HashSet<&str>,
    trashed: &mut TrashedPlaces<'_>,
    existing: &mut Existing,
) -> Result<Vec<String>, rusqlite::Error> {
    let repo_id = &repo.library;
    for (source, file) in &group.files {
        // 最外面的那个才是真正动了的，作品文件夹要看它在不在里面。
        let along = group
            .folders
            .iter()
            .filter(|(folder, _)| is_below(source, folder))
            .map(|(folder, _)| folder.as_str())
            .min_by_key(|folder| folder.len())
            .unwrap_or(source);
        rename_file_asset_record(
            tx,
            repo_id,
            source,
            &asset_store::AssetLocation {
                path: &file.relative_path,
                filename: &file.filename,
                extension: &file.extension,
                modified_at: Some(&file.modified_at),
            },
            along,
        )?;
        existing.remove(source);
        // 内容核对过了，修改时间换成新的，后面写入时不用再算一遍哈希。
        if let Some(record) = load_existing_asset_record(tx, repo_id, &file.relative_path)? {
            existing.insert(file.relative_path.clone(), record);
        }
    }
    // 从里到外：里层可能单独去了别处，先搬走才不会被外层带跑。
    for (source, target) in group.folders.iter().rev() {
        carry_deleted_records(tx, repo_id, source, target, found, trashed, existing)?;
        folders::relocate_folder(tx, repo_id, source, target, trashed)?;
    }
    crate::app_log!(
        "info",
        "repository.sync",
        "movedFilesRecognized",
        "认出在程序外改名或移动的文件，标签和历史跟过去了。",
        serde_json::json!({
            "repoId": repo_id.repo_id(),
            "files": group.files.len(),
            "folders": group.folders,
            "samples": group.files.iter().take(LOGGED_MOVES)
                .map(|(source, file)| [source.as_str(), file.relative_path.as_str()])
                .collect::<Vec<_>>(),
        })
    );
    let targets = group.files.iter();
    Ok(targets
        .map(|(_, file)| file.relative_path.clone())
        .collect())
}

/// 整个文件夹搬走时，里面以前删掉的素材记录也改到新位置，和在程序里改名一样：从回收站放回来时还认得。
/// 新位置上已经有文件或别的记录的不动，跟着以前的同名文件夹进了回收站的也不动。
fn carry_deleted_records(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    source: &str,
    target: &str,
    found: &HashSet<&str>,
    trashed: &mut TrashedPlaces<'_>,
    existing: &mut Existing,
) -> Result<(), rusqlite::Error> {
    let (from, to) = folders::below(source);
    let deleted = tx
        .prepare_cached(
            r#"
            SELECT asset_id, path FROM assets
            WHERE repo_id = ?1 AND path >= ?2 AND path < ?3 AND status = 'deleted'
            "#,
        )?
        .query_map([repo_id.as_str(), &from, &to], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (asset_id, old) in deleted {
        if trashed.went_with(tx, &old, source)? {
            continue;
        }
        let path = format!("{target}{}", &old[source.len()..]);
        if found.contains(path.as_str()) || asset_id_at(tx, repo_id, &path)?.is_some() {
            continue;
        }
        asset_store::park_asset(tx, &asset_id, &path)?;
        if let Some(record) = existing.remove(&old) {
            existing.insert(path, record);
        }
    }
    Ok(())
}

/// 没见过的文件的内容哈希，每个最多读一次；读不了的当作认不出，写入时会照常报错。
#[derive(Default)]
struct ArrivedHashes(HashMap<String, Option<String>>);

impl ArrivedHashes {
    fn of(&mut self, file: &DiscoveredFile) -> Option<&str> {
        self.0
            .entry(file.relative_path.clone())
            .or_insert_with(|| arrived_hash(file))
            .as_deref()
    }
}

fn arrived_hash(file: &DiscoveredFile) -> Option<String> {
    file.absolute_path.as_ref()?;
    file.content_hash()
        .inspect_err(|error| {
            crate::app_log!(
                "warn",
                "repository.sync",
                "hashArrivedFileFailed",
                "新文件读不了，没法认它是不是从别处搬来的。",
                serde_json::json!({ "path": file.relative_path, "error": error })
            );
        })
        .ok()
}

/// 同一份内容恰好一旧一新的，配成一对。
fn pair_by_content<'a>(
    gone: &Existing,
    arrived: &[&'a DiscoveredFile],
    hashes: &mut ArrivedHashes,
) -> BTreeMap<String, &'a DiscoveredFile> {
    let telling = |size: i64| size >= SMALLEST_TELLING_SIZE;
    let sizes = gone
        .values()
        .map(|record| record.size_bytes)
        .filter(|size| telling(*size))
        .collect::<HashSet<_>>();
    let mut old = HashMap::<&str, Vec<&str>>::new();
    for (path, record) in gone.iter().filter(|(_, record)| telling(record.size_bytes)) {
        let hash = record.hash.as_deref().unwrap_or_default();
        old.entry(hash).or_default().push(path);
    }
    let mut new = HashMap::<String, Vec<&DiscoveredFile>>::new();
    for file in arrived
        .iter()
        .filter(|file| sizes.contains(&file.size_bytes))
    {
        if let Some(hash) = hashes.of(file) {
            new.entry(hash.to_string()).or_default().push(file);
        }
    }
    old.into_iter()
        .filter_map(
            |(hash, sources)| match (&sources[..], new.get(hash)?.as_slice()) {
                ([source], [file]) => Some((source.to_string(), *file)),
                _ => None,
            },
        )
        .collect()
}

/// 整个搬走的文件夹，由外到里排，里面剩下的文件一起认进 `moves`。
///
/// 已经认出来的文件只用来提候选：两边路径从文件往上退，剩下的部分一样长就算一对文件夹。原来的确实
/// 不在了、新的以前没见过，再逐个核对里面的文件，过半到了同一个相对位置才算。
fn moved_folders<'a>(
    tx: &Transaction<'_>,
    repo: &RepositoryRecord,
    gone: &Existing,
    arrived: &[&'a DiscoveredFile],
    hashes: &mut ArrivedHashes,
    moves: &mut BTreeMap<String, &'a DiscoveredFile>,
) -> Result<Vec<(String, String)>, rusqlite::Error> {
    let mut candidates = std::collections::BTreeSet::<(String, String)>::new();
    for (source, file) in moves.iter() {
        let mut pair = (
            parent_relative_path(source),
            parent_relative_path(&file.relative_path),
        );
        while !pair.0.is_empty() && !pair.1.is_empty() && pair.0 != pair.1 {
            candidates.insert(pair.clone());
            if name_of(&pair.0) != name_of(&pair.1) {
                break;
            }
            pair = (parent_relative_path(&pair.0), parent_relative_path(&pair.1));
        }
    }
    let root = Path::new(&repo.summary.path);
    let by_path = arrived
        .iter()
        .map(|file| (file.relative_path.as_str(), *file))
        .collect::<HashMap<_, _>>();
    let mut folders = Vec::new();
    for (source, target) in candidates {
        if still_there(&root.join(&source), &root.join(&target))
            || folders::folder_id_at(tx, &repo.library, &target)?.is_some()
        {
            continue;
        }
        let inside = gone.iter().filter(|(path, _)| is_below(path, &source));
        let (mut total, mut there, mut found) = (0, 0, Vec::new());
        for (path, record) in inside {
            total += 1;
            if let Some(file) = moves.get(path) {
                there += usize::from(is_below(&file.relative_path, &target));
                continue;
            }
            let landed = format!("{target}{}", &path[source.len()..]);
            let same = by_path.get(landed.as_str()).filter(|file| {
                file.size_bytes == record.size_bytes && hashes.of(file) == record.hash.as_deref()
            });
            if let Some(file) = same {
                there += 1;
                found.push((path.clone(), *file));
            }
        }
        if there * 2 > total {
            moves.extend(found);
            folders.push((source, target));
        }
    }
    Ok(folders)
}

/// 原来的文件夹是不是还在。不分大小写的磁盘上只改了大小写时，旧名字也打得开，其实是同一个。
fn still_there(source: &Path, target: &Path) -> bool {
    match (fs::canonicalize(source), fs::canonicalize(target)) {
        (Ok(source), Ok(target)) => source != target,
        _ => source.exists(),
    }
}

fn is_below(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.starts_with('/'))
}

fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}
