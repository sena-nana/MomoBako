//! 测试用的假进程插件，只用标准库，由 `test_plugin.rs` 在测试时现编。
//!
//! 图片解码（`image.decode`）按文件名决定行为，逐帧读取（`image.frames`）交回同目录里备好的，取页（`book.list`、`book.extract`）和文字书（`text.*`）按书的内容，字体和模型（`asset.*`）、设计稿和作品（`design.*`、`work.*`）和压缩包（`pack.*`）按文件的内容，别的按请求里的 `mode`；请求有 `log` 时先把 `tag` 追加到那个文件，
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

/// 逐帧读取：源文件里写着总帧数，把同目录里名叫「第一帧-帧数」的文件当成这一批交回，每帧 40 毫秒。
fn frames(line: &str) -> String {
    let path = |key| value(line, key).unwrap().replace("\\\\", "\\");
    let source = path("absolutePath");
    let source = std::path::Path::new(&source);
    let batch = format!("{}-{}", value(line, "first").unwrap(), value(line, "count").unwrap());
    note_call(source, &batch);
    let total = std::fs::read_to_string(source).unwrap();
    let _ = std::fs::copy(source.with_file_name(batch), path("outputPath"));
    format!("{{\"frameCount\":{total},\"loopCount\":2,\"width\":4000,\"height\":2000,\"delaysMs\":[40,0,40,40]}}")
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
        // 第二条指到书外面去了。
        return format!(
            "{{\"pages\":[{}],\"direction\":\"ltr\",\"outline\":[{{\"title\":\"第一章\",\"level\":1,\"page\":0}},{{\"title\":\"没有\",\"level\":1,\"page\":99}}]}}",
            pages.join(",")
        );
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
    let edge = value(line, "maxEdge").map_or(String::new(), |edge| format!("@{edge}"));
    note_call(source, &format!("{}{edge} {name}", asked.join(",")));
    format!("{{\"pages\":[{}]}}", replies.join(","))
}

/// 假的文字书也是一份文字，一行是一节；第一行写着 `cover` 时有封面，写着 `locked` 时打不开。
fn text(line: &str, method: &str) -> Result<String, String> {
    let source = value(line, "absolutePath").unwrap().replace("\\\\", "\\");
    let source = std::path::Path::new(&source);
    let text = std::fs::read_to_string(source).unwrap();
    let lines = text.lines().collect::<Vec<_>>();
    note_call(source, method);
    match method {
        "text.open" if lines[0] == "locked" => Err("这本书有版权保护".into()),
        "text.open" => {
            let sections = lines
                .iter()
                .map(|line| format!("{{\"chars\":{}}}", line.chars().count()))
                .collect::<Vec<_>>();
            let cover = if lines[0] == "cover" { "\"p.png\"" } else { "null" };
            Ok(format!(
                "{{\"sections\":[{}],\"cover\":{cover},\"outline\":[{{\"title\":\"一\",\"level\":1,\"section\":0,\"block\":0}},{{\"title\":\"没有\",\"level\":1,\"section\":99,\"block\":0}}]}}",
                sections.join(",")
            ))
        }
        "text.read" => {
            let section = value(line, "section").unwrap().parse::<usize>().unwrap();
            let line = lines.get(section).ok_or("没有这一节")?;
            Ok(format!(
                "{{\"blocks\":[{{\"kind\":\"heading\",\"level\":1,\"spans\":[{{\"text\":\"{line}\",\"bold\":true}}]}},{{\"kind\":\"奇怪的\"}}]}}"
            ))
        }
        _ => {
            let name = value(line, "name").unwrap();
            let output = value(line, "outputPath").unwrap().replace("\\\\", "\\");
            std::fs::copy(source.with_file_name(name), output)
                .map(|_| "{}".to_string())
                .map_err(|_| "书里没有这个文件".to_string())
        }
    }
}

