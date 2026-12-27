//! 停掉插件留在后台的辅助进程，清理它们的状态文件。
//!
//! 辅助进程起来时插件把进程号写进 `helpers/<名字>/pid.txt`。写下以后那个进程可能早就没了，号码又分给了别的程序，
//! 所以结束前拿进程的启动时间和文件的写入时间对一下：插件是起了进程马上写的，两个时间挨着才是同一个。

use super::*;

/// 写文件比起进程最多晚这么久。
const WRITTEN_WITHIN: Duration = Duration::from_secs(30);
/// 两边的时间都有误差：有的磁盘只记到两秒，有的系统只给整秒。
const CLOCK_ERROR: Duration = Duration::from_secs(2);

/// 状态目录里由宿主清掉的文件。
const STATE_FILES: [&str; 5] = [
    "pid.txt",
    "status.json",
    "port.txt",
    "session.txt",
    "office-convert-helper.ps1",
];

/// 正占着一个进程号的进程。
struct Running {
    started: SystemTime,
    /// 拿着句柄，结束它以前这个号码不会换主人。
    #[cfg(windows)]
    _handle: std::os::windows::io::OwnedHandle,
}

/// `pid.txt` 里的号码现在是谁。
#[derive(Debug, PartialEq, Eq)]
enum Owner {
    /// 就是插件起的那个，可以结束。
    Ours,
    /// 写下号码以后才起来的，是别的程序。
    Later,
    /// 说不准：起得太早，或者写入时间在将来，多半是系统时间被调过。
    Unclear,
}

/// 按时间认：`started` 是进程启动，`written` 是号码写下，`now` 是现在。
fn owner(started: SystemTime, written: SystemTime, now: SystemTime) -> Owner {
    if written > now + CLOCK_ERROR {
        return Owner::Unclear;
    }
    if started > written + CLOCK_ERROR {
        return Owner::Later;
    }
    match written.duration_since(started).unwrap_or_default() <= WRITTEN_WITHIN {
        true => Owner::Ours,
        false => Owner::Unclear,
    }
}

/// 停掉一个插件的辅助进程。号码换了主人、进程已经不在的只清文件；认不准的都留着，由插件自己处理。
pub(in super::super) fn shutdown_helper_state_dir(plugin_data_dir: &Path) -> Result<(), String> {
    let helper_root = plugin_data_dir.join("helpers");
    if !helper_root.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(&helper_root).map_err(io_error)? {
        let state_dir = entry.map_err(io_error)?.path();
        let pid_path = state_dir.join("pid.txt");
        if !pid_path.is_file() {
            continue;
        }
        let pid_raw = fs::read_to_string(&pid_path).map_err(io_error)?;
        let done = match pid_raw.trim().parse::<u32>() {
            Ok(pid) => stop_helper(pid, &pid_path, &state_dir),
            Err(_) => {
                crate::app_log!(
                    "warn",
                    "runtime.helper",
                    "invalidPid",
                    "运行时辅助进程 PID 无效，开始清理状态文件。",
                    serde_json::json!({
                        "stateDir": state_dir.to_string_lossy().to_string(),
                        "pid": pid_raw.trim(),
                    })
                );
                true
            }
        };
        if done {
            for name in STATE_FILES {
                remove_helper_file_if_exists(&state_dir.join(name));
            }
        }
    }
    Ok(())
}

/// 确认是插件起的就结束它。返回状态文件是不是可以清了。
fn stop_helper(pid: u32, pid_path: &Path, state_dir: &Path) -> bool {
    let found = running(pid).and_then(|running| {
        let written = fs::metadata(pid_path)?.modified()?;
        Ok(running.map(|running| {
            let owner = owner(running.started, written, SystemTime::now());
            (running, owner)
        }))
    });
    let left_alone = |reason: &str| {
        crate::app_log!(
            "warn",
            "runtime.helper",
            "helperNotStopped",
            "认不准后台的进程是不是插件起的，没有结束它。",
            serde_json::json!({
                "pid": pid,
                "stateDir": state_dir.to_string_lossy(),
                "reason": reason,
            })
        );
    };
    // 句柄留到结束命令跑完才放。
    let _running = match found {
        Ok(None) => return true,
        Ok(Some((running, Owner::Ours))) => running,
        Ok(Some((_, Owner::Later))) => {
            left_alone("进程是写下进程号以后才起来的");
            return true;
        }
        Ok(Some((_, Owner::Unclear))) => {
            left_alone("进程的启动时间和进程号写下的时间对不上");
            return false;
        }
        Err(error) => {
            left_alone(&format!("启动时间读不到：{error}"));
            return false;
        }
    };
    #[cfg(target_os = "windows")]
    let (name, arguments) = ("taskkill", ["/PID", &pid.to_string(), "/T", "/F"]);
    #[cfg(not(target_os = "windows"))]
    let (name, arguments) = ("kill", ["-TERM", &pid.to_string()]);
    let status = child_process::command(name).args(arguments).status();
    log_helper_shutdown_status(name, pid, state_dir, status);
    true
}

