//! 字体收了哪些字：把 `cmap` 表里的映射读成排好序的码位段。
//!
//! 不用 ttf-parser 自己的遍历：它照着文件里写的范围一个一个数，坏文件写上几十亿个就数不完了。

use ttf_parser::{Face, GlyphId, PlatformId, Tag};

const LAST_CODE_POINT: u32 = 0x10_FFFF;
/// 映射表最多看这么多张，正常的字体不过十来张。
const MAX_SUBTABLES: u16 = 32;

/// 收的字，一段一段的，从小到大，互不相连。
#[derive(Debug, Default)]
pub struct Charset {
    ranges: Vec<(u32, u32)>,
}

/// 映射表按什么认字。
#[derive(Clone, Copy, PartialEq)]
enum Coding {
    /// 码位就是 Unicode；符号字体的码位在自定义区，也照原样算。
    Unicode,
    /// 只有老 Mac 编码的字体，认其中和 ASCII 一样的部分。
    MacRoman,
}

fn coding(platform: PlatformId, encoding: u16) -> Option<Coding> {
    match (platform, encoding) {
        (PlatformId::Unicode, _) | (PlatformId::Windows, 0 | 1 | 10) => Some(Coding::Unicode),
        (PlatformId::Macintosh, 0) => Some(Coding::MacRoman),
        _ => None,
    }
}

/// 一个字对应的字形，没有时为空。
pub fn glyph(face: &Face, c: char) -> Option<GlyphId> {
    let code = u32::from(c);
    let subtables = face.tables().cmap?.subtables;
    (0..subtables.len().min(MAX_SUBTABLES))
        .filter_map(|index| subtables.get(index))
        .filter(|table| match coding(table.platform_id, table.encoding_id) {
            Some(Coding::Unicode) => true,
            Some(Coding::MacRoman) => (0x20..0x7F).contains(&code),
            None => false,
        })
        .filter_map(|table| table.glyph_index(code))
        .find(|glyph| (1..face.number_of_glyphs()).contains(&glyph.0))
}

impl Charset {
    pub fn read(face: &Face) -> Self {
        let mut ranges = Vec::new();
        for wanted in [Coding::Unicode, Coding::MacRoman] {
            collect(face, wanted, &mut ranges);
            if !ranges.is_empty() {
                break;
            }
        }
        Self::from_ranges(ranges)
    }

    /// 排好、合并，去掉控制符、代理区和不是字符的码位。
    pub fn from_ranges(mut ranges: Vec<(u32, u32)>) -> Self {
        const NOT_TEXT: [(u32, u32); 4] =
            [(0, 0x1F), (0x7F, 0x9F), (0xD800, 0xDFFF), (0xFFFE, 0xFFFF)];
        ranges.sort_unstable();
        let mut merged = Vec::<(u32, u32)>::new();
        for (mut first, last) in ranges {
            let last = last.min(LAST_CODE_POINT);
            if let Some((_, end)) = merged.last() {
                first = first.max(end + 1);
            }
            for (from, to) in NOT_TEXT {
                if first < from && last >= from {
                    push(&mut merged, first, from - 1);
                }
                if first <= to && last >= from {
                    first = to + 1;
                }
            }
            push(&mut merged, first, last);
        }
        Self { ranges: merged }
    }

    pub fn ranges(&self) -> &[(u32, u32)] {
        &self.ranges
    }

    pub fn has(&self, c: char) -> bool {
        let code = u32::from(c);
        let after = self.ranges.partition_point(|(first, _)| *first <= code);
        after > 0 && self.ranges[after - 1].1 >= code
    }

    /// 这些字是不是都收了，空白不算。
    pub fn has_all(&self, text: &str) -> bool {
        let mut chars = text.chars().filter(|c| !c.is_whitespace());
        chars.all(|c| self.has(c))
    }

    /// 收了多少个字。
    pub fn len(&self) -> u32 {
        let lengths = self.ranges.iter().map(|(first, last)| last - first + 1);
        lengths.sum()
    }
}

fn push(ranges: &mut Vec<(u32, u32)>, first: u32, last: u32) {
    if first > last {
        return;
    }
    match ranges.last_mut().filter(|range| range.1 + 1 == first) {
        Some(range) => range.1 = last,
        None => ranges.push((first, last)),
    }
}

