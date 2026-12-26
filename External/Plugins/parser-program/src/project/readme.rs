//! 说明文件：哪一份最像，标题是什么，头一段说了什么，引用了哪些本地图片。

use std::sync::LazyLock;

use regex::Regex;

use crate::folder::look::{extension, stem, Listing};
use crate::text::one_line;

fn pattern(text: &str) -> Regex {
    Regex::new(text).expect("pattern")
}

/// 引用的图片：`![说明](路径)`、`![说明][编号]` 的定义，和 `<img src>`。
static PICTURE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r#"!\[[^\]]*\]\(\s*<?([^)\s>]+)|<img[^>]+?src\s*=\s*["']([^"']+)["']|(?m)^\s*\[[^\]]+\]:\s*(\S+)|(?m)^\s*\.\.\s+(?:image|figure)::\s*(\S+)"#,
    )
});

/// 哪一份是说明。README 在前，不带语言的在前，Markdown 在前；再是中文和日文游戏里常见的名字。
pub fn best(list: &Listing) -> Option<&str> {
    let mut files: Vec<_> = list
        .files
        .iter()
        .filter_map(|name| Some((rank(name)?, name.as_str())))
        .collect();
    files.sort();
    files.first().map(|(_, name)| *name)
}

fn rank(name: &str) -> Option<(usize, usize, usize)> {
    let kinds = ["md", "markdown", "txt", "rst", "adoc", ""];
    let kind = kinds.iter().position(|kind| *kind == extension(name));
    let own = stem(name).to_lowercase();
    // `README.zh-CN.md` 的语言在中间；没有扩展名的 `README` 自己就是全名。
    let kind = kind.or_else(|| {
        (own == "readme")
            .then_some(kinds.len())
            .filter(|_| !["html", "pdf", "exe"].contains(&extension(name).as_str()))
    })?;
    if own == "readme" {
        return Some((0, kind, 0));
    }
    if let Some(rest) = own.strip_prefix("readme") {
        let chinese = ["zh", "cn", "chs", "中文", "汉化"]
            .iter()
            .any(|word| rest.contains(word));
        return Some((if chinese { 1 } else { 2 }, kind, own.len()));
    }
    const NAMES: [&str; 14] = [
        "说明",
        "使用说明",
        "游戏说明",
        "说明书",
        "必读",
        "使用方法",
        "安装说明",
        "read me",
        "はじめに",
        "説明書",
        "お読みください",
        "よみがな",
        "マニュアル",
        "説明",
    ];
    if let Some(at) = NAMES.iter().position(|name| own == *name) {
        return Some((3, at, kind));
    }
    let close = ["说明", "必读", "読んで", "はじめに", "説明"];
    close
        .iter()
        .any(|word| own.contains(word))
        .then_some((4, kind, own.len()))
}

#[derive(Debug, Default)]
pub struct Page {
    pub title: Option<String>,
    pub summary: Option<String>,
}

/// 头一个标题和头一段正文，都只留文字。
pub fn read(text: &str, rst: bool) -> Page {
    static HIDDEN: LazyLock<Regex> = LazyLock::new(|| {
        pattern(
            r"(?s)<!--.*?-->|\A---\r?\n.*?\n---\s*\n|<(?:script|style|svg).*?</(?:script|style|svg)>",
        )
    });
    let text = text.replace("\r\n", "\n");
    let text = HIDDEN.replace_all(&text, "\n");
    let lines: Vec<&str> = text.lines().take(400).collect();
    let mut page = Page::default();
    let mut paragraph: Vec<String> = Vec::new();
    let mut fenced = false;
    for (index, line) in lines.iter().enumerate() {
        let line = line.trim();
        if line.starts_with("```") || line.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        let next = lines.get(index + 1).map_or("", |next| next.trim());
        // 标题下面一行全是等号或减号，RST 还用别的符号。
        let bar = |line: &str| {
            let first = line.chars().next();
            let signs = if rst { "=-~^*#\"" } else { "=-" };
            line.len() >= 3
                && first.is_some_and(|c| signs.contains(c) && line.chars().all(|other| other == c))
        };
        let heading = line.starts_with('#')
            || line.starts_with("<h")
            || (!line.is_empty() && bar(next) && !line.starts_with('|'));
        if heading || bar(line) || line.is_empty() {
            if let Some(summary) = finished(&mut paragraph) {
                page.summary = Some(summary);
                break;
            }
            if heading && page.title.is_none() {
                let title = plain(line.trim_start_matches('#').trim_end_matches('#'));
                page.title = Some(title).filter(|title| (1..=60).contains(&title.chars().count()));
            }
            continue;
        }
        // 列表、表格、指令和缩进的代码不是正文。
        let listed = line.starts_with(['|', '*', '-', '+'])
            && line[1..].starts_with([' ', '-', '|', ':'])
            || line.starts_with("..")
            || line.starts_with("[!")
            || line.starts_with("> [!")
            || line.starts_with(':') && rst;
        if !listed {
            paragraph.push(plain(line.trim_start_matches(['>', ' '])));
        }
    }
    if page.summary.is_none() {
        page.summary = finished(&mut paragraph);
    }
    page
}

