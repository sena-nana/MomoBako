//! 动图的帧表：有几帧、每帧多久、落在画布哪里、放几遍。
//!
//! 只走 GIF、PNG、WebP 的文件结构，不解像素，也不依赖别的库。图片解析器拿它填「帧数」和「时长」，
//! 宿主的逐帧解码照它合成，两边不会各算各的。
//! 文件从中间断掉时交回断开以前认得出的那些帧。

use std::io::{self, BufRead, ErrorKind, Read, Seek, SeekFrom};
use std::ops::Range;

mod gif;
mod png;
#[cfg(test)]
mod tests;
mod webp;

/// 一个文件最多认这么多帧，写坏的文件不会把帧表撑大。
const MAX_FRAMES: usize = 100_000;
/// 不到这么久的帧按 [`DEFAULT_DELAY_MS`] 放，和浏览器一样：很多老动图写的是 0。
const SHORTEST_DELAY_MS: u32 = 10;
const DEFAULT_DELAY_MS: u32 = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Gif,
    Png,
    Webp,
}

/// 一帧放完以后，它占的那一块怎么办。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Dispose {
    /// 留着，下一帧画在上面。
    #[default]
    Keep,
    /// 清成透明。文件里写的背景色不用，浏览器也不用。
    Clear,
    /// 恢复成画这一帧以前的样子。
    Restore,
}

/// 帧表里的一帧。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    /// 停多久，已经按浏览器的惯例改过太短的。
    pub delay_ms: u32,
    /// 这一帧的画面落在画布哪里，可能超出画布。
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    /// 按透明度叠在底下的画面上；否则整块换掉。
    pub over: bool,
    pub dispose: Dispose,
    /// WebP 这一帧的图像数据在文件里的位置，别的格式不填。
    pub data: Range<u64>,
}

/// 一个文件的帧表。静态图只有一帧。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Motion {
    pub format: Format,
    pub width: u32,
    pub height: u32,
    pub frames: Vec<Frame>,
    /// 放几遍，没有值时一直循环。
    pub plays: Option<u32>,
    /// PNG：主图不算在动画里，解码时先跳过它。
    pub hidden_still: bool,
}

impl Motion {
    fn new(format: Format, width: u32, height: u32) -> Self {
        Self {
            format,
            width,
            height,
            frames: Vec::new(),
            plays: Some(1),
            hidden_still: false,
        }
    }

    pub fn animated(&self) -> bool {
        self.frames.len() > 1
    }

    /// 放一遍多久。
    pub fn duration_ms(&self) -> u64 {
        self.frames
            .iter()
            .map(|frame| u64::from(frame.delay_ms))
            .sum()
    }
}

/// 读出帧表。不是这三种格式，或者一帧都认不出时为空。
pub fn read(reader: &mut (impl BufRead + Seek)) -> io::Result<Option<Motion>> {
    let mut head = [0; 12];
    if !whole(reader.read_exact(&mut head))? {
        return Ok(None);
    }
    reader.seek(SeekFrom::Start(0))?;
    let motion = if head.starts_with(b"GIF8") {
        gif::read(reader)?
    } else if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        png::read(reader)?
    } else if head.starts_with(b"RIFF") && &head[8..] == b"WEBP" {
        webp::read(reader)?
    } else {
        None
    };
    Ok(motion.filter(|motion| !motion.frames.is_empty()))
}

/// 太短的帧换成默认的时长。
pub fn shown_delay(milliseconds: u32) -> u32 {
    if milliseconds <= SHORTEST_DELAY_MS {
        DEFAULT_DELAY_MS
    } else {
        milliseconds
    }
}

/// 读完整了没有。文件到头不算错误，前面认出的照用。
fn whole<T>(result: io::Result<T>) -> io::Result<bool> {
    match result {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => Ok(false),
        Err(error) => Err(error),
    }
}

/// 从当前位置往后跳。
fn skip(reader: &mut impl Seek, length: u64) -> io::Result<()> {
    let length = i64::try_from(length)
        .map_err(|_| io::Error::new(ErrorKind::InvalidData, "数据块长度超出范围"))?;
    reader.seek_relative(length)
}

/// 读定长的一段；文件到头时为空。
fn take<const N: usize>(reader: &mut impl Read) -> io::Result<Option<[u8; N]>> {
    let mut bytes = [0; N];
    Ok(whole(reader.read_exact(&mut bytes))?.then_some(bytes))
}
