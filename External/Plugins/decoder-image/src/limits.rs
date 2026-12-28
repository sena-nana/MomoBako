//! 工作进程的内存上限。
//!
//! 文件头里写的尺寸不一定说全了要用多少内存（HEIC 的拼块可以比画布大得多），所以在进程上封顶：超过以后申请内存
//! 失败，解码库随之中断，只结束这个工作进程，不会拖慢整台机器。
//!
//! Windows 用作业对象，由插件给工作进程套上；插件自己被结束时系统会关掉作业，工作进程跟着结束，不会在宿主删掉
//! 临时文件以后又写一份。Unix 没有对应的东西，由工作进程开工前给自己设地址空间上限。

use std::process::Child;

/// 解一张图最多用这么多内存。1.28 亿像素的 HEIC 约要 1.5 GiB。
const MAX_MEMORY: u64 = 4 * 1024 * 1024 * 1024;

/// 插件给刚起的工作进程套上限制。套不上就不解。
#[cfg(windows)]
pub(crate) fn confine(child: &Child) -> Result<(), String> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;

    let job = job()?;
    // SAFETY: 作业句柄一直开着；进程句柄属于 `child`，这次调用期间有效。
    if unsafe { AssignProcessToJobObject(job as _, child.as_raw_handle() as _) } == 0 {
        let error = std::io::Error::last_os_error();
        return Err(format!("解码进程的内存上限设不上：{error}"));
    }
    Ok(())
}

/// 整个插件共用一个作业对象，不关闭：插件退出时由系统关，里面的进程一起结束。
#[cfg(windows)]
fn job() -> Result<isize, String> {
    use std::sync::OnceLock;
    use windows_sys::Win32::System::JobObjects::{
        CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOB_OBJECT_LIMIT_PROCESS_MEMORY,
    };

    static JOB: OnceLock<Result<isize, String>> = OnceLock::new();
    JOB.get_or_init(|| {
        let failed = || {
            let error = std::io::Error::last_os_error();
            format!("解码进程的内存上限设不上：{error}")
        };
        // SAFETY: 两个参数都允许为空；`limits` 是对应信息类要求的结构，长度按它自己算。
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return Err(failed());
            }
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags =
                JOB_OBJECT_LIMIT_PROCESS_MEMORY | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            limits.ProcessMemoryLimit = usize::try_from(MAX_MEMORY).unwrap_or(usize::MAX);
            let set = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                std::ptr::from_ref(&limits).cast(),
                std::mem::size_of_val(&limits) as u32,
            );
            if set == 0 {
                return Err(failed());
            }
            Ok(job as isize)
        }
    })
    .clone()
}

/// 别的系统由工作进程自己设。
#[cfg(not(windows))]
pub(crate) fn confine(_child: &Child) -> Result<(), String> {
    Ok(())
}

/// 工作进程开工前给自己设上限。设不上照常解，还有像素上限和时限。
pub(crate) fn limit_own_memory() {
    #[cfg(unix)]
    {
        let limit = libc::rlimit {
            rlim_cur: MAX_MEMORY as libc::rlim_t,
            rlim_max: MAX_MEMORY as libc::rlim_t,
        };
        // SAFETY: 只读传入的结构，只影响本进程。
        unsafe {
            libc::setrlimit(libc::RLIMIT_AS, &limit);
        }
    }
}