/// 假的字体和模型：内容写着 `locked` 时打不开，`font` 不另写文件，`packed` 另写一份，别的当模型。
fn asset(line: &str, method: &str) -> Result<String, String> {
    let source = value(line, "absolutePath").unwrap().replace("\\\\", "\\");
    let source = std::path::Path::new(&source);
    let output = value(line, "outputPath").unwrap().replace("\\\\", "\\");
    let text = std::fs::read_to_string(source).unwrap();
    note_call(source, method);
    if method == "asset.draw" {
        let copied = std::fs::copy(source.with_file_name("p.png"), output);
        return copied.map(|_| "{}".into()).map_err(|_| "画不出来".into());
    }
    if text == "packed" || text == "model" {
        std::fs::write(output, format!("{text}解开的")).unwrap();
    }
    match text.as_str() {
        "locked" => Err("这个文件坏了".into()),
        "font" | "packed" => Ok("{\"faces\":[{\"family\":\"Test Serif\",\"weight\":700,\"glyphs\":2,\"axes\":[{\"tag\":\"wght\",\"min\":200,\"default\":400,\"max\":900}],\"sets\":[{\"title\":\"汉字\",\"blocks\":[{\"title\":\"基本\",\"ranges\":[[28526,28527]]}]}]}]}".into()),
        _ => {
            let beside = source.with_file_name("p.png");
            let beside = beside.to_str().unwrap().replace('\\', "\\\\");
            Ok(format!("{{\"triangles\":12,\"size\":[1,2,3],\"up\":\"z\",\"metres\":0.001,\"textures\":[{{\"name\":\"p.png\",\"path\":\"{beside}\"}},{{\"name\":\"q.png\",\"missing\":true}}]}}"))
        }
    }
}

/// 假的设计稿和作品。画图时交回同目录的 `p.png`，问的是哪一部分记在 `calls` 里；内容写着 `blank` 的作品没什么可画。
fn work(line: &str, method: &str) -> Result<String, String> {
    let source = value(line, "absolutePath").unwrap().replace("\\\\", "\\");
    let source = std::path::Path::new(&source);
    let part = ["board", "layer"].iter().find_map(|key| value(line, key)).unwrap_or("");
    note_call(source, &format!("{method}{part}"));
    let shown = |path: std::path::PathBuf| path.to_str().unwrap().replace('\\', "\\\\");
    let beside = shown(source.with_file_name("p.png"));
    match method {
        "design.open" => Ok(format!("{{\"format\":\"PSD\",\"width\":400,\"height\":300,\"picture\":\"full\",\"boards\":[{{\"name\":\"首页\",\"width\":200,\"height\":300}},{{\"name\":\"坏的\"}}],\"layers\":[{{\"id\":\"7\",\"name\":\"天\",\"kind\":\"pixel\",\"opacity\":50,\"visible\":true,\"drawable\":true}}],\"fonts\":[{{\"name\":\"Sky-Bold\",\"family\":\"Sky\"}}],\"links\":[{{\"name\":\"p.png\",\"path\":\"{beside}\"}},{{\"name\":\"q.png\",\"missing\":true}}]}}")),
        "work.open" => {
            let folder = value(line, "folder").map_or(String::new(), |folder| folder.to_string());
            let outside = shown(std::env::temp_dir());
            Ok(format!("{{\"pictures\":[\"{beside}\",\"{outside}\"],\"launch\":[{{\"path\":\"{}\",\"label\":\"{}\"}}],\"save\":{{\"path\":\"{outside}\",\"label\":\"存档\"}},\"documents\":[{{\"title\":\"全部\",\"path\":\"{folder}\",\"count\":2}}]}}", shown(source.to_path_buf()), !folder.is_empty()))
        }
        "work.draw" if std::fs::read_to_string(source).unwrap() == "blank" => Ok("{\"none\":true}".into()),
        _ => {
            let output = value(line, "outputPath").unwrap().replace("\\\\", "\\");
            std::fs::copy(source.with_file_name("p.png"), output)
                .map(|_| "{\"width\":4000,\"height\":3000}".to_string())
                .map_err(|_| "画不出来".to_string())
        }
    }
}

