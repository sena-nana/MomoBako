//! 后台的 LibreOffice：按需启动、经 UNO 转换，不行时退回命令行转换。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use office_convert_helper::run::{cli_convert, profile_uri, run_limited, run_watched, ProcessTree};
use office_convert_helper::HelperReply;

/// 反复试着连后台进程的最长时间：它刚起来时要过几秒才接受连接。
const READY_LIMIT: Duration = Duration::from_secs(10);
/// 检查 UNO 能不能连上的时限。
const PING_LIMIT: Duration = Duration::from_secs(5);

/// 一次转换。路径已经核对过。
pub(crate) struct Job<'a> {
    pub(crate) source: &'a Path,
    pub(crate) output_dir: &'a Path,
    pub(crate) target: &'a Path,
    pub(crate) limit: Duration,
}

/// LibreOffice 的位置和后台进程。释放时后台进程一起结束。
pub(crate) struct Office {
    soffice: PathBuf,
    data_dir: PathBuf,
    pipe_name: String,
    running: Option<ProcessTree>,
    cancel: Arc<AtomicBool>,
}

impl Office {
    /// `lease` 每次启动都不同，拿来给后台进程的管道起名，不会连到别处留下的进程。
    pub(crate) fn new(
        soffice: PathBuf,
        data_dir: PathBuf,
        lease: &str,
        cancel: Arc<AtomicBool>,
    ) -> Self {
        Self {
            soffice,
            data_dir,
            pipe_name: format!("momobako-office-{lease}"),
            running: None,
            cancel,
        }
    }

    /// 现状，不启动任何东西。
    pub(crate) fn health(&mut self) -> HelperReply {
        let python = self.python();
        // 管道的真实名字由 LibreOffice 加上用户标识，外面拼不准，所以只看连不连得上。
        let ready = self.running.as_mut().is_some_and(ProcessTree::is_running)
            && python.as_deref().is_some_and(|python| self.ping(python));
        HelperReply {
            ok: true,
            soffice_pid: self.running.as_ref().filter(|_| ready).map(ProcessTree::id),
            uno_available: ready,
            python_valid: python.is_some(),
            python_path: python,
            ..HelperReply::default()
        }
    }

