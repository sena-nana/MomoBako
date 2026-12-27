//! 打开压缩包的插件调用：清单 `contributes.archiveReader`。
//!
//! 插件只会两件事：说出包里有什么，把指名的几个写到宿主定的位置。都是后台做、宿主一遍遍问（`pending`），几 GB
//! 的包也不会超过一次调用的时限，还能取消。宿主把取出来的文件按包里的文件夹摆在临时目录里，图片、字体、模型、书
//! 照普通文件打开；关包时整个删掉。
//!
//! 最近打开的留 [`KEPT_ARCHIVES`] 个，有密码的离开时就关。密码只跟着打开的包留在内存里，包一关就没了，不写进日志和
//! 磁盘。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use serde::Deserialize;
use serde_json::{json, Value};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

use super::active_host;
use super::archive_names::{archive_extension, unique_paths};
use super::file_call::{call_for_file, file_mark, FailedFor, FileFailure, FileFailures, FileMark};
use super::work_folder::{path_text, remove_folder, WorkFolder};
use crate::services::repository::{archive_reader_of, plugin_data_dir, NativePluginSpec};

/// 包里还能套包，一层算一个。
const KEPT_ARCHIVES: usize = 6;
/// 为了看一眼取出来的，一次最多写这么多。
const PREVIEW_BYTES: u64 = 8 << 30;
/// 顺带取出来的（模型旁边的贴图、整包一起压的其余文件）最多这么多。
const TOGETHER_BYTES: u64 = 512 << 20;
const TOGETHER_FILES: usize = 2_000;
/// 取进资源库时一批写这么多，摆好一批再取下一批，临时目录不用放得下整个包。
const BATCH_BYTES: u64 = 1 << 30;
const BATCH_FILES: usize = 500;
/// 没写大小的（单独一个 gz）最多解开这么多。
const UNKNOWN_BYTES: u64 = 64 << 30;
/// 失败分开记。
const LISTING: u32 = 0;
const EXTRACTING: u32 = 1;
/// 会带着旁边文件一起用的格式：贴图、材质都在同一个文件夹或下一级。
const WITH_NEIGHBOURS: &[&str] = &[
    "gltf", "obj", "fbx", "dae", "3ds", "blend", "vrm", "ply", "stl", "cue",
];

static NEXT_JOB: AtomicU64 = AtomicU64::new(1);

/// 做到一半要不要停。返回错误就停，原因照这个说。
pub(crate) type Stop<'a> = &'a dyn Fn() -> Result<(), String>;

/// 包里的一个文件。`path` 已经清理过，能当文件名用，也不会重名。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ArchiveFile {
    pub path: String,
    /// 解开后多大；单文件压缩不一定写着。
    pub size: Option<u64>,
    /// 包里写的修改时间。只存了当地时间的不带时区。
    pub modified_at: Option<String>,
}

/// 包打不开是因为要密码。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ArchiveLock {
    /// 给过密码，但不对。
    pub wrong_password: bool,
    /// 连文件名也看不到。
    pub names_hidden: bool,
}

