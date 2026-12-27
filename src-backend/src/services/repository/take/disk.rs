//! 目标盘还剩多少空间。

use super::*;

/// 这个位置所在的盘还能写多少字节；问不出来时为空，照常往下做，写满时再说。
pub(crate) fn free_bytes(folder: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let folder = std::ffi::CString::new(folder.as_os_str().as_bytes()).ok()?;
        let mut info = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
        // SAFETY: 路径以 NUL 结尾，`info` 是大小正确、可写的缓冲；只有成功时才读它。
        let info = unsafe {
            if libc::statvfs(folder.as_ptr(), info.as_mut_ptr()) != 0 {
                return None;
            }
            info.assume_init()
        };
        // 各平台上这两个字段的宽度不同。
        #[allow(clippy::unnecessary_cast)]
        (info.f_bavail as u64).checked_mul(info.f_frsize as u64)
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let folder = folder
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>();
        let mut free = 0_u64;
        // SAFETY: 路径以 NUL 结尾，`free` 在调用期间有效，另外两个输出不要。
        let done = unsafe {
            GetDiskFreeSpaceExW(
                folder.as_ptr(),
                &mut free,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        (done != 0).then_some(free)
    }
}

/// 放不下时说清楚差多少。
pub(super) fn ensure_room(needed: u64, free: Option<u64>) -> Result<(), String> {
    match free {
        Some(free) if free < needed => Err(format!(
            "磁盘空间不够：要 {}，只剩 {}。",
            size_text(needed),
            size_text(free)
        )),
        _ => Ok(()),
    }
}

pub(super) fn size_text(bytes: u64) -> String {
    format_size_label(i64::try_from(bytes).unwrap_or(i64::MAX))
}
