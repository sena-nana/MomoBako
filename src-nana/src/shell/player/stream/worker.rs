//! 播放会话的两个线程：解码线程边读边解、往缓冲里填；声音线程把缓冲里的声音交给声卡，并用已播放的采样数校准时钟。
//!
//! 两个线程只经 [`Shared`] 来往，没有一处持着锁去解码、写声卡或开设备，界面线程取状态不会被它们拖住。

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::SyncSender;
use std::time::{Duration, Instant};

use super::buffer::{Shared, State};
use super::decoder::{
    AudioChunk, AudioFormat, AudioRead, FrameWanted, MediaInfo, StreamDecoder, StreamFrame,
    SubtitleState, VideoRead,
};
use super::output::{AudioOutput, OpenOutput};
use super::tracks::Tracks;

/// 声音少于这么多时先解声音，画面等一等。
const AUDIO_FIRST_US: u64 = 500_000;
/// 两段声音之间差得比这多才补静音或裁掉，再小的是时间戳取整的误差。
const AUDIO_SLACK_US: u64 = 20_000;
/// 解码跟不上时连着丢这么多帧就放一帧过去，画面变慢但不会定住。
const LATE_FRAMES: u32 = 8;
/// 连着读到空样本的次数上限，读不到样本又读不到结尾时不死等。
const MAX_EMPTY_READS: u32 = 10_000;
/// 缓冲满了以后，播放中每隔这么久看一次有没有腾出地方。
const FULL_POLL: Duration = Duration::from_millis(20);
/// 播放中给声卡补数据、读已播放采样数的间隔。
const OUTPUT_POLL: Duration = Duration::from_millis(10);
/// 声卡打不开时隔这么久再试一次。
const REOPEN_AFTER: Duration = Duration::from_secs(2);

/// 在解码线程里打开解码器。
pub(super) type OpenDecoder = Box<dyn FnOnce() -> Result<Box<dyn StreamDecoder>, String> + Send>;

/// 打开的结果：第一段内容已经解出来的信息，或者打不开的原因。
type Opened = SyncSender<Result<MediaInfo, String>>;

/// 解码线程。第一段内容进了缓冲才报告打开成功，文件头对、内容解不开的损坏文件在这里就报错。
pub(super) fn run_decoder(shared: &Shared, open: OpenDecoder, opened: Opened) {
    let result = catch_unwind(AssertUnwindSafe(|| decode(shared, open, &opened)));
    if result.is_err() {
        eprintln!("Nana 流式播放的解码线程中途 panic");
        let error = "解码器中途出错".to_string();
        let _ = opened.try_send(Err(error.clone()));
        shared.update(|state| finish_with(state, error));
    }
}

/// 解码器用不了了：缓冲里的内容放完就结束，并带上原因。
fn finish_with(state: &mut State, error: String) {
    state.error = Some(error);
    state.audio_done = true;
    state.video_done = true;
    state.ended_reading = true;
    state.end_us = reached(state);
}

/// 缓冲里的内容到哪里为止。
fn reached(state: &State) -> u64 {
    let audio = state.info.audio.map(|_| state.audio.end_us()).unwrap_or(0);
    let shown = state
        .shown
        .as_ref()
        .filter(|_| state.frame_shown)
        .map(|frame| frame.end_us);
    let video = state.video.end_us().or(shown).unwrap_or(0);
    state.target_us.max(audio).max(video)
}

fn decode(shared: &Shared, open: OpenDecoder, opened: &Opened) {
    let mut decoder = match open() {
        Ok(decoder) => decoder,
        Err(error) => {
            let _ = opened.send(Err(error));
            return;
        }
    };
    let info = decoder.info().clone();
    if info.audio.is_none() && !info.video {
        let _ = opened.send(Err("没有能播放的画面或音轨".into()));
        return;
    }
    shared.update(|state| *state = State::new(info));
    let mut reader = Reader::new(shared);
    if let Err(error) = reader.first_content(decoder.as_mut()) {
        let _ = opened.send(Err(error));
        return;
    }
    let info = shared.lock().info.clone();
    // 等结果的一方已经不要了（换曲、关窗）时直接收尾。
    if opened.send(Ok(info)).is_err() {
        return;
    }
    while reader.step(decoder.as_mut()) {}
}

