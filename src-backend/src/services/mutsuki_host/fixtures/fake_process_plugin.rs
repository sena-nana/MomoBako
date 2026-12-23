//! 测试用的假进程插件，只用标准库，由 `test_plugin.rs` 在测试时现编。
//!
//! 按请求里的 `mode` 决定行为；请求有 `log` 时先把 `tag` 追加到那个文件，测试靠它核对调用有没有被重放。

use std::io::{BufRead, Write};

/// 取 `"key":` 后面的文字或数字，够测试请求用。
fn value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let rest = &line[line.find(&format!("\"{key}\":"))? + key.len() + 3..];
    match rest.strip_prefix('"') {
        Some(text) => text.split('"').next(),
        None => rest.split([',', '}']).next(),
    }
}

fn main() {
    let mut out = std::io::stdout();
    for line in std::io::stdin().lock().lines() {
        let line = line.unwrap();
        let id = value(&line, "id").unwrap_or("0").to_string();
        let number = |key: &str| value(&line, key).and_then(|n| n.parse::<u64>().ok());
        if let Some(path) = value(&line, "log") {
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .unwrap();
            writeln!(file, "{}", value(&line, "tag").unwrap_or("-")).unwrap();
        }
        let pid = std::process::id();
        let mode = value(&line, "mode").unwrap_or("echo").to_string();
        let mut reply = |body: String| {
            writeln!(out, "{{\"id\":{id},{body}}}").unwrap();
            out.flush().unwrap();
        };
        let request = line.replace('\\', "\\\\").replace('"', "\\\"");
        match mode.as_str() {
            "exit" => std::process::exit(3),
            "sleep" => {
                std::thread::sleep(std::time::Duration::from_millis(number("ms").unwrap()));
                if value(&line, "then") == Some("exit") {
                    std::process::exit(4);
                }
                reply(format!("\"ok\":true,\"output\":{{\"data\":{pid}}}"));
            }
            "replyThenExit" => {
                reply(format!("\"ok\":true,\"output\":{{\"data\":{pid}}}"));
                std::process::exit(0);
            }
            "big" => {
                let text = "x".repeat(number("bytes").unwrap() as usize);
                reply(format!("\"ok\":true,\"output\":{{\"data\":\"{text}\"}}"));
            }
            "fail" => reply("\"ok\":false,\"error\":\"插件自己的原因\"".to_string()),
            "wrongId" => {
                writeln!(out, "{{\"id\":999999,\"ok\":true}}").unwrap();
                out.flush().unwrap();
            }
            // 先写一行坏数据，真正的响应跟在后面。
            "garbageFirst" | "badUtf8First" => {
                let noise: &[u8] = if mode == "garbageFirst" {
                    b"not json\n"
                } else {
                    b"\xff\xfe\n"
                };
                std::io::stdout().write_all(noise).unwrap();
                reply(format!("\"ok\":true,\"output\":{{\"data\":{pid}}}"));
            }
            // 把测试给的 JSON 原样当输出；测试里用单引号写，免得和请求转义混在一起。
            "output" => {
                let output = value(&line, "output").unwrap().replace('\'', "\"");
                reply(format!("\"ok\":true,\"output\":{output}"));
            }
            _ => reply(format!(
                "\"ok\":true,\"output\":{{\"data\":{{\"pid\":{pid},\"request\":\"{request}\"}}}}"
            )),
        }
    }
}
