//! 用 ffmpeg 边读边解：系统解不了的视频，和有字幕的视频。
//!
//! 画面和声音各起一个 ffmpeg，原始像素和样本从标准输出读进来；读得慢时管道满了它自己会等，暂停时不占处理器。
//! 选中的字幕直接画在画面上，样式、位置和特效由 libass 处理（`ffmpeg/subtitles.rs` 选哪一条、怎么拿出来，
//! `ffmpeg/process.rs` 起进程）。跳转就是从新位置重起。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::backend::services::external_tools;
use crate::backend::services::media_probe::{MediaPicture, MediaProbe, probe};

use super::decoder::{
    AudioChunk, AudioFormat, AudioRead, FrameWanted, MediaInfo, StreamDecoder, StreamFrame,
    SubtitleState, VideoRead,
};
use super::picture::{Crop, fitted};
use super::tracks::Tracks;

mod names;
mod process;
mod subtitles;
#[cfg(test)]
mod tests;

use process::{Pipe, Workspace};
use subtitles::{Burn, Extracted, Extraction, Subtitle};

/// 声音统一换成这个格式，声卡和时钟不用管原来是几个声道。
const AUDIO: AudioFormat = AudioFormat {
    sample_rate: 48_000,
    channels: 2,
};
/// 一次读多少声音：100 毫秒。
const AUDIO_BYTES: usize = 48_000 / 10 * 4;
/// 没写帧率时按 30 帧算。
const DEFAULT_RATE: f64 = 30.0;
/// 每秒最多给这么多帧，再多显示器也换不过来。
const MAX_RATE: f64 = 60.0;
/// 拖着窗口改大小时，隔这么久才按新尺寸重起一次。
const RESIZE_EVERY: Duration = Duration::from_millis(500);
/// 比全长短这么多才算提前结束。声音和画面本来就可能差一点。
const EARLY_END_US: u64 = 10_000_000;
/// 内封字幕取出来之前最多等这么久再开始放。小文件一下就好，不用中途再换画面。
const SUBTITLE_WAIT: Duration = Duration::from_millis(300);

/// 能不能用 ffmpeg。测试和离屏验收的结果不能随本机装没装 ffmpeg 变，默认不用，要用的测试自己打开。
static ENABLED: AtomicBool = AtomicBool::new(!cfg!(any(test, feature = "acceptance")));

fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

#[cfg(test)]
pub(crate) fn allow_in_tests() {
    ENABLED.store(true, Ordering::Relaxed);
}

/// ffmpeg 现在就能用，不用等下载。
pub(super) fn at_hand() -> bool {
    enabled() && external_tools::ffmpeg_at_hand()
}

