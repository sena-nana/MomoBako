//! 字体解析器：读字族、样式、字重、文字系统、字形数、版本、厂商和授权，按路径交回元数据候选。
//!
//! 字体集合（TTC）只读第一款。WOFF 是压缩过的网页字体，这里不认。

use std::path::Path;

use momobako_mutsuki_plugin_sdk::{
    candidates::{candidates_batch, put_list, put_number, put_text},
    export_mutsuki_momobako_plugin, PluginCallEnvelope,
};
use serde_json::{Map, Value};
use ttf_parser::{name_id, Face};

/// 候选的来源名。同一来源再读一次会换掉上一次的候选。
const SOURCE: &str = "字体信息";
/// 授权写在字体里常是整篇协议，只留开头这么多字。
const LICENSE_CHARS: usize = 200;
/// 字体要整个读进内存，再大的不读。最大的中日韩字体集合也只有一百多 MB。
const MAX_FONT_BYTES: u64 = 256 * 1024 * 1024;

/// 文字系统和用来判断的字：全都有字形才算支持。
const SCRIPTS: &[(&str, &str)] = &[
    ("拉丁文", "AZaz"),
    ("简体中文", "这们说"),
    ("繁体中文", "這們說"),
    ("日文假名", "あんアン"),
    ("韩文", "가한글"),
    ("西里尔文", "АЯая"),
    ("希腊文", "ΑΩαω"),
    ("阿拉伯文", "ابن"),
    ("希伯来文", "אבת"),
    ("泰文", "กขฮ"),
    ("天城文", "अकह"),
];

export_mutsuki_momobako_plugin!(
    "momobako.parser.font",
    "0.1.0",
    protocols = ["metadata.candidates.batch"],
    requires = [],
    permissions = ["readRepository", "readMetadata", "writeCandidates"],
    handle_call
);

fn handle_call(request: PluginCallEnvelope) -> Result<Value, String> {
    candidates_batch(request, SOURCE, read_fields)
}

fn read_fields(path: &Path) -> Result<Map<String, Value>, String> {
    let size = std::fs::metadata(path).map_err(|error| format!("读不出文件（{error}）"))?;
    if size.len() > MAX_FONT_BYTES {
        return Err("字体文件太大".into());
    }
    let data = std::fs::read(path).map_err(|error| format!("读不出文件（{error}）"))?;
    let face = Face::parse(&data, 0).map_err(|error| format!("不是能识别的字体文件（{error}）"))?;
    let mut fields = Map::new();
    let names = [
        ("family", [name_id::TYPOGRAPHIC_FAMILY, name_id::FAMILY]),
        (
            "style",
            [name_id::TYPOGRAPHIC_SUBFAMILY, name_id::SUBFAMILY],
        ),
        ("foundry", [name_id::MANUFACTURER; 2]),
    ];
    for (key, ids) in names {
        if let Some(value) = ids.iter().find_map(|id| name(&face, *id)) {
            put_text(&mut fields, key, &value);
        }
    }
    if let Some(version) = name(&face, name_id::VERSION) {
        put_text(&mut fields, "version", version_number(&version));
    }
    if let Some(license) = name(&face, name_id::LICENSE) {
        let license = license.split_whitespace().collect::<Vec<_>>().join(" ");
        let short = license.chars().take(LICENSE_CHARS).collect::<String>();
        put_text(&mut fields, "license", &short);
    }
    let weight = u64::from(face.weight().to_number());
    put_number(&mut fields, "weight", Some(weight));
    let glyphs = u64::from(face.number_of_glyphs());
    put_number(&mut fields, "glyphCoverage", Some(glyphs));
    let supported = SCRIPTS
        .iter()
        .filter(|(_, sample)| sample.chars().all(|c| face.glyph_index(c).is_some()))
        .map(|(script, _)| (*script).to_string());
    put_list(&mut fields, "scripts", supported);
    Ok(fields)
}

/// 一个名字条目，先中文、再英文、再随便哪种语言。只看写成 Unicode 的条目。
fn name(face: &Face, id: u16) -> Option<String> {
    const CHINESE: u16 = 0x04;
    const ENGLISH: u16 = 0x09;
    face.names()
        .into_iter()
        .filter(|name| name.name_id == id && name.is_unicode())
        .filter_map(|name| {
            let text = name.to_string().filter(|text| !text.trim().is_empty())?;
            // Windows 语言号的低 10 位是语言，高位是地区。
            let rank = match name.language_id & 0x3FF {
                CHINESE => 0,
                ENGLISH => 1,
                _ => 2,
            };
            Some((rank, text))
        })
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, text)| text)
}

