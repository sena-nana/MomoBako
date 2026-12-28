//! 移走原文件：库里那份确实在、内容对得上、两边不是同一个文件，才删。
//!
//! 同一个文件从另一个网络共享或者挂载点看过去，盘号和编号都可能不一样，光看编号分不清。所以一律先把原文件改成
//! 一个临时名字，再重新列、重新打开库里那份：不在了就是同一个文件，改回来。临时名字底下可能是用户唯一的一份，
//! 改名以前先把「原名、临时名、里面每个文件的样子」写成一张条子落盘；断在哪一步，下次都按条子改回来，或者确认库里
//! 有了、原文件也没人动过，才接着删。

use super::nesting::Libraries;
use super::*;

/// 条子放在服务目录的这个文件夹里，一张一个文件，正在移的那个进程锁着它。
const NOTES_DIR: &str = "taking-away";
/// 一次先核对、改名这么多件，再一起回头看库里。
const BATCH: usize = 64;
/// 核对过才删的，盘一直没再接上，这么久以后不再惦记。库里那份确认过，不会少东西。
const CONFIRMED_KEPT: Duration = Duration::from_secs(30 * 24 * 60 * 60);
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
    /// 库里顶着它的那一份。
    pub(in super::super::super) kept: PathBuf,
    /// 是哪条规则收的，没能改回名字时在那条规则里说。
    pub(in super::super::super) rule_id: Option<&'o str>,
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
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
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
    // 文件夹也要能打开。
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(BACKUP_SEMANTICS)
        .open(path)?;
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

/// 一个文件夹在哪个盘上，重启以后也不变的编号；问不出来时是空的。
fn volume_of(folder: &Path) -> Option<u64> {
    let found = system_volume(folder)?;
    #[cfg(test)]
    if test_support::is_on_other_volume(folder) {
        return Some(!found);
    }
    Some(found)
}

/// `st_dev` 每次挂载都可能不一样，用文件系统自己的编号。
#[cfg(unix)]
fn system_volume(folder: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let folder = std::ffi::CString::new(folder.as_os_str().as_bytes()).ok()?;
    let mut found = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    // SAFETY: 路径以零结尾，`found` 够大，成功以后才读它。
    let volume = unsafe {
        if libc::statvfs(folder.as_ptr(), found.as_mut_ptr()) != 0 {
            return None;
        }
        found.assume_init().f_fsid
    };
    Some(volume as u64).filter(|volume| *volume != 0)
}

#[cfg(windows)]
fn system_volume(folder: &Path) -> Option<u64> {
    let found = system_identity(folder).ok()?;
    Some(found.volume).filter(|volume| *volume != 0)
}