/// 假的压缩包是一份文字，一行一个文件，写成「路径|内容」；内容是 `@名字` 时用同目录里的那个文件，`!` 开头的取不出来。
/// 第一行是「密码 123」时要密码，是「solid」时整包一起压。每个新编号先说一次还没做完。
/// 列内容时记一行「list 包名」，取文件时记「编号,编号 包名」。
fn pack(line: &str, method: &str, asked: &mut std::collections::HashSet<String>) -> Result<String, String> {
    let job = value(line, "jobId").unwrap().to_string();
    if method == "pack.cancel" {
        return Ok("{}".into());
    }
    if asked.insert(job) {
        return Ok("{\"pending\":true,\"bytes\":1}".into());
    }
    let source = value(line, "absolutePath").unwrap().replace("\\\\", "\\");
    let source = std::path::Path::new(&source);
    let name = source.file_name().unwrap().to_string_lossy();
    let text = std::fs::read_to_string(source).unwrap();
    let mut files = text.lines().collect::<Vec<_>>();
    let mut solid = false;
    if let Some(password) = files[0].strip_prefix("密码 ") {
        let given = value(line, "password");
        if given != Some(password) {
            return Ok(format!("{{\"needPassword\":true,\"wrongPassword\":{}}}", given.is_some()));
        }
        files.remove(0);
    } else if files[0] == "solid" {
        solid = true;
        files.remove(0);
    }
    if files[0] == "broken" {
        return Err("少第 2 卷，现在打不开".into());
    }
    if method == "pack.list" {
        note_call(source, &format!("list {name}"));
        let entries = files.iter().enumerate().map(|(index, file)| {
            let (path, text) = file.split_once('|').unwrap();
            // 编号故意不从 0 起。
            format!("{{\"index\":{},\"path\":\"{path}\",\"directory\":{},\"size\":{},\"modifiedAt\":\"2024-05-06T07:08:09Z\"}}", index + 10, path.ends_with('/'), text.len())
        });
        let entries = entries.collect::<Vec<_>>().join(",");
        return Ok(format!("{{\"format\":\"ZIP\",\"solid\":{solid},\"entries\":[{entries}]}}"));
    }
    let mut indexes = Vec::new();
    let mut replies = Vec::new();
    for part in line.split("\"index\":").skip(1) {
        let index = part.split([',', '}']).next().unwrap();
        let output = value(part, "outputPath").unwrap().replace("\\\\", "\\");
        let text = files[index.parse::<usize>().unwrap() - 10].split_once('|').unwrap().1;
        indexes.push(index);
        let error = if text.starts_with('!') {
            "\"校验对不上\"".to_string()
        } else {
            match text.strip_prefix('@') {
                Some(other) => drop(std::fs::copy(source.with_file_name(other), output).unwrap()),
                None => std::fs::write(output, text.replace(';', "\n")).unwrap(),
            }
            "null".to_string()
        };
        replies.push(format!("{{\"index\":{index},\"error\":{error}}}"));
    }
    note_call(source, &format!("{} {name}", indexes.join(",")));
    Ok(format!("{{\"files\":[{}]}}", replies.join(",")))
}

/// 假的导出格式：开头写上格式和画质，后面是收到的文件。内容是「坏的」时写不成。
fn export(line: &str) -> Result<(), String> {
    let place = |key: &str| value(line, key).unwrap().replace("\\\\", "\\");
    let source = std::fs::read(place("absolutePath")).unwrap();
    if source == "坏的".as_bytes() {
        return Err("这个文件写不成".into());
    }
    let mut bytes = format!("{} {}\n", value(line, "format").unwrap(), value(line, "quality").unwrap_or("-")).into_bytes();
    bytes.extend(source);
    std::fs::write(place("outputPath"), bytes).unwrap();
    Ok(())
}

