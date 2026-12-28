//! 预览页的音视频和播放条共用一个当前项，以及播放时钟。
//!
//! 预览音视频时，文件作为临时条目插到当前项后面并接管播放条；预览的正是已经装好的当前项时不重装，
//! 预览页跟着播放条那份会话走。
//! 离开预览页后临时条目留作当前项继续播放。播放时钟只有一份，在这里每帧按真实流逝的时间往前拨，
//! 到头按自然结束切下一项，图片按停留时长切。

use crate::backend::services::repository::PlaybackSessionState;

use super::super::inspect::InspectState;
use super::stream::StreamHandle;
use super::wav_player::{self, Action, Output};
use super::{PlayerMatch, PlayerState, PreviewPcm, QueueItem, find_player_for_extension};

/// 播放时钟拨一帧的结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClockStep {
    /// 没在播放，时钟没动。
    Idle,
    /// 只是进度往前走，界面跟着热信号走，不用重挂。
    Progressed,
    /// 放到头了，已经切到下一项或停在末尾。
    Ended,
    /// 中途解不下去，停在失败状态。
    Failed,
    /// 画面出现或消失，界面要重挂。
    Changed,
}

/// 预览页交给播放条的内容。
pub(crate) enum PreviewMedia {
    /// 边读边放的会话。
    Stream(StreamHandle),
    /// 整段解进内存的声音。没有声音时只走时钟。
    Memory(Option<PreviewPcm>),
}

/// 预览页正在显示的文件。扩展名为空时从路径取。
pub(crate) struct PreviewEntry<'a> {
    pub repo_id: &'a str,
    pub path: &'a str,
    pub extension: &'a str,
    pub asset_id: &'a str,
    /// 在线条目：接管以后播放条再装这一项时先准备播放源。
    pub is_virtual: bool,
}

/// 没有插件带来能放它的播放器。
pub(in crate::shell) const NO_PLAYER: &str = "没有可用于播放此媒体的插件";

impl PlayerState {
    /// 预览刚接管当前项、还没离开预览页。
    pub(crate) fn preview_owns_bar(&self) -> bool {
        !self.preview_path.is_empty()
    }

    /// 当前项已经读好（音视频或图片），控制可以直接落到游标或时钟上。
    pub(super) fn item_loaded(&self) -> bool {
        self.loaded_item.is_some() && self.loaded_item == self.current_id
    }

    /// 当前项装好了并且有声音：流式会话有音轨，或者 PCM 在共用游标里。
    pub(super) fn audible(&self) -> bool {
        self.cursor_item.is_some() && self.cursor_item == self.current_id
    }

    /// 控制落点：当前项有声音就出声，装好了但没有声音只走时钟。还没装好（停过、失败过、换过仓库，或者
    /// 登记的播放器没有原生解码器）时为 `None`：调用方不驱动控制器，「没有原生解码器」这类失败在装载时就写进会话。
    pub(super) fn output(&self) -> Option<Output> {
        if self.audible() {
            Some(Output::Cursor)
        } else if self.item_loaded() {
            Some(Output::Clock)
        } else {
            None
        }
    }

    /// 按落点驱动当前项并换上新的会话状态，返回可能的错误。装着流式会话时交给它，否则交给旧的内存游标。
    pub(super) fn drive(&mut self, output: Output, action: Action) -> Option<String> {
        let session = self.session.clone();
        let (session, error) = match &self.stream {
            Some(stream) => wav_player::control(stream.clone(), session, action),
            None => wav_player::drive(output, &self.wav, session, action),
        };
        self.session = session;
        error
    }

    /// 放掉当前项的声音和画面来源：流式会话的线程随句柄收尾，内存游标停声清空。
    pub(super) fn release_media(&mut self) {
        self.stream = None;
        self.sync_tracks();
        self.wav.clear();
    }

