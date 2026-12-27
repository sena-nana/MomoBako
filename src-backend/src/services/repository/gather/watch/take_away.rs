//! 移走原文件：库里那份确实在、内容对得上、两边不是同一个文件，才删。

use super::nesting::Libraries;
use super::*;

/// 认一个文件用的：在哪个盘上、是第几号，有几个名字指着它。
#[derive(Debug, Clone, Copy)]
struct Identity {
    volume: u64,
    file: u64,
    names: u64,
}

impl Identity {
    fn same_file(&self, other: &Self) -> bool {
        (self.volume, self.file) == (other.volume, other.file)
    }
}

#[cfg(unix)]
fn identity(path: &Path) -> std::io::Result<Identity> {
    use std::os::unix::fs::MetadataExt;
    let metadata = fs::metadata(path)?;
    Ok(Identity {
        volume: metadata.dev(),
        file: metadata.ino(),
        names: metadata.nlink(),
    })
}

#[cfg(windows)]
fn identity(path: &Path) -> std::io::Result<Identity> {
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

/// 库里的 `kept` 是另一份、内容和 `original` 一样，删了原文件也不会少东西。
///
/// 两边是同一份内容的两个名字（硬链接）也行：去掉一个，另一个还在。交回是不是这样。
pub(in super::super::super) fn is_kept_apart(
    libraries: &Libraries,
    original: &Path,
    kept: &Path,
) -> Result<bool, String> {
    let kind = fs::symlink_metadata(original).map_err(io_error)?;
    if !kind.is_file() {
        return Err("它是一个链接，没有动".to_string());
    }
    if let Some(name) = libraries.holding(original) {
        return Err(format!("它就在资源库「{name}」里"));
    }
    let (mine, theirs) = (
        identity(original).map_err(io_error)?,
        identity(kept).map_err(io_error)?,
    );
    let linked = mine.same_file(&theirs);
    let one_place = || canonicalize_local_path(original) == canonicalize_local_path(kept);
    if linked && (mine.names < 2 || one_place()) {
        return Err("它和库里那份是同一个文件".to_string());
    }
    if file_sha256_hash(kept)? != file_sha256_hash(original)? {
        return Err("和库里那份对不上".to_string());
    }
    Ok(linked)
}

/// 移走原文件：核对过，原文件也还是收的时候那个样子，才删。
///
/// 硬链接的先改成一个临时名字，看库里那个名字还指着这份内容，再删；不在了就改回来。
pub(in super::super) fn take_away(
    state: &RepositoryState,
    original: &Path,
    stamp: &Stamp,
    kept: &Path,
) -> Result<(), String> {
    let linked = is_kept_apart(&Libraries::load(state)?, original, kept)?;
    if operation::file_stamp(original)? != *stamp {
        return Err("它又变了".to_string());
    }
    if !linked {
        return fs::remove_file(original).map_err(io_error);
    }
    let known = identity(original).map_err(io_error)?;
    let id = operation::unique_suffix(&original.to_string_lossy());
    let aside = original.with_file_name(format!(".momobako-moved-{}", safe_prefix(&id, 16)));
    operation::rename_without_replacing(original, &aside).map_err(io_error)?;
    let removed = match identity(kept) {
        Ok(now) if now.same_file(&known) => fs::remove_file(&aside).map_err(io_error),
        _ => Err("库里那份不见了，原文件留着".to_string()),
    };
    if removed.is_err() {
        if let Err(error) = operation::rename_without_replacing(&aside, original) {
            log(
                "error",
                "originalNotPutBack",
                "没移走的原文件没能改回原来的名字。",
                serde_json::json!({ "path": aside, "error": error.to_string() }),
            );
        }
    }
    removed
}
