//! 一个文件夹在哪块盘上。
//!
//! 认资源库是不是搬了家时，要确定原来那块盘还在、只是文件夹没了：拔掉的盘，它的挂载目录可能还在但是空的，可能整个
//! 没了，盘符和设备号也会给后来插上的别的盘用。所以认盘自己带的标识，认不出的交回空，当成拿不准。

use super::*;

/// 一块盘。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Volume {
    /// 盘自己带的标识，拔下来再插上不变。
    pub(super) id: String,
    /// 现在挂在哪。
    pub(super) root: PathBuf,
}

/// 文件夹现在在哪块盘上。文件夹不在、读不出来、盘没有认得出的标识时为空。
pub(super) fn volume_of(folder: &Path) -> Option<Volume> {
    #[cfg(test)]
    return test_support::test_volume(folder);
    #[cfg(not(test))]
    ask_system(folder)
}

#[cfg_attr(test, allow(dead_code))]
fn ask_system(folder: &Path) -> Option<Volume> {
    let folder = canonicalize_local_path(folder).ok()?;
    system::volume_of(&folder)
}

/// 往上还在的那一级，它自己不在也往上找。看不出在不在（没有权限、断了线）的为空。
pub(super) fn standing_above(path: &Path) -> Option<&Path> {
    for above in path.ancestors() {
        match fs::symlink_metadata(above) {
            Ok(_) => return Some(above),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
    }
    None
}

/// 确定没有这样东西：读得出来，而且说没有。
pub(super) fn surely_gone(path: &Path) -> bool {
    matches!(fs::symlink_metadata(path), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
}

/// 磁盘上的一个文件，几个硬链接交回同一个。读不出来时为空。
pub(super) fn disk_file_of(path: &Path) -> Option<(u64, u64)> {
    system::disk_file_of(path)
}

#[cfg(unix)]
mod system {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    /// 设备号和文件编号。
    pub(super) fn disk_file_of(path: &Path) -> Option<(u64, u64)> {
        let info = fs::metadata(path).ok()?;
        Some((info.dev(), info.ino()))
    }

    pub(super) fn volume_of(folder: &Path) -> Option<Volume> {
        let device = fs::metadata(folder).ok()?.dev();
        // 往上走到换了设备为止，就是这块盘挂着的地方。
        let root = folder
            .ancestors()
            .take_while(|above| fs::metadata(above).is_ok_and(|info| info.dev() == device))
            .last()?;
        Some(Volume {
            id: identity(root, device)?,
            root: root.to_path_buf(),
        })
    }

    /// ext 和 btrfs 的文件系统标识由 UUID 算出来；别的看 udev 列出的 UUID。网络盘和内存里的都没有。
    #[cfg(target_os = "linux")]
    fn identity(root: &Path, device: u64) -> Option<String> {
        use std::os::unix::ffi::OsStrExt;
        const EXT: u64 = 0xEF53;
        const BTRFS: u64 = 0x9123_683E;
        let place = std::ffi::CString::new(root.as_os_str().as_bytes()).ok()?;
        let mut info = std::mem::MaybeUninit::<libc::statfs>::zeroed();
        // SAFETY: 路径以 NUL 结尾，`info` 是大小正确、可写的缓冲；只有成功时才读它。
        let info = unsafe {
            if libc::statfs(place.as_ptr(), info.as_mut_ptr()) != 0 {
                return None;
            }
            info.assume_init()
        };
        // 各平台上这个字段的宽度和正负不同，只看低 32 位。
        #[allow(clippy::unnecessary_cast)]
        let kind = info.f_type as u64 & 0xFFFF_FFFF;
        if kind == EXT || kind == BTRFS {
            // SAFETY: `fsid_t` 是两个 32 位整数，和 `[u32; 2]` 一样大。
            let id: [u32; 2] = unsafe { std::mem::transmute_copy(&info.f_fsid) };
            return (id != [0, 0]).then(|| format!("fsid:{:08x}{:08x}", id[0], id[1]));
        }
        let listed = fs::read_dir("/dev/disk/by-uuid").ok()?;
        let own = listed
            .flatten()
            .find(|entry| fs::metadata(entry.path()).is_ok_and(|info| info.rdev() == device))?;
        Some(format!("uuid:{}", own.file_name().to_string_lossy()))
    }

    /// 盘根的文件编号和建立时间（精确到纳秒）。不记建立时间的（FAT 这样的）认不出。
    #[cfg(not(target_os = "linux"))]
    fn identity(root: &Path, _device: u64) -> Option<String> {
        /// 1990 年以前的是文件系统随便填的。
        const PLAUSIBLE: Duration = Duration::from_secs(20 * 365 * 24 * 60 * 60);
        let info = fs::metadata(root).ok()?;
        let made = info
            .created()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .filter(|made| *made > PLAUSIBLE)?;
        Some(format!("root:{}:{}", info.ino(), made.as_nanos()))
    }
}

#[cfg(windows)]
mod system {
    use super::*;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, GetVolumeInformationW, GetVolumePathNameW,
        BY_HANDLE_FILE_INFORMATION,
    };

    /// 卷序列号和文件编号。
    pub(super) fn disk_file_of(path: &Path) -> Option<(u64, u64)> {
        let file = File::open(path).ok()?;
        let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::zeroed();
        // SAFETY: 句柄在调用期间开着，`info` 是大小正确、可写的缓冲；只有成功时才读它。
        let info = unsafe {
            if GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) == 0 {
                return None;
            }
            info.assume_init()
        };
        let index = u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow);
        Some((u64::from(info.dwVolumeSerialNumber), index))
    }

    /// 卷序列号，格式化时定下。
    pub(super) fn volume_of(folder: &Path) -> Option<Volume> {
        let folder = folder
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>();
        // 挂载点不会比文件夹自己长，另留一个反斜杠和结尾。
        let mut root = vec![0_u16; folder.len() + 2];
        let mut serial = 0_u32;
        // SAFETY: 输入都以 NUL 结尾，`root` 的长度照实给出，`serial` 在调用期间有效，不要的输出给空。
        let done = unsafe {
            GetVolumePathNameW(folder.as_ptr(), root.as_mut_ptr(), root.len() as u32) != 0
                && GetVolumeInformationW(
                    root.as_ptr(),
                    std::ptr::null_mut(),
                    0,
                    &mut serial,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    0,
                ) != 0
        };
        if !done || serial == 0 {
            return None;
        }
        let length = root.iter().position(|unit| *unit == 0)?;
        Some(Volume {
            id: format!("serial:{serial:08x}"),
            root: PathBuf::from(std::ffi::OsString::from_wide(&root[..length])),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 真的问系统：同一块盘上的文件夹交回同一个标识，盘根在它们上面。认不出标识的盘（容器里常见）不算错。
    #[test]
    fn folders_on_one_disk_share_its_id() {
        let root = test_support::unique_temp_dir("volume");
        let folder = root.join("里面");
        fs::create_dir_all(&folder).unwrap();
        let [one, other] = [&root, &folder].map(|folder| ask_system(folder));
        assert_eq!(one, other);
        if let Some(one) = one {
            assert!(!one.id.is_empty());
            // 记位置时就是这样从真实位置里去掉盘根，剩下的是盘里的位置。
            let real = canonicalize_local_path(&folder).unwrap();
            let inside = real.strip_prefix(&one.root).unwrap();
            assert!(inside.is_relative() && inside.ends_with("里面"));
            assert_eq!(one.root.join(inside), real);
        }
        assert_eq!(ask_system(&root.join("没有")), None);
        let _ = fs::remove_dir_all(root);
    }
}
