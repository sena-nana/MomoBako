//! 宿主测试共用的真实子进程插件。

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

use serde_json::Value;

use super::process::{ProcessLaunch, ProcessPolicy};
use super::restart::RestartPolicy;

/// 编好的假插件，整个测试进程只编一次。
pub(super) fn executable() -> &'static Path {
    static EXECUTABLE: OnceLock<PathBuf> = OnceLock::new();
    EXECUTABLE.get_or_init(|| {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let source = root.join("src/services/mutsuki_host/fixtures/fake_process_plugin.rs");
        let output = std::env::temp_dir().join(format!(
            "momobako-fake-plugin-{}{}",
            std::process::id(),
            std::env::consts::EXE_SUFFIX
        ));
        let status = Command::new(std::env::var_os("RUSTC").unwrap_or("rustc".into()))
            .current_dir(root)
            .args(["--edition", "2021", "-o"])
            .arg(&output)
            .arg(&source)
            .status()
            .expect("rustc should start");
        assert!(status.success(), "fake plugin should compile");
        output
    })
}

pub(super) fn launch(lane: &'static str) -> ProcessLaunch {
    ProcessLaunch {
        plugin_id: "user.fake".to_string(),
        lane,
        executable: executable().to_path_buf(),
        runtime_dir: std::env::temp_dir(),
        runtime: serde_json::json!({}),
    }
}

/// 没有等待的退避，最多重启 `restarts` 次。
pub(super) fn policy(call_timeout: Duration, restarts: usize) -> ProcessPolicy {
    ProcessPolicy {
        call_timeout,
        restart: RestartPolicy {
            backoff: vec![Duration::ZERO; restarts],
            window: Duration::from_secs(600),
        },
        max_response_bytes: None,
    }
}

/// `echo` 响应里的进程号。
pub(super) fn pid(output: &Value) -> u64 {
    output["data"]["pid"]
        .as_u64()
        .expect("echo should report its pid")
}

/// 一个还不存在的调用记录文件，路径里没有要转义的字符。
pub(super) fn call_log(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("momobako-calls-{}-{name}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    PathBuf::from(path.to_string_lossy().replace('\\', "/"))
}

pub(super) fn logged(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}
