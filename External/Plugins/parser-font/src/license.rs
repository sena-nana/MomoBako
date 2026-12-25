//! 授权归成短名。字体里写的常是整段协议，归成短名才能筛选。

use ttf_parser::{name_id, Face, Tag};

use crate::{charset::u16_at, names};

/// 认不出来的授权只留开头这么多字。
const LICENSE_CHARS: usize = 80;
const RESTRICTED: &str = "限制嵌入";

/// 短名和认它的字眼，都是小写。先认写得具体的：Vera 的协议里也有 MIT 的话，LGPL 里也有 GPL 的全称。
const KNOWN: &[(&str, &[&str])] = &[
    (
        "OFL",
        &[
            "open font license",
            "sil.org/ofl",
            "openfontlicense",
            "ofl.txt",
        ],
    ),
    (
        "Apache 2.0",
        &["apache license", "apache.org/licenses", "apache 2"],
    ),
    ("Ubuntu", &["ubuntu font licen"]),
    ("AGPL", &["affero general public"]),
    (
        "LGPL",
        &["lesser general public", "library general public", "lgpl"],
    ),
    (
        "GPL",
        &[
            "general public licen",
            "gnu.org/licenses/gpl",
            "gnu gpl",
            "gpl",
        ],
    ),
    ("CC0", &["publicdomain/zero", "cc0"]),
    // DejaVu 在 Vera 的协议后面写着自己改的部分属于公有领域。
    ("Bitstream Vera", &["bitstream vera"]),
    ("公有领域", &["public domain"]),
    ("IPA", &["ipa font license", "ipa_font_license"]),
    ("Arphic", &["arphic public license"]),
    ("GUST", &["gust font licen"]),
    ("MPL", &["mozilla public licen"]),
    (
        "MIT",
        &[
            "mit license",
            "mit-license",
            "permission is hereby granted, free of charge",
        ],
    ),
];

/// 授权短名；限制嵌入的写在后面，比如「某某公司，限制嵌入」。开源协议本身就允许嵌入，不另外写。
pub fn license(face: &Face) -> Option<String> {
    let written = [
        name_id::LICENSE,
        name_id::LICENSE_URL,
        name_id::COPYRIGHT_NOTICE,
    ];
    let texts = written.map(|id| names::whole(face, id).unwrap_or_default());
    if let Some(short) = texts.iter().find_map(|text| known(text)) {
        return Some(short);
    }
    // 版权声明只用来认协议，它本身不是授权。
    let shown = texts[..2].iter().find(|text| !text.is_empty());
    let shown = shown.map(|text| names::shorten(text, LICENSE_CHARS));
    match (shown, restricted(face)) {
        (Some(text), true) => Some(format!("{text}，{RESTRICTED}")),
        (None, true) => Some(RESTRICTED.into()),
        (text, false) => text,
    }
}

fn known(text: &str) -> Option<String> {
    let text = text.to_ascii_lowercase();
    if let Some((_, rest)) = text.split_once("creativecommons.org/licenses/") {
        let kind = rest.split('/').next().unwrap_or_default();
        let plain = |c: char| c.is_ascii_lowercase() || c == '-';
        if !kind.is_empty() && kind.len() <= 8 && kind.chars().all(plain) {
            return Some(format!("CC {}", kind.to_ascii_uppercase()));
        }
    }
    let found = KNOWN
        .iter()
        .find(|(_, signs)| signs.iter().any(|sign| text.contains(sign)));
    found.map(|(short, _)| (*short).to_string())
}

/// `OS/2` 表的 `fsType`：只有第 1 位的是「没有许可就不能嵌入」，另写着能预览或能编辑的以宽的为准。
fn restricted(face: &Face) -> bool {
    const LICENSE_NEEDED: u16 = 0x0002;
    const USAGE: u16 = 0x000E;
    let os2 = face.raw_face().table(Tag::from_bytes(b"OS/2"));
    let embedding = os2.and_then(|table| u16_at(table, 8));
    embedding.is_some_and(|bits| bits & USAGE == LICENSE_NEEDED)
}

#[cfg(test)]
mod tests {
    use super::known;

    #[test]
    fn licenses_get_short_names() {
        for (text, short) in [
            (
                "This Font Software is licensed under the SIL Open Font License, Version 1.1.",
                Some("OFL"),
            ),
            ("http://scripts.sil.org/OFL", Some("OFL")),
            (
                "Licensed under the Apache License, Version 2.0",
                Some("Apache 2.0"),
            ),
            ("GNU Lesser General Public License", Some("LGPL")),
            (
                "Distributed under the GNU General Public License v3",
                Some("GPL"),
            ),
            (
                "https://creativecommons.org/licenses/by-nd/4.0/",
                Some("CC BY-ND"),
            ),
            (
                "Permission is hereby granted, free of charge, … Bitstream Vera …",
                Some("Bitstream Vera"),
            ),
            ("仅供个人使用，商用请联系我们", None),
        ] {
            assert_eq!(known(text).as_deref(), short, "{text}");
        }
    }
}
