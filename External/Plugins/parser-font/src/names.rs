//! 字体里写的名字：给人看的、宿主字体库认的，和版本号。

use ttf_parser::{name::Name, name_id, Face, Language, PlatformId};

/// 名字最多看这么多条，正常的字体不过几百条。
const MAX_RECORDS: usize = 4096;
/// 一个名字最多留这么多字。
const NAME_CHARS: usize = 120;

fn records<'a>(face: &Face<'a>, id: u16) -> impl Iterator<Item = Name<'a>> {
    let names = face.names().into_iter().take(MAX_RECORDS);
    names.filter(move |name| name.name_id == id)
}

/// 一条名字的文字。没有 Unicode 名字的老字体只有 Mac Roman 编码的。
fn decode(name: &Name) -> Option<String> {
    let mac = name.platform_id == PlatformId::Macintosh && name.encoding_id == 0;
    match (name.is_unicode(), mac) {
        (true, _) => name.to_string(),
        (_, true) => Some(encoding_rs::MACINTOSH.decode(name.name).0.into_owned()),
        _ => None,
    }
}

/// 一个名字条目，给人看的长短。
pub fn text(face: &Face, id: u16) -> Option<String> {
    whole(face, id).map(|text| shorten(&text, NAME_CHARS))
}

/// 一个名字条目的全文：先简体中文、别的中文，再英文，再随便哪种语言，最后是 Mac Roman 的。
pub fn whole(face: &Face, id: u16) -> Option<String> {
    const SIMPLIFIED: u16 = 0x804;
    const CHINESE: u16 = 0x04;
    const ENGLISH: u16 = 0x09;
    records(face, id)
        .filter_map(|name| {
            // Windows 语言号的低 10 位是语言，高位是地区。
            let rank = match (name.platform_id, name.language_id) {
                (PlatformId::Macintosh, _) => 4,
                (PlatformId::Windows, SIMPLIFIED) => 0,
                (PlatformId::Windows, id) if id & 0x3FF == CHINESE => 1,
                (PlatformId::Windows, id) if id & 0x3FF == ENGLISH => 2,
                _ => 3,
            };
            let text = decode(&name).filter(|text| !text.trim().is_empty())?;
            Some((rank, text))
        })
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, text)| text)
}

/// 排版用的名字优先：老程序用的字族名把每个字重拆成一族，归不到一起。
pub fn first_text(face: &Face, ids: &[u16]) -> Option<String> {
    ids.iter().find_map(|id| text(face, *id))
}

/// 样式名，比如「Bold」「粗体」。
pub fn style(face: &Face) -> Option<String> {
    first_text(face, &[name_id::TYPOGRAPHIC_SUBFAMILY, name_id::SUBFAMILY])
}

/// 宿主字体库（NanaUI 的 `nana-text`，底下是 `fontdb`）认这款字体用的族名；它不收的为空。
///
/// 照 `fontdb` 的 `parse_names` 取：排版字族优先于旧字族，美国英语的排第一个，没有才看 Mac Roman 的；
/// 没有 PostScript 名的字体它不收。
pub fn host_family(face: &Face) -> Option<String> {
    records(face, name_id::POST_SCRIPT_NAME).find_map(|name| decode(&name))?;
    [name_id::TYPOGRAPHIC_FAMILY, name_id::FAMILY]
        .into_iter()
        .find_map(|id| {
            let unicode = || {
                let names = records(face, id).filter(Name::is_unicode);
                names.filter_map(|name| Some((name.language(), decode(&name)?)))
            };
            let english =
                unicode().find(|(language, _)| *language == Language::English_UnitedStates);
            let mac = || {
                let mut names = records(face, id).filter(|name| !name.is_unicode());
                let text = names.find_map(|name| decode(&name))?;
                Some((Language::English_UnitedStates, text))
            };
            english.or_else(|| unicode().next()).or_else(mac)
        })
        .map(|(_, family)| family)
}

/// `Version 2.004;hotconv 1.0` 只留 `2.004`。
pub fn version(raw: &str) -> &str {
    let raw = raw.split(';').next().unwrap_or(raw).trim();
    let prefix = raw.get(..7).filter(|p| p.eq_ignore_ascii_case("version"));
    prefix.map_or(raw, |prefix| raw[prefix.len()..].trim())
}

/// 连续的空白算一个，太长的截短。
pub fn shorten(text: &str, most: usize) -> String {
    let text = text.trim_matches('\0');
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(most) {
        Some((end, _)) => format!("{}…", line[..end].trim_end()),
        None => line,
    }
}
