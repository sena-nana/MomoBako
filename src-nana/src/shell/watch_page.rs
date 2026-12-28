//! 视频的预览页：画面在左上，播放控制叠在画面底下，下面是这一集的名字和缩略图选集；右边是系列和这个文件的信息，
//! 查到的候选写在字段旁边。
//!
//! 放着的时候指针停两秒，画面上的控制隐去（`image_view.rs` 记时）；点画面开始或暂停，双击进出全屏。
//! 全屏（`watch_page/full.rs`）和页面用同一套画面和控制。插件自己画预览的素材不用这一页。
//! - `watch_page/stage.rs`：画面和叠在上面的控制；
//! - `watch_page/tracks.rs`：控制条上的字幕和音轨。
//!
//! 名字那一行、选集和右边一栏和阅读页共用，见 `media_page.rs`。

use nana_ui::runtime::view::{AnyView, IntoView, Signal, signal};

use super::ShellViewModel;
use super::files_view;
use super::inspect::PreviewBody;
use super::inspect_view::PreviewSnapshot;
use super::media_formats::is_video;
use super::media_page::{self, Frame, Medium, PageSignals, TOP};
use super::page_track::{self, PageTrack};
use super::plugin_ui::UiPlace;
use super::work_page::PageParts;

mod full;
mod stage;
mod tracks;

pub(super) use full::video_full;
use stage::{Playback, StageView};
pub(super) use stage::{STAGE, SURFACE};

/// 画面下面至少留这么高，名字和一排选集露得出来。
const BELOW: f32 = 232.0;
/// 窗口再矮，画面也不低于这么高。
const LOWEST: f32 = 200.0;

/// 正在预览的视频用这一页。
pub(super) fn shown(model: &ShellViewModel) -> bool {
    files_view::previewing(model)
        && model.plugin_ui.surface(&UiPlace::Preview).is_none()
        && model
            .inspect
            .open_path()
            .and_then(|path| path.rsplit_once('.'))
            .is_some_and(|(_, extension)| is_video(extension))
}

/// 这一页的视频正在放。
pub(super) fn rolling(model: &ShellViewModel) -> bool {
    model.player.session.status == "playing" && shown(model) && page_track::live(model)
}

/// 视频能全屏看：还在读取时先全屏等着；读不出来时不行。播放中途失败时留在全屏，原因和「重试」写在那里。
pub(super) fn can_full(model: &ShellViewModel) -> bool {
    shown(model) && !matches!(model.inspect.body, PreviewBody::Failed(_))
}

/// 正在放的这个视频有字幕或音轨可换。
pub(super) fn switchable(model: &ShellViewModel) -> bool {
    shown(model) && page_track::live(model) && model.player.tracks().any()
}

/// 视频画面的常驻信号。
#[derive(Clone, Copy)]
pub(super) struct WatchSignals {
    track: Signal<PageTrack>,
    stage: Signal<StageView>,
}

impl WatchSignals {
    pub(super) fn new(model: &ShellViewModel) -> Self {
        Self {
            track: signal(PageTrack::project(model)),
            stage: signal(StageView::project(model)),
        }
    }

    /// 写入投影，只写变了的。
    pub(super) fn write(&self, model: &ShellViewModel) {
        self.track.try_set_if_changed(PageTrack::project(model));
        self.stage.try_set_if_changed(StageView::project(model));
    }
}

/// 整页。画面以外的部分见 `media_page.rs`。
pub(super) fn page(
    signals: WatchSignals,
    page: PageSignals,
    content: Signal<PreviewSnapshot>,
    parts: PageParts,
    stacked: bool,
    scope: &str,
) -> AnyView {
    // 这一页有多高：窗口矮的时候画面让一让，名字和选集要露得出来。
    let room = signal(0.0_f32);
    let tallest = move || match room.get() {
        height if height > 0.0 => Some((height - TOP - BELOW).max(LOWEST)),
        _ => None,
    };
    let playback = Playback {
        bar: parts.bar.view(),
        position: parts.hot.position,
    };
    let frame = Frame {
        medium: Medium::Video,
        stacked,
        scope,
    };
    let stage = stage::framed(signals, content, playback, tallest);
    media_page::page(page, stage, ().into_any(), room, parts, frame)
}

#[cfg(test)]
mod tests;
