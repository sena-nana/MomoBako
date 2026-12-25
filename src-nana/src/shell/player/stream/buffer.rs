//! 解码线程、声音线程和界面共用的缓冲。
//!
//! 声音最多留 2 秒，画面最多留 1 秒、而且不超过 [`VIDEO_BYTE_LIMIT`] 字节。放不下时解码线程等着，内存不随时长增长。
//! 每次跳转换一个代次、清空缓冲；解码线程写入前核对代次，旧跳转解出来的东西进不来。

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::clock::MediaClock;
use super::decoder::{AudioFormat, MediaInfo, StreamFrame};

/// 声音缓冲的上限。
pub(super) const AUDIO_LIMIT_US: u64 = 2_000_000;
/// 画面缓冲的时间上限。
pub(super) const VIDEO_LIMIT_US: u64 = 1_000_000;
/// 画面缓冲的字节上限。1280×720 的一帧约 3.5 MiB，够 30 帧的视频留满 1 秒；更大或更密的画面留得短一些。
pub(super) const VIDEO_BYTE_LIMIT: usize = 128 * 1024 * 1024;

/// 等着放的声音，按播放顺序首尾相接。
#[derive(Debug, Default)]
pub(super) struct AudioQueue {
    format: Option<AudioFormat>,
    samples: VecDeque<i16>,
    /// 队首那一帧的播放位置 = `origin_us` + `taken` 帧的时长。
    origin_us: u64,
    taken: u64,
}

impl AudioQueue {
    fn new(format: Option<AudioFormat>) -> Self {
        Self {
            format,
            ..Self::default()
        }
    }

    fn channels(&self) -> usize {
        self.format
            .map_or(1, |format| usize::from(format.channels.max(1)))
    }

    /// 等着放的帧数。
    pub(super) fn frames(&self) -> usize {
        self.samples.len() / self.channels()
    }

    /// 还能放进多少帧。
    pub(super) fn room(&self) -> usize {
        let limit = self
            .format
            .map_or(0, |format| format.us_to_frames(AUDIO_LIMIT_US));
        usize::try_from(limit)
            .unwrap_or(usize::MAX)
            .saturating_sub(self.frames())
    }

    /// 队首的播放位置。
    pub(super) fn front_us(&self) -> u64 {
        let played = self
            .format
            .map_or(0, |format| format.frames_to_us(self.taken));
        self.origin_us.saturating_add(played)
    }

    /// 队尾之后的播放位置，也就是下一段声音该接上的地方。
    pub(super) fn end_us(&self) -> u64 {
        let total = self.taken.saturating_add(self.frames() as u64);
        let length = self.format.map_or(0, |format| format.frames_to_us(total));
        self.origin_us.saturating_add(length)
    }

    /// 接上一段整帧的样本，最多收到上限为止，返回收下的帧数。
    pub(super) fn push(&mut self, samples: &[i16]) -> usize {
        let channels = self.channels();
        let frames = (samples.len() / channels).min(self.room());
        self.samples.extend(&samples[..frames * channels]);
        frames
    }

    /// 接上 `frames` 帧静音，返回收下的帧数。
    pub(super) fn push_silence(&mut self, frames: u64) -> usize {
        let frames = usize::try_from(frames)
            .unwrap_or(usize::MAX)
            .min(self.room());
        let length = self.samples.len() + frames * self.channels();
        self.samples.resize(length, 0);
        frames
    }

    /// 从队首取走最多 `frames` 帧。
    pub(super) fn take(&mut self, frames: usize) -> Vec<i16> {
        let frames = frames.min(self.frames());
        self.taken += frames as u64;
        self.samples.drain(..frames * self.channels()).collect()
    }

    /// 丢掉 `position_us` 以前的声音。没有声卡时用它跟着时钟走。
    pub(super) fn discard_before(&mut self, position_us: u64) {
        let Some(format) = self.format else {
            return;
        };
        let behind = position_us.saturating_sub(self.front_us());
        let frames = usize::try_from(format.us_to_frames(behind))
            .unwrap_or(usize::MAX)
            .min(self.frames());
        self.taken += frames as u64;
        self.samples.drain(..frames * self.channels());
    }

    fn restart(&mut self, position_us: u64) {
        self.samples.clear();
        self.origin_us = position_us;
        self.taken = 0;
    }
}