/// 正在跑的进程，已经结束的为空。读不到时报错，不能当作不在。
#[cfg(windows)]
fn running(pid: u32) -> std::io::Result<Option<Running>> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::{ERROR_INVALID_PARAMETER, FILETIME};
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    // SAFETY: 只要一个查询用的句柄，失败时返回空。
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        let error = std::io::Error::last_os_error();
        // 没有这个进程号时就是这个错误。
        let gone = error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32);
        return if gone { Ok(None) } else { Err(error) };
    }
    // SAFETY: 句柄刚打开，只有这里持有。
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    // SAFETY: 句柄和四个输出都在这次调用期间有效。
    if unsafe { GetProcessTimes(handle.as_raw_handle(), created, exited, kernel, user) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let ticks =
        |time: &FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    // 已经结束、只是还有人拿着句柄。
    if ticks(exited) != 0 {
        return Ok(None);
    }
    Ok(Some(Running {
        started: from_filetime(ticks(created)),
        _handle: handle,
    }))
}

/// Windows 的时间从 1601 年起，每格一百纳秒。
#[cfg(any(windows, test))]
fn from_filetime(ticks: u64) -> SystemTime {
    const TO_UNIX: u64 = 11_644_473_600 * 10_000_000;
    let ticks = ticks.saturating_sub(TO_UNIX);
    SystemTime::UNIX_EPOCH + Duration::new(ticks / 10_000_000, (ticks % 10_000_000) as u32 * 100)
}

/// 正在跑的进程，已经结束的为空。读不到时报错，不能当作不在。
#[cfg(not(windows))]
fn running(pid: u32) -> std::io::Result<Option<Running>> {
    let output = child_process::command("ps")
        .args(["-o", "stat=,etime=", "-p", &pid.to_string()])
        .output()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let mut words = text.split_whitespace();
    let Some(state) = words.next() else {
        // 没有这个进程时什么都不写，也没有错误说明。
        return match output.stderr.is_empty() {
            true => Ok(None),
            false => Err(std::io::Error::other(
                String::from_utf8_lossy(&output.stderr).trim().to_string(),
            )),
        };
    };
    if state.starts_with('Z') {
        return Ok(None);
    }
    let started = words
        .next()
        .and_then(elapsed)
        .and_then(|elapsed| SystemTime::now().checked_sub(elapsed));
    match started {
        Some(started) => Ok(Some(Running { started })),
        None => Err(std::io::Error::other(format!("看不懂：{}", text.trim()))),
    }
}

/// `ps` 写的已运行时间：`[[天-]时:]分:秒`。
#[cfg(not(windows))]
fn elapsed(text: &str) -> Option<Duration> {
    let (days, clock) = text.split_once('-').unwrap_or(("0", text));
    let mut seconds = 0_u64;
    for part in clock.split(':') {
        seconds = seconds * 60 + part.parse::<u64>().ok()?;
    }
    Some(Duration::from_secs(
        days.parse::<u64>().ok()?.checked_mul(86_400)? + seconds,
    ))
}

