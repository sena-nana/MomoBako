//! 暂存：取来的东西先放在资源库自己的 `.momo/gather/<编号>/` 里，和资源库在同一个盘上，进库只要改名。
//!
//! 每个暂存文件夹有一把系统锁，正在用的进程拿着；进程没了自动放开，下次打开资源库时收拾：里面有进库计划
//! （[`Plan`]）的接着放完，没有的删掉，原来的文件都还在原处。

use std::fs::TryLockError;

use super::*;

const STAGING_DIR: &str = "gather";
const LOCK_FILE: &str = "in-use.lock";
const PLAN_FILE: &str = "plan.json";
/// 剪贴板图片和截屏先存在服务目录的这里。
const BYTES_DIR: &str = "gather-bytes";
/// 存了这么久还没收的不要了。
const BYTES_KEPT: Duration = Duration::from_secs(24 * 60 * 60);

/// 暂存里的一个文件，记着取来时的样子。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct StagedFile {
    /// 在这一项里的相对路径；这一项自己就是文件时是空的。
    pub(super) path: String,
    pub(super) size: u64,
    pub(super) hash: String,
    /// 大小和修改时间，写法和索引里一样。硬链接来的，源文件变了它也跟着变，进库前靠它认出来。
    pub(super) stamp: (i64, String),
    /// 和来源是同一份内容，没有多占地方。
    pub(super) linked: bool,
}

/// 取好的一项：一个文件，或一个文件夹连同里面的。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Parcel {
    pub(super) index: usize,
    /// 在暂存文件夹里叫什么。
    pub(super) staged: String,
    pub(super) parent: String,
    pub(super) name: String,
    pub(super) is_folder: bool,
    pub(super) files: Vec<StagedFile>,
    pub(super) metadata: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub(super) origins: Origins,
    pub(super) tags: Vec<String>,
    pub(super) companions: Vec<Companion>,
    /// 和不和库里的比。
    pub(super) compare: bool,
    pub(super) trashed: bool,
    pub(super) instead_of: Option<Superseded>,
    /// 是从库里哪儿复制来的。
    pub(super) copied_from: Option<String>,
    /// 定下来放在哪，进库以前写好；断电以后靠它知道放没放。
    pub(super) target: Option<String>,
}

/// 同一份内容的另一处。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Companion {
    pub(super) staged: String,
    pub(super) parent: String,
    pub(super) name: String,
    pub(super) linked: bool,
    pub(super) target: Option<String>,
}

/// 一次收集用的暂存文件夹。没走到最后的，放下时连里面的一起删掉；写好了计划的留着，下次接着放。
pub(super) struct Staging {
    folder: PathBuf,
    lock: Option<File>,
    next: std::cell::Cell<usize>,
    planned: std::cell::Cell<bool>,
}

impl Staging {
    pub(super) fn create(repo_root: &Path) -> Result<Self, String> {
        let id = operation::unique_suffix(&repo_root.to_string_lossy());
        let folder = staging_root(repo_root).join(safe_prefix(&id, 24));
        fs::create_dir_all(&folder).map_err(io_error)?;
        let lock = try_lock(&folder)?.ok_or("暂存文件夹正被别的程序用着")?;
        Ok(Self {
            folder,
            lock: Some(lock),
            next: std::cell::Cell::new(0),
            planned: std::cell::Cell::new(false),
        })
    }

    /// 接手上次断掉的。别的进程正在用时交回空的。
    fn reopen(folder: PathBuf) -> Result<Option<Self>, String> {
        let planned = folder.join(PLAN_FILE).is_file();
        Ok(try_lock(&folder)?.map(|lock| Self {
            folder,
            lock: Some(lock),
            next: std::cell::Cell::new(0),
            planned: std::cell::Cell::new(planned),
        }))
    }

    /// 给下一项一个位置，交回名字和绝对路径。用编号起名，和来源叫什么无关。
    pub(super) fn slot(&self) -> (String, PathBuf) {
        let number = self.next.get();
        self.next.set(number + 1);
        let name = format!("{number:05}");
        let path = self.folder.join(&name);
        (name, path)
    }

    pub(super) fn path(&self, staged: &str) -> PathBuf {
        self.folder.join(staged)
    }

    /// 写下进库计划，等落盘了才返回。之后不管断在哪都能接着放。
    pub(super) fn save_plan(&self, plan: &Plan) -> Result<(), String> {
        let bytes = serde_json::to_vec(plan).map_err(json_error)?;
        let path = self.folder.join(PLAN_FILE);
        let temporary = self.folder.join(format!("{PLAN_FILE}.part"));
        let mut file = File::create(&temporary).map_err(io_error)?;
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(io_error)?;
        drop(file);
        fs::rename(&temporary, &path).map_err(io_error)?;
        self.planned.set(true);
        operation::flush_folders(&temporary, &path);
        Ok(())
    }

    fn load_plan(&self) -> Result<Option<Plan>, String> {
        match fs::read(self.folder.join(PLAN_FILE)) {
            Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(json_error),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(io_error(error)),
        }
    }

