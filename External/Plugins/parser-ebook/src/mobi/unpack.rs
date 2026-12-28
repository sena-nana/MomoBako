//! 正文的两种压缩：PalmDoc 的滑动窗口，和用词典的 HUFF/CDIC。

/// 词典里的词又由别的词拼成，最多套这么多层。
const MAX_DEPTH: usize = 32;
/// 一条记录展开以后最多这么多字节。正常的是 4096。
const MAX_RECORD_BYTES: usize = 1024 * 1024;

pub enum Unpacker {
    Plain,
    Palm,
    Huffman(Box<Huffman>),
}

pub struct Huffman {
    /// 开头八位直接查：码长，够不够长，这个长度最大的码。
    quick: Vec<(u32, bool, u32)>,
    /// 按码长查：最小和最大的码，都左对齐到三十二位。
    limits: Vec<(u32, u32)>,
    /// 词典：一个词，和它是不是已经展开的。
    words: Vec<(Vec<u8>, bool)>,
}

impl Unpacker {
    /// 第一条是码表，其余的是词典。
    pub fn huffman(parts: &[&[u8]]) -> Result<Self, String> {
        Huffman::new(parts)
            .map(|huffman| Self::Huffman(Box::new(huffman)))
            .ok_or_else(|| "正文的压缩词典坏了".into())
    }

    pub fn unpack(&mut self, record: &[u8], text: &mut Vec<u8>) -> Result<(), String> {
        let start = text.len();
        let done = match self {
            Self::Plain => {
                text.extend_from_slice(record);
                Some(())
            }
            Self::Palm => palm(record, text, start),
            Self::Huffman(huffman) => huffman.unpack(record, text, start, 0),
        };
        done.ok_or_else(|| "正文解不开，文件可能坏了".into())
    }
}

fn palm(record: &[u8], text: &mut Vec<u8>, start: usize) -> Option<()> {
    let mut bytes = record.iter().copied();
    while let Some(byte) = bytes.next() {
        match byte {
            // 后面几个字节照抄。
            1..=8 => text.extend(bytes.by_ref().take(byte as usize)),
            0 | 9..=0x7f => text.push(byte),
            // 一个空格加一个字母。
            0xc0.. => text.extend([b' ', byte ^ 0x80]),
            // 往回多远、抄几个。
            _ => {
                let Some(next) = bytes.next() else { break };
                let pair = usize::from(byte) << 8 | usize::from(next);
                let (back, count) = (pair >> 3 & 0x7ff, (pair & 7) + 3);
                let from = text.len().checked_sub(back).filter(|from| *from >= start)?;
                if back == 0 {
                    return None;
                }
                for at in from..from + count {
                    text.push(text[at]);
                }
            }
        }
        if text.len() - start > MAX_RECORD_BYTES {
            return None;
        }
    }
    Some(())
}

impl Huffman {
    fn new(parts: &[&[u8]]) -> Option<Self> {
        let long = super::long_at;
        let (table, dictionaries) = parts.split_first()?;
        if table.get(..4)? != b"HUFF" {
            return None;
        }
        let (quick_at, limits_at) = (long(table, 8)? as usize, long(table, 12)? as usize);
        let quick = (0..256)
            .map(|at| {
                let value = long(table, quick_at + at * 4)?;
                let length = value & 0x1f;
                if length == 0 {
                    return None;
                }
                Some((length, value & 0x80 != 0, largest(value >> 8, length)))
            })
            .collect::<Option<Vec<_>>>()?;
        let mut limits = vec![(0, 0)];
        for length in 1..=32 {
            let at = limits_at + (length as usize - 1) * 8;
            let (min, max) = (long(table, at)?, long(table, at + 4)?);
            let smallest = (u64::from(min) << (32 - length)) as u32;
            limits.push((smallest, largest(max, length)));
        }
        let mut words = Vec::new();
        for part in dictionaries {
            if part.get(..4)? != b"CDIC" {
                return None;
            }
            let total = long(part, 8)? as usize;
            let bits = long(part, 12)?.min(16);
            for at in 0..(1_usize << bits).min(total.checked_sub(words.len())?) {
                let start = 16 + super::short_at(part, 16 + at * 2)? as usize;
                let head = super::short_at(part, start)?;
                let length = usize::from(head & 0x7fff);
                let word = part.get(start + 2..start + 2 + length)?;
                words.push((word.to_vec(), head & 0x8000 != 0));
            }
        }
        Some(Self {
            quick,
            limits,
            words,
        })
    }