/// 攒下的几行够不够算一段正文。只有徽章、语言切换和目录的不算。
fn finished(paragraph: &mut Vec<String>) -> Option<String> {
    let text = one_line(&paragraph.join(" "));
    paragraph.clear();
    let letters = text.chars().filter(|c| c.is_alphabetic()).count();
    let wide = text
        .chars()
        .filter(|c| c.len_utf8() >= 3 && c.is_alphabetic())
        .count();
    let links =
        text.matches(" | ").count() + text.matches(" · ").count() + text.matches(" • ").count();
    let switch = text.chars().count() < 40
        && (text.contains("English") || text.contains("中文"))
        && (links > 0 || letters < 16);
    // 冒号结尾的是下面那段的引子。
    let lead = text.ends_with([':', '：']);
    (!lead && letters + wide * 2 >= 12 && links < 3 && !switch).then_some(text)
}

/// 去掉标记，只留文字。
fn plain(line: &str) -> String {
    static STEPS: LazyLock<[(Regex, &str); 7]> = LazyLock::new(|| {
        [
            // 带链接的徽章、图片、链接、脚注式链接、标签、强调和代码的记号、`:smile:`。
            (r"\[!\[[^\]]*\]\([^)]*\)\]\([^)]*\)", ""),
            (r"!\[[^\]]*\](?:\([^)]*\)|\[[^\]]*\])", ""),
            (r"\[([^\]]*)\](?:\([^)]*\)|\[[^\]]*\])", "$1"),
            (r"</?[a-zA-Z][^>]*>", ""),
            (r"\*\*|__|``?|~~", ""),
            (r"(^|\W)[*_](\S(?:[^*_]*\S)?)[*_](\W|$)", "$1$2$3"),
            (r":[a-z0-9_+\-]+:", ""),
        ]
        .map(|(text, with)| (pattern(text), with))
    });
    let mut line = line.to_string();
    for (step, with) in STEPS.iter() {
        line = step.replace_all(&line, *with).into_owned();
    }
    for (code, plain) in [
        ("&nbsp;", " "),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&amp;", "&"),
    ] {
        line = line.replace(code, plain);
    }
    one_line(&line)
}

/// 引用的本地图片，按出现的先后；网上的不要。
pub fn pictures(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for picture in PICTURE.captures_iter(text) {
        let Some(path) = picture.iter().skip(1).flatten().next() else {
            continue;
        };
        let path = path.as_str();
        if path.contains("://") || path.starts_with(['#', '/']) || path.starts_with("data:") {
            continue;
        }
        let path = path.split(['?', '#']).next().unwrap_or(path);
        let path = decoded(path).replace('\\', "/");
        if !found.contains(&path) {
            found.push(path);
        }
    }
    found
}

/// `%20` 这样的写法换回来。
fn decoded(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut plain = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let code = path.get(at + 1..at + 3).filter(|_| bytes[at] == b'%');
        match code.and_then(|code| u8::from_str_radix(code, 16).ok()) {
            Some(byte) => {
                plain.push(byte);
                at += 3;
            }
            None => {
                plain.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8(plain).unwrap_or_else(|_| path.to_string())
}
