//! 边读边解的解码器接口，以及按文件选解码器。
//!
//! 解码器在解码线程里建、在解码线程里用，不跨线程。一次只读一小段：音频一包，画面一帧。
//! 读到哪里、丢不丢、留多少都由解码线程决定（`shell/player/stream/worker.rs`）。

use std::path::{Path, PathBuf};

use crate::shell::media_formats;

use super::tracks::Tracks;

/// 交给声音输出的格式。样本都是 16 位、交错排列，单声道或双声道。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct AudioFormat {
    pub sample_rate: u32,
    pub channels: u16,
}

impl AudioFormat {
    /// 采样率和声道数都能用时才给出格式。
    pub(super) fn checked(sample_rate: u32, channels: u16) -> Result<Self, String> {
        if sample_rate == 0 || !(1..=2).contains(&channels) {
            return Err(format!("音轨格式无效：{sample_rate} Hz、{channels} 个声道"));
        }
        Ok(Self {
            sample_rate,
            channels,
        })
    }

    /// 帧数换成微秒。
    pub(super) fn frames_to_us(&self, frames: u64) -> u64 {
        let us = u128::from(frames) * 1_000_000 / u128::from(self.sample_rate.max(1));
        u64::try_from(us).unwrap_or(u64::MAX)
    }

    /// 微秒换成帧数。
    pub(super) fn us_to_frames(&self, us: u64) -> u64 {
        let frames = u128::from(us) * u128::from(self.sample_rate) / 1_000_000;
        u64::try_from(frames).unwrap_or(u64::MAX)
    }
}

/// 打开以后就知道的事。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct MediaInfo {
    /// 容器写的全长。没写时为空，读到结尾才知道。
    pub duration_us: Option<u64>,
    pub audio: Option<AudioFormat>,
    pub video: bool,
    pub tracks: Tracks,
}

/// 一段连续的声音。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct AudioChunk {
    pub start_us: u64,
    pub samples: Vec<i16>,
}

/// 一帧画面，像素是 RGBA。
#[derive(Clone, PartialEq)]
pub(crate) struct StreamFrame {
    /// 换过几次字幕以后的画面，由解码线程填。停着换字幕时时刻没变，界面靠它认出是新画面。
    pub edition: u32,
    pub start_us: u64,
    pub end_us: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl std::fmt::Debug for StreamFrame {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StreamFrame")
            .field("start_us", &self.start_us)
            .field("end_us", &self.end_us)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("bytes", &self.rgba.len())
            .finish()
    }
}

/// 读一次音轨的结果。`Nothing` 目前只有媒体基础会给。
#[derive(Debug)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) enum AudioRead {
    Chunk(AudioChunk),
    /// 这一次没有样本，但还没到结尾。
    Nothing,
    End,
}

/// 要哪一帧画面。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct FrameWanted {
    /// 在这个时间以前就结束的画面不要，解码器不必换算像素。
    pub from_us: u64,
    /// 画面显示的尺寸（设备像素）。换算时缩到这个框里，不放大。
    pub fit: (u32, u32),
}

/// 读一次画面的结果。
#[derive(Debug)]
pub(super) enum VideoRead {
    Frame(StreamFrame),
    /// 读到的一帧太早，没有要它。
    Skipped,
    /// 这一次没有画面，但还没到结尾。
    #[cfg_attr(not(windows), allow(dead_code))]
    Nothing,
    End,
}

/// 选中的字幕准备得怎样了。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SubtitleState {
    /// 没有新情况。
    Settled,
    /// 还在从视频里取，画面先照旧。
    Preparing,
    /// 好了，画面该重来一遍。只报一次。
    Ready,
    /// 显示不了，已经改成不带字幕。只报一次。
    Failed,
}

/// 边读边解的解码器。
pub(super) trait StreamDecoder {
    fn info(&self) -> &MediaInfo;
    fn read_audio(&mut self) -> Result<AudioRead, String>;
    fn read_video(&mut self, wanted: FrameWanted) -> Result<VideoRead, String>;
    /// 定位到不晚于 `position_us` 的地方。超过结尾时停在结尾，之后读出的都是结束。
    fn seek(&mut self, position_us: u64) -> Result<(), String>;
    /// 换成 `tracks` 里选中的字幕和音轨。音轨从下一次定位起换，字幕好了由 [`Self::subtitle`] 报。
    fn select(&mut self, _tracks: &Tracks) {}
    fn subtitle(&mut self) -> SubtitleState {
        SubtitleState::Settled
    }
    /// 只让画面从 `position_us` 重来，声音不动。
    fn restart_picture(&mut self, _position_us: u64) {}
}