/// `Version 2.004;hotconv 1.0` 只留 `2.004`。
fn version_number(raw: &str) -> &str {
    let raw = raw.split(';').next().unwrap_or(raw).trim();
    let prefix = raw.get(..7).filter(|p| p.eq_ignore_ascii_case("version"));
    prefix.map_or(raw, |prefix| raw[prefix.len()..].trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    use momobako_mutsuki_plugin_sdk::candidates::batch_request;

    /// 按 `(语言号, 名字号, 文字)` 拼一款最小的字体：没有字形映射，只有必要的表。
    fn font(names: &[(u16, u16, &str)]) -> Vec<u8> {
        let mut head = vec![0_u8; 54];
        head[18..20].copy_from_slice(&1000_u16.to_be_bytes());
        let mut hhea = vec![0_u8; 36];
        hhea[35] = 1;
        let maxp = [&0x0000_5000_u32.to_be_bytes()[..], &7_u16.to_be_bytes()].concat();
        let mut os2 = vec![0_u8; 78];
        os2[4..6].copy_from_slice(&700_u16.to_be_bytes());
        let (mut records, mut strings) = (Vec::new(), Vec::new());
        for (language, id, text) in names {
            let bytes = text.encode_utf16().flat_map(u16::to_be_bytes);
            let bytes = bytes.collect::<Vec<_>>();
            for value in [
                3,
                1,
                *language,
                *id,
                bytes.len() as u16,
                strings.len() as u16,
            ] {
                records.extend(value.to_be_bytes());
            }
            strings.extend(bytes);
        }
        let start = 6 + records.len() as u16;
        let mut name = [0, names.len() as u16, start]
            .map(u16::to_be_bytes)
            .concat();
        name.extend(records);
        name.extend(strings);

        let tables: [(&[u8; 4], Vec<u8>); 5] = [
            (b"OS/2", os2),
            (b"head", head),
            (b"hhea", hhea),
            (b"maxp", maxp),
            (b"name", name),
        ];
        let mut font = 0x0001_0000_u32.to_be_bytes().to_vec();
        for value in [tables.len() as u16, 0, 0, 0] {
            font.extend(value.to_be_bytes());
        }
        let mut offset = font.len() + tables.len() * 16;
        for (tag, table) in &tables {
            font.extend(*tag);
            for value in [0, offset as u32, table.len() as u32] {
                font.extend(value.to_be_bytes());
            }
            offset += table.len().next_multiple_of(4);
        }
        for (_, mut table) in tables {
            table.resize(table.len().next_multiple_of(4), 0);
            font.extend(table);
        }
        font
    }

    /// 名字先取中文，排版字族优先于旧字族；坏文件只记自己的错误。
    #[test]
    fn reads_names_and_weight() {
        let root = std::env::temp_dir().join(format!("momobako-font-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("temp dir");
        let (good, bad) = (root.join("a.ttf"), root.join("b.otf"));
        let names = [
            (0x409, name_id::FAMILY, "Old Family"),
            (0x409, name_id::TYPOGRAPHIC_FAMILY, "Test Sans"),
            (0x804, name_id::TYPOGRAPHIC_FAMILY, "测试黑体"),
            (0x409, name_id::SUBFAMILY, "Bold"),
            (0x409, name_id::VERSION, "Version 2.004;hotconv 1.0"),
        ];
        std::fs::write(&good, font(&names)).expect("font");
        std::fs::write(&bad, b"not a font").expect("bad file");
        let request = batch_request([("a.ttf", good.as_path()), ("b.otf", bad.as_path())]);
        let answer = handle_call(request).expect("batch");
        assert_eq!(
            answer["candidatesByPath"]["a.ttf"]["fields"],
            serde_json::json!({
                "family": "测试黑体", "style": "Bold", "weight": 700,
                "glyphCoverage": 7, "version": "2.004",
            })
        );
        assert!(answer["errorsByPath"]["b.otf"].is_string());
        let _ = std::fs::remove_dir_all(root);
    }
}