    /// 当前项接上流式会话，有音轨时沿用播放条的音量。
    pub(super) fn attach_stream(&mut self, stream: StreamHandle) {
        self.cursor_item = self.current_id.clone().filter(|_| stream.has_audio());
        self.stream = Some(stream);
        self.adopt_tracks();
        self.apply_cursor_volume();
    }

    /// 当前项的流式会话，有画面时才给。
    pub(crate) fn video_stream(&self) -> Option<&StreamHandle> {
        self.stream
            .as_ref()
            .filter(|stream| self.item_loaded() && stream.has_video())
    }

    /// 已经装好、没有失败的当前项。
    pub(crate) fn ready_item(&self) -> Option<&QueueItem> {
        self.current_item()
            .filter(|_| self.item_loaded() && self.session.status != "failed")
    }

    /// 预览页显示的正是播放器里已经装好、没有失败的当前项。
    pub(crate) fn mirrors_preview(&self, repo_id: Option<&str>, path: Option<&str>) -> bool {
        let Some(path) = path else {
            return false;
        };
        repo_id.is_some()
            && self.repo_id.as_deref() == repo_id
            && self.item_loaded()
            && self.session.status != "failed"
            && self.current_item().is_some_and(|item| item.path == path)
    }

    /// 预览页的音视频读好了。正是已经装好的当前项时，只把播放条的会话写回预览页，声音不断；
    /// 否则插成临时条目接管播放条：游标换成预览的 PCM（没有 PCM 就只走时钟），
    /// 会话换成预览解出的时长和能力，音量沿用播放条的。
    ///
    /// 没有能播放这个扩展名的播放器时不接管，只报「没有可用于播放此媒体的插件」，流式会话随 `media` 放掉。
    /// 返回是否插了临时条目（只有这时才该自动播放）。
    pub(crate) fn take_over_media(
        &mut self,
        entry: PreviewEntry<'_>,
        session: PlaybackSessionState,
        media: PreviewMedia,
        inspect: &mut InspectState,
    ) -> bool {
        if self.mirrors_preview(Some(entry.repo_id), Some(entry.path)) {
            self.publish(inspect);
            return false;
        }
        inspect.no_player = false;
        let Some(item) = self.preview_item(&entry) else {
            inspect.no_player = true;
            eprintln!("Nana 没有可用于播放此媒体的插件：{}", entry.path);
            // 播放条的次行写原因，下一次装载成功或停止时清掉。
            self.session.error = Some(NO_PLAYER.into());
            return false;
        };
        if self
            .repo_id
            .as_deref()
            .is_some_and(|current| current != entry.repo_id)
        {
            self.stop_runtime(false, inspect);
            self.listed = None;
            self.active_player_type_id = None;
            self.current_id = None;
            self.queue.clear();
            self.history.clear();
            self.shuffle_order.clear();
        }
        self.repo_id = Some(entry.repo_id.to_string());
        self.insert_transient(item.clone());
        self.current_id = Some(item.id.clone());
        if self.history.last() != Some(&item.id) {
            self.history.push(item.id.clone());
        }
        // 还在读取（或准备播放源）的播放列表当前项作废；游标、画面和幻灯片都让给预览。
        self.load_generation = self.load_generation.wrapping_add(1);
        self.retry_item = None;
        self.release_media();
        self.still = None;
        self.outside_note = None;
        self.clip_frames = None;
        self.clip_owned = false;
        self.cursor_item = None;
        self.loaded_item = Some(item.id.clone());
        self.preview_path = entry.path.to_string();
        let volume = self.session.volume;
        self.session = PlaybackSessionState {
            session_id: format!("playback-{}", entry.repo_id),
            repo_id: entry.repo_id.to_string(),
            playlist_id: item.playlist_id.clone(),
            playlist_item_id: Some(item.id.clone()),
            volume,
            ..session
        };
        match media {
            PreviewMedia::Stream(stream) => self.attach_stream(stream),
            PreviewMedia::Memory(Some(pcm)) => {
                self.wav.install_preview(pcm);
                self.cursor_item = Some(item.id.clone());
                self.apply_cursor_volume();
            }
            PreviewMedia::Memory(None) => {}
        }
        self.wants_playing = self.session.status == "playing";
        self.can_play = self.session.status != "failed";
        self.publish(inspect);
        true
    }

