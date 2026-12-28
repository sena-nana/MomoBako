//! 让 ffmpeg 说一遍视频里有什么：时长、画面、音轨、字幕和附带的字体。
//!
//! 只用 ffmpeg 一个程序：按需下载的包里不一定有 ffprobe。不给输出文件时 ffmpeg 列出每条流就退出，
//! 列表写在标准错误里，给人看但各版本的格式一直没变，这里逐行读。缩略图和播放器共用。

use std::path::Path;
use std::process::Stdio;

use crate::services::{child_process, external_tools};

/// 一条音轨或字幕。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaTrack {
    /// 在同类轨道里排第几，ffmpeg 的 `0:a:序号`、`0:s:序号` 用它。
    pub index: usize,
    pub codec: String,
    /// 语言代码，没写时为空。
    pub language: String,
    pub title: String,
    pub default: bool,
    /// 只在外语对白时出现的字幕。
    pub forced: bool,
}

/// 画面。封面图不算。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaPicture {
    /// 在画面流里排第几。
    pub index: usize,
    pub codec: String,
    /// 像素格式，例如 `yuv420p10le`。
    pub pixels: String,
    pub width: u32,
    pub height: u32,
    /// 像素宽高比，方像素是 (1, 1)。
    pub aspect: (u32, u32),
    /// 每秒帧数，没写时为空。
    pub rate: Option<f64>,
    /// 文件写明了色彩矩阵。
    pub color_stated: bool,
    /// 播放时要转 90 度或 270 度，宽高对调。
    pub sideways: bool,
}

/// 附带的字体。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaFont {
    /// 在全部流里的编号。
    pub stream: usize,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaProbe {
    pub duration_us: Option<u64>,
    pub picture: Option<MediaPicture>,
    pub audio: Vec<MediaTrack>,
    pub subtitles: Vec<MediaTrack>,
    pub fonts: Vec<MediaFont>,
}

/// 列出文件里的流。要先确认 ffmpeg 能用。
pub fn probe(path: &Path) -> Result<MediaProbe, String> {
    let output = child_process::command(external_tools::ffmpeg_path())
        .args(["-hide_banner", "-nostdin", "-i"])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("ffmpeg 起不来：{error}"))?;
    let listing = String::from_utf8_lossy(&output.stderr);
    if !listing.contains("Input #0") {
        // 列不出流时最后一行是原因。
        let reason = listing.lines().rev().find(|line| !line.trim().is_empty());
        return Err(format!(
            "ffmpeg 读不出这个文件：{}",
            reason.unwrap_or("没有说明原因").trim()
        ));
    }
    Ok(parse(&listing))
}

/// 正在读哪一条流，后面缩进的说明归它。
enum Current {
    None,
    Picture,
    Audio,
    Subtitle,
    Attachment(usize, String),
}

/// 逐行读流的列表。
fn parse(listing: &str) -> MediaProbe {
    let mut probe = MediaProbe::default();
    let mut current = Current::None;
    let mut pictures = 0;
    for line in listing.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("Duration: ") {
            probe.duration_us = rest.split(',').next().and_then(clock);
            continue;
        }
        if let Some(rest) = line.strip_prefix("Stream #0:") {
            current = stream(rest, &mut probe, &mut pictures);
            continue;
        }
        if let Some((key, value)) = line.split_once(':') {
            note(key.trim(), value.trim(), &mut probe, &mut current);
        }
    }
    probe
}

/// 「00:24:00.01」。没写时是「N/A」。
fn clock(text: &str) -> Option<u64> {
    let mut parts = text.trim().split(':');
    let mut next = || parts.next()?.parse::<f64>().ok();
    let seconds = next()? * 3600.0 + next()? * 60.0 + next()?;
    (seconds > 0.0).then_some((seconds * 1_000_000.0) as u64)
}

