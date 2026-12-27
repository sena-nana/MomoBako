//! 用真的辅助进程和一个假的 LibreOffice 走一遍：转换、拒绝、超长请求、超时、退出。
#![cfg(unix)]

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// 假的 LibreOffice：文档内容是 `slow` 时记下进程号然后一直不结束，否则在 `--outdir` 里写出 PDF。
const SOFFICE: &str = r#"#!/bin/sh
while [ $# -gt 0 ]; do
  case "$1" in
    --outdir) out="$2"; shift ;;
    /*) source="$1" ;;
  esac
  shift
done
if [ "$(cat "$source")" = slow ]; then
  echo $$ > "$(dirname "$0")/slow.pid"
  sleep 60
fi
name=$(basename "$source")
echo pdf > "$out/${name%.*}.pdf"
"#;

struct Helper {
    root: PathBuf,
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
}

impl Helper {
    fn start(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("office-helper-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for dir in ["data", "out/one", "elsewhere"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        let soffice = root.join("soffice");
        fs::write(&soffice, SOFFICE).unwrap();
        fs::set_permissions(&soffice, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(root.join("a.docx"), "text").unwrap();
        fs::write(root.join("slow.docx"), "slow").unwrap();
        fs::write(root.join("data/lease"), "first").unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_office-convert-helper"))
            .arg("--soffice-path")
            .arg(&soffice)
            .arg("--data-dir")
            .arg(root.join("data"))
            .arg("--output-root")
            .arg(root.join("out"))
            .args(["--lease", "first"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        Self {
            root,
            input: child.stdin.take(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
        }
    }

    fn send(&mut self, line: &str) {
        let input = self.input.as_mut().unwrap();
        writeln!(input, "{line}").unwrap();
        input.flush().unwrap();
    }

    fn ask(&mut self, request: Value) -> Value {
        self.send(&request.to_string());
        self.answer()
    }

    fn answer(&mut self) -> Value {
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    fn convert(&mut self, source: &str, output: &str) -> Value {
        self.ask(self.request(source, output, 5000))
    }

    fn request(&self, source: &str, output: &str, limit: u64) -> Value {
        json!({
            "op": "convert",
            "sourcePath": self.root.join(source),
            "sourceRoot": self.root,
            "outputDir": self.root.join(output),
            "limitMs": limit,
        })
    }

    fn wait_for_exit(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "辅助进程没有退出");
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn slow_is_alive(&self) -> bool {
        let pid = fs::read_to_string(self.root.join("slow.pid")).unwrap();
        fs::read_to_string(format!("/proc/{}/stat", pid.trim()))
            .is_ok_and(|stat| !stat.contains(") Z "))
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn it_converts_into_the_plugin_directory_only() {
    let mut helper = Helper::start("convert");
    let done = helper.convert("a.docx", "out/one");
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(done["conversionMode"], "cli-fallback");
    assert!(helper.root.join("out/one/a.pdf").is_file());

    let mut outside = helper.request("a.docx", "out/one", 5000);
    outside["sourceRoot"] = json!(helper.root.join("elsewhere"));
    assert_eq!(helper.ask(outside)["ok"], false);

    // 目录在外面、就是根目录、结果已经存在、源文件不在，都不转。
    for (source, output) in [
        ("a.docx", "elsewhere"),
        ("a.docx", "out/one/../../elsewhere"),
        ("a.docx", "out"),
        ("a.docx", "out/one"),
        ("missing.docx", "out/one"),
    ] {
        let refused = helper.convert(source, output);
        assert_eq!(refused["ok"], false, "{source} -> {output}");
    }
    assert!(!helper.root.join("elsewhere/a.pdf").exists());
}

#[test]
fn it_never_listens_and_survives_bad_lines() {
    let mut helper = Helper::start("lines");
    assert_eq!(helper.ask(json!({ "op": "health" }))["ok"], true);
    // 进程打开的句柄里没有套接字，就没有端口可连。
    let sockets = fs::read_dir(format!("/proc/{}/fd", helper.child.id()))
        .unwrap()
        .filter_map(|entry| fs::read_link(entry.unwrap().path()).ok())
        .filter(|target| target.to_string_lossy().starts_with("socket:"))
        .count();
    assert_eq!(sockets, 0);

    helper.send(&"x".repeat(1024 * 1024));
    assert_eq!(helper.answer()["error"], "请求太长");
    helper.send("POST /convert HTTP/1.1");
    assert_eq!(helper.answer()["ok"], false);
    assert_eq!(helper.convert("a.docx", "out/one")["ok"], true);
}

#[test]
fn a_stuck_conversion_ends_and_the_next_one_works() {
    let mut helper = Helper::start("stuck");
    let request = helper.request("slow.docx", "out/one", 800);
    let failed = helper.ask(request);
    assert!(failed["error"].as_str().unwrap().contains("已经停掉"));
    assert!(!helper.slow_is_alive());
    assert_eq!(helper.convert("a.docx", "out/one")["ok"], true);
}

#[test]
fn closing_the_pipe_ends_the_helper_and_its_libreoffice() {
    let mut helper = Helper::start("eof");
    let request = helper.request("slow.docx", "out/one", 60_000);
    helper.send(&request.to_string());
    let deadline = Instant::now() + Duration::from_secs(10);
    while !helper.root.join("slow.pid").is_file() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(20));
    }
    helper.input = None;
    helper.wait_for_exit();
    assert!(!helper.slow_is_alive());
}

#[test]
fn it_leaves_when_told_or_when_another_one_takes_over() {
    let mut told = Helper::start("shutdown");
    assert_eq!(told.ask(json!({ "op": "shutdown" }))["ok"], true);
    told.wait_for_exit();

    let mut replaced = Helper::start("lease");
    assert_eq!(replaced.ask(json!({ "op": "health" }))["ok"], true);
    fs::write(replaced.root.join("data/lease"), "second").unwrap();
    replaced.wait_for_exit();
}