/// 下一步读什么。
enum Next {
    Seek(u64),
    Select(Tracks),
    Audio,
    Video(FrameWanted),
    Finish,
    Wait,
}

/// 解码线程自己的进度。`generation` 是正在解的那一代，写进缓冲前都和共享状态里的核对。
struct Reader<'a> {
    shared: &'a Shared,
    generation: u64,
    target_us: u64,
    /// 解出来、缓冲还放不下的声音和画面。
    audio: Option<AudioChunk>,
    video: Option<StreamFrame>,
    audio_done: bool,
    video_done: bool,
    any_audio: bool,
    any_video: bool,
    late: u32,
    empty: u32,
    /// 正在用的是第几次选的，和哪一条音轨。
    choice: u64,
    sound: usize,
    /// 选中的字幕还在准备。
    preparing: bool,
    /// 换字幕重来过几次画面。
    edition: u32,
}

impl<'a> Reader<'a> {
    fn new(shared: &'a Shared) -> Self {
        let state = shared.lock();
        Self {
            shared,
            generation: state.generation,
            target_us: state.target_us,
            audio: None,
            video: None,
            audio_done: state.info.audio.is_none(),
            video_done: !state.info.video,
            any_audio: false,
            any_video: false,
            late: 0,
            empty: 0,
            choice: state.choice,
            sound: state.info.tracks.sound,
            preparing: false,
            edition: 0,
        }
    }

    /// 读到能开始放为止。画面一帧都解不出、音轨还在时改成只放声音。
    fn first_content(&mut self, decoder: &mut dyn StreamDecoder) -> Result<(), String> {
        loop {
            let (ready, ended, stop, error) = {
                let state = self.shared.lock();
                (
                    state.ready(),
                    state.ended_reading,
                    state.stop,
                    state.error.clone(),
                )
            };
            if stop {
                return Err("播放已经停止".into());
            }
            if ended && !self.any_audio && !self.any_video {
                return Err(error.unwrap_or_else(|| "没有解出内容".into()));
            }
            if ready {
                return Ok(());
            }
            self.step(decoder);
        }
    }

    /// 走一步。返回假表示会话已经停止。
    fn step(&mut self, decoder: &mut dyn StreamDecoder) -> bool {
        let subtitle = decoder.subtitle();
        self.preparing = subtitle == SubtitleState::Preparing;
        if matches!(subtitle, SubtitleState::Ready | SubtitleState::Failed) {
            self.repaint(decoder, subtitle == SubtitleState::Failed);
        }
        let next = {
            let mut state = self.shared.lock();
            if state.stop {
                return false;
            }
            let next = self.next(&mut state);
            if matches!(next, Next::Wait) {
                let limit = (state.playing || self.preparing).then_some(FULL_POLL);
                drop(self.shared.wait(state, limit));
                return true;
            }
            next
        };
        match next {
            Next::Seek(target) => self.seek(decoder, target),
            Next::Select(tracks) => self.select(decoder, &tracks),
            Next::Audio => self.read_audio(decoder),
            Next::Video(wanted) => self.read_video(decoder, wanted),
            Next::Finish => self.finish(),
            Next::Wait => {}
        }
        true
    }