/// 一条流的那一行，例如 `1[0x2](jpn): Audio: aac (LC), 44100 Hz, stereo (default)`。
fn stream(line: &str, probe: &mut MediaProbe, pictures: &mut usize) -> Current {
    let Some((head, body)) = line.split_once(": ") else {
        return Current::None;
    };
    let digits: String = head.chars().take_while(char::is_ascii_digit).collect();
    let language = head
        .split_once('(')
        .and_then(|(_, rest)| rest.split_once(')'))
        .map(|(language, _)| language.to_string())
        .unwrap_or_default();
    let Some((kind, details)) = body.split_once(": ") else {
        return Current::None;
    };
    let track = |index: usize| MediaTrack {
        index,
        codec: details
            .split([' ', ','])
            .next()
            .unwrap_or_default()
            .to_string(),
        language: language.clone(),
        title: String::new(),
        default: details.contains("(default)"),
        forced: details.contains("(forced)"),
    };
    match kind {
        "Video" => {
            let index = *pictures;
            *pictures += 1;
            if probe.picture.is_some() || details.contains("(attached pic)") {
                return Current::None;
            }
            probe.picture = picture(details, index);
            Current::Picture
        }
        "Audio" => {
            probe.audio.push(track(probe.audio.len()));
            Current::Audio
        }
        "Subtitle" => {
            probe.subtitles.push(track(probe.subtitles.len()));
            Current::Subtitle
        }
        "Attachment" => digits.parse().map_or(Current::None, |stream| {
            Current::Attachment(stream, String::new())
        }),
        _ => Current::None,
    }
}

/// 画面那一行里的尺寸、像素宽高比、帧率和有没有写色彩。
fn picture(details: &str, index: usize) -> Option<MediaPicture> {
    let pair = |text: &str, sign: char| -> Option<(u32, u32)> {
        let (left, right) = text.split_once(sign)?;
        Some((left.parse().ok()?, right.parse().ok()?))
    };
    let words: Vec<&str> = details
        .split([' ', ',', '[', ']', '(', ')'])
        .filter(|word| !word.is_empty())
        .collect();
    let (width, height) = words
        .iter()
        .filter_map(|word| pair(word, 'x'))
        .find(|(width, height)| *width > 0 && *height > 0)?;
    let after = |name: &str| {
        let at = words.iter().position(|word| *word == name)?;
        words.get(at + 1).copied()
    };
    let before = |name: &str| {
        let at = words.iter().position(|word| *word == name)?;
        words[at.checked_sub(1)?].parse::<f64>().ok()
    };
    Some(MediaPicture {
        index,
        codec: words.first().copied().unwrap_or_default().to_string(),
        pixels: words
            .iter()
            .find(|word| word.starts_with("yuv") || word.starts_with("gbr"))
            .copied()
            .unwrap_or_default()
            .to_string(),
        width,
        height,
        aspect: after("SAR")
            .and_then(|ratio| pair(ratio, ':'))
            .filter(|(wide, tall)| *wide > 0 && *tall > 0)
            .unwrap_or((1, 1)),
        rate: before("fps")
            .or_else(|| before("tbr"))
            .filter(|rate| *rate > 0.0),
        color_stated: ["bt709", "bt470bg", "smpte170m", "bt2020nc", "gbr"]
            .iter()
            .any(|matrix| words.iter().any(|word| word.starts_with(matrix))),
        sideways: false,
    })
}

/// 流下面缩进的一条说明。
fn note(key: &str, value: &str, probe: &mut MediaProbe, current: &mut Current) {
    match (key, current) {
        ("title", Current::Audio) => set_title(&mut probe.audio, value),
        ("title", Current::Subtitle) => set_title(&mut probe.subtitles, value),
        ("displaymatrix", Current::Picture) => {
            let degrees = value
                .trim_start_matches("rotation of")
                .trim()
                .split(' ')
                .next()
                .and_then(|degrees| degrees.parse::<f64>().ok())
                .unwrap_or(0.0);
            if let Some(picture) = &mut probe.picture {
                picture.sideways = (degrees.abs() % 180.0 - 90.0).abs() < 1.0;
            }
        }
        ("filename", Current::Attachment(_, name)) => *name = value.to_string(),
        ("mimetype", Current::Attachment(stream, name)) => {
            let lower = name.to_lowercase();
            let font = value.contains("font")
                || value.contains("opentype")
                || [".ttf", ".otf", ".ttc"]
                    .iter()
                    .any(|end| lower.ends_with(end));
            if font {
                probe.fonts.push(MediaFont {
                    stream: *stream,
                    name: name.clone(),
                });
            }
        }
        _ => {}
    }
}