/// 假的下载：在给的文件夹里写文件。名字是「外面」时报一个不在那里的，「文件夹」和「同名」写成几层，「空」只留
/// 半截的、什么也不报，「慢」过一会儿才写。
fn download(line: &str) -> String {
    let folder = value(line, "path").unwrap().replace("\\\\", "\\");
    let folder = std::path::Path::new(&folder);
    let write = |name: &str| {
        let place = folder.join(name);
        std::fs::create_dir_all(place.parent().unwrap()).unwrap();
        std::fs::write(&place, "下载的").unwrap();
        place
    };
    let places = match value(line, "name") {
        Some("外面") => {
            write("歌.mp3");
            vec![std::env::current_exe().unwrap()]
        }
        Some("文件夹") => {
            write("碟二/半截.part");
            write("临时/半截.part");
            vec![write("碟二/歌.mp3"), write("封面.jpg")]
        }
        Some("同名") => {
            let name = folder.file_name().unwrap().to_str().unwrap();
            vec![write(&format!("{name}/歌.mp3"))]
        }
        Some("空") => {
            write("半截.part");
            Vec::new()
        }
        Some("慢") => {
            std::fs::write(folder.join("开始了"), "").unwrap();
            std::thread::sleep(std::time::Duration::from_millis(1500));
            vec![write("歌.mp3")]
        }
        _ => vec![write("歌.mp3")],
    };
    let places = places.iter().map(|place| {
        format!("\"{}\"", place.to_str().unwrap().replace('\\', "\\\\"))
    });
    let places = places.collect::<Vec<_>>().join(",");
    format!("{{\"completed\":[{{\"paths\":[{places}]}}]}}")
}

/// 默认元数据：一批里有名字带 `crash` 的就退出，名字带「看旁边」的看有没有同名的歌词，名字带「拼图」的说有哪几张图能拼，`.gif` 和 `.facts` 看内容，
/// 别的都填上歌手。
///
/// 资源库的 `.momo` 里有 `asked` 时，每个文件往里记一行「方法 路径」；有和方法同名的文件时整批答不上来。
fn defaults(line: &str) -> Result<String, String> {
    let method = value(line, "method").unwrap();
    let mut filled = Vec::new();
    let mut unread = Vec::new();
    let mut old = false;
    for entry in line.split("\"absolutePath\":").skip(1) {
        let entry = format!("\"absolutePath\":{entry}");
        let path = value(&entry, "path").unwrap();
        if path.contains("crash") {
            std::process::exit(6);
        }
        let source = value(&entry, "absolutePath").unwrap().replace("\\\\", "\\");
        for folder in std::path::Path::new(&source).ancestors() {
            let state = folder.join(".momo");
            if state.join("asked").exists() {
                let asked = std::fs::OpenOptions::new().append(true).open(state.join("asked"));
                writeln!(asked.unwrap(), "{method} {path}").unwrap();
            }
            if state.join(method).exists() {
                return Err("答不上来".into());
            }
        }
        let fields = if path.ends_with(".gif") || path.ends_with(".facts") {
            let source = value(&entry, "absolutePath").unwrap().replace("\\\\", "\\");
            let beside = |name: &str| std::path::Path::new(&source).with_file_name(name).exists();
            if beside("hold") || beside("part") {
                unread.push(format!("\"{path}\""));
            }
            old |= beside("old");
            facts(&entry)
        } else if path.contains("看旁边") {
            // 旁边有同名的歌词才有字段，和真的音声解析一样。
            let source = value(&entry, "absolutePath").unwrap().replace("\\\\", "\\");
            let lyrics = std::path::Path::new(&source).with_extension("lrc");
            lyrics
                .exists()
                .then(|| "\"lyricStatus\":\"local\"".into())
        } else if path.contains("拼图") {
            Some("\"previewEntries\":[\"图/1.png\",\"坏.png\",\"图/2.png\"]".into())
        } else {
            Some("\"artist\":\"插件填的\"".into())
        };
        filled.extend(fields.map(|fields| format!("\"{path}\":{{{fields}}}")));
    }
    let filled = filled.join(",");
    if old {
        return Ok(format!("{{\"defaultsByPath\":{{{filled}}}}}"));
    }
    let unread = unread.join(",");
    Ok(format!("{{\"defaultsByPath\":{{{filled}}},\"unreadPaths\":[{unread}]}}"))
}