/// 打开一个包的结果。
#[derive(Clone)]
pub enum Opened {
    Open(Arc<OpenArchive>),
    Locked(ArchiveLock),
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ListReply {
    need_password: bool,
    wrong_password: bool,
    names_hidden: bool,
    format: String,
    solid: bool,
    entries: Vec<ListedEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListedEntry {
    index: usize,
    path: String,
    #[serde(default)]
    directory: bool,
    size: Option<u64>,
    modified_at: Option<String>,
}

#[derive(Deserialize)]
struct ExtractReply {
    files: Vec<ExtractedFile>,
}

#[derive(Deserialize)]
struct ExtractedFile {
    index: usize,
    error: Option<String>,
}

#[derive(Clone)]
struct Reader {
    plugin_id: String,
    list_action: String,
    extract_action: String,
    cancel_action: String,
    /// 临时文件放在哪。
    folder: PathBuf,
}

/// 一个打开的包：里面有什么，已经取出来的在哪。
pub struct OpenArchive {
    mark: FileMark,
    reader: Reader,
    pub format: String,
    /// 整包一起压的，每取一次都要从头解。
    solid: bool,
    pub files: Vec<ArchiveFile>,
    /// 每个文件在插件那边的编号，和 `files` 一一对应。
    slots: Vec<usize>,
    /// 每个文件夹里一共有几个文件，下级的也算。空文件夹是 0。
    pub folders: BTreeMap<String, usize>,
    /// 清理过的路径，和包里原来写的路径，各是第几个文件。
    by_path: HashMap<String, usize>,
    password: Option<String>,
    folder: WorkFolder,
    taken: Mutex<HashMap<usize, Taken>>,
    changed: Condvar,
    closed: AtomicBool,
    /// 套在外面的包。它的临时目录里放着这个包自己，不能先删。
    outer: Option<Arc<OpenArchive>>,
}

/// 一个文件取出来没有。
#[derive(Clone)]
enum Taken {
    Working,
    Done,
    Failed(String),
}

/// 一代插件里能打开压缩包的插件，和打开着的包，最近用的在最后。
#[derive(Default)]
pub(super) struct ArchiveReaderTable {
    readers: BTreeMap<String, Reader>,
    failed: FileFailures,
    open: Mutex<Vec<Arc<OpenArchive>>>,
}

impl ArchiveReaderTable {
    /// 按清单排出扩展名归谁。随附插件优先，其余按插件 ID。
    pub(super) fn new(service_root: &Path, specs: &[NativePluginSpec]) -> Self {
        let mut manifests = specs.iter().map(|spec| &spec.manifest).collect::<Vec<_>>();
        manifests.sort_by_key(|manifest| (manifest.source != "builtin", &manifest.plugin_id));
        let mut table = Self::default();
        for manifest in manifests {
            let declared = match archive_reader_of(manifest) {
                None => continue,
                Some(Ok(declared)) => declared,
                Some(Err(reason)) => {
                    crate::app_log!(
                        "warn",
                        "plugin",
                        "archiveReaderIgnored",
                        "打开压缩包的插件声明不合规则，没有用它。",
                        json!({ "pluginId": manifest.plugin_id, "reason": reason })
                    );
                    continue;
                }
            };
            let reader = Reader {
                plugin_id: manifest.plugin_id.clone(),
                list_action: declared.list_action,
                extract_action: declared.extract_action,
                cancel_action: declared.cancel_action,
                folder: plugin_data_dir(service_root, &manifest.plugin_id).join("archives"),
            };
            for extension in declared.extensions {
                table
                    .readers
                    .entry(extension)
                    .or_insert_with(|| reader.clone());
            }
        }
        table
    }

    fn reader(&self, name: &str) -> Result<&Reader, String> {
        self.readers
            .get(&archive_extension(name))
            .ok_or_else(|| "没有能打开这种压缩包的插件".to_string())
    }

    /// 已经打开着的同一份包，顺便记成刚用过。
    fn known(&self, mark: &FileMark) -> Option<Arc<OpenArchive>> {
        let mut open = self.open.lock().ok()?;
        let at = open.iter().position(|archive| archive.mark == *mark)?;
        let archive = open.remove(at);
        open.push(archive.clone());
        Some(archive)
    }

    /// 打开一个包。已经打开而且文件没变的接着用，这时不看 `password`。`kept` 为假时用完就关，不占位置，也不挤掉
    /// 用户正在看的。
    fn open(
        &self,
        path: &Path,
        password: Option<&str>,
        outer: Option<Arc<OpenArchive>>,
        kept: bool,
        stop: Stop,
    ) -> Result<Opened, String> {
        let name = path.file_name().and_then(|name| name.to_str());
        let reader = self.reader(name.unwrap_or_default())?;
        let mark = file_mark(path)?;
        if let Some(archive) = self.known(&mark) {
            return Ok(Opened::Open(archive));
        }
        let reply = self.failed.remembering(path, LISTING, || {
            let mut payload = json!({ "absolutePath": path_text(path)? });
            if let Some(password) = password {
                payload["password"] = json!(password);
            }
            let reply = reader
                .run(&reader.list_action, payload, LISTING, stop, &|_| {})
                .map_err(only_crashes)?;
            serde_json::from_value::<ListReply>(reply)
                .map_err(|error| FileFailure::Host(format!("压缩包插件的结果看不懂：{error}")))
        })?;
        if reply.need_password {
            return Ok(Opened::Locked(ArchiveLock {
                wrong_password: reply.wrong_password,
                names_hidden: reply.names_hidden,
            }));
        }
        let archive = Arc::new(OpenArchive::new(mark, reader, reply, password, outer)?);
        if !kept {
            return Ok(Opened::Open(archive));
        }
        let mut open = self
            .open
            .lock()
            .map_err(|_| "打开的压缩包的锁已损坏".to_string())?;
        // 列内容期间别处可能已经打开了同一个。
        if let Some(known) = open.iter().find(|other| other.mark == archive.mark) {
            return Ok(Opened::Open(known.clone()));
        }
        open.retain(|other| {
            let same = other.mark.0 == archive.mark.0;
            if same {
                other.close();
            }
            !same
        });
        if open.len() >= KEPT_ARCHIVES {
            open.remove(0).close();
        }
        open.push(archive.clone());
        Ok(Opened::Open(archive))
    }

    /// 关掉打开着的包。`secret` 为真时只关有密码的和套在里面的，密码和解开的内容跟着没了。
    fn close(&self, secret: bool) {
        let Ok(mut open) = self.open.lock() else {
            eprintln!("打开的压缩包的锁已损坏，关不了包");
            return;
        };
        open.retain(|archive| {
            let closing = !secret || archive.secret();
            if closing {
                archive.close();
            }
            !closing
        });
    }

    /// 清掉留下的临时文件。只在启动、还没有调用时，和退出、包都关了以后做。
    pub(super) fn clear_leftovers(&self) {
        for reader in self.readers.values() {
            remove_folder(&reader.folder);
        }
    }
}

/// 包打不开的原因可能是旁边少一卷，补上以后这个文件自己没变，所以只记住让插件退出的。
fn only_crashes(failure: FileFailure) -> FileFailure {
    match failure {
        FileFailure::File(reason, FailedFor::Size(_)) => FileFailure::Host(reason),
        other => other,
    }
}

impl Reader {
    /// 做完一件后台的事：带着同一个编号一遍遍问，直到不再是 `pending`。`progress` 收到已经处理了多少字节。
    fn run(
        &self,
        action: &str,
        mut payload: Value,
        purpose: u32,
        stop: Stop,
        progress: &dyn Fn(u64),
    ) -> Result<Value, FileFailure> {
        let job = format!(
            "{}-{}",
            std::process::id(),
            NEXT_JOB.fetch_add(1, Ordering::Relaxed)
        );
        payload["jobId"] = json!(job);
        loop {
            if let Err(reason) = stop() {
                let payload = json!({ "jobId": job });
                if let Err(failure) =
                    call_for_file(&self.plugin_id, &self.cancel_action, payload, purpose)
                {
                    crate::app_log!(
                        "warn",
                        "plugin",
                        "archiveCancelFailed",
                        "没能让压缩包插件停下，它会自己停。",
                        json!({ "error": failure.into_reason() })
                    );
                }
                return Err(FileFailure::Host(reason));
            }
            let reply = call_for_file(&self.plugin_id, action, payload.clone(), purpose)?;
            if reply["pending"] != json!(true) {
                return Ok(reply);
            }
            progress(reply["bytes"].as_u64().unwrap_or(0));
        }
    }
}

impl OpenArchive {
    fn new(
        mark: FileMark,
        reader: &Reader,
        reply: ListReply,
        password: Option<&str>,
        outer: Option<Arc<OpenArchive>>,
    ) -> Result<Self, String> {
        let listed = reply.entries.iter();
        let paths = unique_paths(listed.map(|entry| (entry.path.as_str(), entry.directory)));
        let mut folders = BTreeMap::new();
        let mut by_path = HashMap::new();
        let (mut files, mut slots) = (Vec::new(), Vec::new());
        for (entry, path) in reply.entries.into_iter().zip(paths) {
            let mut parent = match entry.directory {
                true => path.as_str(),
                false => path.rsplit_once('/').map_or("", |(parent, _)| parent),
            };
            while !parent.is_empty() {
                *folders.entry(parent.to_string()).or_insert(0) += usize::from(!entry.directory);
                parent = parent.rsplit_once('/').map_or("", |(parent, _)| parent);
            }
            if entry.directory {
                continue;
            }
            by_path.insert(path.clone(), files.len());
            by_path.entry(entry.path).or_insert(files.len());
            slots.push(entry.index);
            files.push(ArchiveFile {
                path,
                size: entry.size,
                modified_at: entry.modified_at,
            });
        }
        Ok(Self {
            mark,
            folder: WorkFolder::create(&reader.folder)?,
            reader: reader.clone(),
            format: reply.format,
            solid: reply.solid,
            files,
            slots,
            folders,
            by_path,
            password: password.map(str::to_string),
            taken: Mutex::default(),
            changed: Condvar::new(),
            closed: AtomicBool::new(false),
            outer,
        })
    }

    /// 自己或者外面哪一层是用密码打开的。
    pub(crate) fn secret(&self) -> bool {
        self.password.is_some() || self.outer.as_ref().is_some_and(|outer| outer.secret())
    }

    /// 不再要了：正在取的停下。临时文件等最后一个用它的人放手时删。
    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        self.changed.notify_all();
    }

    /// 解开后一共多大；有一个没写大小就说不出来。
    pub fn total_size(&self) -> Option<u64> {
        sum_sizes(self.files.iter().map(|file| file.size))
    }

    /// 这个路径是第几个文件。
    pub fn find(&self, path: &str) -> Option<usize> {
        self.by_path.get(path).copied()
    }

    /// 放缩略图的地方，和取出来的文件在同一个临时目录里。
    pub(crate) fn thumbnail_file(&self, index: usize) -> Result<PathBuf, String> {
        let folder = self.folder.file("thumbnails");
        fs::create_dir_all(&folder).map_err(|error| format!("临时目录建不了：{error}"))?;
        Ok(folder.join(format!("{index}.jpg")))
    }

    fn place(&self, index: usize) -> PathBuf {
        let mut place = self.folder.file("files");
        place.extend(self.files[index].path.split('/'));
        place
    }

    fn slots(&self) -> Result<MutexGuard<'_, HashMap<usize, Taken>>, String> {
        self.taken
            .lock()
            .map_err(|_| "取文件的锁已损坏".to_string())
    }