/// 等着显示的画面，按时间从早到晚。
#[derive(Debug, Default)]
pub(super) struct VideoQueue {
    frames: VecDeque<Arc<StreamFrame>>,
    bytes: usize,
}

impl VideoQueue {
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.frames.len()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    #[cfg(test)]
    pub(super) fn bytes(&self) -> usize {
        self.bytes
    }

    /// 队尾画面的结束时间。
    pub(super) fn end_us(&self) -> Option<u64> {
        self.frames.back().map(|frame| frame.end_us)
    }

    /// 队里画面从头到尾的时长。
    pub(super) fn span_us(&self) -> u64 {
        match (self.frames.front(), self.frames.back()) {
            (Some(first), Some(last)) => last.end_us.saturating_sub(first.start_us),
            _ => 0,
        }
    }

    /// 时间已经留够，不用再解。
    pub(super) fn full(&self) -> bool {
        self.span_us() >= VIDEO_LIMIT_US
    }

    /// 放得下就收下；放不下原样交回。空队总能收下一帧，否则一帧就超限的画面永远放不出来。
    pub(super) fn push(&mut self, frame: StreamFrame) -> Result<(), StreamFrame> {
        let over = self.bytes.saturating_add(frame.rgba.len()) > VIDEO_BYTE_LIMIT;
        if !self.is_empty() && (over || self.full()) {
            return Err(frame);
        }
        self.bytes += frame.rgba.len();
        self.frames.push_back(Arc::new(frame));
        Ok(())
    }

    /// 丢掉已经被后一帧顶替的画面，队首留着现在该显示的那一帧。
    pub(super) fn drop_replaced(&mut self, position_us: u64) {
        while self
            .frames
            .get(1)
            .is_some_and(|next| next.start_us <= position_us)
        {
            self.pop();
        }
    }

    /// 队首该显示了：已经到了它的时间，或者跳转以后还没有画面（`first`）。
    fn due(&self, position_us: u64, first: bool) -> bool {
        self.frames
            .front()
            .is_some_and(|frame| first || frame.start_us <= position_us)
    }

    fn pop(&mut self) -> Option<Arc<StreamFrame>> {
        let frame = self.frames.pop_front()?;
        self.bytes -= frame.rgba.len();
        Some(frame)
    }

    fn clear(&mut self) {
        self.frames.clear();
        self.bytes = 0;
    }
}

/// 一次播放会话的全部可变状态。
#[derive(Debug)]
pub(super) struct State {
    pub info: MediaInfo,
    /// 跳转代次，每次跳转加一。
    pub generation: u64,
    /// 这一代从哪里开始放。
    pub target_us: u64,
    pub playing: bool,
    pub volume: f32,
    pub stop: bool,
    /// 解码线程已经退出，文件也关上了。
    pub closed: bool,
    /// 中途解不下去的原因。缓冲里的内容放完以后才报。
    pub error: Option<String>,
    pub clock: MediaClock,
    /// 时钟由声卡带着走。没有音轨、没有声卡、音轨已经放完时为假。
    pub by_device: bool,
    /// 没有能用的声卡。
    pub no_device: bool,
    pub audio: AudioQueue,
    pub video: VideoQueue,
    /// 音轨读到结尾，声音都进了缓冲。
    pub audio_done: bool,
    /// 画面读到结尾，都进了缓冲。
    pub video_done: bool,
    /// 两条轨都读到结尾，内容都进了缓冲。
    pub ended_reading: bool,
    /// 这一代内容的结尾。读到结尾才知道。
    pub end_us: u64,
    /// 界面已经拿走过这一代的画面。
    pub frame_shown: bool,
    /// 最近拿走的画面。离开再回到预览页时还要画它。
    pub shown: Option<Arc<StreamFrame>>,
    /// 画面显示的尺寸（设备像素）。
    pub view: (u32, u32),
    /// 换过几次字幕或音轨。解码线程据此知道又选了别的。
    pub choice: u64,
    /// 选中的字幕还没画上去。
    pub switching: bool,
    /// 换字幕以后画面重来，第一帧还没给出去。
    pub repaint: bool,
}

impl State {
    pub(super) fn new(info: MediaInfo) -> Self {
        Self {
            generation: 0,
            target_us: 0,
            playing: false,
            volume: 1.0,
            stop: false,
            closed: false,
            error: None,
            clock: MediaClock::at(0),
            by_device: info.audio.is_some(),
            no_device: false,
            audio: AudioQueue::new(info.audio),
            video: VideoQueue::default(),
            audio_done: false,
            video_done: false,
            ended_reading: false,
            end_us: 0,
            frame_shown: false,
            shown: None,
            view: super::DEFAULT_VIEW,
            choice: 0,
            switching: false,
            repaint: false,
            info,
        }
    }

