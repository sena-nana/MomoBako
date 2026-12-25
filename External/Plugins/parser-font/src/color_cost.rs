//! 画彩色字形以前先算一共要走多少层。
//!
//! `COLR` 第 1 版的图层可以引用别的图层，每一层都放大几百倍；中间有坏数据时解析库不回调画笔，画的时候
//! 数不到，只能先在表里算。

use std::collections::HashMap;

use ttf_parser::{Face, GlyphId, Tag};

/// 一个字展开以后最多这么多层。
const MAX_COST: u64 = 100_000;
/// 引用最多跟这么深，和解析库一样。
const MAX_DEPTH: usize = 64;

/// 画得起。没有第 1 版数据的字形是一张平铺的单子，不用算。
pub fn affordable(face: &Face, glyph: GlyphId) -> bool {
    let Some(table) = face.raw_face().table(Tag::from_bytes(b"COLR")) else {
        return true;
    };
    let table = Table(table);
    let Some(top) = table.top(glyph.0) else {
        return true;
    };
    Walk {
        table,
        known: HashMap::new(),
    }
    .cost(top, 0)
        <= MAX_COST
}

struct Table<'a>(&'a [u8]);

impl Table<'_> {
    fn number(&self, at: usize, bytes: usize) -> Option<usize> {
        let bytes = self.0.get(at..at.checked_add(bytes)?)?;
        Some(
            bytes
                .iter()
                .fold(0, |sum, byte| sum << 8 | usize::from(*byte)),
        )
    }

    /// 一个字形最上面那一层在表里的位置：`BaseGlyphList` 里每条是字形号和偏移，按字形号排好。
    fn top(&self, glyph: u16) -> Option<usize> {
        if self.number(0, 2)? == 0 {
            return None;
        }
        let list = self.number(14, 4).filter(|at| *at != 0)?;
        // 和解析库一样地找：坏字体里同一个字形可以有好几条，两边要找到同一条。
        let (mut base, mut size) = (0, self.number(list, 4)?);
        while size > 1 {
            let middle = base + size / 2;
            if self.number(list + 4 + middle * 6, 2)? <= usize::from(glyph) {
                base = middle;
            }
            size -= size / 2;
        }
        let record = list + 4 + base * 6;
        let found = self.number(record, 2)? == usize::from(glyph);
        found.then_some(list + self.number(record + 2, 4)?)
    }

    /// 一层引用的别的层。
    fn below(&self, at: usize) -> Option<Vec<usize>> {
        let offset = |field: usize| Some(at + self.number(at + field, 3)?);
        Some(match self.number(at, 1)? {
            // 一串图层：几层、从 `LayerList` 的第几个开始。
            1 => {
                let list = self.number(18, 4).filter(|at| *at != 0)?;
                let (count, first) = (self.number(at + 1, 1)?, self.number(at + 2, 4)?);
                let layer = |index: usize| Some(list + self.number(list + 4 + index * 4, 4)?);
                (first..first + count).filter_map(layer).collect()
            }
            // 另一个字形的整棵树。
            11 => {
                let glyph = self.number(at + 1, 2)? as u16;
                self.top(glyph).into_iter().collect()
            }
            // 轮廓和各种变形，里面套着一层。
            10 | 12..=31 => vec![offset(1)?],
            // 两层合在一起。
            32 => vec![offset(1)?, offset(5)?],
            _ => Vec::new(),
        })
    }
}

struct Walk<'a> {
    table: Table<'a>,
    /// 算过的层。同一层会从很多地方走到，只算一次，所以这里不会像真画那样指数级变慢。
    known: HashMap<usize, u64>,
}

impl Walk<'_> {
    /// 展开以后一共多少层，读不出来的算一层。绕成圈的当成画不完。
    fn cost(&mut self, at: usize, depth: usize) -> u64 {
        if let Some(known) = self.known.get(&at) {
            return *known;
        }
        if depth >= MAX_DEPTH || self.known.len() as u64 > MAX_COST {
            return u64::MAX;
        }
        self.known.insert(at, u64::MAX);
        let below = self.table.below(at).unwrap_or_default();
        let sum = below.into_iter().fold(1_u64, |sum, at| {
            sum.saturating_add(self.cost(at, depth + 1))
        });
        self.known.insert(at, sum);
        sum
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `levels` 层，每一层是 255 个下一层，最里面的一层读不出来。
    fn nested(levels: usize) -> Vec<u8> {
        let mut table = vec![0; 34];
        table[1] = 1;
        let layers = 34 + 4 + 6;
        table[14..18].copy_from_slice(&34_u32.to_be_bytes());
        table[18..22].copy_from_slice(&(layers as u32).to_be_bytes());
        let paints = 4 + levels * 255 * 4;
        table.extend(1_u32.to_be_bytes());
        table.extend(7_u16.to_be_bytes());
        table.extend(((layers + paints - 34) as u32).to_be_bytes());
        table.extend((levels as u32 * 255).to_be_bytes());
        for level in 0..levels {
            for _ in 0..255 {
                table.extend(((paints + (level + 1) * 6) as u32).to_be_bytes());
            }
        }
        for level in 0..levels {
            table.extend([1, 255]);
            table.extend((level as u32 * 255).to_be_bytes());
        }
        table.push(200);
        table
    }

    #[test]
    fn nested_layers_are_counted_without_walking_them_all() {
        let cost = |levels| {
            let table = nested(levels);
            let table = Table(&table);
            let top = table.top(7).expect("glyph");
            assert_eq!(table.top(8), None);
            let known = HashMap::new();
            Walk { table, known }.cost(top, 0)
        };
        // 同一个字形有三条时，和解析库一样取最后一条。
        let mut twice = nested(0);
        twice.truncate(34);
        twice.extend(3_u32.to_be_bytes());
        for offset in [100_u32, 200, 300] {
            twice.extend(7_u16.to_be_bytes());
            twice.extend(offset.to_be_bytes());
        }
        assert_eq!(Table(&twice).top(7), Some(34 + 300));
        assert_eq!(cost(1), 256);
        assert_eq!(cost(2), 1 + 255 * 256);
        assert_eq!(cost(40), u64::MAX);
    }
}
