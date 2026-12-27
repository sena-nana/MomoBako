//! 停掉 0.1 版留下的辅助进程。那一版在本机端口上收请求，进程号写在 `pid.txt`，端口写在 `port.txt`；现在的辅助
//! 进程不写这两个文件，所以文件在就说明要处理。

use std::time::Instant;

use super::*;

/// 问一个本机端口最多等这么久。
const RETIRED_HTTP_LIMIT: Duration = Duration::from_secs(3);
/// 让它退出以后最多等这么久。
const RETIRED_EXIT_LIMIT: Duration = Duration::from_secs(5);

/// 停掉旧的辅助进程并删掉它的状态文件。停不掉时留着文件，下次调用再试。
///
/// 进程号可能早已换了主人，所以只结束认得出来的：名字就是自带的辅助程序，或者端口上的回答能证明它是我们的。
pub(super) fn retire_old_helper(helper_dir: &Path, host_runtime: &PluginRuntimeContext) {
    let pid_path = helper_dir.join("pid.txt");
    let port_path = helper_dir.join("port.txt");
    if !pid_path.exists() && !port_path.exists() {
        return;
    }
    let number = |path: &Path| fs::read_to_string(path).ok();
    let pid = number(&pid_path).and_then(|raw| raw.trim().parse::<u32>().ok());
    let port = number(&port_path)
        .and_then(|raw| raw.trim().parse::<u16>().ok())
        .filter(|port| *port > 0);
    let answers = port.is_some_and(is_old_helper);
    let ours = pid.filter(|pid| match process_command(*pid) {
        Some(command) => is_old_command(&command, helper_dir, answers),
        None => false,
    });
    let mut problem = None;
    // 先连它起的 LibreOffice 一起结束；只关辅助进程会把真正干活的那个留下。
    if let Some(pid) = ours {
        problem = stop_process(pid).err();
    } else if let Some(port) = port.filter(|_| answers) {
        problem = shut_down(port).err();
    }
    let deadline = Instant::now() + RETIRED_EXIT_LIMIT;
    let alive = || {
        ours.is_some_and(|pid| process_command(pid).is_some()) || port.is_some_and(is_old_helper)
    };
    while alive() {
        if Instant::now() >= deadline {
            write_host_log_silently(
                host_runtime,
                "warn",
                "oldHelperStillRunning",
                "旧版的 Office 转换辅助进程没有停下，下次再试。",
                serde_json::json!({ "pid": ours, "port": port, "error": problem }),
            );
            return;
        }
        thread::sleep(Duration::from_millis(100));
    }
    if ours.is_some() || answers {
        write_host_log_silently(
            host_runtime,
            "info",
            "oldHelperStopped",
            "旧版的 Office 转换辅助进程已经停掉。",
            serde_json::json!({ "pid": ours, "port": port }),
        );
    }
    for name in [
        "status.json",
        "office-convert-helper.ps1",
        "port.txt",
        "pid.txt",
    ] {
        remove_stale_file_with_log(
            host_runtime,
            &helper_dir.join(name),
            "daemonStateCleanupFailed",
            "旧版 Office 转换辅助进程的状态文件清理失败。",
        );
    }
}

/// 命令行是不是旧的辅助进程：自带的辅助程序、带着这个目录里脚本的 PowerShell，或者用这个目录当用户配置的
/// LibreOffice（旧版在别的系统上直接常驻它）。`answers` 是端口上已经有人按旧格式回答。
fn is_old_command(command: &str, helper_dir: &Path, answers: bool) -> bool {
    let plain = |text: &str| text.replace('\\', "/").to_lowercase();
    let command = plain(command);
    command.contains("office-convert-helper.exe")
        || command.contains(&plain(&helper_dir.to_string_lossy()))
        || (answers && command.contains("powershell"))
}

