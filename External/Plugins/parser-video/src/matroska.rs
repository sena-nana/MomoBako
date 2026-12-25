//! MKV 和 WebM：EBML 元素，编号和大小都是变长整数。描述信息在 `Info` 和 `Tracks` 里，
//! 一般排在画面数据（`Cluster`）前面。

use std::io::{self, Read, Seek, SeekFrom};

use super::{language, VideoInfo, MAX_HEADER_BYTES, MAX_TOP_LEVEL};

const EBML: u32 = 0x1A45_DFA3;
const DOC_TYPE: u32 = 0x4282;
const SEGMENT: u32 = 0x1853_8067;
const INFO: u32 = 0x1549_A966;
const TIME_SCALE: u32 = 0x2A_D7B1;
const DURATION: u32 = 0x4489;
const TRACKS: u32 = 0x1654_AE6B;
const TRACK: u32 = 0xAE;
const TRACK_TYPE: u32 = 0x83;
const CODEC: u32 = 0x86;
const NAME: u32 = 0x536E;
const LANGUAGE: u32 = 0x22_B59C;
const LANGUAGE_TAG: u32 = 0x22_B59D;
const VIDEO: u32 = 0xE0;
const WIDTH: u32 = 0xB0;
const HEIGHT: u32 = 0xBA;

/// 一个元素的头。大小是 `None` 表示没写（直播录下来的文件）。
struct Head {
    id: u32,
    size: Option<u64>,
}

/// 从头走到 `Info` 和 `Tracks` 都读到为止，画面数据跳过去。
pub(super) fn read<R: Read + Seek>(reader: &mut R) -> io::Result<VideoInfo> {
    let end = reader.seek(SeekFrom::End(0))?;
    reader.seek(SeekFrom::Start(0))?;
    let mut info = VideoInfo {
        container: "MKV",
        ..Default::default()
    };
    let (mut has_info, mut has_tracks) = (false, false);
    let mut seen = 0;
    while !(has_info && has_tracks) && reader.stream_position()? < end {
        seen += 1;
        if seen > MAX_TOP_LEVEL {
            break;
        }
        let head = match read_head(reader) {
            Ok(head) => head,
            // 尾巴不完整的文件，前面读到的照样算。
            Err(error) if has_tracks && error.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(error) => return Err(error),
        };
        if head.id == SEGMENT {
            continue;
        }
        let Some(size) = head.size else {
            break;
        };
        if ![EBML, INFO, TRACKS].contains(&head.id) {
            let next = reader.stream_position()?.checked_add(size);
            match next.filter(|next| *next <= end) {
                Some(next) => reader.seek(SeekFrom::Start(next))?,
                None => break,
            };
            continue;
        }
        if size > MAX_HEADER_BYTES || size > end {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "描述信息太大"));
        }
        let mut body = vec![0; size as usize];
        reader.read_exact(&mut body)?;
        match head.id {
            EBML => {
                if elements(&body).any(|(id, value)| id == DOC_TYPE && text(value) == "webm") {
                    info.container = "WebM";
                }
            }
            INFO => {
                has_info = true;
                info.duration_ms = duration_ms(&body);
            }
            _ => {
                has_tracks = true;
                for (id, track) in elements(&body) {
                    if id == TRACK {
                        add_track(track, &mut info);
                    }
                }
            }
        }
    }
    if !has_info && !has_tracks {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "没有描述信息"));
    }
    Ok(info)
}

/// 读元素头。编号保留长度标记，大小去掉标记；大小各位全是 1 表示没写。
fn read_head(reader: &mut impl Read) -> io::Result<Head> {
    let mut variable = |limit: u32| -> io::Result<(u64, u32)> {
        let mut first = [0];
        reader.read_exact(&mut first)?;
        let length = first[0].leading_zeros() + 1;
        if length > limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "元素编号或大小不对",
            ));
        }
        let mut value = u64::from(first[0]);
        for _ in 1..length {
            let mut next = [0];
            reader.read_exact(&mut next)?;
            value = value << 8 | u64::from(next[0]);
        }
        Ok((value, length))
    };
    let (id, _) = variable(4)?;
    let (raw, length) = variable(8)?;
    let mask = (1_u64 << (7 * length)) - 1;
    let size = raw & mask;
    Ok(Head {
        id: id as u32,
        size: (size != mask).then_some(size),
    })
}

