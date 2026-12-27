//! 动图的播放头：按每一帧自己的时长往前走，按文件写的遍数停下。
//!
//! 时间由宿主的计时器给，到点才换帧，不按固定帧率空转。下一帧还没解好时停在原地等，解好了接着走，不会为了
//! 追时间连跳几帧。

use std::sync::Arc;

use super::session::{Frame, Session};
use crate::backend::services::image_codec::AnimationInfo;

/// 一次最多补这么久，电脑睡醒以后不把睡着的时间补回来。
const LONGEST_STEP_MS: u64 = 1_000;

#[derive(Clone, Debug)]
pub(crate) struct Player {
    session: Session,
    pub info: AnimationInfo,
    /// 播放头在第几帧。画面可能还停在前一帧，等它解好。
    index: usize,
    /// 正显示的一帧。
    frame: Option<Arc<Frame>>,
    /// 播放头那一帧还没解好。
    waiting: bool,
    elapsed_ms: u64,
    playing: bool,
    /// 正拖着进度，先不走。
    held: bool,
    /// 放完了几遍。
    laps: u32,
    /// 该放的遍数放完了，停在最后一帧。
    finished: bool,
}

impl Player {
    pub(crate) fn new(session: Session, info: AnimationInfo) -> Self {
        let mut player = Self {
            session,
            info,
            index: 0,
            frame: None,
            waiting: true,
            elapsed_ms: 0,
            playing: true,
            held: false,
            laps: 0,
            finished: false,
        };
        player.show();
        player
    }

    /// 一共几帧。后面坏掉的不算。
    pub(crate) fn total(&self) -> usize {
        self.session.total().unwrap_or(self.info.frames)
    }

    pub(crate) fn index(&self) -> usize {
        self.index
    }

    pub(crate) fn playing(&self) -> bool {
        self.playing
    }

    /// 用户自己停住的，或者放完以后又拖到了别处；自己放完停下的不算。
    pub(crate) fn stopped(&self) -> bool {
        !self.playing && !self.finished
    }

    pub(crate) fn held(&self) -> bool {
        self.held
    }

    /// 正显示的一帧，和认它用的名字。
    pub(crate) fn picture(&self) -> Option<(&Frame, String)> {
        let frame = self.frame.as_ref()?;
        let token = format!("motion:{}:{:p}", self.session.id(), Arc::as_ptr(frame));
        Some((frame, token))
    }

    /// 时间过去了这么久，先记着，不换帧。
    pub(crate) fn pass(&mut self, step_ms: u64) {
        if self.running() {
            self.elapsed_ms += step_ms.min(LONGEST_STEP_MS);
        }
    }

    /// 到点的换到下一帧。返回画面或帧号变了没有。
    pub(crate) fn advance(&mut self) -> bool {
        let mut changed = self.waiting && self.show();
        while self.running() {
            let delay = self.delay();
            if self.elapsed_ms < delay {
                break;
            }
            self.elapsed_ms -= delay;
            self.forward();
            changed = true;
        }
        changed
    }

    /// 离下一帧还有多久。不走、或者在等解码时没有。
    pub(crate) fn due_in(&self) -> Option<u64> {
        self.running()
            .then(|| self.delay().saturating_sub(self.elapsed_ms))
    }

    /// 开始或停住。放完停下的从头再放。
    pub(crate) fn toggle(&mut self) {
        self.playing = !self.playing;
        self.elapsed_ms = 0;
        if self.playing && std::mem::take(&mut self.finished) {
            self.laps = 0;
            self.go(0);
        }
    }

    /// 往前或往后几帧，两头接起来。
    pub(crate) fn step(&mut self, step: i32) {
        let total = self.total().max(1) as i64;
        let target = (self.index as i64 + i64::from(step)).rem_euclid(total);
        self.seek(target as usize);
    }

    /// 停到第几帧上；在放的接着从那里放。
    pub(crate) fn seek(&mut self, index: usize) {
        self.finished = false;
        self.go(index.min(self.total().saturating_sub(1)));
    }

    /// 拖着进度时先停在手底下那一帧。
    pub(crate) fn hold(&mut self, held: bool) {
        self.held = held;
        self.elapsed_ms = 0;
    }

    fn running(&self) -> bool {
        self.playing && !self.held && !self.waiting && self.total() > 1
    }

    fn delay(&self) -> u64 {
        self.frame
            .as_ref()
            .map_or(0, |frame| u64::from(frame.delay_ms))
            .max(1)
    }

    fn forward(&mut self) {
        if self.index + 1 < self.total() {
            self.go_on(self.index + 1);
            return;
        }
        self.lap();
    }

    /// 放完一遍：还有就从头，没有就停在这里。
    fn lap(&mut self) {
        // 停着时翻到了坏掉的地方，不算放完。
        if !self.playing {
            self.go_on(self.index);
            return;
        }
        self.laps = self.laps.saturating_add(1);
        if self.info.plays.is_some_and(|plays| self.laps >= plays) {
            self.playing = false;
            self.finished = true;
            self.elapsed_ms = 0;
            return;
        }
        self.go_on(0);
    }

    fn go(&mut self, index: usize) {
        self.elapsed_ms = 0;
        self.go_on(index);
    }

    fn go_on(&mut self, index: usize) {
        self.index = index;
        self.show();
    }

    /// 把播放头那一帧换到画面上。没解好时等着，返回换上了没有。
    fn show(&mut self) -> bool {
        // 等着的时候发现后面坏掉了：当作放到了头。
        let total = self.total();
        if total > 0 && self.index >= total {
            self.index = total - 1;
            self.lap();
            return !self.waiting;
        }
        match self.session.take(self.index) {
            Some(frame) => {
                self.frame = Some(frame);
                self.waiting = false;
                true
            }
            None => {
                // 晚到的那一帧从换上时算起。
                self.waiting = true;
                self.elapsed_ms = 0;
                false
            }
        }
    }
}
