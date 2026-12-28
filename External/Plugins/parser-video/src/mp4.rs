//! MP4 和 MOV：一层套一层的盒子，描述信息都在 `moov` 里，它可能在文件开头，也可能在最后。

use std::io::{self, Read, Seek, SeekFrom};

use super::{array, language, VideoInfo, MAX_HEADER_BYTES, MAX_TOP_LEVEL};

/// 读 `moov`。顶层的其他盒子（主要是画面数据）直接跳过。
pub(super) fn read<R: Read + Seek>(reader: &mut R) -> io::Result<VideoInfo> {
    let end = reader.seek(SeekFrom::End(0))?;
    let mut at = 0;
    let mut quicktime = false;
    for _ in 0..MAX_TOP_LEVEL {
        if at + 8 > end {
            break;
        }
        reader.seek(SeekFrom::Start(at))?;
        let mut head = [0; 8];
        reader.read_exact(&mut head)?;
        let kind = [head[4], head[5], head[6], head[7]];
        let mut size = u64::from(u32::from_be_bytes([head[0], head[1], head[2], head[3]]));
        let mut header = 8;
        if size == 1 {
            let mut long = [0; 8];
            reader.read_exact(&mut long)?;
            size = u64::from_be_bytes(long);
            header = 16;
        } else if size == 0 {
            size = end - at;
        }
        if size < header || size > end - at {
            return Err(invalid("盒子大小不对"));
        }
        let body = size - header;
        if &kind == b"ftyp" && body >= 4 {
            let mut brand = [0; 4];
            reader.read_exact(&mut brand)?;
            quicktime = &brand == b"qt  ";
        }
        if &kind == b"moov" {
            if body > MAX_HEADER_BYTES {
                return Err(invalid("描述信息太大"));
            }
            let mut moov = vec![0; body as usize];
            reader.read_exact(&mut moov)?;
            let mut info = movie(&moov);
            info.container = if quicktime { "MOV" } else { "MP4" };
            return Ok(info);
        }
        at += size;
    }
    Err(invalid("没有描述信息，文件可能不完整"))
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// 依次交回一段字节里的盒子：种类和内容。大小不对就停在那里。
fn boxes(mut bytes: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    std::iter::from_fn(move || {
        let size = u32::from_be_bytes(array(bytes, 0)?) as usize;
        let kind = array(bytes, 4)?;
        let size = if size == 0 { bytes.len() } else { size };
        let body = bytes.get(8..size)?;
        bytes = &bytes[size..];
        Some((kind, body))
    })
}

/// 沿 `path` 逐层找第一个盒子。
fn find<'a>(bytes: &'a [u8], path: &[&[u8; 4]]) -> Option<&'a [u8]> {
    path.iter().try_fold(bytes, |bytes, kind| {
        boxes(bytes)
            .find(|(found, _)| found == *kind)
            .map(|(_, body)| body)
    })
}

fn movie(moov: &[u8]) -> VideoInfo {
    let mut info = VideoInfo::default();
    if let Some((scale, mut duration)) = find(moov, &[b"mvhd"]).and_then(timing) {
        if duration == 0 {
            // 分段的 MP4 把总时长写在另一处。
            duration = find(moov, &[b"mvex", b"mehd"])
                .and_then(fragment_duration)
                .unwrap_or(0);
        }
        let ms = u128::from(duration) * 1000 / u128::from(scale.max(1));
        info.duration_ms = u64::try_from(ms).unwrap_or(0);
    }
    for (kind, track) in boxes(moov) {
        if &kind == b"trak" {
            add_track(track, &mut info);
        }
    }
    info
}

/// `mvhd` 和 `mdhd` 的时间单位和时长。时长全是 1 表示不知道，当作 0。
fn timing(body: &[u8]) -> Option<(u32, u64)> {
    let (scale, duration) = if *body.first()? == 1 {
        let duration = u64::from_be_bytes(array(body, 24)?);
        (
            array(body, 20)?,
            if duration == u64::MAX { 0 } else { duration },
        )
    } else {
        let duration = u32::from_be_bytes(array(body, 16)?);
        let known = if duration == u32::MAX { 0 } else { duration };
        (array(body, 12)?, u64::from(known))
    };
    Some((u32::from_be_bytes(scale), duration))
}

fn fragment_duration(body: &[u8]) -> Option<u64> {
    if *body.first()? == 1 {
        array(body, 4).map(u64::from_be_bytes)
    } else {
        array(body, 4).map(|bytes| u64::from(u32::from_be_bytes(bytes)))
    }
}

/// 一条轨道：画面取第一条的尺寸和编码，声音取第一条的编码，语言每条都记。
fn add_track(track: &[u8], info: &mut VideoInfo) {
    let Some(kind) = find(track, &[b"mdia", b"hdlr"]).and_then(|body| array::<4>(body, 8)) else {
        return;
    };
    let language = find(track, &[b"mdia", b"mdhd"]).and_then(track_language);
    let sample = find(track, &[b"mdia", b"minf", b"stbl", b"stsd"])
        .and_then(|body| boxes(body.get(8..)?).next());
    match &kind {
        b"vide" => {
            let Some((codec, body)) = sample else { return };
            if info.video_codec.is_none() {
                info.video_codec = Some(codec_name(codec));
                let side = |at| array(body, at).map(|bytes| u32::from(u16::from_be_bytes(bytes)));
                info.size = side(24).zip(side(26));
            }
        }
        b"soun" => {
            if let (None, Some((codec, _))) = (&info.audio_codec, sample) {
                info.audio_codec = Some(codec_name(codec));
            }
            info.audio_languages.extend(language);
        }
        b"sbtl" | b"subt" | b"text" | b"clcp" => info.subtitle_languages.extend(language),
        _ => {}
    }
}

/// `mdhd` 的语言：三个字母各占 5 位。小于 0x400 的是老 QuickTime 的编号，不认。
fn track_language(body: &[u8]) -> Option<String> {
    let at = if *body.first()? == 1 { 32 } else { 20 };
    let packed = u16::from_be_bytes(array(body, at)?);
    if packed < 0x400 || packed == 0x7FFF {
        return None;
    }
    let letter = |shift: u16| char::from(((packed >> shift) & 0x1F) as u8 + 0x60);
    let code = [letter(10), letter(5), letter(0)]
        .iter()
        .collect::<String>();
    let valid = code.chars().all(|c| c.is_ascii_lowercase());
    valid.then(|| language(&code, "")).flatten()
}

fn codec_name(code: [u8; 4]) -> String {
    let known = match &code {
        b"avc1" | b"avc3" => "H.264",
        b"hvc1" | b"hev1" | b"dvh1" | b"dvhe" => "H.265",
        b"av01" => "AV1",
        b"vp08" => "VP8",
        b"vp09" => "VP9",
        b"mp4v" => "MPEG-4",
        b"apch" | b"apcn" | b"apcs" | b"apco" | b"ap4h" | b"ap4x" => "ProRes",
        b"mp4a" => "AAC",
        b"alac" => "ALAC",
        b"ac-3" => "AC-3",
        b"ec-3" => "E-AC-3",
        b"Opus" => "Opus",
        b"fLaC" => "FLAC",
        b".mp3" => "MP3",
        b"sowt" | b"twos" | b"lpcm" | b"in24" | b"ipcm" => "PCM",
        _ => return String::from_utf8_lossy(&code).trim().to_string(),
    };
    known.to_string()
}