    /// 决定下一步读什么。
    ///
    /// 算法：先看有没有换字幕或音轨，再看代次，换了就去定位。再把手上放不下的内容试着放进缓冲。两条轨都要读时，声音不到
    /// [`AUDIO_FIRST_US`] 先读声音，否则谁的缓冲短先读谁；两条轨的读取位置始终靠近，容器里交错存放的另一条轨
    /// 不会在解码器里越积越多。
    fn next(&mut self, state: &mut State) -> Next {
        if state.choice != self.choice {
            self.choice = state.choice;
            return Next::Select(state.info.tracks.clone());
        }
        state.switching = self.preparing;
        if state.generation != self.generation {
            self.generation = state.generation;
            self.target_us = state.target_us;
            return Next::Seek(state.target_us);
        }
        let position = state.position(Instant::now());
        // 界面不取画面时（预览页藏着、窗口最小化）由这里往前丢，画面缓冲不会一直满着挡住解码。
        state.video.drop_replaced(position);
        self.place(state);
        let audio_wanted = !self.audio_done && self.audio.is_none();
        let video_wanted = !self.video_done && self.video.is_none() && !state.video.full();
        let audio_us = state
            .audio
            .end_us()
            .saturating_sub(position.max(state.audio.front_us()));
        if audio_wanted
            && (!video_wanted || audio_us < AUDIO_FIRST_US || audio_us <= state.video.span_us())
        {
            return Next::Audio;
        }
        if video_wanted {
            let late = state.playing && self.any_video && self.late < LATE_FRAMES;
            return Next::Video(FrameWanted {
                from_us: if late {
                    position.max(self.target_us)
                } else {
                    self.target_us
                },
                fit: state.view,
            });
        }
        let placed = self.audio.is_none() && self.video.is_none();
        if self.audio_done && self.video_done && placed && !state.ended_reading {
            return Next::Finish;
        }
        Next::Wait
    }

    /// 把手上的内容放进缓冲，放不下的留着。声音按时间戳接：早于目标的裁掉，中间缺的补静音。
    fn place(&mut self, state: &mut State) {
        let mut changed = false;
        if let (Some(format), Some(chunk)) = (state.info.audio, self.audio.as_mut()) {
            changed |= place_audio(state, format, chunk);
            if chunk.samples.is_empty() {
                self.audio = None;
            }
        }
        if let Some(frame) = self.video.take() {
            match state.video.push(frame) {
                Ok(()) => changed = true,
                Err(frame) => self.video = Some(frame),
            }
        }
        if self.audio_done && self.audio.is_none() && !state.audio_done {
            state.audio_done = true;
            changed = true;
        }
        if self.video_done && self.video.is_none() && !state.video_done {
            state.video_done = true;
            changed = true;
        }
        if changed {
            self.shared.notify();
        }
    }

    /// 换字幕或音轨。换音轨从现在的位置重新定位；字幕等准备好了只重来画面。
    fn select(&mut self, decoder: &mut dyn StreamDecoder, tracks: &Tracks) {
        decoder.select(tracks);
        if self.sound == tracks.sound {
            return;
        }
        self.sound = tracks.sound;
        self.shared.update(|state| {
            // 正好又跳转了的，那一次定位就会用上新的音轨。
            if state.generation == self.generation {
                let position = state.position(Instant::now());
                state.seek(position);
            }
        });
    }

    /// 字幕换好了（或者显示不了，改成不带）：画面从现在的位置重来。
    fn repaint(&mut self, decoder: &mut dyn StreamDecoder, failed: bool) {
        let from = self.shared.update(|state| {
            if failed && state.choice == self.choice {
                state.info.tracks.drop_subtitle();
            }
            // 正好又跳转了的，接下来的定位会重来。
            (state.info.video && state.generation == self.generation)
                .then(|| state.repaint(Instant::now()))
        });
        self.edition = self.edition.wrapping_add(1);
        let Some(from) = from else {
            return;
        };
        self.target_us = from;
        self.video = None;
        self.video_done = false;
        self.late = 0;
        decoder.restart_picture(from);
    }

    fn seek(&mut self, decoder: &mut dyn StreamDecoder, target: u64) {
        self.audio = None;
        self.video = None;
        self.late = 0;
        self.empty = 0;
        let (audio, video) = {
            let state = self.shared.lock();
            (state.info.audio.is_some(), state.info.video)
        };
        self.audio_done = !audio;
        self.video_done = !video;
        if let Err(error) = decoder.seek(target) {
            eprintln!("Nana 流式播放跳转到 {target} 微秒失败：{error}");
            self.fail(format!("跳转失败：{error}"));
        }
    }