/// 移走这些原文件，交回每一件移成了没有。没移走的原样留着，说明为什么。
///
/// 分批做：一批都核对过、都改了名，再回头看库里。库里的文件夹这时重新列，同一个文件夹一批只列一次。
pub(in super::super::super) fn take_away(
    state: &RepositoryState,
    originals: &[Original<'_>],
    stop: &dyn CancellationCheck,
) -> Vec<Result<(), String>> {
    let mut results = Vec::with_capacity(originals.len());
    for batch in originals.chunks(BATCH) {
        let libraries = Libraries::load(state);
        let checked = batch.iter().map(|original| {
            let libraries = libraries.as_ref().map_err(String::clone)?;
            check(libraries, original, stop)
        });
        let checked = checked.collect::<Vec<_>>();
        let renamed = batch.iter().zip(checked).map(|(original, checked)| {
            let checked = checked?;
            stop.checkpoint()?;
            rename_aside(state, original, checked)
        });
        let renamed = renamed.collect::<Vec<_>>();
        let mut listed = Listed::new();
        results.extend(
            renamed
                .into_iter()
                .map(|renamed| renamed.and_then(|renamed| renamed.finish(&mut listed))),
        );
    }
    results
}

/// 核对的时候两边各是什么样子。
struct Checked {
    stamp: Stamp,
    kept_stamp: Stamp,
}

/// 改成了临时名字，还没删。
struct Renamed {
    slip: Slip,
    /// 和库里那份对的文件现在在哪，核对的时候什么样子。
    file: PathBuf,
    stamp: Stamp,
}

/// 写好条子，再改成临时名字。
fn rename_aside(
    state: &RepositoryState,
    original: &Original<'_>,
    checked: Checked,
) -> Result<Renamed, String> {
    let Original { entry, file, .. } = *original;
    let id = operation::unique_suffix(&entry.to_string_lossy());
    let aside = entry.with_file_name(format!(".momobako-moved-{}", safe_prefix(&id, 24)));
    let inside = file
        .strip_prefix(entry)
        .map_err(|error| error.to_string())?;
    let moved_file = match inside.as_os_str().is_empty() {
        true => aside.clone(),
        false => aside.join(inside),
    };
    let mut before = contents(entry)?;
    // 收进库以后又变了的，按收的时候算。
    if let Some((_, stamp)) = before.iter_mut().find(|(path, _)| path == inside) {
        *stamp = checked.stamp.clone();
    }
    let slip = Slip::write(
        state,
        Moving {
            volume: entry.parent().and_then(volume_of),
            rule_id: original.rule_id.map(str::to_string),
            original: entry.to_path_buf(),
            aside,
            kept: original.kept.clone(),
            kept_stamp: checked.kept_stamp,
            before,
        },
    )?;
    if let Err(error) = rename(entry, &slip.moving.aside) {
        let reason = io_error(error);
        // 网络盘报了错，也可能其实改成了。
        return Err(match (spot(entry), spot(&slip.moving.aside)) {
            (Spot::There, Spot::Gone) => {
                slip.forget();
                reason
            }
            (_, Spot::There) => slip.give_back(reason),
            _ => format!("{reason}。{}", slip.moving.lost()),
        });
    }
    operation::flush_folders(entry, &slip.moving.aside);
    crash_point("take-away-renamed");
    Ok(Renamed {
        slip,
        file: moved_file,
        stamp: checked.stamp,
    })
}

/// 改成临时名字的那一步，测试里能让它改成了却报错。
fn rename(entry: &Path, aside: &Path) -> std::io::Result<()> {
    operation::rename_without_replacing(entry, aside)?;
    #[cfg(test)]
    test_support::renamed_aside()?;
    Ok(())
}

impl Renamed {
    fn finish(self, listed: &mut Listed) -> Result<(), String> {
        let unchanged = match operation::file_stamp(&self.file) {
            Ok(now) if now == self.stamp => Ok(()),
            _ => Err("它又变了".to_string()),
        };
        let moving = &self.slip.moving;
        let unchanged = unchanged.and_then(|()| moving.check_untouched());
        match unchanged.and_then(|()| moving.check_kept(listed)) {
            Ok(()) => self.slip.remove(),
            Err(reason) => Err(self.slip.give_back(reason)),
        }
    }
}

/// 一个位置上有没有东西。只有系统明说没有才算没有，网络断了、没权限都是看不清。
enum Spot {
    There,
    Gone,
    Unsure(String),
}

fn spot(path: &Path) -> Spot {
    match fs::symlink_metadata(path) {
        Ok(_) => Spot::There,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Spot::Gone,
        Err(error) => Spot::Unsure(error.to_string()),
    }
}

/// 要移走的东西里每个文件在哪、什么样子。`entry` 就是文件时只有它自己，位置是空的。
fn contents(entry: &Path) -> Result<Vec<(PathBuf, Stamp)>, String> {
    let mut found = Vec::new();
    let mut left = vec![entry.to_path_buf()];
    while let Some(path) = left.pop() {
        // 链接看它自己，不看它指着的。
        let metadata = fs::symlink_metadata(&path).map_err(io_error)?;
        if metadata.is_dir() {
            for inner in fs::read_dir(&path).map_err(io_error)? {
                left.push(inner.map_err(io_error)?.path());
            }
            continue;
        }
        let modified = metadata.modified().map_err(io_error)?;
        let modified = system_time_to_rfc3339(modified).map_err(time_error)?;
        let place = path
            .strip_prefix(entry)
            .map_err(|error| error.to_string())?;
        found.push((place.to_path_buf(), (metadata.len() as i64, modified)));
    }
    Ok(found)
}

/// 改名以后列过的库里文件夹：里面有哪些名字，都是小写。
type Listed = HashMap<PathBuf, HashSet<String>>;

/// 改名以前能看出来的：是链接、在资源库里、和库里那份明显是同一个文件、内容对不上的，都不动。
fn check(
    libraries: &Libraries,
    original: &Original<'_>,
    stop: &dyn CancellationCheck,
) -> Result<Checked, String> {
    let Original { entry, file, .. } = *original;
    let kept = original.kept.as_path();
    let stamp = match &original.stamp {
        Some(stamp) => stamp.clone(),
        None => operation::file_stamp(file)?,
    };
    let kept_stamp = operation::file_stamp(kept)?;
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
    Ok(Checked { stamp, kept_stamp })
}

/// 条子上写的：什么改成了什么，库里哪一份顶着它。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Moving {
    /// 原文件在哪个盘上。
    volume: Option<u64>,
    rule_id: Option<String>,
    original: PathBuf,
    aside: PathBuf,
    kept: PathBuf,
    kept_stamp: Stamp,
    /// 改名以前里面每个文件的样子。没写的条子当成都变过，不会删。
    #[serde(default)]
    before: Vec<(PathBuf, Stamp)>,
}

