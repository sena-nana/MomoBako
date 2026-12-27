//! PSD 里一个通道的画面，一行一行解开：不压缩、RLE、ZIP 和带预测的 ZIP；1、8、16、32 位都换成 8 位。
//!
//! 每个通道各开一次文件，几个通道并排往下读，不用把整张图放进内存。

use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use flate2::read::ZlibDecoder;
use momobako_mutsuki_plugin_sdk::disk::{self, DiskFile};

use crate::bytes::SHORT;
use crate::compose::from_light;

/// 通道数据在文件的哪里，怎么压的。
#[derive(Clone, Copy, Debug)]
pub struct Packed {
    pub compression: u16,
    /// 压缩方式后面那个字节的位置，RLE 从这里起是每行的长度。
    pub start: u64,
    /// 这一段到哪里为止。
    pub end: u64,
    pub width: u32,
    pub height: u32,
    pub depth: u16,
    /// 几个通道连着压在一起时，它是第几个，一共几个。图层的通道各自分开。
    pub index: u32,
    pub count: u32,
    /// PSB 每行的长度是四个字节。
    pub large: bool,
}

enum Source {
    /// 每行一样长。
    Raw(BufReader<DiskFile>),
    /// 每行从哪里开始，比行数多一个。
    Rle(BufReader<DiskFile>, Vec<u64>),
    Zip(ZlibDecoder<BufReader<std::io::Take<DiskFile>>>, bool),
}

pub struct Plane {
    packed: Packed,
    source: Source,
    /// 顺着读时下一个会读到的行。
    next: u32,
    line: Vec<u8>,
    squeezed: Vec<u8>,
    mixed: Vec<u8>,
}

impl Plane {
    pub fn open(path: &Path, packed: Packed) -> Result<Self, String> {
        let failed = |error: std::io::Error| format!("读不出文件（{error}）");
        let mut file = disk::open(path).map_err(failed)?;
        let row = row_bytes(packed.width, packed.depth);
        let before = u64::from(packed.index) * u64::from(packed.height);
        let source = match packed.compression {
            0 => {
                let start = packed.start + before * row as u64;
                file.seek(SeekFrom::Start(start)).map_err(failed)?;
                Source::Raw(BufReader::new(file))
            }
            1 => {
                let wide = if packed.large { 4 } else { 2 };
                let rows = u64::from(packed.count) * u64::from(packed.height);
                let table = rows * wide;
                if packed.start + table > packed.end {
                    return Err(SHORT.into());
                }
                file.seek(SeekFrom::Start(packed.start)).map_err(failed)?;
                let mut reader = BufReader::new(file);
                let mut at = packed.start + table;
                let mut starts = Vec::with_capacity(packed.height as usize + 1);
                let mut length = [0_u8; 4];
                for index in 0..before + u64::from(packed.height) {
                    if index >= before {
                        starts.push(at);
                    }
                    let length = &mut length[4 - wide as usize..];
                    reader.read_exact(length).map_err(failed)?;
                    at += length
                        .iter()
                        .fold(0, |sum, byte| sum << 8 | u64::from(*byte));
                }
                starts.push(at);
                Source::Rle(reader, starts)
            }
            2 | 3 => {
                file.seek(SeekFrom::Start(packed.start)).map_err(failed)?;
                let inside = file.take(packed.end.saturating_sub(packed.start));
                let mut unpacked = ZlibDecoder::new(BufReader::new(inside));
                if before > 0 {
                    let skipped = (&mut unpacked).take(before * row as u64);
                    std::io::copy(&mut { skipped }, &mut std::io::sink()).map_err(failed)?;
                }
                Source::Zip(unpacked, packed.compression == 3)
            }
            other => return Err(format!("不认得的压缩方式（{other}）")),
        };
        Ok(Self {
            packed,
            source,
            next: 0,
            line: vec![0; row],
            squeezed: Vec::new(),
            mixed: Vec::new(),
        })
    }

