//! AVI：RIFF 块，描述信息在开头的 `hdrl` 列表里。AVI 不记语言和字幕。

use std::io::{self, Read, Seek, SeekFrom};

use super::{array, VideoInfo, MAX_HEADER_BYTES, MAX_TOP_LEVEL};

/// 读第一个 `hdrl` 列表。
pub(super) fn read<R: Read + Seek>(reader: &mut R) -> io::Result<VideoInfo> {
    let end = reader.seek(SeekFrom::End(0))?;
    let mut at = 12;
    for _ in 0..MAX_TOP_LEVEL {
        if at + 12 > end {
            break;
        }
        reader.seek(SeekFrom::Start(at))?;
        let mut head = [0; 12];
        reader.read_exact(&mut head)?;
        let size = u64::from(u32::from_le_bytes([head[4], head[5], head[6], head[7]]));
        if head.starts_with(b"LIST") && head.ends_with(b"hdrl") && size >= 4 {
            let size = size - 4;
            if size > MAX_HEADER_BYTES || size > end {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "描述信息太大"));
            }
            let mut body = vec![0; size as usize];
            reader.read_exact(&mut body)?;
            return Ok(header(&body));
        }
        at += 8 + size + size % 2;
    }
    Err(io::Error::new(io::ErrorKind::InvalidData, "没有描述信息"))
}

/// 依次交回一段字节里的块：种类和内容。大小不对就停在那里。
fn chunks(mut bytes: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    std::iter::from_fn(move || {
        let kind = array(bytes, 0)?;
        let size = u32::from_le_bytes(array(bytes, 4)?) as usize;
        let body = bytes.get(8..size.checked_add(8)?)?;
        bytes = bytes.get(8 + size + size % 2..).unwrap_or_default();
        Some((kind, body))
    })
}

fn header(body: &[u8]) -> VideoInfo {
    let mut info = VideoInfo {
        container: "AVI",
        ..Default::default()
    };
    for (kind, body) in chunks(body) {
        match &kind {
            b"avih" => {
                let number = |at| array(body, at).map(|bytes| u64::from(u32::from_le_bytes(bytes)));
                // 每帧微秒数乘总帧数。超过 1 GB 的文件这里只算第一段，以画面流写的为准（见 [`stream_ms`]）。
                let ms = number(0).unwrap_or(0) * number(16).unwrap_or(0) / 1000;
                info.duration_ms = info.duration_ms.max(ms);
            }
            b"LIST" if body.starts_with(b"strl") => add_stream(&body[4..], &mut info),
            _ => {}
        }
    }
    info
}

/// 流自己写的时长：长度 × 单位 ÷ 速率。
fn stream_ms(head: &[u8]) -> Option<u64> {
    let number = |at| array(head, at).map(|bytes| u64::from(u32::from_le_bytes(bytes)));
    let (scale, rate, length) = (number(20)?, number(24)?, number(32)?);
    let ms = u128::from(length) * u128::from(scale) * 1000 / u128::from(rate.max(1));
    u64::try_from(ms).ok().filter(|_| rate > 0)
}

fn add_stream(body: &[u8], info: &mut VideoInfo) {
    let find = |wanted: &[u8; 4]| {
        chunks(body)
            .find(|(kind, _)| kind == wanted)
            .map(|(_, b)| b)
    };
    let (Some(head), Some(format)) = (find(b"strh"), find(b"strf")) else {
        return;
    };
    if head.starts_with(b"vids") && info.video_codec.is_none() {
        let side = |at| array(format, at).map(|bytes| i32::from_le_bytes(bytes).unsigned_abs());
        info.size = side(4).zip(side(8));
        info.duration_ms = info.duration_ms.max(stream_ms(head).unwrap_or(0));
        info.video_codec = array(format, 16).map(video_codec);
    } else if head.starts_with(b"auds") && info.audio_codec.is_none() {
        info.audio_codec = array(format, 0).and_then(|tag| audio_codec(u16::from_le_bytes(tag)));
    }
}

fn video_codec(code: [u8; 4]) -> String {
    let upper = code.to_ascii_uppercase();
    match upper.as_slice() {
        b"H264" | b"X264" | b"AVC1" => "H.264".into(),
        b"HEVC" | b"H265" | b"X265" => "H.265".into(),
        b"XVID" | b"DIVX" | b"DX50" | b"MP4V" | b"FMP4" => "MPEG-4".into(),
        b"MJPG" => "MJPEG".into(),
        [0, 0, 0, 0] => "未压缩".into(),
        _ => String::from_utf8_lossy(&code).trim().to_string(),
    }
}

fn audio_codec(tag: u16) -> Option<String> {
    let name = match tag {
        0x0001 | 0x0003 | 0xFFFE => "PCM",
        0x0050 => "MP2",
        0x0055 => "MP3",
        0x00FF => "AAC",
        0x0160..=0x0163 => "WMA",
        0x2000 => "AC-3",
        0x2001 => "DTS",
        _ => return None,
    };
    Some(name.to_string())
}
