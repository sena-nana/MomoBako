//! 起一个外部程序并管住它：不弹窗口、不占标准输出、有时限，结束时连它再起的进程一起结束。
//!
//! Windows 的 `soffice.exe` 只是外壳，真正干活的是它起的 `soffice.bin`，只结束外壳会把后者留下。所以用作业对象
//! 收住整棵进程树；作业句柄由本进程持有，本进程退出或崩溃时系统关掉句柄，里面的进程跟着结束。
//! 别的系统用单独的进程组。

use std::io;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

/// 一个外部程序和它起的全部进程。释放时全部结束。
pub struct ProcessTree {
    child: Child,
    #[cfg(windows)]
    job: windows::Job,
}

impl ProcessTree {
    /// 启动程序。收不住进程树时不留着它跑。
    pub fn spawn(command: &mut Command) -> io::Result<Self> {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let job = windows::Job::new()?;
            let mut child = command.creation_flags(CREATE_NO_WINDOW).spawn()?;
            if let Err(error) = job.assign(&child) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
            Ok(Self { child, job })
        }
        #[cfg(not(windows))]
        {
            #[cfg(unix)]
            std::os::unix::process::CommandExt::process_group(command, 0);
            Ok(Self {
                child: command.spawn()?,
            })
        }
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    /// 程序是否还在。
    pub fn is_running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// 等程序结束；到时间或 `stop` 说该停时还没结束就带着原因返回，进程由释放时收掉。
    fn wait(
        &mut self,
        limit: Duration,
        stop: &mut dyn FnMut() -> Option<String>,
    ) -> io::Result<Result<ExitStatus, String>> {
        let deadline = Instant::now() + limit;
        loop {
            if let Some(status) = self.child.try_wait()? {
                return Ok(Ok(status));
            }
            if let Some(reason) = stop() {
                return Ok(Err(reason));
            }
            if Instant::now() >= deadline {
                return Ok(Err(format!("超过 {} 秒，已经停掉", limit.as_secs())));
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for ProcessTree {
    fn drop(&mut self) {
        #[cfg(windows)]
        self.job.terminate();
        #[cfg(unix)]
        if self.is_running() {
            // 组长还没被回收，进程组号不会落到别的进程上。
            signal_group("KILL", self.child.id());
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// 给整个进程组发信号；进程组号就是组长的进程号。组已经不在时什么也不发生。
#[cfg(unix)]
fn signal_group(signal: &str, leader: u32) {
    quiet_kill(signal, &format!("-{leader}"));
}

#[cfg(unix)]
fn quiet_kill(signal: &str, target: &str) {
    let _ = Command::new("kill")
        .args([&format!("-{signal}"), "--", target])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// 强行结束辅助进程，连它正在跑的转换程序一起。`helper` 必须还没有被回收，进程号才一定是它的。
///
/// Windows 上作业对象会在辅助进程没了以后收掉里面的程序。别的系统上转换程序各在自己的进程组里，不会跟着走，
/// 所以：先让辅助进程停住（不会再起新的），记下它的子进程，结束辅助进程，再逐个结束这些子进程的进程组。
pub fn kill_helper(helper: &mut Child) -> io::Result<()> {
    if !matches!(helper.try_wait(), Ok(None)) {
        return Ok(());
    }
    #[cfg(unix)]
    let groups = {
        quiet_kill("STOP", &helper.id().to_string());
        children(helper.id())
    };
    helper.kill()?;
    #[cfg(unix)]
    for leader in groups? {
        signal_group("KILL", leader);
    }
    Ok(())
}

/// 一个进程的子进程里自己当组长的那些：[`ProcessTree`] 起的都是。
#[cfg(unix)]
fn children(parent: u32) -> io::Result<Vec<u32>> {
    let output = Command::new("ps")
        .args(["-A", "-o", "pid=,ppid=,pgid="])
        .stdin(Stdio::null())
        .output()?;
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut numbers = line.split_whitespace().map(|text| text.parse().ok());
            let (pid, from, group) = (numbers.next()??, numbers.next()??, numbers.next()??);
            (from == parent && group == pid).then_some(pid)
        })
        .collect())
}

/// 跑一次程序，超过时限或 `cancel` 就结束它。`what` 写进出错说明。
pub fn run_limited(
    command: &mut Command,
    limit: Duration,
    cancel: &AtomicBool,
    what: &str,
) -> Result<(), String> {
    let mut stop = || cancel.load(Ordering::Relaxed).then(|| "中途停下了".into());
    run_watched(command, limit, &mut stop, what)
}

/// 跑一次程序，超过时限就结束它；`stop` 不时会被问一次，给出原因也结束。
pub fn run_watched(
    command: &mut Command,
    limit: Duration,
    stop: &mut dyn FnMut() -> Option<String>,
    what: &str,
) -> Result<(), String> {
    let mut tree = ProcessTree::spawn(command).map_err(|error| format!("{what}起不来：{error}"))?;
    match tree.wait(limit, stop) {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(status)) => Err(format!("{what}没有成功（{status}）")),
        Ok(Err(reason)) => Err(format!("{what}{reason}")),
        Err(error) => Err(format!("{what}的状态读不出来：{error}")),
    }
}

/// 用命令行让 LibreOffice 把 `source` 转成 PDF 写进 `output_dir`，每次起一个进程。
pub fn cli_convert(soffice: &Path, profile: &Path, source: &Path, output_dir: &Path) -> Command {
    let mut command = Command::new(soffice);
    command
        .args(["--headless", "--nologo", "--nofirststartwizard"])
        .args(["--convert-to", "pdf", "--outdir"])
        .arg(output_dir)
        .arg(source)
        .arg(format!("-env:UserInstallation={}", profile_uri(profile)));
    command
}

/// LibreOffice 的用户配置目录写成它认的地址。
pub fn profile_uri(path: &Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");
    format!("file:///{}", path.trim_start_matches('/'))
}

/// 把当前进程放进「句柄一关就全部结束」的作业，以后起的进程都在里面。别的系统不需要。
pub fn contain_self() -> io::Result<()> {
    #[cfg(windows)]
    windows::contain_self()?;
    Ok(())
}

#[cfg(windows)]
mod windows {
    use std::io;
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    /// 一个作业对象。句柄不可继承，只有本进程持有。
    pub(super) struct Job(HANDLE);

    // SAFETY: 作业句柄可以在任意线程使用。
    unsafe impl Send for Job {}

    impl Job {
        pub(super) fn new() -> io::Result<Self> {
            // SAFETY: 两个参数都允许为空；`limits` 是对应信息类要求的结构，长度按它自己算。
            unsafe {
                let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if handle.is_null() {
                    return Err(io::Error::last_os_error());
                }
                let job = Self(handle);
                let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let set = SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    std::ptr::from_ref(&limits).cast(),
                    std::mem::size_of_val(&limits) as u32,
                );
                if set == 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(job)
            }
        }

        pub(super) fn assign(&self, child: &Child) -> io::Result<()> {
            self.assign_handle(child.as_raw_handle() as HANDLE)
        }

        fn assign_handle(&self, process: HANDLE) -> io::Result<()> {
            // SAFETY: 两个句柄在这次调用期间都有效。
            if unsafe { AssignProcessToJobObject(self.0, process) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }

        pub(super) fn terminate(&self) {
            // SAFETY: 句柄由自己持有。
            unsafe {
                TerminateJobObject(self.0, 1);
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: 句柄由自己持有，只关一次。
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    /// 句柄故意不关：进程退出时由系统关。
    pub(super) fn contain_self() -> io::Result<()> {
        let job = Job::new()?;
        // SAFETY: 伪句柄总是有效。
        job.assign_handle(unsafe { GetCurrentProcess() })?;
        std::mem::forget(job);
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_program_that_never_ends_is_stopped_with_its_children() {
        let marker = std::env::temp_dir().join(format!("office-run-{}", std::process::id()));
        let started = Instant::now();
        let error = run_limited(
            Command::new("sh")
                .arg("-c")
                .arg(format!("sleep 60 & echo $! > '{}'; wait", marker.display())),
            Duration::from_millis(500),
            &AtomicBool::new(false),
            "转换",
        )
        .unwrap_err();
        assert!(error.contains("已经停掉"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(10));
        let child = std::fs::read_to_string(&marker).unwrap();
        thread::sleep(Duration::from_millis(100));
        let alive = std::fs::read_to_string(format!("/proc/{}/stat", child.trim()))
            .is_ok_and(|stat| !stat.contains(") Z "));
        assert!(!alive);
        std::fs::remove_file(marker).unwrap();
    }

    #[test]
    fn exit_codes_and_cancellation_are_reported() {
        let run = |code: &str, cancel: bool| {
            let mut command = Command::new("sh");
            command.args(["-c", code]);
            run_limited(
                &mut command,
                Duration::from_secs(5),
                &AtomicBool::new(cancel),
                "转换",
            )
        };
        assert!(run("exit 0", false).is_ok());
        assert!(run("exit 3", false).unwrap_err().contains("没有成功"));
        assert!(run("sleep 60", true).unwrap_err().contains("中途停下"));
    }
}
