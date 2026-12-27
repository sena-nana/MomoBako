//! 收进来的东西叫什么：不能用的字换掉，重名的加序号。

use super::*;

const WINDOWS_RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];
/// 文件名最多多少字节，给序号留了余地。
const MAX_NAME_BYTES: usize = 230;

/// 来源给的名字能用就原样用，不能用的把不行的字换掉。
pub(super) fn usable(name: &str) -> String {
    let plain = !name.contains(|ch: char| ch.is_control() || "<>:\"|?*".contains(ch))
        && !name.ends_with('.')
        && name.len() <= MAX_NAME_BYTES;
    match validate_new_entry_name(name) {
        Ok(name) if plain => name,
        _ => shorten(&sanitize_filename(name, "未命名")),
    }
}

/// 太长的截掉名字的后半截，扩展名留着。
fn shorten(name: &str) -> String {
    let (stem, extension) = split_extension(name, false);
    if name.len() <= MAX_NAME_BYTES || extension.len() > 32 {
        return cut(name, MAX_NAME_BYTES).to_string();
    }
    format!("{}{extension}", cut(stem, MAX_NAME_BYTES - extension.len()))
}

/// 最多留这么多字节，不切断一个字。
fn cut(text: &str, bytes: usize) -> &str {
    let mut end = text.len().min(bytes);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// 名字和扩展名，扩展名带着点。文件夹不分。
fn split_extension(name: &str, is_folder: bool) -> (&str, &str) {
    match name.rfind('.').filter(|at| *at > 0 && !is_folder) {
        Some(at) => name.split_at(at),
        None => (name, ""),
    }
}

/// 重名时加了序号的名字：`a (2).png`，文件夹是 `深 (2)`。
pub(super) fn numbered(name: &str, is_folder: bool, number: usize) -> String {
    let (stem, extension) = split_extension(name, is_folder);
    format!("{stem} ({number}){extension}")
}

/// 已经有主的位置：磁盘上的，和这一批里前面几件定下的。不分大小写，Windows 上才不会撞。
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
                    .map(|entry| operation::folded(&entry.file_name().to_string_lossy()))
                    .collect()
            });
        let numbered = (2..).map(|number| numbered(name, is_folder, number));
        let name = std::iter::once(name.to_string())
            .chain(numbered)
            .find(|name| !taken.contains(&operation::folded(name)))
            .unwrap_or_else(|| name.to_string());
        taken.insert(operation::folded(&name));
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

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let hex = bytes
            .get(index + 1..index + 3)
            .filter(|_| bytes[index] == b'%');
        let decoded = hex
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        output.push(decoded.unwrap_or(bytes[index]));
        index += if decoded.is_some() { 3 } else { 1 };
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
    if is_internal_repository_dir(&sanitized)
        || WINDOWS_RESERVED_NAMES.contains(&sanitized.to_ascii_uppercase().as_str())
    {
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
    let forbidden = |ch: char| ch.is_control() || "<>:\"/\\|?*".contains(ch);
    value
        .chars()
        .map(|ch| if forbidden(ch) { '_' } else { ch })
        .collect()
}
