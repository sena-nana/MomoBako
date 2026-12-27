//! 移走原文件：库里那份确实在、内容对得上、两边不是同一个文件，才删。
//!
//! 同一个文件从另一个网络共享或者挂载点看过去，盘号和编号都可能不一样，光看编号分不清。所以一律先把原文件改成
//! 一个临时名字，再重新列、重新打开库里那份：不在了就是同一个文件，改回来。临时名字底下可能是用户唯一的一份，
//! 改名以前先把「原名、临时名」写成一张条子落盘；断在哪一步，下次都按条子改回来，或者确认库里有了才接着删。

use super::nesting::Libraries;
use super::*;

/// 条子放在服务目录的这个文件夹里，一张一个文件，正在移的那个进程锁着它。
const NOTES_DIR: &str = "taking-away";
/// 条子后面多出这一行，是核对过了、正在删。
const CONFIRMED: &str = "\nconfirmed\n";

/// 要移走的一样东西。
pub(in super::super::super) struct Original<'o> {
    /// 要删的：文件自己，或者只装着它的文件夹（Eagle 一件素材一个文件夹）。
    pub(in super::super::super) entry: &'o Path,
    /// 和库里那份对的文件，就是 `entry` 或者在它里面。
    pub(in super::super::super) file: &'o Path,
    /// 收的时候什么样子，没说就是现在的样子。
    pub(in super::super::super) stamp: Option<Stamp>,
}

/// 认一个文件用的：在哪个盘上、是第几号，有几个名字指着它。
#[derive(Debug, Clone, Copy)]
struct Identity {
    volume: u64,
    file: u64,
    names: u64,
}

fn identity(path: &Path) -> std::io::Result<Identity> {
    let found = system_identity(path)?;
    #[cfg(test)]
    if test_support::is_on_other_volume(path) {
        let volume = !found.volume;
        return Ok(Identity { volume, ..found });
    }
    Ok(found)
}

#[cfg(unix)]
fn system_identity(path: &Path) -> std::io::Result<Identity> {
    use std::os::unix::fs::MetadataExt;
    let metadata = fs::metadata(path)?;
    Ok(Identity {
        volume: metadata.dev(),
        file: metadata.ino(),
        names: metadata.nlink(),
    })
}

#[cfg(windows)]
fn system_identity(path: &Path) -> std::io::Result<Identity> {
    use std::os::windows::io::AsRawHandle;
    /// `BY_HANDLE_FILE_INFORMATION`，全是 32 位的格子。
    #[repr(C)]
    #[derive(Default)]
    struct Information {
        attributes: u32,
        times: [u32; 6],
        volume: u32,
        size: [u32; 2],
        names: u32,
        file_high: u32,
        file_low: u32,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetFileInformationByHandle(
            file: std::os::windows::io::RawHandle,
            information: *mut Information,
        ) -> i32;
    }
    let file = File::open(path)?;
    let mut found = Information::default();
    // SAFETY: 句柄在 `file` 活着时有效，`found` 的布局和系统要的一样，调用不保留指针。
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut found) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(Identity {
        volume: found.volume.into(),
        file: u64::from(found.file_high) << 32 | u64::from(found.file_low),
        names: found.names.into(),
    })
}

/// 移走原文件。没移走的原样留着，说明为什么。
pub(in super::super::super) fn take_away(
    state: &RepositoryState,
    original: &Original<'_>,
    kept: &Path,
    stop: &dyn CancellationCheck,
) -> Result<(), String> {
    let Original { entry, file, .. } = *original;
    let stamp = match &original.stamp {
        Some(stamp) => stamp.clone(),
        None => operation::file_stamp(file)?,
    };
    let kept_stamp = operation::file_stamp(kept)?;
    check(&Libraries::load(state)?, original, kept, stop)?;
    let id = operation::unique_suffix(&entry.to_string_lossy());
    let aside = entry.with_file_name(format!(".momobako-moved-{}", safe_prefix(&id, 24)));
    let inside = file
        .strip_prefix(entry)
        .map_err(|error| error.to_string())?;
    let moved_file = match inside.as_os_str().is_empty() {
        true => aside.clone(),
        false => aside.join(inside),
    };
    let slip = Slip::write(
        state,
        Moving {
            original: entry.to_path_buf(),
            aside,
            kept: kept.to_path_buf(),
            kept_stamp,
        },
    )?;
    if let Err(error) = operation::rename_without_replacing(entry, &slip.moving.aside) {
        slip.forget();
        return Err(io_error(error));
    }
    operation::flush_folders(entry, &slip.moving.aside);
    crash_point("take-away-renamed");
    let unchanged = match operation::file_stamp(&moved_file) {
        Ok(now) if now == stamp => Ok(()),
        _ => Err("它又变了".to_string()),
    };
    match unchanged.and_then(|()| slip.moving.check_kept()) {
        Ok(()) => slip.remove(),
        Err(reason) => slip.give_back(reason),
    }
}

