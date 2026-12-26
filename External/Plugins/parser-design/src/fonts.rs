//! 由文件里写的字体名（多半是 PostScript 名）猜出字族和字重，宿主拿字族去字体库里找。

use crate::document::Font;

/// 拆不对的常见字体，照字体文件里的英文字族名写。
const KNOWN: &[(&str, &str)] = &[
    ("ArialMT", "Arial"),
    ("CourierNewPSMT", "Courier New"),
    ("DINPro", "DINPro"),
    ("MicrosoftJhengHei", "Microsoft JhengHei"),
    ("MicrosoftYaHei", "Microsoft YaHei"),
    ("MicrosoftYaHeiUI", "Microsoft YaHei UI"),
    ("MyriadPro", "Myriad Pro"),
    ("PingFangHK", "PingFang HK"),
    ("PingFangSC", "PingFang SC"),
    ("PingFangTC", "PingFang TC"),
    ("SFProDisplay", "SF Pro Display"),
    ("SFProText", "SF Pro Text"),
    ("STHeitiSC", "Heiti SC"),
    ("SimHei", "SimHei"),
    ("SimSun", "SimSun"),
    ("NSimSun", "NSimSun"),
    ("TimesNewRomanPS", "Times New Roman"),
    ("TimesNewRomanPSMT", "Times New Roman"),
    ("YouYuan", "YouYuan"),
];

/// Photoshop 自己用来占位的字体，不算用到。
const INTERNAL: &[&str] = &["AdobeInvisFont", "AdobeBlank", "AdobeNotDef"];

/// 只有一个名字时。没有名字或是占位字体的是 `None`。
pub fn from_name(name: &str) -> Option<Font> {
    let name = name.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    if name.is_empty() || INTERNAL.contains(&name) {
        return None;
    }
    let (family, style) = match name.split_once(['-', ',']) {
        Some((family, style)) if !family.is_empty() && !style.is_empty() => (family, Some(style)),
        _ => (name, None),
    };
    let known = KNOWN.iter().find(|(from, _)| *from == family);
    let family = match known {
        Some((_, family)) => (*family).to_string(),
        None if family.contains(' ') => family.to_string(),
        None => spaced(family),
    };
    let style = style.map(|style| match style {
        "BoldMT" | "BoldItalicMT" | "ItalicMT" => spaced(style.trim_end_matches("MT")),
        _ => spaced(style),
    });
    Some(Font {
        name: name.to_string(),
        family,
        style,
    })
}

/// 文件里另外写着字族时用写着的。
pub fn with_family(name: &str, family: &str, style: &str) -> Option<Font> {
    let mut font = from_name(if name.trim().is_empty() { family } else { name })?;
    if !family.trim().is_empty() {
        font.family = family.trim().to_string();
    }
    if !style.trim().is_empty() {
        font.style = Some(style.trim().to_string());
    }
    Some(font)
}

/// `SourceHanSansCN` 拆成 `Source Han Sans CN`：小写后面的大写前、几个大写接小写时最后那个大写前断开。
fn spaced(name: &str) -> String {
    let letters = name.chars().collect::<Vec<_>>();
    let mut text = String::new();
    for (at, letter) in letters.iter().enumerate() {
        let before = at.checked_sub(1).map(|at| letters[at]);
        let after = letters.get(at + 1);
        let starts = letter.is_uppercase()
            && before.is_some_and(|before| {
                before.is_lowercase()
                    || (before.is_uppercase() && after.is_some_and(|after| after.is_lowercase()))
            });
        if starts {
            text.push(' ');
        }
        text.push(if *letter == '_' { ' ' } else { *letter });
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn families_are_read_from_postscript_names() {
        let read = |name: &str| {
            let font = from_name(name).expect("font");
            (font.family, font.style.unwrap_or_default())
        };
        let pair = |family: &str, style: &str| (family.to_string(), style.to_string());
        assert_eq!(
            read("SourceHanSansCN-Bold"),
            pair("Source Han Sans CN", "Bold")
        );
        assert_eq!(read("Arial-BoldMT"), pair("Arial", "Bold"));
        assert_eq!(read("ArialMT"), pair("Arial", ""));
        assert_eq!(read("MicrosoftYaHei-Bold"), pair("Microsoft YaHei", "Bold"));
        assert_eq!(
            read("HelveticaNeue-CondensedBlack"),
            pair("Helvetica Neue", "Condensed Black")
        );
        assert_eq!(read("思源黑体"), pair("思源黑体", ""));
        assert_eq!(from_name("AdobeInvisFont"), None);
        assert_eq!(from_name(" \0"), None);
    }
}
