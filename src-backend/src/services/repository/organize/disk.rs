//! 整理用到的磁盘操作：不覆盖的改名，以及目标文件夹里现在有什么。

use super::*;

/// 一个文件夹里的一项。
#[derive(Debug, Clone)]
struct Listed {
    name: String,
    is_dir: bool,
}

/// 目标文件夹的内容，每个文件夹只读一遍磁盘。
///
/// 名字比较不分大小写：Windows 和 macOS 上只差大小写就是同一个文件，资源库也可能搬过去用，
/// 所以在分大小写的系统上也按同一套规则判断。
pub(super) struct DiskIndex {
    root: PathBuf,
    canonical_root: PathBuf,
    /// 文件夹（实际写法）→ 小写名字 → 同名的几项。不存在的文件夹是空的。
    folders: HashMap<String, HashMap<String, Vec<Listed>>>,
    /// 这一批要新建的文件夹：小写路径 → 第一次出现的写法。
    planned: HashMap<String, String>,
}

impl DiskIndex {
    pub(super) fn new(root: &Path) -> Result<Self, String> {
        Ok(Self {
            root: root.to_path_buf(),
            canonical_root: root.canonicalize().map_err(io_error)?,
            folders: HashMap::new(),
            planned: HashMap::new(),
        })
    }