/// 在后台下载，这一次不等。装过的什么都不做。
pub(super) fn fetch_for_next_time() {
    if !enabled() {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("nana-ffmpeg-fetch".into())
        // 下载失败由那边记日志。
        .spawn(|| drop(external_tools::ensure_ffmpeg_ready()));
    if let Err(error) = spawned {
        eprintln!("Nana 下载 ffmpeg 的线程起不来：{error}");
    }
}

/// 这个视频该直接用 ffmpeg：有字幕或不止一条音轨可换，或者是媒体基础解不了的 10 位 H.264。
pub(super) fn better_than_system(path: &Path) -> bool {
    let probe = match probe(&external_tools::input_path(path)) {
        Ok(probe) => probe,
        Err(error) => {
            eprintln!("Nana 看不出 {} 有没有字幕：{error}", path.display());
            return false;
        }
    };
    let deep = probe
        .picture
        .as_ref()
        .is_some_and(|picture| picture.codec == "h264" && picture.pixels.contains("p10"));
    let choices = probe.audio.len() > 1 || !subtitles::list(path, &probe).is_empty();
    (deep || choices) && decodes(path)
}

/// 真的解一帧和一小段声音试试。列得出流不等于解得开，本机的 ffmpeg 可能缺解码器，这时该留给系统。
fn decodes(path: &Path) -> bool {
    let tried = Workspace::create().and_then(|workspace| {
        let args = ["-frames:v", "1", "-t", "0.2", "-f", "null"];
        workspace
            .decode(&external_tools::input_path(path), 0, &args, "try.log")?
            .outcome()
    });
    tried
        .inspect_err(|error| eprintln!("Nana ffmpeg 解不了 {}：{error}", path.display()))
        .is_ok()
}

/// 打开。没有 ffmpeg 时会等它下载完。
pub(super) fn open(path: &Path) -> Result<Box<dyn StreamDecoder>, String> {
    if !enabled() {
        return Err("当前构建没有能解视频的解码器".into());
    }
    external_tools::ensure_ffmpeg_ready()
        .map_err(|error| format!("放这个视频要用 ffmpeg，但它没有准备好：{error}"))?;
    Ok(Box::new(FfmpegStream::open(path)?))
}

struct FfmpegStream {
    path: PathBuf,
    info: MediaInfo,
    probe: MediaProbe,
    /// 能显示的字幕，和 `info.tracks` 里的一一对应。
    subtitles: Vec<Subtitle>,
    picture: Option<MediaPicture>,
    /// 放哪一条音轨。
    sound: Option<usize>,
    rate: (u32, u32),
    /// 字幕画什么。内封的取出来以前是空的。
    burn: Option<Burn>,
    extraction: Option<Extraction>,
    extracted: Extracted,
    /// 换字幕的结果，等解码线程来问。
    news: Option<SubtitleState>,
    video: Option<Frames>,
    /// 下一次起画面进程时从哪里开始。
    video_from: u64,
    resized: Option<Instant>,
    audio: Option<Sound>,
    audio_from: u64,
    /// 放在最后：上面的进程都收掉以后才删临时文件夹。
    workspace: Workspace,
}

/// 正在出画面的一个进程。
struct Frames {
    pipe: Pipe,
    from_us: u64,
    size: (u32, u32),
    count: u64,
}

/// 正在出声音的一个进程。
struct Sound {
    pipe: Pipe,
    from_us: u64,
    frames: u64,
}

impl FfmpegStream {
    fn open(path: &Path) -> Result<Self, String> {
        let path = external_tools::input_path(path);
        let probe = probe(&path)?;
        let sound = default_sound(&probe);
        if probe.picture.is_none() && sound.is_none() {
            return Err("没有可解的画面或音轨".into());
        }
        let subtitles = match probe.picture {
            Some(_) => subtitles::list(&path, &probe),
            None => Vec::new(),
        };
        let shown = subtitles::choose(&subtitles, subtitles::dubbed(&probe));
        let workspace = Workspace::create()?;
        let mut stream = Self {
            info: MediaInfo {
                duration_us: probe.duration_us,
                audio: sound.map(|_| AUDIO),
                video: probe.picture.is_some(),
                tracks: Tracks {
                    subtitles: names::subtitles(&subtitles),
                    sounds: names::sounds(&probe.audio),
                    subtitle: shown,
                    sound: probe
                        .audio
                        .iter()
                        .position(|track| Some(track.index) == sound)
                        .unwrap_or(0),
                },
            },
            rate: rational(probe.picture.as_ref().and_then(|picture| picture.rate)),
            picture: probe.picture.clone(),
            probe,
            subtitles,
            sound,
            burn: None,
            extraction: None,
            extracted: Extracted::default(),
            news: None,
            video: None,
            video_from: 0,
            resized: None,
            audio: None,
            audio_from: 0,
            workspace,
            path,
        };
        stream.prepare_first(shown);
        Ok(stream)
    }

    /// 开始放之前准备默认的字幕，稍等一下，来得及的第一帧就带上。
    fn prepare_first(&mut self, shown: Option<usize>) {
        if shown.is_none() {
            return;
        }
        self.show(shown);
        let deadline = Instant::now() + SUBTITLE_WAIT;
        while self.extraction.is_some() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
            self.collect_subtitle();
        }
        // 画面还没开始，用不着重来。
        self.news = self.news.filter(|news| *news != SubtitleState::Ready);
    }

    /// 换成第几条字幕，为空时不显示。要从视频里取的先照旧画，取好再换；拿不出来的改成不带字幕。
    fn show(&mut self, subtitle: Option<usize>) {
        self.extraction = None;
        let Some(subtitle) = subtitle.and_then(|index| self.subtitles.get(index)) else {
            self.burn = None;
            self.news = Some(SubtitleState::Ready);
            return;
        };
        self.news = None;
        let prepared = subtitles::prepare(
            &self.path,
            &self.probe,
            subtitle,
            &self.extracted,
            &self.workspace,
        );
        match prepared {
            Ok((Some(burn), _)) => {
                self.burn = Some(burn);
                self.news = Some(SubtitleState::Ready);
            }
            Ok((None, extraction)) => self.extraction = extraction,
            Err(error) => self.lose_subtitle(&error),
        }
    }

    /// 内封字幕取好了就换上。
    fn collect_subtitle(&mut self) {
        let Some(extraction) = &mut self.extraction else {
            return;
        };
        let Some(result) = extraction.finished() else {
            return;
        };
        let track = extraction.track;
        self.extraction = None;
        match result {
            Ok(burn) => {
                self.extracted.tracks.push(track);
                self.burn = Some(burn);
                self.news = Some(SubtitleState::Ready);
            }
            Err(error) => self.lose_subtitle(&error),
        }
    }

    fn lose_subtitle(&mut self, error: &str) {
        eprintln!("Nana 字幕用不了，改成不显示：{error}");
        self.burn = None;
        self.news = Some(SubtitleState::Failed);
    }

    /// 按 `size` 从 [`Self::video_from`] 起画面进程。
    fn start_video(&mut self, picture: &MediaPicture, size: (u32, u32)) -> Result<(), String> {
        let graph = video_graph(
            picture,
            self.rate,
            size,
            self.video_from,
            self.burn.as_ref(),
        );
        let pipe = self.workspace.decode(
            &self.path,
            self.video_from,
            &[
                "-filter_complex",
                &graph,
                "-map",
                "[out]",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
            ],
            "video.log",
        )?;
        self.video = Some(Frames {
            pipe,
            from_us: self.video_from,
            size,
            count: 0,
        });
        Ok(())
    }

    /// 从还没读的那一帧起重新开始，换尺寸时用。
    fn restart_video(&mut self) {
        if let Some(frames) = self.video.take() {
            self.video_from = frames.from_us + frame_us(self.rate, frames.count);
        }
    }

    /// 画面读到头了。一帧都没有又是出错退出的，带字幕时去掉字幕再试一次，否则交回原因。
    fn video_ended(&mut self) -> Result<VideoRead, String> {
        let Some(frames) = &mut self.video else {
            return Ok(VideoRead::End);
        };
        if frames.count > 0 {
            let outcome = frames.pipe.outcome();
            let at = frames.from_us + frame_us(self.rate, frames.count);
            log_early_end("画面", outcome, at, self.info.duration_us);
            return Ok(VideoRead::End);
        }
        let Err(error) = frames.pipe.outcome() else {
            return Ok(VideoRead::End);
        };
        let from_us = frames.from_us;
        if self.burn.is_some() {
            self.lose_subtitle(&error);
            self.video = None;
            return Ok(VideoRead::Nothing);
        }
        if from_us > 0 {
            // 从片尾附近起的可能正好什么都没有，前面放过的不因此算失败。
            eprintln!("Nana 从 {from_us} 微秒起没有画面：{error}");
            return Ok(VideoRead::End);
        }
        Err(error)
    }
}