/// 改名以前能看出来的：是链接、在资源库里、和库里那份明显是同一个文件、内容对不上的，都不动。
fn check(
    libraries: &Libraries,
    original: &Original<'_>,
    kept: &Path,
    stop: &dyn CancellationCheck,
) -> Result<(), String> {
    let Original { entry, file, .. } = *original;
    let kind = fs::symlink_metadata(entry).map_err(io_error)?;
    let inner = fs::symlink_metadata(file).map_err(io_error)?;
    if !inner.is_file() || (entry != file && !kind.is_dir()) {
        return Err("它是一个链接，没有动".to_string());
    }
    if let Some(name) = libraries.holding(file) {
        return Err(format!("它就在资源库「{name}」里"));
    }
    let mine = identity(file).map_err(io_error)?;
    let theirs = identity(kept).map_err(io_error)?;
    let same = (mine.volume, mine.file) == (theirs.volume, theirs.file);
    let one_place = || canonicalize_local_path(file) == canonicalize_local_path(kept);
    // 有两个名字的（硬链接）去掉一个，另一个还在。
    if same && (mine.names < 2 || one_place()) {
        return Err("它和库里那份是同一个文件".to_string());
    }
    if file_sha256_until(kept, stop)? != file_sha256_until(file, stop)? {
        return Err("和库里那份对不上".to_string());
    }
    Ok(())
}

/// 条子上写的：什么改成了什么，库里哪一份顶着它。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Moving {
    original: PathBuf,
    aside: PathBuf,
    kept: PathBuf,
    kept_stamp: Stamp,
}

impl Moving {
    /// 原文件改了名以后，库里那份还在、还是核对过的样子。拿不准就是错，不删。
    ///
    /// 网络盘会把看过的名字和属性记在本机，所以重新列一遍它在的文件夹、重新打开它，不用先前看到的。那个文件夹里
    /// 要是有了刚起的临时名字，两边就是同一个地方。
    fn check_kept(&self) -> Result<(), String> {
        let gone = |error: std::io::Error| format!("库里那份看不到了，可能就是同一个文件：{error}");
        let (Some(folder), Some(name)) = (self.kept.parent(), self.kept.file_name()) else {
            return Err("库里那份的位置不对".to_string());
        };
        let aside = self.aside.file_name();
        if aside.is_some_and(|aside| operation::occupied(&folder.join(aside))) {
            return Err("它和库里那份其实是同一个文件".to_string());
        }
        let wanted = operation::folded(&name.to_string_lossy());
        let mut listed = false;
        for entry in fs::read_dir(folder).map_err(gone)? {
            let found = entry.map_err(gone)?.file_name();
            listed |= operation::folded(&found.to_string_lossy()) == wanted;
        }
        if !listed {
            return Err(gone(std::io::ErrorKind::NotFound.into()));
        }
        let mut file = File::open(&self.kept).map_err(gone)?;
        if self.kept_stamp.0 > 0 {
            file.read_exact(&mut [0]).map_err(gone)?;
        }
        if operation::file_stamp(&self.kept)? != self.kept_stamp {
            return Err("库里那份刚刚变了".to_string());
        }
        Ok(())
    }
}