    fn read_audio(&mut self, decoder: &mut dyn StreamDecoder) {
        match decoder.read_audio() {
            Ok(AudioRead::Chunk(chunk)) => {
                self.empty = 0;
                self.any_audio |= !chunk.samples.is_empty();
                self.audio = Some(chunk);
            }
            Ok(AudioRead::Nothing) => {
                if self.starved("音轨") {
                    self.audio_done = true;
                }
            }
            Ok(AudioRead::End) => self.audio_done = true,
            Err(error) if self.any_video || !self.video_done => {
                eprintln!("Nana 视频音轨解码失败，后面没有声音：{error}");
                self.audio_done = true;
            }
            Err(error) => {
                eprintln!("Nana 音轨解码失败：{error}");
                self.fail(error);
            }
        }
    }

    fn read_video(&mut self, decoder: &mut dyn StreamDecoder, wanted: FrameWanted) {
        match decoder.read_video(wanted) {
            Ok(VideoRead::Frame(mut frame)) => {
                frame.edition = self.edition;
                self.empty = 0;
                self.late = 0;
                self.any_video = true;
                self.video = Some(frame);
            }
            Ok(VideoRead::Skipped) => {
                self.empty = 0;
                self.late = self.late.saturating_add(1);
            }
            Ok(VideoRead::Nothing) => {
                if self.starved("画面") {
                    self.video_done = true;
                }
            }
            Ok(VideoRead::End) => self.end_video(),
            Err(error) if self.any_video => {
                eprintln!("Nana 画面解码失败：{error}");
                self.fail(error);
            }
            Err(error) => {
                eprintln!("Nana 解不出画面：{error}");
                if self.shared.lock().info.audio.is_none() {
                    self.fail(error);
                } else {
                    self.end_video();
                }
            }
        }
    }

    /// 画面读到结尾。一帧都没解出来时改成只放声音。
    fn end_video(&mut self) {
        self.video_done = true;
        if !self.any_video && self.target_us == 0 {
            eprintln!("Nana 没有解出画面，只放声音");
            self.shared.update(|state| state.info.video = false);
        }
    }

    /// 连着读不到内容的次数到了上限。
    fn starved(&mut self, track: &str) -> bool {
        self.empty += 1;
        let starved = self.empty > MAX_EMPTY_READS;
        if starved {
            eprintln!("Nana {track}一直读不到内容，按读到结尾处理");
            self.empty = 0;
        }
        starved
    }

    fn fail(&mut self, error: String) {
        self.audio_done = true;
        self.video_done = true;
        let generation = self.generation;
        self.shared.update(|state| {
            if state.generation == generation {
                state.error = Some(error);
            }
        });
    }

    /// 都读完了：记下结尾。从头读到尾时，容器没写全长就用实际长度。
    fn finish(&mut self) {
        let generation = self.generation;
        self.shared.update(|state| {
            if state.generation != generation {
                return;
            }
            state.end_us = reached(state);
            state.ended_reading = true;
            if state.info.duration_us.is_none() && state.error.is_none() {
                state.info.duration_us = Some(state.end_us);
            }
        });
    }
}

/// 把一段声音接到缓冲尾上，用掉的部分从 `chunk` 里去掉。返回缓冲变了没有。
fn place_audio(state: &mut State, format: AudioFormat, chunk: &mut AudioChunk) -> bool {
    let channels = usize::from(format.channels);
    let end = state.audio.end_us();
    if chunk.start_us.saturating_add(AUDIO_SLACK_US) < end {
        // 比缓冲尾早：跳转落在前一个包里，或者时间戳倒退，重叠的部分裁掉。
        let overlap = usize::try_from(format.us_to_frames(end - chunk.start_us))
            .unwrap_or(usize::MAX)
            .min(chunk.samples.len() / channels);
        cut_front(chunk, format, overlap);
        if chunk.samples.is_empty() {
            return false;
        }
    }
    let mut changed = false;
    if chunk.start_us > end.saturating_add(AUDIO_SLACK_US) {
        let gap = format.us_to_frames(chunk.start_us - end);
        let filled = state.audio.push_silence(gap) as u64;
        changed = filled > 0;
        if filled < gap {
            return changed;
        }
    }
    let taken = state.audio.push(&chunk.samples);
    cut_front(chunk, format, taken);
    if chunk.samples.len() < channels {
        chunk.samples.clear();
    }
    changed || taken > 0
}

