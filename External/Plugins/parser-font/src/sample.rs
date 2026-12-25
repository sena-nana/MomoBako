//! 选样张：看字体收了哪些字，挑一句它真能画的话。

use ttf_parser::Face;

use crate::{
    blocks::{self, Set},
    charset::{u16_at, u32_at, Charset},
    glyph, names,
};

/// 一种文字：在元数据里叫什么、收了哪几个字才算支持、大字写什么、样张写什么。
struct Script {
    label: &'static str,
    probe: &'static str,
    big: &'static str,
    text: &'static str,
}

const fn script(
    label: &'static str,
    probe: &'static str,
    big: &'static str,
    text: &'static str,
) -> Script {
    Script {
        label,
        probe,
        big,
        text,
    }
}

/// 支持几种文字时取靠前的。中日韩字体都收着拉丁字母，所以排在前面；日文和韩文的写法不同，
/// 用各自才有的字分开。大字不连写也不成词，阿拉伯文这类要连写的只写一个字母。
const SCRIPTS: &[Script] = &[
    script("简体中文", "这们说", "永字", "海边的灯塔又亮了"),
    script("日文假名", "あんアン", "あ永", "海辺の灯台がまた光った"),
    script("韩文", "가한글", "가나", "바닷가 등대가 다시 켜졌다"),
    script("繁体中文", "這們說", "永字", "海邊的燈塔又亮了"),
    script("拉丁文", "AZaz", "Aa", "The lighthouse is lit again"),
    script("西里尔文", "АЯая", "Яя", "Маяк снова горит"),
    script("希腊文", "ΑΩαω", "Ωω", "Ο φάρος άναψε πάλι"),
    script("阿拉伯文", "ابن", "ع", "المنارة تضيء من جديد"),
    script("希伯来文", "אבת", "בא", "המגדלור דולק שוב"),
    script("泰文", "กขฮ", "กข", "ประภาคารสว่างอีกครั้ง"),
    script("天城文", "अकह", "अ", "दीपस्तंभ फिर जल उठा"),
];

/// 彩色表情字体的样张。
const EMOJI: Script = script("表情", "😀", "😀🐱", "😀🐱🌈🍉🚀🎉");

/// 从收的字里挑时最多挑这么多个，最多试这么多个。
const PICKED: usize = 8;
const TRIED: usize = 64;
const MAX_RANGES: usize = 60_000;

/// 样张：缩略图上的大字，和给宿主的一句话。
#[derive(Debug, Default)]
pub struct Sample {
    pub big: Vec<char>,
    pub text: String,
}

/// 支持的文字，一种一个名字。
pub fn scripts(charset: &Charset) -> impl Iterator<Item = String> + '_ {
    let supported = SCRIPTS.iter().filter(|s| charset.has_all(s.probe));
    supported.map(|script| script.label.to_string())
}

/// 先试各种文字现成的句子，都写不出来（图标字体、只切了一小片的网页字体）就从收的字里挑。
///
/// 收了的字也可能是空白的，图标字体的字母常这样，所以每个字都要看有没有东西可画。什么都画不出时为空。
pub fn pick(face: &Face, charset: &Charset) -> Sample {
    let colored = glyph::is_colored(face).then_some(&EMOJI);
    let own = own_script(face);
    let order = colored
        .into_iter()
        .chain(SCRIPTS.iter().filter(|script| Some(script.label) == own))
        .chain(SCRIPTS)
        .chain([&EMOJI]);
    let draws = |c: char| c.is_whitespace() || glyph::draws(face, c);
    for script in order {
        if charset.has_all(script.text) && script.text.chars().all(draws) {
            let big = script.big.chars().filter(|c| glyph::draws(face, *c));
            let mut big = big.collect::<Vec<_>>();
            if big.is_empty() {
                big = script.text.chars().take(2).collect();
            }
            let text = script.text.to_string();
            return Sample { big, text };
        }
    }
    let picked = spread(face, charset);
    Sample {
        big: picked.iter().copied().take(2).collect(),
        text: picked.into_iter().collect(),
    }
}

/// 从收得最多的那一组里隔开挑几个画得出来的。标点和拉丁字母几乎每款都带着，别的都没有才用它们。
fn spread(face: &Face, charset: &Charset) -> Vec<char> {
    let mut sets = {
        let mut budget = MAX_RANGES;
        blocks::group(charset, &mut budget)
    };
    sets.sort_by_key(|set| {
        let common = matches!(set.set, Some(Set::Marks | Set::Latin));
        (common, std::cmp::Reverse(set.count()))
    });
    let mut drawn = sets.iter().map(|set| {
        let step = (set.count() as usize).div_ceil(TRIED).max(1);
        let tried = set.chars().step_by(step);
        tried.filter(|c| glyph::draws(face, *c)).collect::<Vec<_>>()
    });
    let drawn = drawn.find(|drawn| !drawn.is_empty()).unwrap_or_default();
    let step = (drawn.len() / PICKED).max(1);
    drawn.into_iter().step_by(step).take(PICKED).collect()
}

/// 中日韩的字都收全了的字体，字形照哪个地方的写法。先看族名末尾的地区，再看 `OS/2` 表只标了哪一种编码。
fn own_script(face: &Face) -> Option<&'static str> {
    let family = names::host_family(face).unwrap_or_default();
    let named = family.split_whitespace().rev().find_map(|word| match word {
        "SC" | "CN" | "GB" => Some("简体中文"),
        "TC" | "TW" | "HK" => Some("繁体中文"),
        "JP" | "J" => Some("日文假名"),
        "KR" | "K" => Some("韩文"),
        _ => None,
    });
    let marked = || {
        let os2 = face
            .raw_face()
            .table(ttf_parser::Tag::from_bytes(b"OS/2"))?;
        let pages = u32_at(os2, 78).filter(|_| u16_at(os2, 0).is_some_and(|v| v > 0))?;
        match pages >> 17 & 0b1111 {
            0b0001 => Some("日文假名"),
            0b0010 => Some("简体中文"),
            0b0100 => Some("韩文"),
            0b1000 => Some("繁体中文"),
            _ => None,
        }
    };
    named.or_else(marked)
}