    /// 读一行，换成一个像素一个字节。行号只会越来越大。
    pub fn read(&mut self, row: u32, line: &mut [u8]) -> Result<(), String> {
        let failed = |_| SHORT.to_string();
        let length = self.line.len();
        match &mut self.source {
            Source::Raw(file) => {
                let skipped = i64::from(row - self.next) * length as i64;
                file.seek_relative(skipped).map_err(failed)?;
                file.read_exact(&mut self.line).map_err(failed)?;
            }
            Source::Rle(file, starts) => {
                let (from, to) = (starts[row as usize], starts[row as usize + 1]);
                // 压得再差也就每 128 个字节多一个。
                let most = (length + length / 64 + 64) as u64;
                let here = file.stream_position().map_err(failed)?;
                file.seek_relative(from as i64 - here as i64)
                    .map_err(failed)?;
                self.squeezed.resize((to - from).min(most) as usize, 0);
                file.read_exact(&mut self.squeezed).map_err(failed)?;
                unpack_bits(&self.squeezed, &mut self.line);
            }
            Source::Zip(unpacked, predicted) => {
                // 每一行的预测各自独立，跳过的行不用还原。
                for _ in self.next..=row {
                    unpacked.read_exact(&mut self.line).map_err(failed)?;
                }
                if *predicted {
                    unpredict(&mut self.line, self.packed.depth, &mut self.mixed);
                }
            }
        }
        self.next = row + 1;
        narrow(&self.line, self.packed.depth, line);
        Ok(())
    }
}

pub fn row_bytes(width: u32, depth: u16) -> usize {
    match depth {
        1 => width.div_ceil(8) as usize,
        depth => width as usize * usize::from(depth / 8),
    }
}

/// PackBits：一个字节说后面是几个原样的，还是一个重复几次。不够一行的补 0，多的不要。
pub fn unpack_bits(mut packed: &[u8], line: &mut [u8]) {
    let mut at = 0;
    while let Some((&head, rest)) = packed.split_first() {
        packed = rest;
        let left = line.len() - at;
        if left == 0 {
            break;
        }
        if head < 128 {
            let count = (usize::from(head) + 1).min(packed.len());
            let (plain, rest) = packed.split_at(count);
            packed = rest;
            let count = count.min(left);
            line[at..at + count].copy_from_slice(&plain[..count]);
            at += count;
        } else if head > 128 {
            let Some((&value, rest)) = packed.split_first() else {
                break;
            };
            packed = rest;
            let count = (257 - usize::from(head)).min(left);
            line[at..at + count].fill(value);
            at += count;
        }
    }
    line[at..].fill(0);
}

/// 带预测的一行存的是和左边的差。32 位的先按字节的高低分成四段再求差。
fn unpredict(line: &mut [u8], depth: u16, mixed: &mut Vec<u8>) {
    match depth {
        16 => {
            let mut last = 0_u16;
            for pair in line.chunks_exact_mut(2) {
                last = last.wrapping_add(u16::from_be_bytes([pair[0], pair[1]]));
                pair.copy_from_slice(&last.to_be_bytes());
            }
        }
        _ => {
            let mut last = 0_u8;
            for value in line.iter_mut() {
                last = last.wrapping_add(*value);
                *value = last;
            }
            if depth == 32 {
                mixed.clear();
                mixed.extend_from_slice(line);
                let width = line.len() / 4;
                for (at, value) in line.chunks_exact_mut(4).enumerate() {
                    for (part, byte) in value.iter_mut().enumerate() {
                        *byte = mixed[part * width + at];
                    }
                }
            }
        }
    }
}

/// 换成 8 位。1 位的 1 是黑；32 位的是线性光，换成 sRGB。
fn narrow(source: &[u8], depth: u16, line: &mut [u8]) {
    match depth {
        1 => {
            for (at, to) in line.iter_mut().enumerate() {
                let black = source[at / 8] >> (7 - at % 8) & 1 == 1;
                *to = if black { 0 } else { 255 };
            }
        }
        16 => {
            for (to, pair) in line.iter_mut().zip(source.chunks_exact(2)) {
                let value = u32::from(u16::from_be_bytes([pair[0], pair[1]]));
                *to = ((value * 255 + 32_895) >> 16) as u8;
            }
        }
        32 => {
            for (to, four) in line.iter_mut().zip(source.chunks_exact(4)) {
                let value = f32::from_be_bytes([four[0], four[1], four[2], four[3]]);
                let value = if value.is_finite() { value } else { 0.0 };
                *to = (from_light(value.clamp(0.0, 1.0)) * 255.0 + 0.5) as u8;
            }
        }
        _ => line.copy_from_slice(&source[..line.len()]),
    }
}
