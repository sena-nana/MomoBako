//! 测试用的假进程插件，只用标准库，由 `test_plugin.rs` 在测试时现编。
//!
//! 图片解码（`image.decode`）按文件名决定行为，取页（`book.list`、`book.extract`）按书的内容，别的按请求里的 `mode`；请求有 `log` 时先把 `tag` 追加到那个文件，
//! 测试靠它核对调用有没有被重放。

use std::io::{BufRead, Write};

/// 取 `"key":` 后面的文字或数字，够测试请求用。
fn value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let rest = &line[line.find(&format!("\"{key}\":"))? + key.len() + 3..];
    match rest.strip_prefix('"') {
        Some(text) => text.split('"').next(),
        None => rest.split([',', '}']).next(),
    }
}

/// 文件名带 `exit` 就退出，带 `empty` 就什么都不写；其余把源文件原样当成解出的图，尺寸报成 4000×3000。
/// 每收到一次就在同目录的 `calls` 里记一行文件名。
fn decode(line: &str) -> &'static str {
    let path = |key| value(line, key).unwrap().replace("\\\\", "\\");
    let source = path("absolutePath");
    let source = std::path::Path::new(&source);
    let name = source.file_name().unwrap().to_string_lossy();
    note_call(source, &name);
    if name.contains("exit") {
        std::process::exit(5);
    }
    if !name.contains("empty") {
        std::fs::copy(source, path("outputPath")).unwrap();
    }
    r#"{"width":4000,"height":3000}"#
}

/// 在源文件同目录的 `calls` 里记一行。
fn note_call(source: &std::path::Path, text: &str) {
    let mut calls = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(source.with_file_name("calls"))
        .unwrap();
    writeln!(calls, "{text}").unwrap();
}

/// 假的书是一份文字，每行是同目录里当作一页的文件名；`!` 开头的那页取不出来。
/// 列页时记一行「list 书名」，取页时记「页号,页号 书名」。
fn book(line: &str, listing: bool) -> String {
    let source = value(line, "absolutePath").unwrap().replace("\\\\", "\\");
    let source = std::path::Path::new(&source);
    let name = source.file_name().unwrap().to_string_lossy();
    let text = std::fs::read_to_string(source).unwrap();
    let pages = text.lines().collect::<Vec<_>>();
    if listing {
        note_call(source, &format!("list {name}"));
        let pages = pages
            .iter()
            .map(|page| format!("{{\"name\":\"{page}\",\"width\":400,\"height\":300}}"))
            .collect::<Vec<_>>();
        return format!("{{\"pages\":[{}]}}", pages.join(","));
    }
    let mut asked = Vec::new();
    let mut replies = Vec::new();
    for part in line.split("\"index\":").skip(1) {
        let index = part.split([',', '}']).next().unwrap();
        let output = value(part, "outputPath").unwrap().replace("\\\\", "\\");
        let page = pages[index.parse::<usize>().unwrap()];
        asked.push(index);
        if page.starts_with('!') {
            replies.push(format!("{{\"index\":{index},\"error\":\"这一页坏了\"}}"));
            continue;
        }
        std::fs::copy(source.with_file_name(page), output).unwrap();
        replies.push(format!("{{\"index\":{index},\"name\":\"{page}\"}}"));
    }
    note_call(source, &format!("{} {name}", asked.join(",")));
    format!("{{\"pages\":[{}]}}", replies.join(","))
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
        if value(&line, "method") == Some("image.decode") {
            reply(format!("\"ok\":true,\"output\":{}", decode(&line)));
            continue;
        }
        if let Some(method @ ("book.list" | "book.extract")) = value(&line, "method") {
            let output = book(&line, method == "book.list");
            reply(format!("\"ok\":true,\"output\":{output}"));
            continue;
        }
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