/// 进程的命令行，Windows 上只有程序名。进程不在时为空。
pub(super) fn process_command(pid: u32) -> Option<String> {
    #[cfg(windows)]
    let output = with_no_window(Command::new("tasklist").args([
        "/FI",
        &format!("PID eq {pid}"),
        "/FO",
        "CSV",
        "/NH",
    ]))
    .output()
    .ok()?;
    #[cfg(not(windows))]
    let output = Command::new("ps")
        .args(["-o", "args=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    // tasklist 没找到时也写一句话，只认带引号的那一行。
    let found = output.status.success()
        && !text.is_empty()
        && (!cfg!(windows) || text.contains(&format!("\"{pid}\"")));
    found.then_some(text)
}

/// 端口上的回答是不是旧的辅助进程。
fn is_old_helper(port: u16) -> bool {
    let answer = || -> Result<serde_json::Value, reqwest::Error> {
        local_client()?
            .get(format!("http://127.0.0.1:{port}/health"))
            .send()?
            .json()
    };
    answer().is_ok_and(|body| {
        matches!(
            body.get("runtime").and_then(serde_json::Value::as_str),
            Some("office-convert-helper" | "libreoffice-helper")
        )
    })
}

fn shut_down(port: u16) -> Result<(), String> {
    local_client()
        .and_then(|client| {
            client
                .post(format!("http://127.0.0.1:{port}/shutdown"))
                .send()
        })
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// 只连本机，不走系统代理。
fn local_client() -> Result<Client, reqwest::Error> {
    Client::builder()
        .no_proxy()
        .timeout(RETIRED_HTTP_LIMIT)
        .build()
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    use super::*;

    fn helper_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("office-retired-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("status.json"), "{}").unwrap();
        dir
    }

    /// 按旧格式回答的服务，收到 `/shutdown` 就停。
    fn old_helper() -> (u16, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut head = String::new();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                while reader.read_line(&mut head).unwrap() > 2 {}
                let body = r#"{"ok":true,"runtime":"office-convert-helper"}"#;
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
                if head.starts_with("POST /shutdown") {
                    return;
                }
            }
        });
        (port, server)
    }

    #[test]
    fn an_old_helper_on_its_port_is_shut_down() {
        let dir = helper_dir("port");
        let (port, server) = old_helper();
        fs::write(dir.join("port.txt"), port.to_string()).unwrap();
        // 进程号已经换了主人（这里是测试自己），不能动它。
        fs::write(dir.join("pid.txt"), std::process::id().to_string()).unwrap();
        retire_old_helper(&dir, &PluginRuntimeContext::default());
        server.join().unwrap();
        for name in ["port.txt", "pid.txt", "status.json"] {
            assert!(!dir.join(name).exists(), "{name}");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn an_old_resident_libreoffice_is_stopped_by_its_profile() {
        let dir = helper_dir("pid");
        let mut child = Command::new("sh")
            .args(["-c", "sleep 60; :", "soffice"])
            .arg(format!(
                "-env:UserInstallation=file://{}/profile",
                dir.display()
            ))
            .spawn()
            .unwrap();
        fs::write(dir.join("pid.txt"), child.id().to_string()).unwrap();
        // 收尸的线程：进程结束后要有人回收，否则进程号还查得到。
        let reaper = thread::spawn(move || child.wait().unwrap());
        retire_old_helper(&dir, &PluginRuntimeContext::default());
        assert!(!reaper.join().unwrap().success());
        assert!(!dir.join("pid.txt").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_recognisable_processes_are_ours() {
        let dir = Path::new("C:\\Momo\\helpers\\libreoffice");
        let tasklist = |name: &str| format!("\"{name}\",\"42\",\"Console\",\"1\",\"9 K\"");
        assert!(is_old_command(
            &tasklist("office-convert-helper.exe"),
            dir,
            false
        ));
        assert!(!is_old_command(&tasklist("powershell.exe"), dir, false));
        assert!(is_old_command(&tasklist("powershell.exe"), dir, true));
        assert!(!is_old_command(&tasklist("notepad.exe"), dir, true));
    }
}
