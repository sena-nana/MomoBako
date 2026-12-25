//! 视频的预览页：画面在左上，播放控制叠在画面底下，下面是这一集的名字和缩略图选集；右边是系列和这个文件的信息，
//! 查到的候选写在字段旁边。
//!
//! 放着的时候指针停两秒，画面上的控制隐去（`image_view.rs` 记时）；点画面开始或暂停，双击进出全屏。
//! 全屏（`watch_page/full.rs`）和页面用同一套画面和控制。插件自己画预览的素材不用这一页。
//! - `watch_page/stage.rs`：画面和叠在上面的控制；
//! - `watch_page/tracks.rs`：控制条上的字幕和音轨；
//! - `watch_page/episodes.rs`：名字那一行和选集；
//! - `watch_page/aside.rs`：右边一栏。

use nana_ui::runtime::view::{AnyView, IntoView, Signal, Store, signal, store, widget};
use nana_ui::runtime::{AlignSpec, LengthSpec, ScrollAxes, ScrollView, SizeChanged, Stack};
use nana_ui_core::SpacingStep;

use super::ShellViewModel;
use super::files::FileRow;
use super::files_view::{self, style::column};
use super::group_list::{self, GroupHead};
use super::inspect::PreviewBody;
use super::inspect_metadata_view::unlisted_entry;
use super::inspect_view::PreviewSnapshot;
use super::media_formats::is_video;
use super::page_track::{self, PageTrack};
use super::plugin_ui::UiPlace;
use super::row_sync::sync_rows;
use super::work_page::PageParts;
use crate::theme_map::tiers::{self, Edge};

mod aside;
mod episodes;
mod full;
mod stage;
mod tracks;

use aside::AsideView;
use episodes::{Episode, NameView};
pub(super) use full::video_full;
use stage::{Playback, StageView};
pub(super) use stage::{STAGE, SURFACE};

/// 还没有缩略图的格子里画什么。
const PLACEHOLDER: nana_ui::Icon = super::player_view::icons::FILE_VIDEO;
/// 滚动区的键，后面接这个系列的身份。
pub(super) const SCROLL: &str = "watch-scroll-";
/// 右边一栏的宽，不算它右边的页边。
const ASIDE: f32 = 284.0;
/// 右边一栏离主区右边多远。
const ASIDE_RIGHT: f32 = 36.0;
/// 画面离主区左边和上边多远。
const LEFT: f32 = 28.0;
const TOP: f32 = 28.0;
const BOTTOM: f32 = 48.0;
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

/// 选集和系列封面要解码的图。
pub(super) fn pictures(model: &ShellViewModel) -> Vec<String> {
    if !shown(model) {
        return Vec::new();
    }
    let (_, rows) = group_list::episode_list(model);
    let mut paths = rows
        .into_iter()
        .filter_map(|row| row.thumbnail)
        .chain(aside::cover(model))
        .collect::<Vec<_>>();
    paths.sort_unstable();
    paths.dedup();
    paths
}

/// 归约收尾：选集里还没有缩略图的，排到生成队列里。它们不一定在当前文件列表里。
/// 成员可能在打开这一页以前就读好了，所以按「这一份排过没有」认，不在读回来的时候排。
pub(super) fn settle(model: &mut ShellViewModel) {
    if !shown(model) || !model.group_list.take_fresh() {
        return;
    }
    let rows = group_list::bare_members(model)
        .into_iter()
        .map(|(path, extension, asset_id)| {
            FileRow::from_entry(&unlisted_entry(&path, &extension, &asset_id))
        })
        .collect();
    model.files.want_thumbnails(rows);
}

/// 视频页的常驻信号。
#[derive(Clone, Copy)]
pub(super) struct WatchSignals {
    track: Signal<PageTrack>,
    stage: Signal<StageView>,
    name: Signal<NameView>,
    group: Signal<Option<GroupHead>>,
    episodes: Store<Vec<Episode>>,
    aside: Signal<AsideView>,
}

