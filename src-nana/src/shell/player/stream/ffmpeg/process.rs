//! 起 ffmpeg 进程、从它的标准输出读，和放字幕、日志的临时文件夹。
//!
//! 进程的工作目录就是临时文件夹，滤镜里只写其中的短文件名：Windows 盘符的冒号、名字里的方括号和引号在滤镜
//! 语法里都要转义，这样就不用写路径。

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::backend::services::{child_process, external_tools};

const PREFIX: &str = "momobako-stream-";
/// 隔了这么久没动的临时文件夹是退出程序时没来得及删的。
const LEFT_BEHIND: Duration = Duration::from_secs(24 * 60 * 60);

/// 删掉以前留下的。别的窗口可能正在用新的，所以只删旧的。
fn sweep(temp: &Path) {
    let entries = match fs::read_dir(temp) {
        Ok(entries) => entries,
        Err(error) => {
            eprintln!("Nana 看不了临时目录 {}：{error}", temp.display());
            return;
        }
    };
    for entry in entries.flatten() {
        let mine = entry.file_name().to_string_lossy().starts_with(PREFIX);
        let age = || entry.metadata().ok()?.modified().ok()?.elapsed().ok();
        if mine
            && age().is_some_and(|age| age > LEFT_BEHIND)
            && let Err(error) = fs::remove_dir_all(entry.path())
        {
            eprintln!(
                "Nana 删不掉旧的临时文件夹 {}：{error}",
                entry.path().display()
            );
        }
    }
}

/// 一次播放用的临时文件夹，放掉时删除。
pub(super) struct Workspace {
    dir: PathBuf,
}

impl Workspace {
    pub(super) fn create() -> Result<Self, String> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = format!(
            "{PREFIX}{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let temp = std::env::temp_dir();
        static SWEPT: Once = Once::new();
        SWEPT.call_once(|| sweep(&temp));
        let dir = temp.join(name);
        // 进程号会重用，不能混进别人留下的字体。
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("fonts"))
            .map_err(|error| format!("建不了播放用的临时文件夹：{error}"))?;
        Ok(Self { dir })
    }

    pub(super) fn file(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    /// 在这个文件夹里跑的 ffmpeg，只在出错时说话，写进 `log`。
    pub(super) fn ffmpeg(&self, log: &str) -> Result<Command, String> {
        let log = File::create(self.file(log))
            .map_err(|error| format!("建不了 ffmpeg 的日志：{error}"))?;
        let mut command = child_process::command(external_tools::ffmpeg_path());
        command
            .current_dir(&self.dir)
            .args(["-hide_banner", "-nostdin", "-y", "-loglevel", "fatal"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log);
        Ok(command)
    }

    /// 从 `from_us` 起解 `input`，按 `output` 的参数写到标准输出。
    pub(super) fn decode(
        &self,
        input: &Path,
        from_us: u64,
        output: &[&str],
        log: &str,
    ) -> Result<Pipe, String> {
        let mut command = self.ffmpeg(log)?;
        // 从头开始时不写：没下完的 MKV 没有索引，跳到零秒会一下跳到文件尾。
        if from_us > 0 {
            command.args(["-ss", &format!("{:.6}", from_us as f64 / 1_000_000.0)]);
        }
        let mut child = command
            .arg("-i")
            .arg(input)
            .args(output)
            .arg("pipe:1")
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|error| format!("ffmpeg 起不来：{error}"))?;
        let output = child.stdout.take();
        let process = Process {
            child,
            log: self.file(log),
        };
        Ok(Pipe {
            output: output.ok_or("读不了 ffmpeg 的输出")?,
            process,
        })
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.dir) {
            eprintln!(
                "Nana 删不掉播放用的临时文件夹 {}：{error}",
                self.dir.display()
            );
        }
    }
}

/// 一个 ffmpeg 进程，放掉时结束它并等它退出，这样它开着的文件也关上了。
pub(super) struct Process {
    child: Child,
    log: PathBuf,
}

impl Process {
    pub(super) fn start(mut command: Command, log: PathBuf) -> Result<Self, String> {
        let child = command
            .spawn()
            .map_err(|error| format!("ffmpeg 起不来：{error}"))?;
        Ok(Self { child, log })
    }

    /// 已经退出时给出结果，失败带上它说的最后一句。
    pub(super) fn finished(&mut self) -> Option<Result<(), String>> {
        let status = match self.child.try_wait() {
            Ok(status) => status?,
            Err(error) => return Some(Err(format!("等不到 ffmpeg 退出：{error}"))),
        };
        Some(self.explain(status.success()))
    }

    fn explain(&self, success: bool) -> Result<(), String> {
        if success {
            return Ok(());
        }
        let said = fs::read(&self.log).unwrap_or_default();
        let said = String::from_utf8_lossy(&said);
        let last = said.lines().rev().find(|line| !line.trim().is_empty());
        Err(format!(
            "ffmpeg 解不了：{}",
            last.unwrap_or("没有说明原因").trim()
        ))
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // 已经自己退出的结束不了，不算错误。
        let _ = self.child.kill();
        if let Err(error) = self.child.wait() {
            eprintln!("Nana 等不到 ffmpeg 退出：{error}");
        }
    }
}

/// 从标准输出读原始数据的进程。
pub(super) struct Pipe {
    output: ChildStdout,
    process: Process,
}

impl Pipe {
    /// 读满 `length` 字节；到结尾时交回剩下的，可能是空的。
    pub(super) fn read(&mut self, length: usize) -> Result<Vec<u8>, String> {
        let mut bytes = Vec::with_capacity(length);
        (&mut self.output)
            .take(length as u64)
            .read_to_end(&mut bytes)
            .map_err(|error| format!("读不了 ffmpeg 的输出：{error}"))?;
        Ok(bytes)
    }

    /// 输出读完以后，等它退出并说明结果。
    pub(super) fn outcome(&mut self) -> Result<(), String> {
        let status = self
            .process
            .child
            .wait()
            .map_err(|error| format!("等不到 ffmpeg 退出：{error}"))?;
        self.process.explain(status.success())
    }
}