fn cut_front(chunk: &mut AudioChunk, format: AudioFormat, frames: usize) {
    if frames == 0 {
        return;
    }
    chunk.samples.drain(..frames * usize::from(format.channels));
    chunk.start_us = chunk
        .start_us
        .saturating_add(format.frames_to_us(frames as u64));
}

/// 声音线程。没有音轨的文件不起这个线程。
pub(super) fn run_output(shared: &Shared, format: AudioFormat, open: Option<OpenOutput>) {
    let result = catch_unwind(AssertUnwindSafe(|| {
        let mut speaker = Speaker::new(shared, format, open);
        while speaker.step() {}
    }));
    if result.is_err() {
        eprintln!("Nana 流式播放的声音线程中途 panic，后面没有声音");
        shared.update(|state| state.lose_device(Instant::now()));
    }
}

/// 声音线程自己的进度。
struct Speaker<'a> {
    shared: &'a Shared,
    format: AudioFormat,
    open: Option<OpenOutput>,
    output: Option<Box<dyn AudioOutput>>,
    /// 上次打开失败的时刻和原因。原因没变时不重复记日志。
    failed: Option<(Instant, String)>,
    generation: u64,
    /// 声卡计数为零时对应的播放位置，和这之后写进去的帧数。
    base_us: Option<u64>,
    written: u64,
    running: bool,
    volume: Option<f32>,
    /// 声音全交给声卡以后，它报的帧数和这个数上次变的时刻。
    tail: Option<(u64, Instant)>,
}

/// 声卡报的帧数离写进去的只差这么点、又停了这么久，就当放完了：有的驱动会少报最后几帧。
const TAIL_SLACK_MS: u64 = 20;
const TAIL_STUCK: Duration = Duration::from_millis(200);

/// 锁里决定、锁外去做的一步。
struct Turn {
    playing: bool,
    volume: f32,
    restart: bool,
    audio_done: bool,
}

impl<'a> Speaker<'a> {
    fn new(shared: &'a Shared, format: AudioFormat, open: Option<OpenOutput>) -> Self {
        Self {
            shared,
            format,
            open,
            output: None,
            failed: None,
            generation: shared.lock().generation,
            base_us: None,
            written: 0,
            running: false,
            volume: None,
            tail: None,
        }
    }

    /// 写进去的声音放完了没有。
    fn drained(&mut self, played: u64, now: Instant) -> bool {
        let left = self.written.saturating_sub(played);
        if left == 0 {
            return true;
        }
        let since = match self.tail {
            Some((last, since)) if last == played => since,
            _ => {
                self.tail = Some((played, now));
                now
            }
        };
        self.format.frames_to_us(left) <= TAIL_SLACK_MS * 1_000
            && now.saturating_duration_since(since) >= TAIL_STUCK
    }

    /// 走一步。返回假表示会话已经停止。
    fn step(&mut self) -> bool {
        let turn = {
            let mut state = self.shared.lock();
            if state.stop {
                return false;
            }
            let restart = state.generation != self.generation;
            self.generation = state.generation;
            if self.output.is_none() {
                // 没有声卡时声音跟着系统时钟丢掉，解码才能接着往前走。
                let position = state.position(Instant::now());
                state.audio.discard_before(position);
                self.shared.notify();
            }
            Turn {
                playing: state.playing && state.ready(),
                volume: state.volume,
                restart,
                audio_done: state.audio_done,
            }
        };
        if turn.playing && self.output.is_none() {
            self.reopen();
        }
        if self.output.is_some()
            && let Err(error) = self.feed(&turn)
        {
            eprintln!("Nana 声音输出中断，准备重新打开：{error}");
            self.drop_output();
        }
        let state = self.shared.lock();
        if state.stop {
            return false;
        }
        // 干活期间状态又变了就马上再走一步，不带着旧状态去等。
        let playing = state.playing && state.ready();
        if state.generation == self.generation && playing == turn.playing {
            let limit = state.playing.then_some(OUTPUT_POLL);
            drop(self.shared.wait(state, limit));
        }
        true
    }