/// 要放的本地文件。扩展名取资源库里的，在线条目的缓存文件名不一定带。
#[derive(Clone, Debug)]
pub(crate) struct MediaSource {
    pub path: PathBuf,
    pub extension: String,
}

type Opener = fn(&Path) -> Result<Box<dyn StreamDecoder>, String>;

/// 按文件选解码器。
///
/// 开头是 RIFF/WAVE 的用自有解析；视频见 [`open_video`]；WMA 只交给媒体基础（只有 Windows 有），symphonia 先探测只会
/// 白扫一遍；其余音频由 symphonia 解，其中 [`media_formats::SYSTEM_FIRST`] 里的先试媒体基础。
/// 前一个打不开时换下一个。都打不开时返回第一个的原因，它最贴近这个扩展名。
pub(super) fn open_decoder(source: &MediaSource) -> Result<Box<dyn StreamDecoder>, String> {
    let extension = source.extension.as_str();
    let compressed: (&str, Opener) = ("symphonia", super::compressed::open);
    let system = system();
    let mut openers = Vec::new();
    if super::wav::is_wave(&source.path)? {
        openers.push(("WAV", super::wav::open as Opener));
        openers.extend(system);
    } else if media_formats::is_video(extension) {
        return open_video(&source.path);
    } else if media_formats::listed(media_formats::SYSTEM_AUDIO, extension) {
        openers.extend(system);
    } else if media_formats::listed(media_formats::SYSTEM_FIRST, extension) {
        openers.extend(system);
        openers.push(compressed);
    } else {
        openers.push(compressed);
        openers.extend(system);
    }
    let mut tries = Tries::new(&source.path);
    for opener in openers {
        if let Some(decoder) = tries.open(opener) {
            return Ok(decoder);
        }
    }
    Err(tries.reason())
}

/// 系统自带的解码器，只有 Windows 有。
fn system() -> Option<(&'static str, Opener)> {
    #[cfg(windows)]
    return Some(("媒体基础", super::media_foundation::open));
    #[cfg(not(windows))]
    None
}

/// 视频由媒体基础还是 ffmpeg 解。
///
/// 媒体基础能用显卡，也不用等下载，能放的先给它；它不画字幕、不换音轨，也解不了 10 位 H.264 这类，这些给 ffmpeg。
/// ffmpeg 还没下载时先用媒体基础放着，在后台下载，下次打开就有字幕；媒体基础放不了的才等下载。
/// 媒体基础只解得出声音时也换 ffmpeg，它也不行再退回只放声音。
fn open_video(path: &Path) -> Result<Box<dyn StreamDecoder>, String> {
    let ffmpeg: (&str, Opener) = ("ffmpeg", super::ffmpeg::open);
    let mut tries = Tries::new(path);
    let Some(system) = system() else {
        return tries.open(ffmpeg).ok_or_else(|| tries.reason());
    };
    let at_hand = super::ffmpeg::at_hand();
    let better = at_hand && super::ffmpeg::better_than_system(path);
    if better && let Some(decoder) = tries.open(ffmpeg) {
        return Ok(decoder);
    }
    let played = tries.open(system);
    if played.as_ref().is_some_and(|decoder| decoder.info().video) {
        if !at_hand {
            super::ffmpeg::fetch_for_next_time();
        }
        return played.ok_or_else(|| tries.reason());
    }
    if !better && let Some(decoder) = tries.open(ffmpeg) {
        return Ok(decoder);
    }
    played.ok_or_else(|| tries.reason())
}

/// 挨个试解码器，记下第一个打不开的原因。
struct Tries<'a> {
    path: &'a Path,
    first_error: Option<String>,
}

impl<'a> Tries<'a> {
    fn new(path: &'a Path) -> Self {
        Self {
            path,
            first_error: None,
        }
    }

    fn open(&mut self, (name, open): (&str, Opener)) -> Option<Box<dyn StreamDecoder>> {
        open(self.path)
            .inspect_err(|error| {
                eprintln!(
                    "Nana 流式解码器 {name} 打不开 {}：{error}",
                    self.path.display()
                );
                self.first_error.get_or_insert_with(|| error.clone());
            })
            .ok()
    }

    fn reason(self) -> String {
        self.first_error
            .unwrap_or_else(|| "当前构建没有能边读边解这种文件的解码器".into())
    }
}