/// 依次交回一段字节里的元素：编号和内容。大小不对就停在那里。
fn elements(mut bytes: &[u8]) -> impl Iterator<Item = (u32, &[u8])> {
    std::iter::from_fn(move || {
        let head = read_head(&mut bytes).ok()?;
        let size = usize::try_from(head.size?).ok()?;
        let body = bytes.get(..size)?;
        bytes = &bytes[size..];
        Some((head.id, body))
    })
}

fn text(value: &[u8]) -> String {
    let text = String::from_utf8_lossy(value);
    text.trim_end_matches('\0').to_string()
}

fn unsigned(value: &[u8]) -> u64 {
    let bytes = value.iter().take(8);
    bytes.fold(0, |number, byte| number << 8 | u64::from(*byte))
}

fn float(value: &[u8]) -> f64 {
    match value.len() {
        4 => super::array(value, 0).map_or(0.0, |bytes| f64::from(f32::from_be_bytes(bytes))),
        8 => super::array(value, 0).map_or(0.0, f64::from_be_bytes),
        _ => 0.0,
    }
}

/// 时长乘上时间单位（纳秒，默认一毫秒）。
fn duration_ms(body: &[u8]) -> u64 {
    let (mut scale, mut duration) = (1_000_000, 0.0);
    for (id, value) in elements(body) {
        match id {
            TIME_SCALE => scale = unsigned(value),
            DURATION => duration = float(value),
            _ => {}
        }
    }
    // 负数和 NaN 转成 0，过大的停在上限。
    (duration * scale as f64 / 1_000_000.0).round() as u64
}

/// 一条轨道：画面取第一条的尺寸和编码，声音取第一条的编码，语言每条都记。
/// 没写语言的按规范是英语，实际多半只是没填，当作不知道。
fn add_track(track: &[u8], info: &mut VideoInfo) {
    let (mut kind, mut codec, mut size) = (0, String::new(), None);
    let (mut old_language, mut new_language, mut name) = (None, None, String::new());
    for (id, value) in elements(track) {
        match id {
            TRACK_TYPE => kind = unsigned(value),
            CODEC => codec = codec_name(&text(value)),
            LANGUAGE => old_language = Some(text(value)),
            LANGUAGE_TAG => new_language = Some(text(value)),
            NAME => name = text(value),
            VIDEO => {
                let side = |wanted| {
                    let mut found = elements(value).filter(|(id, _)| *id == wanted);
                    found.next().map(|(_, value)| unsigned(value) as u32)
                };
                size = side(WIDTH).zip(side(HEIGHT));
            }
            _ => {}
        }
    }
    let read = |code: Option<String>| language(&code?, &name);
    let language = read(new_language).or_else(|| read(old_language));
    match kind {
        1 if info.video_codec.is_none() => {
            info.video_codec = Some(codec);
            info.size = size;
        }
        2 => {
            info.audio_codec.get_or_insert(codec);
            info.audio_languages.extend(language);
        }
        17 => info.subtitle_languages.extend(language),
        _ => {}
    }
}

fn codec_name(id: &str) -> String {
    let known = match id {
        "V_MPEG4/ISO/AVC" => "H.264",
        "V_MPEGH/ISO/HEVC" => "H.265",
        "V_AV1" => "AV1",
        "V_VP8" => "VP8",
        "V_VP9" => "VP9",
        "V_MPEG2" => "MPEG-2",
        "A_OPUS" => "Opus",
        "A_VORBIS" => "Vorbis",
        "A_FLAC" => "FLAC",
        "A_AC3" => "AC-3",
        "A_EAC3" => "E-AC-3",
        "A_TRUEHD" => "TrueHD",
        "A_MPEG/L3" => "MP3",
        _ if id.starts_with("V_MPEG4") => "MPEG-4",
        _ if id.starts_with("A_AAC") => "AAC",
        _ if id.starts_with("A_DTS") => "DTS",
        _ if id.starts_with("A_PCM") => "PCM",
        _ => id.trim_start_matches("V_").trim_start_matches("A_"),
    };
    known.to_string()
}