fn set_title(tracks: &mut [MediaTrack], value: &str) {
    // 章节和节目也有标题，只有紧跟在这条流后面的第一条算。
    if let Some(track) = tracks.last_mut().filter(|track| track.title.is_empty()) {
        track.title = value.to_string();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 6.1 版对一个真文件列出来的样子，加上旋转和封面的写法。
    const LISTING: &str = "\
[matroska,webm @ 0x5639ba698ec0] Could not find codec parameters for stream 5
Input #0, matroska,webm, from 'ep.mkv':
  Metadata:
    title           : 某番
  Duration: 00:24:06.02, start: -0.023000, bitrate: 153 kb/s
  Stream #0:0: Video: mjpeg (Baseline), yuvj420p(pc, bt470bg/unknown/unknown), 600x800, 90k tbr, 90k tbn (attached pic)
  Stream #0:1[0x1](und): Video: h264 (High 10) (avc1 / 0x31637661), yuv420p10le(tv, bt709, progressive), 1440x1080 [SAR 4:3 DAR 16:9], 1150 kb/s, 23.98 fps, 23.98 tbr, 1k tbn (default)
    Metadata:
      ENCODER         : Lavc60.31.102 libx264
    Side data:
      displaymatrix: rotation of -90.00 degrees
  Stream #0:2(jpn): Audio: aac (LC), 44100 Hz, mono, fltp (default)
    Metadata:
      title           : 主音轨
  Stream #0:3(chi): Subtitle: ass (ssa) (default) (forced)
    Metadata:
      title           : 简体: 中文
  Stream #0:4: Subtitle: hdmv_pgs_subtitle (pgssub), 1920x1080
  Stream #0:5: Attachment: ttf
    Metadata:
      filename        : ..\\方正.ttf
      mimetype        : application/x-truetype-font
  Stream #0:6: Attachment: none
    Metadata:
      filename        : cover.jpg
      mimetype        : image/jpeg
At least one output file must be specified
";

    #[test]
    fn reads_what_ffmpeg_lists() {
        let probe = parse(LISTING);
        assert_eq!(probe.duration_us, Some(1_446_020_000));
        assert_eq!(
            probe.picture,
            Some(MediaPicture {
                index: 1,
                codec: "h264".into(),
                pixels: "yuv420p10le".into(),
                width: 1440,
                height: 1080,
                aspect: (4, 3),
                rate: Some(23.98),
                color_stated: true,
                sideways: true,
            })
        );
        assert_eq!(probe.audio.len(), 1);
        assert_eq!(probe.audio[0].title, "主音轨");
        assert_eq!(probe.audio[0].language, "jpn");
        assert_eq!(probe.subtitles.len(), 2);
        let first = &probe.subtitles[0];
        assert_eq!(
            (first.codec.as_str(), first.title.as_str()),
            ("ass", "简体: 中文")
        );
        assert!(first.default && first.forced);
        assert_eq!(probe.subtitles[1].codec, "hdmv_pgs_subtitle");
        assert_eq!(
            probe.fonts,
            [MediaFont {
                stream: 5,
                name: "..\\方正.ttf".into()
            }]
        );
    }

    #[test]
    fn missing_facts_stay_empty() {
        let probe = parse(
            "Input #0, x:\n  Duration: N/A, start: 0\n  Stream #0:0: Video: vp9, yuv420p, 64x36\n",
        );
        assert_eq!(probe.duration_us, None);
        let picture = probe.picture.expect("画面");
        assert_eq!(
            (picture.aspect, picture.rate, picture.color_stated),
            ((1, 1), None, false)
        );
    }
}