    /// 把一个文件取出来，交回它在哪。取过的直接用，别处正在取的等它。
    pub fn file(&self, index: usize, stop: Stop) -> Result<PathBuf, String> {
        if index >= self.files.len() {
            return Err("包里没有这个文件".to_string());
        }
        let mut taken = self.slots()?;
        let wanted = loop {
            self.still_open()?;
            match taken.get(&index) {
                Some(Taken::Done) => return Ok(self.place(index)),
                Some(Taken::Failed(reason)) => return Err(reason.clone()),
                Some(Taken::Working) => {
                    stop()?;
                    let wait = std::time::Duration::from_millis(200);
                    taken = self
                        .changed
                        .wait_timeout(taken, wait)
                        .map_err(|_| "取文件的锁已损坏".to_string())?
                        .0;
                }
                None => {
                    let mut wanted = self.together(index);
                    wanted.retain(|index| !taken.contains_key(index));
                    taken.extend(wanted.iter().map(|index| (*index, Taken::Working)));
                    break wanted;
                }
            }
        };
        drop(taken);
        self.fetch(&wanted, stop)?;
        match self.slots()?.get(&index) {
            Some(Taken::Done) => Ok(self.place(index)),
            Some(Taken::Failed(reason)) => Err(reason.clone()),
            _ => Err("插件没有交回这个文件".to_string()),
        }
    }

