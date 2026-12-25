//! 给没有名字的字体补上名字。
//!
//! 网页字体和从文档里拆出来的字体常把名字删掉省地方，宿主的字体库却不收没有名字的。补一张只有族名和
//! PostScript 名的 `name` 表，别的表原样搬过去，另写一份交给宿主。

use ttf_parser::{name_id, Tag};

use crate::{names, source::FontFile};

const NAME: Tag = Tag::from_bytes(b"name");

/// 宿主认得的、集合、坏得读不出来的都原样交回。
pub fn with_names(file: FontFile, family: &str) -> FontFile {
    match renamed(&file, family) {
        Some(bytes) => FontFile::from_unpacked(bytes),
        None => file,
    }
}

fn renamed(file: &FontFile, family: &str) -> Option<Vec<u8>> {
    let face = file.face(0).ok()?;
    if file.faces() > 1 || file.starts_with(b"ttcf") || names::host_family(&face).is_some() {
        return None;
    }
    let raw = face.raw_face();
    let kept = raw.table_records.into_iter().filter(|r| r.tag != NAME);
    let mut tables = kept
        .filter_map(|record| Some((record.tag, record.check_sum, raw.table(record.tag)?)))
        .collect::<Vec<_>>();
    let names = name_table(family);
    tables.push((NAME, 0, &names));
    tables.sort_by_key(|(tag, ..)| *tag);

    let mut font = file[..4].to_vec();
    let count = tables.len() as u16;
    let power = count.ilog2() as u16;
    let range = 16 << power;
    for value in [count, range, power, count * 16 - range] {
        font.extend(value.to_be_bytes());
    }
    let mut offset = font.len() + tables.len() * 16;
    for (tag, sum, table) in &tables {
        let place = [tag.0, *sum, offset as u32, table.len() as u32];
        font.extend(place.map(u32::to_be_bytes).concat());
        offset += table.len().next_multiple_of(4);
    }
    for (_, _, table) in tables {
        font.extend(table);
        font.resize(font.len().next_multiple_of(4), 0);
    }
    Some(font)
}

/// 只有英文族名和 PostScript 名的 `name` 表。PostScript 名里不能有空格和括号，也不能超出 ASCII。
fn name_table(family: &str) -> Vec<u8> {
    let family = names::shorten(family, 60);
    let plain = |c: &char| c.is_ascii_alphanumeric() || *c == '-';
    let mut script = family.chars().filter(plain).collect::<String>();
    if script.is_empty() {
        script = "Unnamed".into();
    }
    let (mut records, mut strings) = (Vec::<u16>::new(), Vec::new());
    for (id, text) in [
        (name_id::FAMILY, &family),
        (name_id::POST_SCRIPT_NAME, &script),
    ] {
        let start = strings.len() as u16;
        strings.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
        let length = strings.len() as u16 - start;
        records.extend([3, 1, 0x409, id, length, start]);
    }
    let header = [0, 2, 6 + records.len() as u16 * 2];
    let numbers = header.into_iter().chain(records);
    let mut table = numbers.flat_map(u16::to_be_bytes).collect::<Vec<_>>();
    table.extend(strings);
    table
}
