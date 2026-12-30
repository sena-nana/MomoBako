//! 收进来的东西叫什么：不能用的字换掉，重名的加序号。

use super::*;

/// 来源给的名字能用就原样用，不能用的换掉。规则和别的入口是同一套（[`entry_names`]）。
pub(super) fn usable(name: &str) -> String {
    validate_listed_entry_name(name).unwrap_or_else(|_| {
        let name = clean_entry_name(name);
        let mark = if is_unlisted_name(&name) { "_" } else { "" };
        format!("{mark}{name}")
    })
}

/// 名字和扩展名，扩展名带着点。文件夹不分。
fn split_extension(name: &str, is_folder: bool) -> (&str, &str) {
    match name.rfind('.').filter(|at| *at > 0 && !is_folder) {
        Some(at) => name.split_at(at),
        None => (name, ""),
    }
}

/// 重名时加了序号的名字：`a (2).png`，文件夹是 `深 (2)`。加上以后太长的，名字的后半截让出来。
pub(super) fn numbered(name: &str, is_folder: bool, number: usize) -> String {
    let (mut stem, extension) = split_extension(name, is_folder);
    loop {
        let numbered = format!("{stem} ({number}){extension}");
        let shorter = stem.char_indices().last().map(|(at, _)| &stem[..at]);
        match shorter.filter(|_| is_too_long(&numbered)) {
            Some(shorter) => stem = shorter,
            None => return numbered,
        }
    }
}

/// 已经有主的位置：磁盘上的，和这一批里前面几件定下的。不分大小写，也不认末尾的点和空格，放到 Windows 上才不会撞。
pub(super) struct Names<'r> {
    root: &'r Path,
    /// 文件夹 → 里面已有的名字，都是小写。
    folders: HashMap<String, HashSet<String>>,
}

impl<'r> Names<'r> {
    pub(super) fn new(root: &'r Path) -> Self {
        Self {
            root,
            folders: HashMap::new(),
        }
    }

    /// 在 `parent` 里给它一个还没人用的名字，交回相对路径：`a.png` 有了就叫 `a (2).png`，文件夹是 `深 (2)`。
    pub(super) fn claim(&mut self, parent: &str, name: &str, is_folder: bool) -> String {
        let root = self.root;
        let taken = self
            .folders
            .entry(operation::folded(parent))
            .or_insert_with(|| {
                // 还没建的文件夹里什么也没有。
                let entries = fs::read_dir(root.join(parent)).into_iter().flatten();
                entries
                    .flatten()
                    .map(|entry| entry_name_key(&entry.file_name().to_string_lossy(), true))
                    .collect()
            });
        let numbered = (2..).map(|number| numbered(name, is_folder, number));
        let name = std::iter::once(name.to_string())
            .chain(numbered)
            .find(|name| !taken.contains(&entry_name_key(name, true)))
            .unwrap_or_else(|| name.to_string());
        taken.insert(entry_name_key(&name, true));
        join_relative_path(parent, &name)
    }
}

/// 网址最后一段当名字。
pub(super) fn name_from_url(url: &str) -> Option<String> {
    let (_, rest) = url.split_once("://")?;
    let path = rest.split(['?', '#']).next()?;
    let (_, path) = path.split_once('/')?;
    let last = path.rsplit('/').find(|part| !part.trim().is_empty())?;
    Some(percent_decode(last)).filter(|name| !name.trim().is_empty())
}

/// 解开 `%E5` 这样的写法。按字节看，百分号后面跟着别的文字也不会从字的中间切开。
pub(in super::super) fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let digit = |at: usize| {
        let digit = char::from(*bytes.get(at)?).to_digit(16)?;
        u8::try_from(digit).ok()
    };
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let escaped = digit(index + 1).zip(digit(index + 2));
        if let (b'%', Some((high, low))) = (bytes[index], escaped) {
            output.push(high * 16 + low);
            index += 3;
            continue;
        }
        output.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&output).to_string()
}

/// 一段名字里 Windows 不许用的字换成下划线，空的用 `fallback`。
pub(in super::super) fn sanitize_segment(value: &str, fallback: &str) -> String {
    let replaced = replace_forbidden(value);
    let mut sanitized = replaced
        .trim()
        .trim_end_matches('.')
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if sanitized.is_empty() {
        sanitized = fallback.to_string();
    }
    if is_internal_repository_dir(&sanitized) || is_reserved_device_name(&sanitized) {
        sanitized = format!("_{sanitized}");
    }
    sanitized
}

/// 文件名，扩展名另算。
pub(in super::super) fn sanitize_filename(filename: &str, fallback: &str) -> String {
    let (stem, extension) = split_extension(filename, false);
    let (other_stem, other_extension) = split_extension(fallback, false);
    let extension = match extension {
        "" | "." => other_extension.to_string(),
        extension => replace_forbidden(extension).trim_end().to_string(),
    };
    format!("{}{extension}", sanitize_segment(stem, other_stem))
}

fn replace_forbidden(value: &str) -> String {
    value.replace(is_forbidden_name_char, "_")
}