/// 把用得上的映射表都读一遍。几张表常指着同一份数据，只读一次。
fn collect(face: &Face, wanted: Coding, ranges: &mut Vec<(u32, u32)>) {
    let (Some(cmap), Some(raw)) = (
        face.tables().cmap,
        face.raw_face().table(Tag::from_bytes(b"cmap")),
    ) else {
        return;
    };
    let glyphs = face.number_of_glyphs();
    let mut seen = Vec::new();
    for index in 0..cmap.subtables.len().min(MAX_SUBTABLES) {
        let offset = u32_at(raw, 8 + usize::from(index) * 8).unwrap_or(0) as usize;
        let Some(table) = cmap.subtables.get(index) else {
            continue;
        };
        if coding(table.platform_id, table.encoding_id) != Some(wanted) || seen.contains(&offset) {
            continue;
        }
        seen.push(offset);
        let data = raw.get(offset..).unwrap_or_default();
        let last = match (wanted, u16_at(data, 0)) {
            (_, Some(12)) => {
                grouped(data, glyphs, true, ranges);
                continue;
            }
            (_, Some(13)) => {
                grouped(data, glyphs, false, ranges);
                continue;
            }
            (Coding::MacRoman, _) => 0x7E,
            (_, Some(10)) => LAST_CODE_POINT,
            _ => 0xFFFF,
        };
        let first = if wanted == Coding::MacRoman { 0x20 } else { 0 };
        for code in first..=last {
            let glyph = table.glyph_index(code);
            if glyph.is_some_and(|glyph| (1..glyphs).contains(&glyph.0)) {
                push(ranges, code, code);
            }
        }
    }
}

/// 格式 12 和 13：一条记一段码位。规范要求从小到大，倒着写或重叠的部分不算，所以一共不会超过全部码位。
///
/// `counting` 时字形号跟着码位往上加（12），否则整段共用一个字形（13）。
fn grouped(data: &[u8], glyphs: u16, counting: bool, ranges: &mut Vec<(u32, u32)>) {
    let count = u32_at(data, 12).unwrap_or(0) as usize;
    let groups = data.get(16..).unwrap_or_default().chunks_exact(12);
    let mut next = 0;
    for group in groups.take(count) {
        let [Some(mut first), Some(mut last), Some(mut glyph)] =
            [0, 4, 8].map(|at| u32_at(group, at))
        else {
            break;
        };
        if counting {
            // 0 号字形是「没有这个字」，超出字形总数的画不出来。
            if glyph == 0 {
                (first, glyph) = (first.saturating_add(1), 1);
            }
            let room = u32::from(glyphs).saturating_sub(glyph);
            if room == 0 {
                continue;
            }
            last = last.min(first.saturating_add(room - 1));
        } else if glyph == 0 || glyph >= u32::from(glyphs) {
            continue;
        }
        let (first, last) = (first.max(next), last.min(LAST_CODE_POINT));
        if first <= last {
            push(ranges, first, last);
            next = last + 1;
        }
    }
}

pub fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes(bytes.try_into().ok()?))
}

pub fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes(bytes.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 重叠、相连的段合成一段，控制符和代理区去掉。
    #[test]
    fn ranges_are_merged_and_cleaned() {
        let charset = Charset::from_ranges(vec![
            (0x50, 0x60),
            (0x00, 0x45),
            (0x46, 0x55),
            (0xD000, 0xE001),
            (0xFFF0, 0xFFFFFF),
        ]);
        assert_eq!(
            charset.ranges(),
            [
                (0x20, 0x60),
                (0xD000, 0xD7FF),
                (0xE000, 0xE001),
                (0xFFF0, 0xFFFD),
                (0x10000, 0x10FFFF)
            ]
        );
        assert!(charset.has(' ') && charset.has('`') && !charset.has('a'));
    }

    /// 写着几十亿个字的坏表不会一个个数，也不会越过码位的上限。
    #[test]
    fn absurd_groups_are_bounded() {
        let mut data = [0_u8, 12].to_vec();
        data.extend([0; 10]);
        data.extend(3_u32.to_be_bytes());
        for value in [0_u32, u32::MAX, 1, 0, u32::MAX, 1, 0x20, 0x30, 9_999] {
            data.extend(value.to_be_bytes());
        }
        let mut ranges = Vec::new();
        grouped(&data, 100, true, &mut ranges);
        assert_eq!(ranges, [(0, 98)]);
        ranges.clear();
        grouped(&data, 100, false, &mut ranges);
        assert_eq!(ranges, [(0, LAST_CODE_POINT)]);
    }
}