    /// 离开预览页（选别的文件、回到目录）。临时条目留作当前项，有声音的继续放；
    /// 只有画面的条目离开后没有东西可放，停在当前位置。
    pub(crate) fn disarm_preview_audio(&mut self) {
        if !self.preview_owns_bar() {
            return;
        }
        self.preview_path.clear();
        if !self.audible() && self.session.status == "playing" {
            if let Some(error) = self.drive(Output::Clock, Action::Pause) {
                eprintln!("Nana 离开预览页时暂停失败：{error}");
            }
            self.wants_playing = false;
        }
    }

    /// 预览接管后的自动播放，和播放条上点播放走同一条路。
    pub(crate) fn play_from_preview(&mut self, inspect: &mut InspectState) {
        self.set_playing(true, inspect);
    }

    /// 播放时钟在走：在播放，而且当前项已经装好。宿主据此一直要帧，进度条和停留计时才跟得上真实时间。
    pub(crate) fn clock_running(&self) -> bool {
        self.session.status == "playing" && self.item_loaded()
    }

    /// 测试用：接管整段解进内存的预览。
    #[cfg(test)]
    pub(crate) fn take_over_preview(
        &mut self,
        entry: PreviewEntry<'_>,
        session: PlaybackSessionState,
        pcm: Option<PreviewPcm>,
        inspect: &mut InspectState,
    ) -> bool {
        self.take_over_media(entry, session, PreviewMedia::Memory(pcm), inspect)
    }

    /// 播放时钟：播放中每帧往前拨 `step_ms`（两帧之间真实流逝的毫秒数），把新进度写回预览页。到头（音视频到时长、
    /// 图片到停留时长）按自然结束切下一项，没有下一项就停在末尾。返回这一帧是只往前走还是切了项。
    ///
    /// 算法：条目没装好、不在播放时不动。流式会话有自己的主时钟，这里只把它的位置抄进会话，放没放完也以它为准；
    /// 图片和旧的内存播放器由这里拨钟。到头先把会话停在时长处并停掉游标，
    /// 再交给 `play_next(true)`，单曲循环、随机和列表循环的取舍都在那里。
    pub(crate) fn advance_clock(&mut self, step_ms: u64, inspect: &mut InspectState) -> ClockStep {
        if !self.clock_running() {
            return ClockStep::Idle;
        }
        let (next, finished) = match self.stream.as_ref().map(StreamHandle::status) {
            Some(status) => {
                self.session.duration_ms = status.duration_ms;
                if let Some(error) = status.error {
                    return self.fail_stream(status.position_ms, error, inspect);
                }
                (status.position_ms, status.finished)
            }
            None => {
                let duration = self.session.duration_ms.unwrap_or(0);
                let next = self.session.current_time_ms.saturating_add(step_ms);
                (next, duration != 0 && next >= duration)
            }
        };
        if !finished {
            let limit = self.session.duration_ms.filter(|duration| *duration > 0);
            self.session.current_time_ms = limit.map_or(next, |limit| next.min(limit));
            self.publish(inspect);
            return ClockStep::Progressed;
        }
        self.session.current_time_ms = self.session.duration_ms.unwrap_or(next);
        if self.audible() {
            if let Some(error) = self.drive(Output::Cursor, Action::Pause) {
                eprintln!("Nana 播放到头后停声失败：{error}");
            }
        }
        self.session.status = "paused".into();
        self.play_next(true, inspect);
        ClockStep::Ended
    }

