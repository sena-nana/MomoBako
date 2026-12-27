//! 从外面看一个进程有哪些顶层窗口：要强行结束别的程序以前，先看它是不是正被人用着。
//!
//! 不问那个程序自己，它可能已经卡住了。只看得到当前桌面上的窗口；别的系统上用不着，总是空的。

use std::io;

/// 一个顶层窗口。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppWindow {
    pub visible: bool,
    /// 窗口类名，看得出是哪种窗口。
    pub class: String,
}

/// 进程的全部顶层窗口。
#[cfg(not(windows))]
pub fn of_process(_pid: u32) -> io::Result<Vec<AppWindow>> {
    Ok(Vec::new())
}

/// 进程的全部顶层窗口。
#[cfg(windows)]
pub fn of_process(pid: u32) -> io::Result<Vec<AppWindow>> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetWindowThreadProcessId, IsWindowVisible,
    };

    struct Search {
        pid: u32,
        found: Vec<AppWindow>,
    }

    unsafe extern "system" fn each(window: HWND, search: LPARAM) -> i32 {
        // SAFETY: `search` 就是下面传进来的那个，枚举期间一直有效，只有这一处在用。
        let search = unsafe { &mut *(search as *mut Search) };
        let mut owner = 0;
        // SAFETY: 窗口句柄由系统给出，中途没了时各函数返回零。
        unsafe { GetWindowThreadProcessId(window, &mut owner) };
        if owner == search.pid {
            let mut name = [0_u16; 256];
            // SAFETY: 缓冲区和它的长度对得上。
            let length = unsafe { GetClassNameW(window, name.as_mut_ptr(), name.len() as i32) };
            let length = usize::try_from(length).unwrap_or_default();
            search.found.push(AppWindow {
                // SAFETY: 同上。
                visible: unsafe { IsWindowVisible(window) } != 0,
                class: String::from_utf16_lossy(&name[..length]),
            });
        }
        1
    }

    let mut search = Search {
        pid,
        found: Vec::new(),
    };
    // SAFETY: 回调只在这次调用期间用 `search`。
    if unsafe { EnumWindows(Some(each), &raw mut search as LPARAM) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(search.found)
}