    /// 把一个文件夹连同下级取出来，交回它在哪。有一个没取成就算没取成。
    pub(crate) fn folder(&self, path: &str, stop: Stop) -> Result<PathBuf, String> {
        let files = self.files_under(&[path.to_string()]);
        let mut wanted = files.clone();
        {
            let mut taken = self.slots()?;
            self.still_open()?;
            wanted.retain(|index| !taken.contains_key(index));
            taken.extend(wanted.iter().map(|index| (*index, Taken::Working)));
        }
        if !wanted.is_empty() {
            self.fetch(&wanted, stop)?;
        }
        for index in files {
            self.file(index, stop)?;
        }
        let mut place = self.folder.file("files");
        place.extend(path.split('/'));
        fs::create_dir_all(&place).map_err(|error| format!("临时目录建不了：{error}"))?;
        Ok(place)
    }

    /// 取出标成正在取的这几个，记下成没成，叫醒等着的。
    fn fetch(&self, wanted: &[usize], stop: Stop) -> Result<(), String> {
        let stop = || self.still_open().and_then(|()| stop());
        let outputs = wanted.iter().map(|index| (*index, self.place(*index)));
        let result = self.extract(&outputs.collect::<Vec<_>>(), PREVIEW_BYTES, &stop, &|_| {});
        let mut taken = self.slots()?;
        for index in wanted {
            taken.remove(index);
        }
        let result =
            result.map(|states| {
                taken.extend(states.into_iter().map(|(index, state)| {
                    (index, state.map_or_else(Taken::Failed, |()| Taken::Done))
                }));
            });
        self.changed.notify_all();
        result
    }