    /// 流式会话中途解不下去：能放的已经放完，停在失败状态并写明原因，不自动跳到下一项。
    fn fail_stream(
        &mut self,
        position_ms: u64,
        error: String,
        inspect: &mut InspectState,
    ) -> ClockStep {
        eprintln!("Nana 播放到 {position_ms} 毫秒后解不下去：{error}");
        self.session.current_time_ms = position_ms;
        self.release_media();
        self.cursor_item = None;
        self.loaded_item = None;
        self.wants_playing = false;
        self.fail_session(error);
        self.publish(inspect);
        ClockStep::Failed
    }

    /// 测试用：游标里当前项的声音是否在放。测试构建不打开声卡，只看游标状态。
    #[cfg(test)]
    pub(crate) fn cursor_playing(&self) -> bool {
        self.audible() && self.wav.is_playing()
    }

    /// 新装进游标的 PCM 用播放条当前的音量，不让换曲把音量弹回 100%。
    pub(super) fn apply_cursor_volume(&mut self) {
        if !self.audible() || !self.session.can_volume {
            return;
        }
        let volume = self.session.volume;
        if let Some(error) = self.drive(Output::Cursor, Action::Volume(volume)) {
            eprintln!("Nana 新条目沿用音量失败：{error}");
        }
    }

    /// 临时条目插到当前项后面，同一路径的旧临时条目先去掉。随机模式下也排在当前项后面。
    pub(super) fn insert_transient(&mut self, item: QueueItem) {
        let current = self.current_id.clone();
        self.queue
            .retain(|queue_item| !queue_item.transient || queue_item.path != item.path);
        let Some(index) = current.as_ref().and_then(|id| {
            self.queue
                .iter()
                .position(|queue_item| &queue_item.id == id)
        }) else {
            self.queue.push(item);
            return;
        };
        self.queue.insert(index + 1, item.clone());
        if self.mode != super::PlaybackMode::Shuffle {
            return;
        }
        let mut order: Vec<String> = self
            .shuffle_order
            .iter()
            .filter(|id| self.queue.iter().any(|queue_item| &queue_item.id == *id))
            .cloned()
            .collect();
        if let Some(order_index) = order.iter().position(|id| Some(id) == current.as_ref()) {
            order.insert(order_index + 1, item.id);
            self.shuffle_order = order;
        }
    }

    /// 按扩展名找播放器，拼出预览文件的临时条目。找不到播放器返回 `None`。
    pub(super) fn preview_item(&mut self, entry: &PreviewEntry<'_>) -> Option<QueueItem> {
        let filename = entry
            .path
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(entry.path)
            .to_string();
        let extension = if entry.extension.trim().is_empty() {
            filename
                .rsplit_once('.')
                .map(|(_, ext)| ext.to_string())
                .unwrap_or_default()
        } else {
            entry.extension.to_string()
        };
        let extension = extension
            .trim()
            .trim_start_matches('.')
            .to_ascii_lowercase();
        let (player_type_id, label, file_class) = self.entry_player(&extension)?;
        Some(self.transient_item(
            entry,
            &filename,
            &extension,
            &player_type_id,
            &label,
            &file_class,
        ))
    }

    /// 这个扩展名的文件能不能放。
    pub(in crate::shell) fn plays(&self, extension: &str) -> bool {
        self.entry_player(extension).is_some()
    }

    /// 能放这个扩展名的音视频播放器：插件登记的贡献优先，其次是内置候选。
    pub(super) fn entry_player(&self, extension: &str) -> Option<(String, String, String)> {
        match find_player_for_extension(extension, &self.candidates, &self.contributions)? {
            PlayerMatch::Native(candidate) => Some((
                candidate.player_type_id.clone(),
                candidate.label.clone(),
                candidate.file_class.clone(),
            )),
            PlayerMatch::Contribution(contribution) => Some((
                contribution.player_type_id.clone(),
                contribution.label.clone(),
                contribution.file_class.clone(),
            )),
        }
    }
}