    /// 转换一份文档，返回走的是哪条路。
    ///
    /// 有自带的 Python 时让后台进程转，省掉每次启动的时间；失败就结束后台进程，剩下的时间交给命令行转换。
    pub(crate) fn convert(&mut self, job: &Job<'_>) -> Result<&'static str, String> {
        let deadline = Instant::now() + job.limit;
        let uno_error = match self.convert_managed(job, deadline) {
            Ok(()) => return Ok("uno"),
            Err(error) => error,
        };
        self.running = None;
        // 没有自带的 Python 时本来就走命令行，不算出错。
        if self.python().is_some() {
            eprintln!("后台转换没有成功，改用命令行：{uno_error}");
        }
        // 前一条路可能留下写到一半的文件。
        let _ = fs::remove_file(job.target);
        run_limited(
            &mut cli_convert(
                &self.soffice,
                &self.data_dir.join("profile"),
                job.source,
                job.output_dir,
            ),
            deadline.saturating_duration_since(Instant::now()),
            &self.cancel,
            "LibreOffice 转换",
        )
        .and_then(|()| written(job.target))
        .map(|()| "cli-fallback")
        .map_err(|error| format!("{uno_error}；改用命令行：{error}"))
    }

    fn convert_managed(&mut self, job: &Job<'_>, deadline: Instant) -> Result<(), String> {
        let python = self.python().ok_or("没有 LibreOffice 自带的 Python")?;
        let filter = pdf_filter(job.source).ok_or("不认识的文档类型")?;
        self.ensure_running()?;
        let script = self.script("uno_convert.py", include_str!("uno_convert.py"))?;
        let left = deadline.saturating_duration_since(Instant::now());
        let (running, cancel) = (&mut self.running, &self.cancel);
        // 后台进程自己退出了就没有东西可连，不用等满时限。
        let mut stop = || {
            if cancel.load(Ordering::Relaxed) {
                return Some("中途停下了".into());
            }
            let gone = !running.as_mut().is_some_and(ProcessTree::is_running);
            gone.then(|| "做不下去：后台 LibreOffice 自己退出了".into())
        };
        run_watched(
            Command::new(python)
                .arg(script)
                .arg(job.source)
                .arg(job.target)
                .arg(&self.pipe_name)
                .arg(filter)
                .arg(left.min(READY_LIMIT).as_secs_f32().to_string()),
            left,
            &mut stop,
            "后台转换",
        )?;
        written(job.target)
    }

    /// 后台进程不在就起一个。什么时候能连由转换脚本反复试出来。
    fn ensure_running(&mut self) -> Result<(), String> {
        if !self.running.as_mut().is_some_and(ProcessTree::is_running) {
            let mut command = Command::new(&self.soffice);
            command
                .args(["--headless", "--nologo", "--nodefault"])
                .args(["--nofirststartwizard", "--norestore", "--invisible"])
                .arg(format!(
                    "--accept=pipe,name={};urp;StarOffice.ComponentContext",
                    self.pipe_name
                ))
                .arg(format!(
                    "-env:UserInstallation={}",
                    profile_uri(&self.data_dir.join("profile"))
                ));
            let tree = ProcessTree::spawn(&mut command)
                .map_err(|error| format!("后台 LibreOffice 起不来：{error}"))?;
            self.running = Some(tree);
        }
        Ok(())
    }

    fn ping(&self, python: &Path) -> bool {
        let Ok(script) = self.script("uno_ping.py", include_str!("uno_ping.py")) else {
            return false;
        };
        run_limited(
            Command::new(python).arg(script).arg(&self.pipe_name),
            PING_LIMIT,
            &self.cancel,
            "UNO 检查",
        )
        .is_ok()
    }

    /// 脚本写在插件自己的目录里，每次用前重写。
    fn script(&self, name: &str, text: &str) -> Result<PathBuf, String> {
        let path = self.data_dir.join(name);
        fs::write(&path, text).map_err(|error| format!("转换脚本写不下：{error}"))?;
        Ok(path)
    }

    /// LibreOffice 自带的 Python，只有 Windows 的安装里有。
    fn python(&self) -> Option<PathBuf> {
        let program = self.soffice.parent()?;
        [
            program.join("python.exe"),
            program.join("python-core-3.11.11/bin/python.exe"),
        ]
        .into_iter()
        .find(|path| path.is_file())
    }
}

fn written(target: &Path) -> Result<(), String> {
    if target.is_file() {
        return Ok(());
    }
    Err("没有生成 PDF".into())
}

fn pdf_filter(source: &Path) -> Option<&'static str> {
    let extension = source.extension()?.to_str()?.to_ascii_lowercase();
    match extension.as_str() {
        "doc" | "docx" | "docm" | "dot" | "dotx" | "dotm" => Some("writer_pdf_Export"),
        "xls" | "xlsx" | "xlsm" | "xlsb" | "xlt" | "xltx" | "xltm" => Some("calc_pdf_Export"),
        "ppt" | "pptx" | "pptm" | "pps" | "ppsx" | "ppsm" | "pot" | "potx" | "potm" => {
            Some("impress_pdf_Export")
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_office_family_has_its_export_filter() {
        for (name, filter) in [
            ("a.docx", Some("writer_pdf_Export")),
            ("a.XLSX", Some("calc_pdf_Export")),
            ("a.pptx", Some("impress_pdf_Export")),
            ("a.txt", None),
            ("a", None),
        ] {
            assert_eq!(pdf_filter(Path::new(name)), filter, "{name}");
        }
    }
}