    fn still_open(&self) -> Result<(), String> {
        match self.closed.load(Ordering::Acquire) {
            true => Err("压缩包已经关了".to_string()),
            false => Ok(()),
        }
    }

    /// 要这一个时顺带取哪些。
    ///
    /// 模型带着旁边的贴图用，同一个文件夹连同下级一起取。整包一起压的每次都要从头解：总共不大就一次全取出来，
    /// 大的也把同一个文件夹里的带上，翻下一张时不用再等。加起来都有上限，要的那个总在。
    fn together(&self, index: usize) -> Vec<usize> {
        let path = &self.files[index].path;
        let folder = &path[..path.rfind('/').map_or(0, |at| at + 1)];
        let extension = path
            .rsplit_once('.')
            .map(|(_, end)| end.to_ascii_lowercase());
        let neighbours = extension.is_some_and(|end| WITH_NEIGHBOURS.contains(&&*end));
        let mut wanted = vec![index];
        if !neighbours && !self.solid {
            return wanted;
        }
        let small = self.files.len() <= TOGETHER_FILES
            && self
                .total_size()
                .is_some_and(|total| total <= TOGETHER_BYTES);
        let whole = self.solid && small;
        let mut left = TOGETHER_BYTES;
        for (other, file) in self.files.iter().enumerate() {
            if wanted.len() >= TOGETHER_FILES {
                break;
            }
            let near = whole || file.path.starts_with(folder);
            let Some(size) = file.size.filter(|size| *size <= left) else {
                continue;
            };
            if near && other != index {
                left -= size;
                wanted.push(other);
            }
        }
        wanted
    }