impl StreamDecoder for FfmpegStream {
    fn info(&self) -> &MediaInfo {
        &self.info
    }

    fn read_audio(&mut self) -> Result<AudioRead, String> {
        let Some(track) = self.sound else {
            return Ok(AudioRead::End);
        };
        if self.audio.is_none() {
            // 声音比画面晚开始、中间有空的，补上静音，时间才对得上。
            let map = format!("0:a:{track}");
            let rate = format!("aresample={}:async=1:first_pts=0", AUDIO.sample_rate);
            let pipe = self.workspace.decode(
                &self.path,
                self.audio_from,
                &["-map", &map, "-af", &rate, "-ac", "2", "-f", "s16le"],
                "audio.log",
            )?;
            self.audio = Some(Sound {
                pipe,
                from_us: self.audio_from,
                frames: 0,
            });
        }
        let Some(sound) = &mut self.audio else {
            return Ok(AudioRead::End);
        };
        let bytes = sound.pipe.read(AUDIO_BYTES)?;
        if bytes.len() < 4 {
            let outcome = sound.pipe.outcome();
            if sound.frames == 0 {
                outcome?;
            } else {
                let at = sound.from_us + AUDIO.frames_to_us(sound.frames);
                log_early_end("声音", outcome, at, self.info.duration_us);
            }
            return Ok(AudioRead::End);
        }
        let samples: Vec<i16> = bytes
            .chunks_exact(2)
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        let start_us = sound.from_us + AUDIO.frames_to_us(sound.frames);
        sound.frames += (samples.len() / 2) as u64;
        Ok(AudioRead::Chunk(AudioChunk { start_us, samples }))
    }