fn log_helper_shutdown_status(
    command: &str,
    pid: u32,
    state_dir: &Path,
    result: std::io::Result<std::process::ExitStatus>,
) {
    match result {
        Ok(status) if status.success() => {
            crate::app_log!(
                "info",
                "runtime.helper",
                "shutdownSuccess",
                "运行时辅助进程已停止。",
                serde_json::json!({
                    "command": command,
                    "pid": pid,
                    "stateDir": state_dir.to_string_lossy().to_string(),
                })
            );
        }
        Ok(status) => {
            crate::app_log!(
                "warn",
                "runtime.helper",
                "shutdownStatusFailed",
                "运行时辅助进程停止命令返回失败状态。",
                serde_json::json!({
                    "command": command,
                    "pid": pid,
                    "status": status.to_string(),
                    "stateDir": state_dir.to_string_lossy().to_string(),
                })
            );
        }
        Err(error) => {
            crate::app_log!(
                "warn",
                "runtime.helper",
                "shutdownCommandFailed",
                "运行时辅助进程停止命令执行失败。",
                serde_json::json!({
                    "command": command,
                    "pid": pid,
                    "error": error.to_string(),
                    "stateDir": state_dir.to_string_lossy().to_string(),
                })
            );
        }
    }
}

fn remove_helper_file_if_exists(path: &Path) {
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            crate::app_log!(
                "warn",
                "runtime.helper",
                "stateFileCleanupFailed",
                "运行时辅助进程状态文件清理失败。",
                serde_json::json!({
                    "path": path.to_string_lossy().to_string(),
                    "error": error.to_string(),
                })
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_is_ours_only_when_it_started_just_before_its_number_was_written() {
        let at = |seconds: u64| SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000 + seconds);
        assert_eq!(owner(at(100), at(101), at(5000)), Owner::Ours);
        // 磁盘把时间记早了一点。
        assert_eq!(owner(at(101), at(100), at(5000)), Owner::Ours);
        assert_eq!(owner(at(200), at(100), at(5000)), Owner::Later);
        assert_eq!(owner(at(10), at(100), at(5000)), Owner::Unclear);
        // 写下以后时钟往回调过。
        assert_eq!(owner(at(100), at(101), at(50)), Owner::Unclear);
        let unix = from_filetime(116_444_736_000_000_000 + 15_000_000);
        assert_eq!(unix, SystemTime::UNIX_EPOCH + Duration::from_millis(1500));
    }

    #[cfg(unix)]
    mod with_processes {
        use super::*;
        use std::process::{Child, Command};

        fn sleeper() -> Child {
            let child = Command::new("sleep").arg("60").spawn();
            child.expect("sleep")
        }

        /// 写好状态文件，号码的写入时间挪 `ago` 那么久。
        fn state_dir(name: &str, pid: u32, ago: Duration) -> (PathBuf, PathBuf) {
            let root = test_support::unique_temp_dir(name);
            let dir = root.join("helpers").join("aria2");
            fs::create_dir_all(&dir).expect("state dir");
            fs::write(dir.join("status.json"), "{}").expect("status");
            fs::write(dir.join("pid.txt"), pid.to_string()).expect("pid");
            let file = File::options().write(true).open(dir.join("pid.txt"));
            let written = SystemTime::now() - ago;
            file.and_then(|file| file.set_modified(written))
                .expect("time");
            (root, dir)
        }

        #[test]
        fn the_helper_a_plugin_started_is_stopped() {
            let mut child = sleeper();
            let (root, dir) = state_dir("helper-ours", child.id(), Duration::ZERO);
            shutdown_helper_state_dir(&root).expect("stopped");
            assert!(!child.wait().expect("ended").success());
            assert!(!dir.join("pid.txt").exists() && !dir.join("status.json").exists());
            fs::remove_dir_all(root).expect("cleanup");
        }

        #[test]
        fn another_program_with_the_same_number_is_left_running() {
            let mut child = sleeper();
            let hour = Duration::from_secs(3600);
            let (root, dir) = state_dir("helper-later", child.id(), hour);
            shutdown_helper_state_dir(&root).expect("cleaned");
            assert!(child.try_wait().expect("state").is_none(), "还在跑");
            assert!(!dir.join("pid.txt").exists());
            fs::remove_dir_all(root).expect("cleanup");
            child.kill().expect("kill");
            child.wait().expect("ended");
        }

        #[test]
        fn running_time_is_read_in_every_form() {
            let seconds = |text| elapsed(text).map(|time| time.as_secs());
            assert_eq!(seconds("00:07"), Some(7));
            assert_eq!(seconds("01:02:03"), Some(3723));
            assert_eq!(seconds("2-00:00:01"), Some(172_801));
            assert_eq!(seconds("?"), None);
            let me = running(std::process::id()).expect("ps");
            assert!(me.is_some_and(|me| me.started <= SystemTime::now()));
            assert!(running(u32::MAX >> 2).expect("ps").is_none());
        }
    }
}