    /// 让插件把几个文件写到指定的地方，交回每一个成没成。
    fn extract(
        &self,
        outputs: &[(usize, PathBuf)],
        limit: u64,
        stop: Stop,
        progress: &dyn Fn(u64),
    ) -> Result<Vec<(usize, Result<(), String>)>, String> {
        let mut asked = Vec::new();
        for (index, output) in outputs {
            if let Some(folder) = output.parent() {
                fs::create_dir_all(folder).map_err(|error| format!("临时目录建不了：{error}"))?;
            }
            let output = path_text(output).map_err(FileFailure::into_reason)?;
            asked.push(json!({ "index": self.slots[*index], "outputPath": output }));
        }
        let mut payload = json!({
            "absolutePath": path_text(&self.mark.0).map_err(FileFailure::into_reason)?,
            "outputs": asked,
            "maxBytes": limit,
        });
        if let Some(password) = &self.password {
            payload["password"] = json!(password);
        }
        let reply = self
            .reader
            .run(
                &self.reader.extract_action,
                payload,
                EXTRACTING,
                stop,
                progress,
            )
            .map_err(FileFailure::into_reason)?;
        let reply = serde_json::from_value::<ExtractReply>(reply)
            .map_err(|error| format!("压缩包插件的结果看不懂：{error}"))?;
        let mut replies = reply
            .files
            .into_iter()
            .map(|file| (file.index, file.error))
            .collect::<HashMap<_, _>>();
        let states = outputs.iter().map(|(index, output)| {
            let state = match replies.remove(&self.slots[*index]) {
                Some(Some(error)) => Err(error),
                Some(None) if real_file(output) => Ok(self.keep_time(*index, output)),
                _ => Err("插件没有交回这个文件".to_string()),
            };
            (*index, state)
        });
        Ok(states.collect())
    }

    /// 取出来的文件用包里写的修改时间。只存了当地时间的说不准是哪一刻，不改。
    fn keep_time(&self, index: usize, file: &Path) {
        let written = self.files[index].modified_at.as_deref();
        let Some(at) = written.and_then(|at| OffsetDateTime::parse(at, &Rfc3339).ok()) else {
            return;
        };
        let changed = fs::File::options()
            .write(true)
            .open(file)
            .and_then(|file| file.set_modified(at.into()));
        if let Err(error) = changed {
            eprintln!("取出来的文件改不了修改时间：{}：{error}", file.display());
        }
    }

    /// 取出一批文件交给 `place` 摆到别处，和看的时候取的互不相干。一批一批来，临时目录不用放得下整个包；整包一起
    /// 压的只好一次取完。交回没成的和原因。
    pub(crate) fn hand_out(
        &self,
        indexes: &[usize],
        stop: Stop,
        progress: &dyn Fn(u64),
        place: &mut dyn FnMut(usize, &Path) -> Result<(), String>,
    ) -> Result<Vec<(usize, String)>, String> {
        let mut failed = Vec::new();
        let mut before = 0_u64;
        for batch in self.batches(indexes) {
            let folder = WorkFolder::create(&self.reader.folder)?;
            let outputs = batch.iter().map(|index| (*index, folder.file(index)));
            let sizes = batch.iter().map(|index| self.files[*index].size);
            let size = sum_sizes(sizes);
            let limit = size.map_or(UNKNOWN_BYTES, |size| size.saturating_add(1 << 20));
            let outputs = outputs.collect::<Vec<_>>();
            let states = self.extract(&outputs, limit, stop, &|bytes| {
                progress(before.saturating_add(bytes))
            })?;
            for ((index, state), (_, output)) in states.into_iter().zip(&outputs) {
                if let Err(reason) = state.and_then(|()| place(index, output)) {
                    failed.push((index, reason));
                }
            }
            before = before.saturating_add(size.unwrap_or(0));
            progress(before);
        }
        Ok(failed)
    }