    /// 打开声卡。打不开时时钟改走系统时间，隔一会儿再试；本平台没有声音输出时不再试。
    fn reopen(&mut self) {
        let now = Instant::now();
        let waiting = self
            .failed
            .as_ref()
            .is_some_and(|(at, _)| now.saturating_duration_since(*at) < REOPEN_AFTER);
        if waiting {
            return;
        }
        let result = match self.open.as_mut() {
            Some(open) => open(self.format),
            None => Err("本平台没有声音输出".to_string()),
        };
        match result {
            Ok(output) => {
                if self.failed.take().is_some() {
                    eprintln!("Nana 声音输出已经重新打开");
                }
                self.output = Some(output);
                self.base_us = None;
                self.written = 0;
                self.running = false;
                self.volume = None;
                self.tail = None;
                self.shared.update(|state| {
                    state.no_device = false;
                    state.by_device = true;
                });
            }
            Err(error) => {
                if self.failed.as_ref().is_none_or(|(_, last)| *last != error) {
                    eprintln!("Nana 没有可用的声音输出，画面按系统时间走：{error}");
                }
                self.failed = Some((Instant::now(), error));
                self.shared
                    .update(|state| state.lose_device(Instant::now()));
            }
        }
    }

    fn drop_output(&mut self) {
        self.output = None;
        self.shared
            .update(|state| state.lose_device(Instant::now()));
    }

    /// 给声卡补数据并校准时钟。
    ///
    /// 算法：播放位置 = 这一代第一帧的位置 + 声卡报的已播放帧数。样本先从缓冲取出、放开锁再写声卡；写完发现代次
    /// 变了，下一步会整个重置，不会拿旧位置去校准。音轨放完以后时钟交还系统时间，画面还能接着走完。
    fn feed(&mut self, turn: &Turn) -> Result<(), String> {
        let Some(output) = self.output.as_mut() else {
            return Ok(());
        };
        if turn.restart {
            output.reset()?;
            self.base_us = None;
            self.written = 0;
            self.running = false;
            self.tail = None;
        }
        if self.volume != Some(turn.volume) {
            output.set_volume(turn.volume)?;
            self.volume = Some(turn.volume);
        }
        if !turn.playing {
            if self.running {
                output.pause()?;
                self.running = false;
            }
            let played = output.played()?;
            self.calibrate(played, false);
            return Ok(());
        }
        let room = output.writable()?;
        let samples = {
            let mut state = self.shared.lock();
            if state.generation != self.generation {
                return Ok(());
            }
            let front = state.audio.front_us();
            let samples = state.audio.take(room);
            if !samples.is_empty() {
                self.base_us.get_or_insert(front);
                self.shared.notify();
            }
            samples
        };
        if !samples.is_empty() {
            output.write(&samples)?;
            self.written += (samples.len() / usize::from(self.format.channels)) as u64;
        }
        if !self.running && self.written > 0 {
            output.start()?;
            self.running = true;
        }
        let played = output.played()?.min(self.written);
        if turn.audio_done && self.drained(played, Instant::now()) {
            let mut state = self.shared.lock();
            if state.generation == self.generation && state.audio.frames() == 0 {
                drop(state);
                self.calibrate(played, true);
                state = self.shared.lock();
                if state.generation == self.generation && state.by_device {
                    let now = Instant::now();
                    state.clock.release(now);
                    state.by_device = false;
                    state.follow_system_clock(now);
                    drop(state);
                    self.shared.notify();
                }
                return Ok(());
            }
        }
        self.calibrate(played, true);
        Ok(())
    }

    /// 把声卡报的已播放帧数写进时钟。代次变了、音轨已经放完时不写；声卡还没收到声音时只跟着停。
    fn calibrate(&self, played: u64, running: bool) {
        let position = self
            .base_us
            .map(|base| base.saturating_add(self.format.frames_to_us(played.min(self.written))));
        let now = Instant::now();
        let mut state = self.shared.lock();
        if state.generation != self.generation || !state.by_device {
            return;
        }
        let running = running && state.playing;
        if !running {
            state.clock.stop(now);
        }
        if let Some(position) = position {
            state.clock.calibrate(position, now);
            if running {
                state.clock.start(now);
            }
        }
    }
}