impl WatchSignals {
    pub(super) fn new(model: &ShellViewModel) -> Self {
        let (group, episodes) = episodes::list(model);
        Self {
            track: signal(PageTrack::project(model)),
            stage: signal(StageView::project(model)),
            name: signal(NameView::project(model)),
            group: signal(group),
            episodes: store(episodes),
            aside: signal(AsideView::project(model)),
        }
    }

    /// 写入投影，只写变了的。
    pub(super) fn write(&self, model: &ShellViewModel) {
        let (group, episodes) = episodes::list(model);
        self.track.try_set_if_changed(PageTrack::project(model));
        self.stage.try_set_if_changed(StageView::project(model));
        self.name.try_set_if_changed(NameView::project(model));
        self.group.try_set_if_changed(group);
        sync_rows(self.episodes, episodes::id, episodes);
        self.aside.try_set_if_changed(AsideView::project(model));
    }
}

/// 整页。`scope` 是滚动区的键，换一个系列时回到顶上。`stacked` 时右边一栏排到选集下面，整页一起滚。
pub(super) fn page(
    signals: WatchSignals,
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
    let main = vec![
        stage::framed(signals, content, playback, tallest),
        episodes::name_line(signals, parts),
        episodes::strip(signals),
    ];
    let aside = aside::aside(signals, parts);
    let body = if stacked {
        let mut all = main;
        all.push(aside);
        scroll(all, true, format!("{SCROLL}{scope}"))
    } else {
        let left = scroll(main, false, format!("{SCROLL}{scope}"));
        let right = widget(
            Stack::fill_column(0.0)
                .min_height(LengthSpec::Px(0.0))
                .grow(0.0)
                .shrink(0.0)
                .with_layout(|layout| {
                    let width = Some(LengthSpec::Px(ASIDE + ASIDE_RIGHT));
                    layout.width = width;
                    layout.min_width = width;
                    layout.flex_basis = width;
                }),
        )
        .children((aside_scroll(aside, format!("watch-aside-{scope}")),))
        .key("watch-right");
        widget(
            Stack::fill_row(0.0)
                .align(AlignSpec::Stretch)
                .min_width(LengthSpec::Px(0.0))
                .min_height(LengthSpec::Px(0.0)),
        )
        .children((left, right))
        .into_any()
    };
    widget(
        Stack::fill_column(0.0)
            .min_width(LengthSpec::Px(0.0))
            .min_height(LengthSpec::Px(0.0)),
    )
    .children((body,))
    .key("watch-page")
    .on_cx(move |_, event: &SizeChanged, _| {
        if event.height > 0.0 {
            room.set_if_changed(event.height);
        }
    })
    .into_any()
}

fn scroll_view(key: String, content: AnyView) -> AnyView {
    widget(ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
        layout.width = Some(LengthSpec::Fill);
        layout.min_width = Some(LengthSpec::Px(0.0));
        layout.min_height = Some(LengthSpec::Px(0.0));
        layout.flex_grow = Some(1.0);
        layout.flex_shrink = Some(1.0);
        layout.flex_basis = Some(LengthSpec::Px(0.0));
    }))
    .children((content,))
    .key(key)
    .into_any()
}

/// 画面、名字和选集这一栏。
fn scroll(children: Vec<AnyView>, stacked: bool, key: String) -> AnyView {
    let content = widget(
        column(SpacingStep::PageTight)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .grow(0.0)
            .shrink(0.0)
            .with_layout(|layout| {
                // 画板上量出来的页边，不是间距档。
                tiers::pad_px(layout, LEFT, TOP, BOTTOM);
                if !stacked {
                    tiers::padding(layout, &[Edge::Right], SpacingStep::Page);
                }
            }),
    )
    .children(children)
    .key("watch-content")
    .into_any();
    scroll_view(key, content)
}

fn aside_scroll(aside: AnyView, key: String) -> AnyView {
    let content = widget(
        Stack::column(0.0)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .grow(0.0)
            .shrink(0.0)
            .with_layout(|layout| {
                tiers::pad_px(layout, 0.0, TOP, BOTTOM);
                tiers::pad_edge_px(layout, Edge::Right, ASIDE_RIGHT);
            }),
    )
    .children((aside,))
    .into_any();
    scroll_view(key, content)
}

#[cfg(test)]
mod tests;