    fn batches(&self, indexes: &[usize]) -> Vec<Vec<usize>> {
        let mut batches = Vec::<Vec<usize>>::new();
        let mut bytes = 0_u64;
        for index in indexes {
            let size = self.files[*index].size.unwrap_or(0);
            let full = |batch: &Vec<usize>| {
                !self.solid
                    && (batch.len() >= BATCH_FILES || bytes.saturating_add(size) > BATCH_BYTES)
            };
            if batches.last().is_none_or(full) {
                batches.push(Vec::new());
                bytes = 0;
            }
            bytes = bytes.saturating_add(size);
            if let Some(batch) = batches.last_mut() {
                batch.push(*index);
            }
        }
        batches
    }

    /// 忘掉没取成的，下次重新取。
    pub(crate) fn retry(&self) {
        if let Ok(mut taken) = self.slots() {
            taken.retain(|_, state| !matches!(state, Taken::Failed(_)));
        }
    }

    /// 这些路径下面的全部文件：文件就是它自己，文件夹连同下级，空路径是整个包。
    pub(crate) fn files_under(&self, paths: &[String]) -> Vec<usize> {
        let chosen = paths.iter().map(String::as_str).collect::<HashSet<_>>();
        let inside = |path: &str| {
            chosen.contains("")
                || chosen.contains(path)
                || path
                    .match_indices('/')
                    .any(|(at, _)| chosen.contains(&path[..at]))
        };
        let files = self.files.iter().enumerate();
        files
            .filter(|(_, file)| inside(&file.path))
            .map(|(index, _)| index)
            .collect()
    }
}

/// 插件写出来的是不是真的文件。包里的符号链接能指到任何地方，建成了链接的删掉。
fn real_file(output: &Path) -> bool {
    match fs::symlink_metadata(output) {
        Ok(found) if found.is_file() => true,
        Ok(found) if found.is_symlink() => {
            eprintln!("压缩包插件写出了一个链接，不要：{}", output.display());
            if let Err(error) = fs::remove_file(output) {
                eprintln!("删不掉压缩包里的链接：{error}");
            }
            false
        }
        _ => false,
    }
}

/// 合起来多大；有一个没写大小就说不出来。包里能假报大小，加满为止。
pub(crate) fn sum_sizes(mut sizes: impl Iterator<Item = Option<u64>>) -> Option<u64> {
    sizes.try_fold(0_u64, |sum, size| Some(sum.saturating_add(size?)))
}

/// 这个文件名能不能当压缩包打开，认得分卷。
pub fn plugin_opens_archive(name: &str) -> bool {
    active_host().is_ok_and(|host| host.readers().archives().reader(name).is_ok())
}

/// 打开一个包并留着。`outer` 是套在外面的那个。
pub(crate) fn open_archive(
    path: &Path,
    password: Option<&str>,
    outer: Option<Arc<OpenArchive>>,
    stop: Stop,
) -> Result<Opened, String> {
    active_host()?
        .readers()
        .archives()
        .open(path, password, outer, true, stop)
}

/// 打开一个包看一眼，用完就关，不挤掉用户正在看的。已经打开着的直接用。
pub(crate) fn peek_archive(path: &Path, stop: Stop) -> Result<Opened, String> {
    active_host()?
        .readers()
        .archives()
        .open(path, None, None, false, stop)
}

/// 离开压缩包以后关掉有密码的：密码和解开的内容不留着。
pub(crate) fn close_secret_archives() -> Result<(), String> {
    active_host()?.readers().archives().close(true);
    Ok(())
}

/// 退出前关掉全部的包，清掉临时文件。
pub(crate) fn close_all_archives() {
    // 没有插件宿主时也没有打开的包。
    if let Ok(host) = active_host() {
        let readers = host.readers().archives();
        readers.close(false);
        readers.clear_leftovers();
    }
}