/// 一张落了盘的条子，拿着的时候锁着。
struct Slip {
    path: PathBuf,
    file: File,
    moving: Moving,
}

impl Slip {
    fn write(state: &RepositoryState, moving: Moving) -> Result<Self, String> {
        let bytes = serde_json::to_vec(&moving).map_err(json_error)?;
        let folder = state.root.join(NOTES_DIR);
        fs::create_dir_all(&folder).map_err(io_error)?;
        let id = operation::unique_suffix(&moving.original.to_string_lossy());
        let path = folder.join(format!("{}.json", safe_prefix(&id, 32)));
        let mut file = File::create_new(&path).map_err(io_error)?;
        file.try_lock().map_err(|error| error.to_string())?;
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(io_error)?;
        operation::flush_folders(&folder, &path);
        Ok(Self { path, file, moving })
    }

    /// 打开上次留下的，连同是不是核对过了正在删。别的进程正拿着的交回空的。
    fn reopen(path: PathBuf) -> Result<Option<(Self, bool)>, String> {
        let mut file = OpenOptions::new()
            .read(true)
            .append(true)
            .open(&path)
            .map_err(io_error)?;
        match file.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => return Ok(None),
            Err(fs::TryLockError::Error(error)) => return Err(io_error(error)),
        }
        let mut text = String::new();
        file.read_to_string(&mut text).map_err(io_error)?;
        let mut lines = text.lines();
        let moving = lines.next().unwrap_or_default();
        let confirmed = lines.next() == Some(CONFIRMED.trim());
        match serde_json::from_str(moving) {
            Ok(moving) => Ok(Some((Self { path, file, moving }, confirmed))),
            Err(error) => {
                // 落了盘才改名，没写完的什么也没动过。
                log(
                    "warn",
                    "slipUnreadable",
                    "移走原文件的条子没写完就断了，原文件没有动过。",
                    serde_json::json!({ "error": error.to_string() }),
                );
                drop(file);
                remove_slip(&path);
                Ok(None)
            }
        }
    }

    fn forget(self) {
        // Windows 上锁着的文件删不掉。
        drop(self.file);
        remove_slip(&self.path);
    }

    /// 核对过了，删掉。删不掉的改回原来的名字。
    fn remove(mut self) -> Result<(), String> {
        let aside = &self.moving.aside;
        let removed = match aside.is_dir() {
            // 文件夹要删好几步，断在中间时接着删，不把删了一半的改回来。
            true => self
                .file
                .write_all(CONFIRMED.as_bytes())
                .and_then(|()| self.file.sync_all())
                .and_then(|()| {
                    crash_point("take-away-confirmed");
                    fs::remove_dir_all(aside)
                }),
            false => fs::remove_file(aside),
        };
        match removed {
            Ok(()) => {
                operation::flush_folders(aside, aside);
                self.forget();
                Ok(())
            }
            Err(error) => self.give_back(io_error(error)),
        }
    }

    /// 因为 `reason` 没移成，改回来。
    fn give_back(self, reason: String) -> Result<(), String> {
        match self.put_back() {
            Ok(()) => Err(reason),
            Err(stuck) => Err(format!("{reason}。{stuck}")),
        }
    }

    /// 改回原来的名字；那个名字又有别的东西了就加个序号，绝不盖掉。改不回来的条子留着，下次再试。
    fn put_back(self) -> Result<(), String> {
        let Moving {
            original, aside, ..
        } = &self.moving;
        let name = original.file_name().unwrap_or_default().to_string_lossy();
        let numbered = (2..100).map(|number| naming::numbered(&name, aside.is_dir(), number));
        for name in std::iter::once(name.to_string()).chain(numbered) {
            let target = original.with_file_name(name);
            match put_back_as(aside, &target) {
                Ok(()) => {
                    operation::flush_folders(aside, &target);
                    self.forget();
                    return Ok(());
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(self.moving.stuck(&error.to_string())),
            }
        }
        Err(self.moving.stuck("那里的名字都有别的东西占着"))
    }

    /// 上次没走完的：接着删，或者改回来。`source` 是盯着的文件夹，临时名字所在的文件夹被挪走时在它里面找。
    fn settle(mut self, confirmed: bool, source: Option<&Path>) -> Result<(), String> {
        if fs::symlink_metadata(&self.moving.aside).is_err() {
            let folder = self.moving.aside.parent();
            if folder.is_some_and(Path::is_dir) {
                // 没来得及改名，或者已经删好了。
                self.forget();
                return Ok(());
            }
            let Some(source) = source.filter(|source| source.is_dir()) else {
                return Err(self.moving.stuck("它所在的文件夹现在看不到"));
            };
            let name = self.moving.aside.file_name().unwrap_or_default();
            let Some(found) = find(source, name).map_err(|error| self.moving.stuck(&error))? else {
                log(
                    "warn",
                    "movedAsideGone",
                    "改成临时名字的原文件连同文件夹一起不在了，不再找它。",
                    serde_json::json!({ "path": self.moving.aside }),
                );
                self.forget();
                return Ok(());
            };
            let old_name = self.moving.original.file_name().unwrap_or_default();
            self.moving.original = found.with_file_name(old_name);
            self.moving.aside = found;
        }
        if confirmed && self.moving.check_kept().is_ok() {
            return self.remove();
        }
        self.put_back()
    }
}