    fn read_video(&mut self, wanted: FrameWanted) -> Result<VideoRead, String> {
        let Some(picture) = self.picture.clone() else {
            return Ok(VideoRead::End);
        };
        let size = frame_size(&picture, wanted.fit);
        let settled = self
            .resized
            .is_none_or(|resized| resized.elapsed() >= RESIZE_EVERY);
        if let Some(frames) = &self.video
            && settled
            && worth_resizing(frames.size, size)
        {
            self.resized = Some(Instant::now());
            self.restart_video();
        }
        if self.video.is_none() {
            self.start_video(&picture, size)?;
        }
        let Some(frames) = &mut self.video else {
            return Ok(VideoRead::End);
        };
        let (width, height) = frames.size;
        let length = width as usize * height as usize * 4;
        let rgba = frames.pipe.read(length)?;
        if rgba.len() < length {
            return self.video_ended();
        }
        let (from, count) = (frames.from_us, frames.count);
        frames.count += 1;
        let start_us = from + frame_us(self.rate, count);
        let end_us = from + frame_us(self.rate, count + 1);
        if end_us <= wanted.from_us {
            return Ok(VideoRead::Skipped);
        }
        Ok(VideoRead::Frame(StreamFrame {
            edition: 0,
            start_us,
            end_us,
            width,
            height,
            rgba,
        }))
    }

    fn seek(&mut self, position_us: u64) -> Result<(), String> {
        self.video = None;
        self.audio = None;
        self.video_from = position_us;
        self.audio_from = position_us;
        Ok(())
    }

    fn select(&mut self, tracks: &Tracks) {
        let sound = self.probe.audio.get(tracks.sound);
        self.sound = sound.map(|track| track.index);
        if self.info.tracks.subtitle != tracks.subtitle {
            self.show(tracks.subtitle);
        }
        self.info.tracks = tracks.clone();
    }

    fn subtitle(&mut self) -> SubtitleState {
        self.collect_subtitle();
        match self.news.take() {
            Some(SubtitleState::Failed) => {
                self.info.tracks.drop_subtitle();
                SubtitleState::Failed
            }
            Some(news) => news,
            None if self.extraction.is_some() => SubtitleState::Preparing,
            None => SubtitleState::Settled,
        }
    }

    fn restart_picture(&mut self, position_us: u64) {
        self.video = None;
        self.video_from = position_us;
    }
}

/// 第 `count` 帧离开头多远。
fn frame_us((top, bottom): (u32, u32), count: u64) -> u64 {
    let us = u128::from(count) * 1_000_000 * u128::from(bottom) / u128::from(top);
    u64::try_from(us).unwrap_or(u64::MAX)
}