    /// 跳转：换代次、清空缓冲，时钟停在新位置等数据。
    pub(super) fn seek(&mut self, position_us: u64) {
        let target = self
            .info
            .duration_us
            .map_or(position_us, |duration| position_us.min(duration));
        self.generation = self.generation.wrapping_add(1);
        self.target_us = target;
        self.clock.seek(target);
        self.audio.restart(target);
        self.video.clear();
        self.by_device = self.info.audio.is_some() && !self.no_device;
        self.error = None;
        self.audio_done = false;
        self.video_done = false;
        self.ended_reading = false;
        self.frame_shown = false;
        self.repaint = false;
    }

    /// 换了字幕：丢掉解好的画面，返回该从哪里重来。声音和时钟照走，屏幕上留着旧的一帧，直到新的解出来。
    pub(super) fn repaint(&mut self, now: Instant) -> u64 {
        let position = self.position(now);
        self.video.clear();
        self.video_done = false;
        self.ended_reading = false;
        self.repaint = true;
        self.switching = false;
        position
    }

    /// 新位置的数据够开始放了。有画面时先等第一帧，免得声音先跑出去。
    pub(super) fn ready(&self) -> bool {
        let waiting_for_picture = self.info.video && !self.video_done;
        self.ended_reading
            || if waiting_for_picture {
                !self.video.is_empty() || self.frame_shown
            } else {
                self.audio.frames() > 0 || self.audio_done
            }
    }

    /// 时钟不归声卡管时，按播放意图和数据开走或停下。声卡带着的时钟由声音线程开停。
    pub(super) fn follow_system_clock(&mut self, now: Instant) {
        if self.by_device {
            return;
        }
        // 已经走起来的不因为一时没数据停下，画面晚了由解码线程丢帧追上。
        if !self.playing {
            self.clock.stop(now);
        } else if self.ready() {
            self.clock.start(now);
        }
    }

    /// 声卡没了：时钟从当前位置改按系统时间走。
    pub(super) fn lose_device(&mut self, now: Instant) {
        self.no_device = true;
        self.clock.release(now);
        self.by_device = false;
        self.follow_system_clock(now);
    }

    /// 现在的播放位置。读到结尾以后不超过结尾。
    pub(super) fn position(&mut self, now: Instant) -> u64 {
        self.follow_system_clock(now);
        let position = self.clock.position(now);
        if self.ended_reading {
            position.min(self.end_us)
        } else {
            position
        }
    }

    /// 放完了。
    pub(super) fn finished(&mut self, now: Instant) -> bool {
        self.ended_reading && !self.by_device && self.position(now) >= self.end_us
    }

    /// 取走现在该显示的一帧。没到换画面的时候为空。
    pub(super) fn take_frame(&mut self, now: Instant) -> Option<Arc<StreamFrame>> {
        let position = self.position(now);
        self.video.drop_replaced(position);
        if !self.video.due(position, !self.frame_shown || self.repaint) {
            return None;
        }
        self.frame_shown = true;
        self.repaint = false;
        self.shown = self.video.pop();
        self.shown.clone()
    }
}

/// 状态和叫醒两个线程的条件变量。
#[derive(Debug)]
pub(super) struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    pub(super) fn new(state: State) -> Self {
        Self {
            state: Mutex::new(state),
            changed: Condvar::new(),
        }
    }

    /// 持锁的代码都不会让状态停在半路，别的线程 panic 过也照常用。
    pub(super) fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 等别的线程改状态，最多等 `limit`；没有上限时一直等到有人叫醒。
    pub(super) fn wait<'a>(
        &self,
        state: MutexGuard<'a, State>,
        limit: Option<Duration>,
    ) -> MutexGuard<'a, State> {
        match limit {
            Some(limit) => {
                self.changed
                    .wait_timeout(state, limit)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0
            }
            None => self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner),
        }
    }

    pub(super) fn notify(&self) {
        self.changed.notify_all();
    }

    /// 改状态并叫醒两个线程。
    pub(super) fn update<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let result = change(&mut self.lock());
        self.changed.notify_all();
        result
    }
}