    /// 一次取一个码，换成词典里的词；没展开的词自己又是一串码。
    fn unpack(
        &mut self,
        record: &[u8],
        text: &mut Vec<u8>,
        start: usize,
        depth: usize,
    ) -> Option<()> {
        if depth > MAX_DEPTH {
            return None;
        }
        let total = record.len() * 8;
        let mut at = 0;
        while at < total {
            let mut window = 0_u64;
            for byte in 0..5 {
                let byte = record.get(at / 8 + byte).copied().unwrap_or(0);
                window = window << 8 | u64::from(byte);
            }
            let code = (window >> (8 - at % 8)) as u32;
            let (mut length, enough, mut max) = self.quick[(code >> 24) as usize];
            if !enough {
                while code < self.limits.get(length as usize)?.0 {
                    length += 1;
                }
                max = self.limits.get(length as usize)?.1;
            }
            at += length as usize;
            // 末尾不够一个码的几位是补齐用的。
            if at > total {
                break;
            }
            let word = (max.checked_sub(code)? >> (32 - length)) as usize;
            let (body, open) = self.words.get(word)?;
            if *open {
                text.extend_from_slice(body);
            } else {
                let body = body.clone();
                let from = text.len();
                self.unpack(&body, text, start, depth + 1)?;
                self.words[word] = (text[from..].to_vec(), true);
            }
            if text.len() - start > MAX_RECORD_BYTES {
                return None;
            }
        }
        Some(())
    }
}

/// 这个长度里最大的码，左对齐到三十二位，后面补满 1。
fn largest(max: u32, length: u32) -> u32 {
    (((u64::from(max) + 1) << (32 - length)) - 1) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palm_copies_and_repeats() {
        let mut text = Vec::new();
        // 「abc」，往回 3 个抄 6 个，空格加 d，照抄两个高位字节。
        let back = 0x8000_u16 | 3 << 3 | 3;
        let mut record = b"abc".to_vec();
        record.extend(back.to_be_bytes());
        record.extend([b'd' | 0x80, 2, 0xe6, 0xbd]);
        Unpacker::Palm.unpack(&record, &mut text).unwrap();
        assert_eq!(text, b"abcabcabc d\xe6\xbd");
        assert!(Unpacker::Palm.unpack(&[0x80, 0x40], &mut text).is_err());
    }

    /// 两位一个码，四个词；第三个词自己是两个码拼的。
    #[test]
    fn huffman_words_unfold() {
        let mut table = b"HUFF\0\0\0\x18".to_vec();
        table.extend(24_u32.to_be_bytes());
        table.extend((24_u32 + 1024).to_be_bytes());
        table.resize(24, 0);
        for _ in 0..256 {
            table.extend((3_u32 << 8 | 0x80 | 2).to_be_bytes());
        }
        table.resize(24 + 1024 + 256, 0);
        let mut words = b"CDIC\0\0\0\x10".to_vec();
        words.extend(4_u32.to_be_bytes());
        words.extend(2_u32.to_be_bytes());
        // 码越大词号越小：11→0，10→1，01→2，00→3。
        let entries: [(&[u8], u16); 4] = [
            (b"ti", 0x8000),
            (b"de", 0x8000),
            (&[0b1110_0000], 0),
            (b"!", 0x8000),
        ];
        let mut offset = 8_u16;
        let mut bodies = Vec::new();
        for (body, flag) in entries {
            words.extend(offset.to_be_bytes());
            bodies.extend((body.len() as u16 | flag).to_be_bytes());
            bodies.extend(body);
            offset += 2 + body.len() as u16;
        }
        words.extend(bodies);
        let mut unpacker = Unpacker::huffman(&[&table, &words]).unwrap();
        let mut text = Vec::new();
        unpacker.unpack(&[0b0111_1000], &mut text).unwrap();
        // 01 是「tide!!」：一个字节里有四个码。
        assert_eq!(text, b"tide!!tide!");
    }
}