/// 离片尾还远就读完了，多半是文件不完整或 ffmpeg 中途退出，记下来。已经放出来的照样算数。
fn log_early_end(what: &str, outcome: Result<(), String>, at: u64, duration: Option<u64>) {
    if let Err(error) = outcome {
        eprintln!("Nana {what}在 {at} 微秒处中断：{error}");
    } else if let Some(duration) = duration.filter(|duration| at + EARLY_END_US < *duration) {
        eprintln!("Nana {what}只到 {at} 微秒，全长 {duration} 微秒，文件可能不完整");
    }
}

/// 文件标成默认的音轨，没标时用第一条。
fn default_sound(probe: &MediaProbe) -> Option<usize> {
    let track = probe.audio.iter().find(|track| track.default);
    track.or(probe.audio.first()).map(|track| track.index)
}

/// 画面放进 `fit` 框里的尺寸。
fn frame_size(picture: &MediaPicture, fit: (u32, u32)) -> (u32, u32) {
    let (mut size, mut aspect) = ((picture.width, picture.height), picture.aspect);
    if picture.sideways {
        size = (size.1, size.0);
        aspect = (aspect.1, aspect.0);
    }
    let whole = Crop {
        x: 0,
        y: 0,
        width: size.0 as usize,
        height: size.1 as usize,
    };
    fitted(whole, aspect, fit)
}

/// 要不要为新的尺寸重起进程：变大了会糊，小得多了是白解；差一点的由界面缩放。
fn worth_resizing(now: (u32, u32), wanted: (u32, u32)) -> bool {
    wanted.0 > now.0 || wanted.1 > now.1 || now.0 > wanted.0 / 2 * 3
}

/// 帧率写成分数。ffmpeg 只列两位小数，影视常用的几个按标准的分数算。
fn rational(rate: Option<f64>) -> (u32, u32) {
    let rate = rate.unwrap_or(DEFAULT_RATE);
    for whole in [24_u32, 30, 60] {
        if (rate - f64::from(whole) * 1000.0 / 1001.0).abs() < 0.006 {
            return (whole * 1000, 1001);
        }
    }
    let rate = rate.clamp(1.0, MAX_RATE);
    ((rate * 1000.0).round() as u32, 1000)
}

/// 画面的处理步骤。
///
/// 算法：先按固定帧率取帧，之后第几帧就是第几个时刻，不用另外读时间戳；再缩到显示尺寸、换成 RGB；最后画字幕，
/// 这样小窗口里的字也是清楚的。进程从 `from_us` 起放，它眼里的时间从零开始，文字字幕按整片的时间写，
/// 所以画字幕前把时间加回去，画完再减掉。图形字幕和画面走同一个输入，不用换算；
/// 字幕先结束时画面直接过去，不然 ffmpeg 在结尾会想补上亿帧。
/// 没写色彩矩阵的高清片按 BT.709 换算，不然会偏色。
fn video_graph(
    picture: &MediaPicture,
    rate: (u32, u32),
    (width, height): (u32, u32),
    from_us: u64,
    burn: Option<&Burn>,
) -> String {
    let matrix = if !picture.color_stated && picture.height >= 720 {
        ":in_color_matrix=bt709"
    } else {
        ""
    };
    let base = format!(
        "[0:v:{}]fps={}/{}:start_time=0,scale={width}:{height}{matrix},setsar=1,format=rgb0",
        picture.index, rate.0, rate.1
    );
    let from = from_us as f64 / 1_000_000.0;
    match burn {
        None => format!("{base}[out]"),
        Some(Burn::Text { file, fonts }) => {
            let fonts = if *fonts { ":fontsdir=fonts" } else { "" };
            format!(
                "{base},setpts=PTS+{from:.6}/TB,\
                 subtitles=f={file}:original_size={}x{}{fonts},setpts=PTS-{from:.6}/TB[out]",
                picture.width, picture.height
            )
        }
        Some(Burn::Picture(track)) => format!(
            "{base}[picture];[0:s:{track}]scale={width}:{height}[words];\
             [picture][words]overlay=format=rgb:eof_action=pass[out]"
        ),
    }
}