    /// 计划作废，放下时连暂存一起删掉。
    pub(super) fn drop_plan(&self) {
        self.planned.set(false);
    }

    /// 都放好了，或者里面的不用要了。
    pub(super) fn done(self) {
        self.drop_plan();
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        // 崩溃时留着原样，和进程当场没了一样。
        if self.planned.get() || thread::panicking() {
            return;
        }
        // Windows 上锁着的文件删不掉。
        self.lock = None;
        if let Err(error) = fs::remove_dir_all(&self.folder) {
            log(
                "warn",
                "stagingLeft",
                "用完的暂存文件夹没能删掉，下次打开资源库时再删。",
                serde_json::json!({ "error": error.to_string() }),
            );
        }
    }
}

fn staging_root(repo_root: &Path) -> PathBuf {
    repository_meta_dir(repo_root).join(STAGING_DIR)
}

fn try_lock(folder: &Path) -> Result<Option<File>, String> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(folder.join(LOCK_FILE))
        .map_err(io_error)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(io_error(error)),
    }
}

/// 收拾上次断掉的：有计划的接着放完，没有的删掉。拿着写锁调用。
pub(in super::super) fn recover_unfinished(
    state: &RepositoryState,
    repo_id: &str,
) -> Result<(), String> {
    let repo = state.load_repository_record(repo_id)?;
    if !repository_supports_local_write_access(&repo) {
        return Ok(());
    }
    let folders = match fs::read_dir(staging_root(Path::new(&repo.summary.path))) {
        Ok(folders) => folders,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(io_error(error)),
    };
    for folder in folders.flatten().filter(|entry| entry.path().is_dir()) {
        let Some(staging) = Staging::reopen(folder.path())? else {
            continue;
        };
        let finished = staging.load_plan().and_then(|plan| match plan {
            Some(mut plan) => {
                let mut response = GatherResponse::default();
                let done = commit(state, &staging, &mut plan, &mut None, &mut response)
                    .and_then(|()| plan.note(state, &response));
                done.map(|()| {
                    log(
                        "info",
                        "recovered",
                        "接着收完了上次断掉的。",
                        serde_json::json!({ "repoId": repo_id, "collected": response.collected.len() }),
                    );
                })
            }
            None => Ok(()),
        });
        match finished {
            Ok(()) => staging.done(),
            // 留着，下次再试；里面可能是只此一份的截屏。
            Err(error) => log(
                "error",
                "recoverFailed",
                "上次断掉的没能接着收完，下次再试。",
                serde_json::json!({ "repoId": repo_id, "error": error }),
            ),
        }
    }
    Ok(())
}

/// 存一段字节，交回取它用的名字。
pub(in super::super) fn stage_bytes(
    service_root: &Path,
    extension: &str,
    bytes: &[u8],
) -> Result<String, String> {
    if extension.is_empty() || !extension.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return Err(format!("不认识的扩展名：{extension}"));
    }
    let folder = service_root.join(BYTES_DIR);
    fs::create_dir_all(&folder).map_err(io_error)?;
    let id = operation::unique_suffix("bytes");
    let token = format!("{}.{}", safe_prefix(&id, 32), extension.to_lowercase());
    let mut file = File::create(folder.join(&token)).map_err(io_error)?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(io_error)?;
    Ok(token)
}

/// 在存字节的文件夹里起一个没用过的位置。
pub(super) fn spare_bytes_path(service_root: &Path) -> Result<PathBuf, String> {
    let folder = service_root.join(BYTES_DIR);
    fs::create_dir_all(&folder).map_err(io_error)?;
    let id = operation::unique_suffix("cover");
    Ok(folder.join(safe_prefix(&id, 32)))
}

/// 按名字找存好的字节。只认自己起的名字，写成路径的不理。
pub(super) fn staged_bytes(service_root: &Path, token: &str) -> Result<PathBuf, Failure> {
    let known = token
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.')
        && !token.starts_with('.')
        && !token.contains("..");
    let path = service_root.join(BYTES_DIR).join(token);
    if known && path.is_file() {
        return Ok(path);
    }
    Err(Failure::new(
        "sourceGone",
        "这张图没有存下来，或者已经收过了",
    ))
}

pub(super) fn forget_bytes(service_root: &Path, token: &str) {
    if let Ok(path) = staged_bytes(service_root, token) {
        remove_bytes(&path);
    }
}

pub(super) fn remove_bytes(path: &Path) {
    if let Err(error) = fs::remove_file(path) {
        log(
            "warn",
            "bytesLeft",
            "存着的图片删不掉。",
            serde_json::json!({ "error": error.to_string() }),
        );
    }
}

/// 清掉存了很久没收的。收好的当场就删了，留下的多半是中途退出的。
pub(in super::super) fn clear_old_bytes(service_root: &Path) {
    let Ok(entries) = fs::read_dir(service_root.join(BYTES_DIR)) else {
        return;
    };
    for entry in entries.flatten() {
        let age = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .map(|modified| modified.elapsed().unwrap_or_default());
        if age.is_ok_and(|age| age < BYTES_KEPT) {
            continue;
        }
        remove_bytes(&entry.path());
    }
}