impl Moving {
    /// 改了名以后没有人动过：现在有的文件都和改名以前一样。少了的不算，可能是上次删到一半。
    fn check_untouched(&self) -> Result<(), String> {
        let before = self.before.iter().collect::<HashSet<_>>();
        match contents(&self.aside)?
            .iter()
            .all(|one| before.contains(one))
        {
            true => Ok(()),
            false => Err("它又变了".to_string()),
        }
    }

    /// 原文件改了名以后，库里那份还在、还是核对过的样子。拿不准就是错，不删。
    ///
    /// 网络盘会把看过的名字和属性记在本机，所以重新列一遍它在的文件夹、重新打开它，不用先前看到的。那个文件夹里
    /// 要是有了刚起的临时名字，两边就是同一个地方。
    fn check_kept(&self, listed: &mut Listed) -> Result<(), String> {
        let gone = |error: std::io::Error| format!("库里那份看不到了，可能就是同一个文件：{error}");
        let (Some(folder), Some(name)) = (self.kept.parent(), self.kept.file_name()) else {
            return Err("库里那份的位置不对".to_string());
        };
        let aside = self.aside.file_name();
        if aside.is_some_and(|aside| operation::occupied(&folder.join(aside))) {
            return Err("它和库里那份其实是同一个文件".to_string());
        }
        if !listed.contains_key(folder) {
            let mut names = HashSet::new();
            for entry in fs::read_dir(folder).map_err(gone)? {
                let found = entry.map_err(gone)?.file_name();
                names.insert(operation::folded(&found.to_string_lossy()));
            }
            listed.insert(folder.to_path_buf(), names);
        }
        let wanted = operation::folded(&name.to_string_lossy());
        if !listed
            .get(folder)
            .is_some_and(|names| names.contains(&wanted))
        {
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
        // 写完整了才叫这个名字，锁跟着文件走。
        let part = path.with_extension("part");
        let mut file = File::create_new(&part).map_err(io_error)?;
        file.try_lock().map_err(|error| error.to_string())?;
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(io_error)?;
        fs::rename(&part, &path).map_err(io_error)?;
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
                // 里面说不定写着唯一的线索，换个名字留着，不删。
                let aside = path.with_extension("unreadable");
                drop(file);
                let renamed = operation::rename_without_replacing(&path, &aside);
                log(
                    "error",
                    "slipUnreadable",
                    "移走原文件的条子坏了，留在一边。",
                    serde_json::json!({
                        "path": aside,
                        "error": error.to_string(),
                        "renameError": renamed.err().map(|error| error.to_string()),
                    }),
                );
                Ok(None)
            }
        }
    }

    fn forget(self) {
        // Windows 上锁着的文件删不掉。
        drop(self.file);
        remove_slip(&self.path);
    }

    /// 核对过了，删掉。先在条子上写下来，断在中间时接着删。删不掉的改回原来的名字。
    fn remove(mut self) -> Result<(), String> {
        let written = self
            .file
            .write_all(CONFIRMED.as_bytes())
            .and_then(|()| self.file.sync_all());
        if let Err(error) = written {
            return Err(self.give_back(io_error(error)));
        }
        crash_point("take-away-confirmed");
        let aside = &self.moving.aside;
        let removed = match aside.is_dir() {
            true => fs::remove_dir_all(aside)
                .map_err(|error| format!("没删完，文件夹里可能已经不全了：{error}")),
            false => fs::remove_file(aside).map_err(io_error),
        };
        match removed {
            Ok(()) => {
                operation::flush_folders(aside, aside);
                self.forget();
                Ok(())
            }
            Err(reason) => Err(self.give_back(reason)),
        }
    }

    /// 因为 `reason` 没移成，改回来。交回要告诉用户的话。
    fn give_back(self, reason: String) -> String {
        match self.put_back() {
            Ok(()) => reason,
            Err(stuck) => format!("{reason}。{stuck}"),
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

    /// 上次没走完的：接着删，或者改回来。`source` 是盯着的文件夹，临时名字不在原处时在它里面找。
    ///
    /// 看不到临时名字不等于办完了：盘可能没接上、换成了别的，文件夹也可能整个挪走了。只有还是那个盘，而且原来的
    /// 名字在，或者写着核对过了，才不再管它。两个名字都没了而文件夹好好的，是用户自己拿走了，说一次就不再找。
    fn settle(mut self, confirmed: bool, source: Option<&Path>) -> Result<(), String> {
        match spot(&self.moving.aside) {
            Spot::There => {}
            Spot::Unsure(error) => return Err(self.moving.stuck(&error)),
            Spot::Gone => {
                let folder = self.moving.aside.parent();
                let done = confirmed || matches!(spot(&self.moving.original), Spot::There);
                if done && folder.is_some_and(|folder| self.moving.is_same_volume(folder)) {
                    self.forget();
                    return Ok(());
                }
                let source = source.filter(|source| source.is_dir());
                let name = self.moving.aside.file_name().unwrap_or_default();
                match source.map(|source| find(source, name)) {
                    Some(Found::Here(found)) => {
                        let old_name = self.moving.original.file_name().unwrap_or_default();
                        self.moving.original = found.with_file_name(old_name);
                        self.moving.aside = found;
                    }
                    found => {
                        let looked = matches!(found, Some(Found::Nowhere))
                            && source.is_some_and(|source| self.moving.is_same_volume(source));
                        if confirmed && (looked || self.age() > CONFIRMED_KEPT) {
                            let Moving {
                                original, aside, ..
                            } = &self.moving;
                            log(
                                "warn",
                                "slipDropped",
                                "核对过、正在删的原文件找不到了，不再找。库里那份当时确认过。",
                                serde_json::json!({ "original": original, "aside": aside }),
                            );
                            self.forget();
                            return Ok(());
                        }
                        let unsure = matches!(found, Some(Found::NotSure));
                        if !unsure && self.moving.is_taken_from_its_folder() {
                            let reason = self.moving.stuck("两个名字都已经不在了，不再找它");
                            self.forget();
                            return Err(reason);
                        }
                        return Err(self.moving.lost());
                    }
                }
            }
        }
        if confirmed {
            let untouched = self.moving.check_untouched();
            match untouched.and_then(|()| self.moving.check_kept(&mut Listed::new())) {
                Ok(()) => return self.remove(),
                Err(reason) => log(
                    "warn",
                    "movedAsideKept",
                    "删到一半断了，不能接着删，剩下的改回原来的名字，里面可能已经不全。",
                    serde_json::json!({ "path": self.moving.original, "reason": reason }),
                ),
            }
        }
        self.put_back()
    }

    /// 最后一次写这张条子到现在多久了。
    fn age(&self) -> Duration {
        let written = self.file.metadata().and_then(|file| file.modified());
        let age = written.ok().and_then(|at| at.elapsed().ok());
        age.unwrap_or_default()
    }
}

impl Moving {
    /// 还是原来那个盘。问不出编号的盘，文件夹在就算。
    fn is_same_volume(&self, folder: &Path) -> bool {
        folder.is_dir() && (self.volume.is_none() || volume_of(folder) == self.volume)
    }

    /// 原来的文件夹还在那个盘上、也读得出来，里面却两个名字都没有。问不出盘号的不敢说。
    fn is_taken_from_its_folder(&self) -> bool {
        let Some(folder) = self.aside.parent().filter(|_| self.volume.is_some()) else {
            return false;
        };
        let readable = || fs::read_dir(folder).is_ok_and(|mut list| list.all(|one| one.is_ok()));
        let gone = |path: &Path| matches!(spot(path), Spot::Gone);
        self.is_same_volume(folder) && readable() && gone(&self.original) && gone(&self.aside)
    }

    fn lost(&self) -> String {
        self.stuck("两个名字现在都看不到，可能盘没接上，也可能连文件夹一起挪走了")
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

/// 找得怎么样。
enum Found {
    Here(PathBuf),
    Nowhere,
    /// 有的子文件夹打不开，没有找全。
    NotSure,
}

/// 在文件夹里（连同下级）按名字找。打不开的子文件夹记下来，接着找别处。
fn find(folder: &Path, name: &std::ffi::OsStr) -> Found {
    let mut folders = vec![folder.to_path_buf()];
    let mut skipped = false;
    while let Some(folder) = folders.pop() {
        let listed = fs::read_dir(&folder).and_then(|entries| {
            for entry in entries {
                let entry = entry?;
                if entry.file_name() == name {
                    return Ok(Some(entry.path()));
                }
                if entry.file_type()?.is_dir() {
                    folders.push(entry.path());
                }
            }
            Ok(None)
        });
        match listed {
            Ok(Some(found)) => return Found::Here(found),
            Ok(None) => {}
            Err(error) => {
                skipped = true;
                log(
                    "warn",
                    "findSkipped",
                    "找改了名的原文件时，有一个文件夹打不开。",
                    serde_json::json!({ "path": folder, "error": error.to_string() }),
                );
            }
        }
    }
    match skipped {
        true => Found::NotSure,
        false => Found::Nowhere,
    }
}

/// 这次收拾哪些条子。
pub(in super::super) enum Whose<'w> {
    /// 这条规则的，和它盯着的文件夹里的。
    Rule(&'w str, &'w Path),
    /// 剩下的：Eagle 那边的，停了、删了的规则的。给出的这些规则自己会管。
    Others(&'w [(&'w str, &'w Path)]),
}

impl Whose<'_> {
    fn covers(&self, moving: &Moving) -> bool {
        let of = |(id, source): (&str, &Path)| {
            moving.rule_id.as_deref() == Some(id) || moving.original.starts_with(source)
        };
        match self {
            Self::Rule(id, source) => of((id, source)),
            Self::Others(rules) => !rules.iter().any(|rule| of(*rule)),
        }
    }
}

/// 收拾上次断掉的、没能改回来的。交回还是没办成的：原来在哪，现在怎么了。
pub(in super::super) fn settle_left(
    state: &RepositoryState,
    whose: &Whose<'_>,
) -> HashMap<PathBuf, String> {
    let mut stuck = HashMap::new();
    let Ok(slips) = fs::read_dir(state.root.join(NOTES_DIR)) else {
        // 从来没移走过东西。
        return stuck;
    };
    for path in slips.flatten().map(|entry| entry.path()) {
        let extension = path.extension().unwrap_or_default();
        if extension == "part" {
            remove_unwritten(&path);
        }
        if extension != "json" {
            continue;
        }
        let (slip, confirmed) = match Slip::reopen(path) {
            Ok(Some(found)) => found,
            Ok(None) => continue,
            Err(error) => {
                log(
                    "warn",
                    "slipUnopened",
                    "移走原文件的条子打不开，下次再看。",
                    serde_json::json!({ "error": error }),
                );
                continue;
            }
        };
        if !whose.covers(&slip.moving) {
            continue;
        }
        let original = slip.moving.original.clone();
        let source = match whose {
            Whose::Rule(_, source) => Some(*source),
            Whose::Others(_) => None,
        };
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

/// 没写完就断了的条子，那时还什么也没动。正在写的锁着，不碰。
fn remove_unwritten(path: &Path) {
    let free = File::open(path).is_ok_and(|file| file.try_lock().is_ok());
    if free {
        remove_slip(path);
    }
}

/// 测试里模拟断电的位置。
fn crash_point(point: &str) {
    #[cfg(test)]
    test_support::operation_crash_point(point);
    #[cfg(not(test))]
    let _ = point;
}
