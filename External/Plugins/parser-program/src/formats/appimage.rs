//! AppImage：一个 Linux 程序，后面接着一份 SquashFS，里面有桌面文件和图标。

use std::path::Path;

use super::squashfs::Squash;
use crate::facts::{Facts, ARM, ARM64, BITS_32, BITS_64, LINUX};
use crate::source::{u16_le, u32_le, u64_le, Source};

/// 可执行文件头里写的机器类型。
pub fn machine(head: &[u8]) -> Option<&'static str> {
    if !head.starts_with(b"\x7FELF") {
        return None;
    }
    Some(match u16_le(head, 18)? {
        62 => BITS_64,
        3 => BITS_32,
        183 => ARM64,
        40 => ARM,
        _ => return None,
    })
}

/// 程序自己的部分到哪里为止：段表在最后面。
fn end_of_program(head: &[u8]) -> Option<u64> {
    let (table, size, count) = if *head.get(4)? == 2 {
        (u64_le(head, 40)?, u16_le(head, 58)?, u16_le(head, 60)?)
    } else {
        (
            u64::from(u32_le(head, 32)?),
            u16_le(head, 46)?,
            u16_le(head, 48)?,
        )
    };
    table.checked_add(u64::from(size) * u64::from(count))
}

pub fn read(path: &Path, icon: bool) -> Result<Facts, String> {
    let source = Source::open(path)?;
    let head = source.read_some(0, 64)?;
    if !head.starts_with(b"\x7FELF") {
        return Err("不是完整的 AppImage".into());
    }
    let mut facts = Facts {
        platform: Some(LINUX),
        architecture: machine(&head),
        installer: Some("AppImage"),
        ..Facts::default()
    };
    let inside = end_of_program(&head).ok_or("程序头不完整".to_string());
    // 里面读不了时，架构和文件名里的资料还能用。
    let read = inside
        .and_then(|at| Squash::open(&source, at))
        .and_then(|files| describe(&files, icon, &mut facts));
    if let Err(error) = read {
        eprintln!("appimage contents not read {}: {error}", path.display());
    }
    Ok(facts)
}

fn describe(files: &Squash, icon: bool, facts: &mut Facts) -> Result<(), String> {
    let items = files.list(files.root())?;
    let desktop = items.iter().find(|item| item.name.ends_with(".desktop"));
    let desktop = desktop.ok_or("里面没有桌面文件")?;
    let inode = files.find(&desktop.name).ok_or("桌面文件的链接是断的")?;
    let text = crate::text::decode(&files.file(inode)?);
    let get = |key: &str| {
        let own = text.split("\n[").next().unwrap_or_default();
        let mut pairs = own.lines().filter_map(|line| line.split_once('='));
        let found = pairs.find(|(name, _)| name.trim() == key)?.1.trim();
        (!found.is_empty()).then(|| found.to_string())
    };
    facts.title = get("Name");
    facts.version = get("X-AppImage-Version");
    if icon {
        // `.DirIcon` 是规定的位置，常常是个链接。
        let own = get("Icon").map(|name| format!("{name}.png"));
        let names = own.into_iter().chain([".DirIcon".to_string()]);
        facts.icon = names
            .filter_map(|name| files.file(files.find(&name)?).ok())
            .find_map(|bytes| crate::picture::from_bytes(&bytes));
    }
    Ok(())
}