    fn list(&mut self, folder: &str) -> Result<&HashMap<String, Vec<Listed>>, String> {
        if !self.folders.contains_key(folder) {
            let mut names = HashMap::<String, Vec<Listed>>::new();
            match fs::read_dir(self.root.join(folder)) {
                Ok(entries) => {
                    for entry in entries {
                        let entry = entry.map_err(io_error)?;
                        let name = entry.file_name().to_string_lossy().to_string();
                        // 跟着符号链接看它指向的是不是文件夹。
                        let is_dir = fs::metadata(entry.path())
                            .map(|metadata| metadata.is_dir())
                            .unwrap_or(false);
                        names
                            .entry(folded(&name))
                            .or_default()
                            .push(Listed { name, is_dir });
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(format!("读不了文件夹「{folder}」：{error}")),
            }
            self.folders.insert(folder.to_string(), names);
        }
        Ok(&self.folders[folder])
    }

    /// 把算出来的文件夹对到实际的写法上：已有的（不分大小写）用已有的，这一批里先出现的写法带着后面的走。
    /// 路上有同名文件，或者文件夹是指到资源库外面的链接时，返回原因。
    pub(super) fn resolve_folder(&mut self, names: &[String]) -> Result<String, String> {
        let mut current = String::new();
        for name in names {
            let wanted = join_relative_path(&current, name);
            let found = self.list(&current)?.get(&folded(name)).and_then(|items| {
                items
                    .iter()
                    .find(|item| item.is_dir && item.name == *name)
                    .or_else(|| items.iter().find(|item| item.is_dir))
                    .or_else(|| items.first())
                    .cloned()
            });
            current = match found {
                Some(item) if item.is_dir => {
                    let path = join_relative_path(&current, &item.name);
                    let inside = self
                        .root
                        .join(&path)
                        .canonicalize()
                        .is_ok_and(|real| real.starts_with(&self.canonical_root));
                    if !inside {
                        return Err(format!("「{path}」指到资源库外面，不能往里移动"));
                    }
                    path
                }
                Some(item) => {
                    let path = join_relative_path(&current, &item.name);
                    return Err(format!("「{path}」是文件，不能当文件夹"));
                }
                None => self
                    .planned
                    .entry(folded(&wanted))
                    .or_insert(wanted)
                    .clone(),
            };
        }
        Ok(current)
    }

    /// 占着这个位置的路径，不分大小写。
    pub(super) fn occupants(&mut self, folder: &str, name: &str) -> Result<Vec<String>, String> {
        Ok(self
            .list(folder)?
            .get(&folded(name))
            .into_iter()
            .flatten()
            .map(|item| join_relative_path(folder, &item.name))
            .collect())
    }
}

/// 比较路径用的小写写法。
pub(super) fn folded(path: &str) -> String {
    path.to_lowercase()
}

/// 这个位置上有没有东西；断掉的符号链接也算有。
pub(super) fn occupied(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// 这个位置上有东西，而且名字的大小写也一样。
///
/// Windows 和 macOS 上 `f.txt` 还没改成 `F.txt` 时，按 `F.txt` 也打得开；判断「移到了没有」要看真正的名字。
/// 名字读不出来（断掉的链接）或者是指到别处的链接时，不挑大小写。
pub(super) fn occupied_as_spelled(path: &Path) -> bool {
    occupied(path)
        && path
            .canonicalize()
            .map_or(true, |real| match (real.file_name(), path.file_name()) {
                (Some(real), Some(wanted)) => {
                    same_spelling(&real.to_string_lossy(), &wanted.to_string_lossy())
                }
                _ => true,
            })
}

/// 两个名字不是「只差大小写」。
fn same_spelling(real: &str, wanted: &str) -> bool {
    real == wanted || folded(real) != folded(wanted)
}

/// 文件的大小和修改时间，写法和资源库索引里的一致。
pub(super) fn file_stamp(path: &Path) -> Result<(i64, String), String> {
    let metadata = fs::metadata(path).map_err(io_error)?;
    if !metadata.is_file() {
        return Err("不是文件".to_string());
    }
    let modified = metadata.modified().map_err(io_error)?;
    let modified = system_time_to_rfc3339(modified).map_err(time_error)?;
    Ok((metadata.len() as i64, modified))
}

/// 改名，目标已经有东西时失败，绝不覆盖。
///
/// `fs::rename` 会直接盖掉目标，先查再改之间也可能有别的程序放进文件，所以用系统提供的「目标存在就失败」的
/// 改名。文件系统不支持这种改名时，退回先查再改。
pub(super) fn rename_without_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    match exclusive_rename(from, to) {
        Some(result) => result,
        None if occupied(to) => Err(std::io::ErrorKind::AlreadyExists.into()),
        None => fs::rename(from, to),
    }
}

/// 等改名落盘，免得断电以后记录在、改名却丢了。NTFS 自己按先后记日志，不用另外等。
pub(super) fn flush_folders(from: &Path, to: &Path) {
    #[cfg(unix)]
    for folder in [from.parent(), to.parent()].into_iter().flatten() {
        if let Err(error) = fs::File::open(folder).and_then(|folder| folder.sync_all()) {
            crate::app_log!(
                "warn",
                "organize",
                "flushFailed",
                "整理时没能等到改名落盘。",
                serde_json::json!({ "error": error.to_string() })
            );
        }
    }
    #[cfg(not(unix))]
    let _ = (from, to);
}

/// 系统调用的结果；系统或文件系统不支持时是 `None`。
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn exclusive_rename(from: &Path, to: &Path) -> Option<std::io::Result<()>> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let from = CString::new(from.as_os_str().as_bytes()).ok()?;
    let to = CString::new(to.as_os_str().as_bytes()).ok()?;
    // SAFETY: 两个指针都来自上面还活着的 `CString`，以 NUL 结尾；调用不保留指针。
    #[cfg(target_os = "linux")]
    let status = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    // SAFETY: 同上。
    #[cfg(target_os = "macos")]
    let status = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    if status == 0 {
        return Some(Ok(()));
    }
    let error = std::io::Error::last_os_error();
    match error.raw_os_error() {
        Some(libc::ENOSYS | libc::EINVAL | libc::ENOTSUP) => None,
        _ => Some(Err(error)),
    }
}

/// `MoveFileExW` 不带「替换已有文件」的标志时，目标存在就失败。
#[cfg(target_os = "windows")]
fn exclusive_rename(from: &Path, to: &Path) -> Option<std::io::Result<()>> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }
    // 用规范路径（`\\?\` 开头）绕开 260 个字符的上限；规范化只看文件夹，不跟着文件本身的链接走。
    let wide = |path: &Path| {
        let folder = path.parent()?.canonicalize().ok()?;
        Some(
            folder
                .join(path.file_name()?)
                .as_os_str()
                .encode_wide()
                .chain([0])
                .collect::<Vec<u16>>(),
        )
    };
    let (from, to) = (wide(from)?, wide(to)?);
    // SAFETY: 两段缓冲都以 0 结尾，调用期间一直有效，系统不保留指针。
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } != 0 {
        Some(Ok(()))
    } else {
        Some(Err(std::io::Error::last_os_error()))
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn exclusive_rename(_from: &Path, _to: &Path) -> Option<std::io::Result<()>> {
    None
}

/// 读一个文件的内容是不是资源库记着的那个。先比大小，大小一样再算哈希；记录里没有哈希时只比大小。
pub(super) fn same_content(path: &Path, size_bytes: i64, hash: Option<&str>) -> bool {
    let Ok((size, _)) = file_stamp(path) else {
        return false;
    };
    size == size_bytes
        && match hash.filter(|hash| is_content_hash(hash)) {
            Some(hash) => file_sha256_hash(path).is_ok_and(|actual| actual == hash),
            None => true,
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 只改大小写的移动：没动之前不能当成已经移到，不分大小写的系统上也一样。
    #[test]
    fn spelling_tells_a_case_only_move_apart() {
        assert!(!same_spelling("f.txt", "F.txt"));
        assert!(same_spelling("F.txt", "F.txt"));
        assert!(same_spelling("别处.txt", "F.txt"), "链接指到别处");

        let root = std::env::temp_dir().join(format!(
            "momobako-spelling-{}-{}",
            std::process::id(),
            now_rfc3339().replace(':', "")
        ));
        fs::create_dir_all(&root).expect("folder");
        fs::write(root.join("f.txt"), "甲").expect("f");
        assert!(occupied_as_spelled(&root.join("f.txt")));
        assert!(!occupied_as_spelled(&root.join("F.txt")));
        fs::remove_dir_all(root).expect("cleanup");
    }

    #[test]
    fn exclusive_rename_never_replaces_the_target() {
        let root = std::env::temp_dir().join(format!(
            "momobako-exclusive-rename-{}-{}",
            std::process::id(),
            now_rfc3339().replace(':', "")
        ));
        fs::create_dir_all(&root).expect("folder");
        let (from, to) = (root.join("a"), root.join("b"));
        fs::write(&from, "甲").expect("a");
        fs::write(&to, "乙").expect("b");
        let error = rename_without_replacing(&from, &to).expect_err("目标已有文件");
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&to).expect("b"), "乙");
        assert_eq!(fs::read_to_string(&from).expect("a"), "甲");
        fs::remove_file(&to).expect("remove");
        rename_without_replacing(&from, &to).expect("空位可以移");
        assert!(!occupied(&from));
        fs::remove_dir_all(root).expect("cleanup");
    }
}