/// 看内容的默认元数据，读过的（已经有 `format`）不再读，每读一次在同目录的 `calls` 里记一行。
///
/// `.gif` 报帧数。`.facts` 每行一个 `字段=文字`，写着 `crash` 就退出。旁边有个叫 `hold` 的文件时说
/// 没读到，还有个叫 `old` 的就像以前的插件那样不说；叫 `part` 时少读出
/// 专辑，也说没读到。内容是 `broken` 的读过了，没有字段。
fn facts(entry: &str) -> Option<String> {
    if entry.contains("\"format\":") && !entry.contains("\"reread\":") {
        return None;
    }
    let source = value(entry, "absolutePath").unwrap().replace("\\\\", "\\");
    let source = std::path::Path::new(&source);
    note_call(source, &source.file_name().unwrap().to_string_lossy());
    if source.with_file_name("hold").exists() {
        return None;
    }
    let bytes = std::fs::read(source).unwrap();
    if source.extension().is_some_and(|extension| extension == "gif") {
        let frames = bytes.windows(3).filter(|at| *at == [0x21, 0xF9, 0x04]).count();
        return Some(format!("\"format\":\"GIF\",\"frameCount\":{frames}"));
    }
    let text = String::from_utf8(bytes).unwrap();
    if text.trim() == "crash" {
        std::process::exit(6);
    }
    if text.trim() == "broken" {
        return None;
    }
    let part = source.with_file_name("part").exists();
    let fields = text.lines().filter_map(|line| line.split_once('='));
    let fields = fields.filter(|(key, _)| !part || *key != "album");
    let fields = fields.map(|(key, value)| format!("\"{key}\":\"{value}\""));
    Some(fields.collect::<Vec<_>>().join(","))
}

fn main() {
    let mut asked = std::collections::HashSet::new();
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
        if value(&line, "method") == Some("export.write") {
            reply(match export(&line) {
                Ok(()) => "\"ok\":true,\"output\":{}".into(),
                Err(error) => format!("\"ok\":false,\"error\":\"{error}\""),
            });
            continue;
        }
        if value(&line, "method") == Some("online.get") {
            reply(format!("\"ok\":true,\"output\":{}", download(&line)));
            continue;
        }
        if value(&line, "method") == Some("image.frames") {
            reply(format!("\"ok\":true,\"output\":{}", frames(&line)));
            continue;
        }
        if value(&line, "method").is_some_and(|method| method.starts_with("metadata.defaults.")) {
            reply(match defaults(&line) {
                Ok(output) => format!("\"ok\":true,\"output\":{output}"),
                Err(error) => format!("\"ok\":false,\"error\":\"{error}\""),
            });
            continue;
        }
        if let Some(method @ ("book.list" | "book.extract")) = value(&line, "method") {
            let output = book(&line, method == "book.list");
            reply(format!("\"ok\":true,\"output\":{output}"));
            continue;
        }
        if let Some(method) = value(&line, "method").filter(|method| method.starts_with("text.")) {
            reply(match text(&line, method) {
                Ok(output) => format!("\"ok\":true,\"output\":{output}"),
                Err(error) => format!("\"ok\":false,\"error\":\"{error}\""),
            });
            continue;
        }
        if let Some(method) = value(&line, "method")
            .filter(|method| method.starts_with("design.") || method.starts_with("work."))
        {
            reply(match work(&line, method) {
                Ok(output) => format!("\"ok\":true,\"output\":{output}"),
                Err(message) => format!("\"ok\":false,\"error\":\"{message}\""),
            });
            continue;
        }
        if let Some(method) = value(&line, "method").filter(|method| method.starts_with("asset.")) {
            reply(match asset(&line, method) {
                Ok(output) => format!("\"ok\":true,\"output\":{output}"),
                Err(error) => format!("\"ok\":false,\"error\":\"{error}\""),
            });
            continue;
        }
        if let Some(method) = value(&line, "method").filter(|method| method.starts_with("pack.")) {
            reply(match pack(&line, method, &mut asked) {
                Ok(output) => format!("\"ok\":true,\"output\":{output}"),
                Err(error) => format!("\"ok\":false,\"error\":\"{error}\""),
            });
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
