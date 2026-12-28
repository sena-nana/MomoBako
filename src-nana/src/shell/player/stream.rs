//! 流式播放会话：打开本地文件，边读边解边放，不把整个文件或整段内容放进内存。
//!
//! 界面只拿 [`StreamHandle`]：发播放、暂停、跳转、音量，读位置、时长和当前画面，都是取一下锁就返回。
//! 解码和声音各有一个线程（`stream/worker.rs`），缓冲和跳转代次在 `stream/buffer.rs`，时钟在 `stream/clock.rs`。
//! 最后一个句柄放掉时通知两个线程收尾，不等它们。
//!
//! 这里打不开的文件退回整段解进内存的旧播放器（`wav_player.rs`、`shell/inspect/support/video_preview.rs`）。
//! 旧播放器等 `docs/nana-streaming-acceptance.md` 在 Windows 真机上全部通过以后删除。

#[cfg(windows)]
mod apartment;
mod buffer;
mod clock;
mod compressed;
mod decoder;
mod ffmpeg;
#[cfg(windows)]
mod media_foundation;
mod output;
mod peaks;
mod picture;
#[cfg(test)]
mod tests;
mod tracks;
#[cfg(all(windows, not(test)))]
mod wasapi;
mod wav;
mod worker;

use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use crate::backend::services::repository::PlaybackSessionState;
use crate::host_api::PlaybackMediaPlugin;

use buffer::{Shared, State};
use decoder::MediaInfo;
use output::OpenOutput;
use worker::OpenDecoder;

pub(crate) use decoder::{MediaSource, StreamFrame};
#[cfg(test)]
pub(crate) use ffmpeg::allow_in_tests as allow_ffmpeg_in_tests;
pub(crate) use peaks::{merge as merge_peaks, read_peaks};
pub use tracks::TrackPick;
pub(crate) use tracks::{TrackName, Tracks};

/// 还不知道画面显示多大时按这个尺寸解。
const DEFAULT_VIEW: (u32, u32) = (1280, 720);
/// 画面最多解到这么大（4K），显示得再大也不超过。
const MAX_VIEW: (u32, u32) = (3840, 2160);

/// 一次播放会话的句柄。克隆只多一个引用。
#[derive(Clone)]
pub struct StreamHandle {
    session: Arc<Session>,
}

struct Session {
    shared: Arc<Shared>,
    info: MediaInfo,
    #[cfg(test)]
    threads: std::sync::Mutex<Vec<thread::JoinHandle<()>>>,
}

impl Drop for Session {
    /// 只通知线程收尾。解码器可能正在读慢速磁盘，在界面线程里等它会卡住窗口。
    fn drop(&mut self) {
        self.shared.update(|state| state.stop = true);
    }
}

/// 读出并装好的一项：会话初始状态和播放句柄。
#[derive(Clone, Debug)]
pub struct StreamParts {
    pub session: PlaybackSessionState,
    pub stream: StreamHandle,
}

/// 界面一次读到的播放状态。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StreamStatus {
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    /// 内容已经放完。
    pub finished: bool,
    /// 中途解不下去的原因，放完已经解出的内容以后才给出。
    pub error: Option<String>,
}

/// 打开本地文件，第一段内容解出来以后返回停在开头的会话。会等磁盘和解码器，只能在任务线程里调用。
pub(crate) fn open(repo_id: &str, source: MediaSource) -> Result<StreamParts, String> {
    let name = source.path.display().to_string();
    let decoder: OpenDecoder = Box::new(move || decoder::open_decoder(&source));
    let stream = StreamHandle::start(decoder, output::system()).map_err(|error| {
        eprintln!("Nana 流式播放打不开 {name}：{error}");
        error
    })?;
    Ok(StreamParts {
        session: stream.paused_session(repo_id),
        stream,
    })
}

impl StreamHandle {
    /// 起解码线程，等它解出第一段内容；有音轨再起声音线程。
    fn start(decoder: OpenDecoder, output: Option<OpenOutput>) -> Result<Self, String> {
        let shared = Arc::new(Shared::new(State::new(MediaInfo::default())));
        let (opened, result) = mpsc::sync_channel(1);
        let decoding = {
            let shared = shared.clone();
            spawn("nana-stream-decode", move || {
                worker::run_decoder(&shared, decoder, opened);
                shared.update(|state| state.closed = true);
            })?
        };
        let info = result
            .recv()
            .map_err(|_| "解码线程没有交回结果".to_string())??;
        let mut threads = vec![decoding];
        if let Some(format) = info.audio {
            let shared = shared.clone();
            let speaking = spawn("nana-stream-audio", {
                let shared = shared.clone();
                move || worker::run_output(&shared, format, output)
            })
            .inspect_err(|_| shared.update(|state| state.stop = true))?;
            threads.push(speaking);
        }
        #[cfg(not(test))]
        drop(threads);
        Ok(Self {
            session: Arc::new(Session {
                shared,
                info,
                #[cfg(test)]
                threads: std::sync::Mutex::new(threads),
            }),
        })
    }

