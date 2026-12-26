//! 认出一个 Windows 程序是用什么打包的安装程序。只看各打包工具自己留下的记号。

use super::pe::{Id, Pe};
use super::pe_version::Info;
use crate::naming;
use crate::source::find;

/// 在文件头和接在后面的部分各看这么多。
const HEAD: usize = 1024 * 1024;
/// 自解压包的记号就在接上去的那段开头。
const NEAR: usize = 64 * 1024;

pub const NSIS: &str = "NSIS 安装包";
pub const INNO: &str = "Inno Setup 安装包";
const PLAIN: &str = "安装程序";

/// 是哪种安装程序；不是安装程序的没有。
pub fn kind(pe: &Pe, info: &Info, stem: &str) -> Option<&'static str> {
    let section = |name: &str| pe.sections.iter().any(|section| section.name == name);
    if section(".wixburn") {
        return Some("WiX 安装包");
    }
    // Inno 的偏移表是固定编号的资源。
    if info.mentions("Inno Setup") || (pe.has_data_resource(11111) && section(".itext")) {
        return Some(INNO);
    }
    let overlay = pe.source.read_some(pe.overlay(), HEAD).unwrap_or_default();
    if section(".ndata") || find(&overlay, b"NullsoftInst").is_some() {
        return Some(NSIS);
    }
    let near = &overlay[..overlay.len().min(NEAR)];
    if info.mentions("InstallShield") || find(near, b"InstallShield").is_some() {
        return Some("InstallShield 安装包");
    }
    let tail = pe.source.len().saturating_sub(4096);
    let tail = pe.source.read_some(tail, 4096).unwrap_or_default();
    if find(&tail, b"ADVINSTSFX").is_some() {
        return Some("Advanced Installer 安装包");
    }
    let head = pe.source.read_some(0, HEAD).unwrap_or_default();
    // Squirrel 把整个包放在自己起名的资源里，程序里写着解到哪个临时文件夹。
    let own_data = pe.resource_types().contains(&Id::Name("DATA".into()));
    if own_data && find(&head, &wide("SquirrelTemp")).is_some() {
        return Some("Squirrel 安装包");
    }
    if find(&head, b"Velopack").is_some() || find(&head, &wide("Velopack")).is_some() {
        return Some("Velopack 安装包");
    }
    if near.starts_with(b"7z\xBC\xAF\x27\x1C") || find(near, b";!@Install@!UTF-8!").is_some() {
        return Some("7-Zip 自解压包");
    }
    if find(near, b"Rar!\x1A\x07").is_some() {
        return Some("WinRAR 自解压包");
    }
    named(info, stem).then_some(PLAIN)
}

/// 文件名或描述里说了自己是安装程序。
fn named(info: &Info, stem: &str) -> bool {
    let stem = naming::key(stem);
    let description = naming::key(info.get("FileDescription").unwrap_or_default());
    ["setup", "installer", "安装程序", "安装包"]
        .iter()
        .any(|word| stem.starts_with(word) || stem.ends_with(word) || description.ends_with(word))
}

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}