impl Moving {
    fn stuck(&self, reason: &str) -> String {
        let name = |path: &Path| {
            let name = path.file_name().unwrap_or_default();
            name.to_string_lossy().into_owned()
        };
        let (original, aside) = (name(&self.original), name(&self.aside));
        format!("「{original}」现在叫「{aside}」，没能改回原来的名字：{reason}")
    }
}

/// 改回去的那一步，测试里能让它失败。
fn put_back_as(aside: &Path, target: &Path) -> std::io::Result<()> {
    #[cfg(test)]
    test_support::putting_back()?;
    operation::rename_without_replacing(aside, target)
}

fn remove_slip(path: &Path) {
    if let Err(error) = fs::remove_file(path) {
        log(
            "warn",
            "slipLeft",
            "用完的条子没能删掉，下次再删。",
            serde_json::json!({ "error": error.to_string() }),
        );
    }
}

/// 在文件夹里（连同下级）按名字找。有一处读不了就算没找完。
fn find(folder: &Path, name: &std::ffi::OsStr) -> Result<Option<PathBuf>, String> {
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).map_err(io_error)? {
            let entry = entry.map_err(io_error)?;
            if entry.file_name() == name {
                return Ok(Some(entry.path()));
            }
            if entry.file_type().map_err(io_error)?.is_dir() {
                folders.push(entry.path());
            }
        }
    }
    Ok(None)
}

/// 收拾上次断掉的、没能改回来的。`source` 有值时只管它里面的。交回还是没办成的：原来在哪，现在怎么了。
pub(in super::super) fn settle_left(
    state: &RepositoryState,
    source: Option<&Path>,
) -> HashMap<PathBuf, String> {
    let mut stuck = HashMap::new();
    let Ok(slips) = fs::read_dir(state.root.join(NOTES_DIR)) else {
        // 从来没移走过东西。
        return stuck;
    };
    for entry in slips.flatten() {
        let (slip, confirmed) = match Slip::reopen(entry.path()) {
            Ok(Some(found)) => found,
            Ok(None) => continue,
            Err(error) => {
                log(
                    "warn",
                    "slipUnreadable",
                    "移走原文件的条子打不开，下次再看。",
                    serde_json::json!({ "error": error }),
                );
                continue;
            }
        };
        let original = slip.moving.original.clone();
        if source.is_some_and(|source| !original.starts_with(source)) {
            continue;
        }
        if let Err(reason) = slip.settle(confirmed, source) {
            log(
                "error",
                "originalNotPutBack",
                "没移走的原文件还没能改回原来的名字。",
                serde_json::json!({ "path": original, "reason": reason }),
            );
            stuck.insert(original, reason);
        }
    }
    stuck
}

/// 测试里模拟断电的位置。
fn crash_point(point: &str) {
    #[cfg(test)]
    test_support::operation_crash_point(point);
    #[cfg(not(test))]
    let _ = point;
}