    /// 停在开头、可以跳转的会话。没有音轨时不给音量。
    fn paused_session(&self, repo_id: &str) -> PlaybackSessionState {
        PlaybackSessionState {
            session_id: format!("playback-{repo_id}"),
            repo_id: repo_id.to_string(),
            playlist_id: String::new(),
            playlist_item_id: None,
            status: "paused".into(),
            current_time_ms: 0,
            duration_ms: self.session.info.duration_us.map(to_ms),
            volume: 1.0,
            can_seek: true,
            can_volume: self.has_audio(),
            error: None,
            updated_at: String::new(),
        }
    }

    /// 结束会话，等解码线程把文件关上，最多等 `limit`。返回等没等到。
    pub(crate) fn close(self, limit: Duration) -> bool {
        self.session.shared.update(|state| state.stop = true);
        let deadline = Instant::now() + limit;
        loop {
            if self.session.shared.lock().closed {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(2));
        }
    }

    pub(crate) fn has_audio(&self) -> bool {
        self.session.info.audio.is_some()
    }

    pub(crate) fn has_video(&self) -> bool {
        self.session.info.video
    }

    pub(crate) fn status(&self) -> StreamStatus {
        let now = Instant::now();
        let mut state = self.session.shared.lock();
        let finished = state.finished(now);
        StreamStatus {
            position_ms: to_ms(state.position(now)),
            duration_ms: state.info.duration_us.map(to_ms),
            error: finished.then(|| state.error.clone()).flatten(),
            finished,
        }
    }

    /// 能换的字幕和音轨。
    pub(crate) fn tracks(&self) -> Tracks {
        self.session.shared.lock().info.tracks.clone()
    }

    /// 换字幕或音轨，从现在的位置接着放。
    pub(crate) fn pick(&self, pick: TrackPick) {
        self.session.shared.update(|state| {
            if state.info.tracks.pick(pick) {
                state.choice = state.choice.wrapping_add(1);
                state.switching = state.info.video;
            }
        });
    }

    /// 到了换画面的时候给出新的一帧，没到时为空。
    pub(crate) fn next_frame(&self) -> Option<Arc<StreamFrame>> {
        let frame = self.session.shared.lock().take_frame(Instant::now());
        if frame.is_some() {
            self.session.shared.notify();
        }
        frame
    }

    /// 最近给出的画面。离开再回到预览页时用。
    pub(crate) fn shown_frame(&self) -> Option<Arc<StreamFrame>> {
        self.session.shared.lock().shown.clone()
    }

    /// 跳转、换字幕以后（或者刚打开）的第一帧还没给出去。暂停时宿主据此接着要帧，等到新画面为止。
    pub(crate) fn awaiting_frame(&self) -> bool {
        let state = self.session.shared.lock();
        let none_left = state.video_done && state.video.is_empty();
        let none_yet = !state.frame_shown || state.repaint;
        state.info.video && (state.switching || none_yet && !none_left)
    }

    /// 画面显示的尺寸（设备像素）。之后解出的画面按它缩小。
    pub(crate) fn set_view(&self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        let view = (width.min(MAX_VIEW.0), height.min(MAX_VIEW.1));
        self.session.shared.lock().view = view;
    }

    /// 两个句柄是不是同一次会话。
    #[cfg(test)]
    pub(crate) fn same_session(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.session, &other.session)
    }
}

impl std::fmt::Debug for StreamHandle {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StreamHandle")
            .field("info", &self.session.info)
            .finish_non_exhaustive()
    }
}

impl PlaybackMediaPlugin for StreamHandle {
    fn play(&mut self) -> Result<(), String> {
        self.session.shared.update(|state| {
            state.playing = true;
            state.follow_system_clock(Instant::now());
        });
        Ok(())
    }

    fn pause(&mut self) -> Result<(), String> {
        self.session.shared.update(|state| {
            state.playing = false;
            state.follow_system_clock(Instant::now());
        });
        Ok(())
    }

    fn seek(&mut self, position_ms: u64) -> Result<(), String> {
        let position = position_ms.saturating_mul(1_000);
        self.session.shared.update(|state| state.seek(position));
        Ok(())
    }

    fn set_volume(&mut self, volume: f32) -> Result<(), String> {
        self.session.shared.update(|state| state.volume = volume);
        Ok(())
    }
}

fn to_ms(us: u64) -> u64 {
    us / 1_000
}

fn spawn(
    name: &str,
    run: impl FnOnce() + Send + 'static,
) -> Result<thread::JoinHandle<()>, String> {
    thread::Builder::new()
        .name(name.into())
        .spawn(run)
        .map_err(|error| {
            eprintln!("Nana 流式播放的线程 {name} 起不来：{error}");
            format!("播放线程起不来：{error}")
        })
}
