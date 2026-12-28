//! 流式播放的单元测试。
//!
//! 解码器和声音输出都是假的，或者读仓库里的小样本文件，不打开声卡。假声卡放了多少帧由测试给出，
//! 等线程做完一件事时轮询状态，不靠固定的睡眠时长。

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::buffer::{
    AUDIO_LIMIT_US, AudioQueue, State, VIDEO_BYTE_LIMIT, VIDEO_LIMIT_US, VideoQueue,
};
use super::decoder::{
    AudioChunk, AudioFormat, AudioRead, FrameWanted, MediaInfo, StreamDecoder, StreamFrame,
    SubtitleState, VideoRead,
};
use super::output::{AudioOutput, OpenOutput};
use super::{StreamHandle, StreamParts, TrackName, TrackPick, Tracks};
use crate::host_api::PlaybackMediaPlugin;

mod files;
mod session;
mod shell;
mod switching;

const FORMAT: AudioFormat = AudioFormat {
    sample_rate: 1_000,
    channels: 1,
};
/// 假画面每秒 20 帧。
const FRAME_US: u64 = 50_000;
/// 假声音每段 100 毫秒。
const CHUNK_US: u64 = 100_000;

/// 一直等到条件成立。十秒还不成立就是卡住了。
fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(Instant::now() < deadline, "等不到：{what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// 假解码器的脚本和它留下的记录。
#[derive(Default)]
struct Script {
    length_us: u64,
    audio: bool,
    video: bool,
    /// 声音读到这里就报错。
    audio_breaks_at: Option<u64>,
    /// 解码器放掉了没有。
    dropped: AtomicBool,
    /// 为真时跳转停在里面不返回，模拟慢速磁盘。
    hold_seek: AtomicBool,
    seeks: Mutex<Vec<u64>>,
    /// 画面单独重来过的位置。
    repaints: Mutex<Vec<u64>>,
    /// 选中的字幕的情况，选了以后才报。
    subtitle: Mutex<Option<SubtitleState>>,
    /// 一换字幕就报好了。先写进 `subtitle` 的话，可能在换以前就被取走。
    ready_at_once: bool,
    tracks: Tracks,
    selected: Mutex<Vec<Tracks>>,
    audio_reads: AtomicU32,
}

impl Script {
    fn new(length_ms: u64, audio: bool, video: bool) -> Self {
        Self {
            length_us: length_ms * 1_000,
            audio,
            video,
            ..Self::default()
        }
    }
}

/// 声音样本的值是它所在的毫秒数（对 10000 取余），画面的第一个字节是帧号，测试据此认出内容来自哪里。
struct FakeDecoder {
    script: Arc<Script>,
    info: MediaInfo,
    audio_at: u64,
    video_at: u64,
}

impl FakeDecoder {
    fn new(script: Arc<Script>) -> Self {
        Self {
            info: MediaInfo {
                duration_us: Some(script.length_us),
                audio: script.audio.then_some(FORMAT),
                video: script.video,
                tracks: script.tracks.clone(),
            },
            script,
            audio_at: 0,
            video_at: 0,
        }
    }
}

impl Drop for FakeDecoder {
    fn drop(&mut self) {
        self.script.dropped.store(true, Ordering::SeqCst);
    }
}

impl StreamDecoder for FakeDecoder {
    fn info(&self) -> &MediaInfo {
        &self.info
    }

    fn read_audio(&mut self) -> Result<AudioRead, String> {
        self.script.audio_reads.fetch_add(1, Ordering::SeqCst);
        if self
            .script
            .audio_breaks_at
            .is_some_and(|at| self.audio_at >= at)
        {
            return Err("音轨坏了".into());
        }
        if self.audio_at >= self.script.length_us {
            return Ok(AudioRead::End);
        }
        let start_us = self.audio_at;
        let end = (start_us + CHUNK_US).min(self.script.length_us);
        self.audio_at = end;
        Ok(AudioRead::Chunk(AudioChunk {
            start_us,
            samples: (start_us / 1_000..end / 1_000)
                .map(|ms| (ms % 10_000) as i16)
                .collect(),
        }))
    }

    fn read_video(&mut self, wanted: FrameWanted) -> Result<VideoRead, String> {
        if self.video_at >= self.script.length_us {
            return Ok(VideoRead::End);
        }
        let start_us = self.video_at;
        let end_us = start_us + FRAME_US;
        self.video_at = end_us;
        if end_us <= wanted.from_us {
            return Ok(VideoRead::Skipped);
        }
        let mut frame = frame(start_us, 8);
        // 第二个字节是选过几次，认得出画面换没换。
        frame.rgba[1] = self.script.selected.lock().expect("记录").len() as u8;
        Ok(VideoRead::Frame(frame))
    }

    fn seek(&mut self, position_us: u64) -> Result<(), String> {
        self.script.seeks.lock().expect("记录").push(position_us);
        while self.script.hold_seek.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
        // 真的解码器只能落在前面的包和关键帧上。
        self.audio_at = position_us / CHUNK_US * CHUNK_US;
        self.video_at = position_us / 1_000_000 * 1_000_000;
        Ok(())
    }

    fn select(&mut self, tracks: &Tracks) {
        let mut selected = self.script.selected.lock().expect("记录");
        selected.push(tracks.clone());
        if self.script.ready_at_once {
            *self.script.subtitle.lock().expect("状态") = Some(SubtitleState::Ready);
        }
    }

    fn subtitle(&mut self) -> SubtitleState {
        if self.script.selected.lock().expect("记录").is_empty() {
            return SubtitleState::Settled;
        }
        let mut subtitle = self.script.subtitle.lock().expect("状态");
        match *subtitle {
            Some(SubtitleState::Preparing) => SubtitleState::Preparing,
            _ => subtitle.take().unwrap_or(SubtitleState::Settled),
        }
    }

    fn restart_picture(&mut self, position_us: u64) {
        self.script.repaints.lock().expect("记录").push(position_us);
        self.video_at = position_us / FRAME_US * FRAME_US;
    }
}

fn frame(start_us: u64, bytes: usize) -> StreamFrame {
    let mut rgba = vec![0; bytes];
    if let Some(first) = rgba.first_mut() {
        *first = (start_us / FRAME_US % 256) as u8;
    }
    StreamFrame {
        edition: 0,
        start_us,
        end_us: start_us + FRAME_US,
        width: 2,
        height: 1,
        rgba,
    }
}

/// 假声卡。放了多少帧由测试写进 `played`。
#[derive(Default)]
struct Card {
    opened: AtomicU32,
    /// 打不开。
    missing: AtomicBool,
    /// 打开以后下一次调用报错，模拟拔掉。
    unplugged: AtomicBool,
    running: AtomicBool,
    played: AtomicU64,
    written: Mutex<Vec<i16>>,
    volumes: Mutex<Vec<f32>>,
    closed: AtomicU32,
}

struct FakeOutput(Arc<Card>);

/// 假声卡的缓冲：200 毫秒。
const CARD_FRAMES: usize = 200;

impl AudioOutput for FakeOutput {
    fn writable(&mut self) -> Result<usize, String> {
        if self.0.unplugged.swap(false, Ordering::SeqCst) {
            return Err("设备拔掉了".into());
        }
        let written = self.0.written.lock().expect("样本").len();
        let played = self.0.played.load(Ordering::SeqCst) as usize;
        Ok((played.min(written) + CARD_FRAMES).saturating_sub(written))
    }

    fn write(&mut self, samples: &[i16]) -> Result<(), String> {
        self.0.written.lock().expect("样本").extend(samples);
        Ok(())
    }

    fn start(&mut self) -> Result<(), String> {
        self.0.running.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn pause(&mut self) -> Result<(), String> {
        self.0.running.store(false, Ordering::SeqCst);
        Ok(())
    }

    fn reset(&mut self) -> Result<(), String> {
        self.0.running.store(false, Ordering::SeqCst);
        self.0.played.store(0, Ordering::SeqCst);
        self.0.written.lock().expect("样本").clear();
        Ok(())
    }

    fn played(&mut self) -> Result<u64, String> {
        Ok(self.0.played.load(Ordering::SeqCst))
    }

    fn set_volume(&mut self, volume: f32) -> Result<(), String> {
        self.0.volumes.lock().expect("音量").push(volume);
        Ok(())
    }
}

impl Drop for FakeOutput {
    fn drop(&mut self) {
        self.0.closed.fetch_add(1, Ordering::SeqCst);
    }
}

impl Card {
    fn opener(self: &Arc<Self>) -> OpenOutput {
        let card = self.clone();
        Box::new(move |format| {
            assert_eq!(format, FORMAT);
            card.opened.fetch_add(1, Ordering::SeqCst);
            if card.missing.load(Ordering::SeqCst) {
                return Err("没有声音设备".into());
            }
            card.played.store(0, Ordering::SeqCst);
            card.written.lock().expect("样本").clear();
            Ok(Box::new(FakeOutput(card.clone())))
        })
    }

    fn first_sample(&self) -> Option<i16> {
        self.written.lock().expect("样本").first().copied()
    }
}

/// 用假解码器和可选的假声卡开一个会话。
fn start(script: &Arc<Script>, card: Option<&Arc<Card>>) -> StreamHandle {
    let script = script.clone();
    StreamHandle::start(
        Box::new(move || Ok(Box::new(FakeDecoder::new(script)) as Box<dyn StreamDecoder>)),
        card.map(Card::opener),
    )
    .expect("打开假会话")
}

fn parts(stream: &StreamHandle) -> StreamParts {
    StreamParts {
        session: stream.paused_session("repo"),
        stream: stream.clone(),
    }
}

/// 等两个线程都退出。
fn join(threads: Vec<std::thread::JoinHandle<()>>) {
    wait_until("播放线程退出", || {
        threads.iter().all(std::thread::JoinHandle::is_finished)
    });
}

impl StreamHandle {
    /// 取出线程句柄，放掉会话以后还能看它们退出没有。
    fn threads(&self) -> Vec<std::thread::JoinHandle<()>> {
        std::mem::take(&mut *self.session.threads.lock().expect("线程"))
    }

    /// 同一时刻缓冲里的声音帧数、画面时长、画面字节。
    fn buffered(&self) -> (usize, u64, usize) {
        let state = self.session.shared.lock();
        (
            state.audio.frames(),
            state.video.span_us(),
            state.video.bytes(),
        )
    }
}
