//! 作品页的排版和常驻信号：左边一栏滚动，右边是歌词。

use std::sync::Arc;

use nana_ui::runtime::view::{
    AnyView, IntoView, Signal, Store, computed, signal, store, untrack, widget,
};
use nana_ui::runtime::{LengthSpec, NodeStyle, ScrollAxes, ScrollView, Stack};
use nana_ui_core::SpacingStep;

use super::{Spread, WorkView, head, tracks};
use crate::shell::ShellViewModel;
use crate::shell::completion;
use crate::shell::field_bind::StyleField;
use crate::shell::files_view::style::column;
use crate::shell::group_list::{self, GroupHead, GroupRow};
use crate::shell::hot::HotSignals;
use crate::shell::inspect_library::{self, FactsView};
use crate::shell::inspect_lyrics::{LyricLine, active_index};
use crate::shell::inspect_metadata_view::{self, MetadataSignals};
use crate::shell::inspect_view::{HeadView, lyric_column};
use crate::shell::page_track::PageTrack;
use crate::shell::player_view::bar::BarSignals;
use crate::shell::plugin_ui::{PluginBlock, plugin_block_list};
use crate::shell::row_sync::sync_rows;
use crate::theme_map::tiers::{self, Edge};

/// 曲目这一栏最宽多少；没有歌词时可以再宽一些。
const TRACKS_WIDTH: f32 = 760.0;
const ALONE_WIDTH: f32 = 920.0;
/// 评分、备注和标签这些最宽多少。
const DETAILS_WIDTH: f32 = 520.0;
/// 歌词列的宽，它左右留的空。
const LYRICS_WIDTH: f32 = 280.0;
const LYRICS_MAX: f32 = 420.0;
const LYRICS_LEFT: f32 = 52.0;
const LYRICS_RIGHT: f32 = 48.0;
/// 歌词排在曲目下面时的高。
const LYRICS_HEIGHT: f32 = 320.0;
/// 左边一栏长宽时比歌词优先多少倍。
const LEFT_FIRST: f32 = 1000.0;
/// 左边和上面让出「返回」的地方；窄窗口左边放不下，改成从它下面开始。
const LEFT: f32 = 64.0;
const TOP: f32 = 52.0;
const NARROW_TOP: f32 = 72.0;
const BOTTOM: f32 = 64.0;
/// 滚动区的键，后面接这部作品的身份。
pub(in crate::shell) const SCROLL: &str = "work-scroll-";

/// 作品页的常驻信号。
#[derive(Clone, Copy)]
pub(in crate::shell) struct WorkSignals {
    pub(super) view: Signal<WorkView>,
    pub(super) track: Signal<PageTrack>,
    pub(super) group: Signal<Option<GroupHead>>,
    pub(super) rows: Store<Vec<GroupRow>>,
    pub(super) peaks: Signal<Option<Arc<[u8]>>>,
    lyrics: Signal<Vec<LyricLine>>,
    active: Signal<Option<usize>>,
}

impl WorkSignals {
    pub(in crate::shell) fn new(model: &ShellViewModel) -> Self {
        let (group, rows) = group_list::track_list(model);
        Self {
            view: signal(WorkView::project(model)),
            track: signal(PageTrack::project(model)),
            group: signal(group),
            rows: store(rows),
            peaks: signal(model.waveform.current()),
            lyrics: signal(lyrics(model)),
            active: signal(active(model)),
        }
    }

    /// 写入投影，只写变了的。
    pub(in crate::shell) fn write(&self, model: &ShellViewModel) {
        let (group, rows) = group_list::track_list(model);
        self.view.try_set_if_changed(WorkView::project(model));
        self.track.try_set_if_changed(PageTrack::project(model));
        self.group.try_set_if_changed(group);
        sync_rows(self.rows, tracks::row_id, rows);
        self.peaks.try_set_if_changed(model.waveform.current());
        if self.lyrics.defined_at().is_some()
            && self
                .lyrics
                .with_untracked(|lines| *lines != lyrics_ref(model))
        {
            self.lyrics.set(lyrics(model));
        }
        self.active.try_set_if_changed(active(model));
    }
}

fn lyrics_ref(model: &ShellViewModel) -> &[LyricLine] {
    if super::shown(model) {
        &model.inspect.lyrics
    } else {
        &[]
    }
}

fn lyrics(model: &ShellViewModel) -> Vec<LyricLine> {
    lyrics_ref(model).to_vec()
}

/// 唱到第几行。
fn active(model: &ShellViewModel) -> Option<usize> {
    let lines = lyrics_ref(model);
    let session = model.inspect.media_session()?;
    active_index(lines, session.current_time_ms)
}

/// 这一页要用到的别处的信号。
#[derive(Clone, Copy)]
pub(in crate::shell) struct PageParts {
    pub head: Signal<HeadView>,
    pub blocks: Signal<Vec<PluginBlock>>,
    pub facts: Signal<FactsView>,
    pub metadata: MetadataSignals,
    pub bar: BarSignals,
    pub hot: HotSignals,
}

/// 整页。`scope` 是滚动区的键，换一部作品时回到顶上。
pub(in crate::shell) fn page(
    signals: WorkSignals,
    parts: PageParts,
    spread: Spread,
    scope: &str,
) -> AnyView {
    let sung = computed(move || signals.lyrics.with(|lines| !lines.is_empty()));
    let track = signals.track;
    let live = computed(move || track.with(|track| track.live));
    let words = lyric_column(signals.lyrics, signals.active, live);
    let head = head::work_head(signals, parts, spread);
    let list = tracks::track_list(signals, parts);
    let details = details(parts);
    if spread.beside() {
        let style = move || left_style(sung.get());
        let left = widget(Stack::column(0.0).style(untrack(style)))
            .prop::<NodeStyle, StyleField>(style)
            .children((scroll(vec![head, list, details], spread, scope),))
            .key("work-main");
        let right = widget(lyrics_frame())
            .visible(move || sung.get())
            .children((words,))
            .key("work-lyrics");
        return widget(
            Stack::fill_row(0.0)
                .min_height(LengthSpec::Px(0.0))
                .min_width(LengthSpec::Px(0.0)),
        )
        .children((left, right))
        .key("work-page")
        .into_any();
    }
    let words = widget(
        Stack::column(0.0)
            .width(LengthSpec::Fill)
            .height(LengthSpec::Px(LYRICS_HEIGHT))
            .min_height(LengthSpec::Px(LYRICS_HEIGHT))
            .grow(0.0)
            .shrink(0.0),
    )
    .visible(move || sung.get())
    .children((words,))
    .key("work-lyrics")
    .into_any();
    widget(Stack::fill_column(0.0).min_height(LengthSpec::Px(0.0)))
        .children((scroll(vec![head, list, words, details], spread, scope),))
        .key("work-page")
        .into_any()
}

/// 左边一栏：先长到曲目的宽，再宽的才给歌词；窗口窄时让它收窄，歌词保住自己的宽。
fn left_style(sung: bool) -> NodeStyle {
    Stack::fill_column(0.0)
        .min_width(LengthSpec::Px(0.0))
        .min_height(LengthSpec::Px(0.0))
        .with_layout(|layout| {
            layout.flex_basis = Some(LengthSpec::Px(0.0));
            layout.flex_shrink = Some(1.0);
            if sung {
                layout.flex_grow = Some(LEFT_FIRST);
                layout.max_width = Some(LengthSpec::Px(LEFT + TRACKS_WIDTH));
            } else {
                layout.flex_grow = Some(1.0);
                tiers::pad_edge_px(layout, Edge::Right, LYRICS_RIGHT);
            }
        })
        .node_style()
}

fn lyrics_frame() -> Stack {
    Stack::fill_column(0.0)
        .min_height(LengthSpec::Px(0.0))
        .with_layout(|layout| {
            let frame = LYRICS_LEFT + LYRICS_RIGHT;
            layout.width = Some(LengthSpec::Px(LYRICS_WIDTH + frame));
            layout.min_width = Some(LengthSpec::Px(LYRICS_WIDTH + frame));
            layout.flex_basis = Some(LengthSpec::Px(LYRICS_WIDTH + frame));
            layout.flex_grow = Some(1.0);
            layout.flex_shrink = Some(0.0);
            layout.max_width = Some(LengthSpec::Px(LYRICS_MAX + frame));
            // 画板上量出来的两边留空，不是间距档。
            tiers::pad_edge_px(layout, Edge::Left, LYRICS_LEFT);
            tiers::pad_edge_px(layout, Edge::Right, LYRICS_RIGHT);
        })
}

/// 滚动的一栏。
fn scroll(children: Vec<AnyView>, spread: Spread, scope: &str) -> AnyView {
    let content = widget(
        column(SpacingStep::Page)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .max_width(LEFT + ALONE_WIDTH)
            .grow(0.0)
            .shrink(0.0)
            .with_layout(|layout| {
                if spread == Spread::Narrow {
                    tiers::padding(layout, &Edge::X, SpacingStep::Page);
                    tiers::pad_px(layout, 0.0, NARROW_TOP, BOTTOM);
                } else {
                    tiers::pad_px(layout, 0.0, TOP, BOTTOM);
                    tiers::pad_edge_px(layout, Edge::Left, LEFT);
                    if !spread.beside() {
                        tiers::pad_edge_px(layout, Edge::Right, LYRICS_RIGHT);
                    }
                }
            }),
    )
    .children(children)
    .key("work-content");
    widget(ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
        layout.width = Some(LengthSpec::Fill);
        layout.min_height = Some(LengthSpec::Px(0.0));
        layout.flex_grow = Some(1.0);
        layout.flex_shrink = Some(1.0);
        layout.flex_basis = Some(LengthSpec::Px(0.0));
    }))
    .children((content,))
    .key(format!("{SCROLL}{scope}"))
    .into_any()
}

/// 正在放的这个文件自己的：评分、备注、标签、来源、插件写的信息和更多信息。
fn details(parts: PageParts) -> AnyView {
    let metadata = parts.metadata;
    let facts = widget(
        column(SpacingStep::Xxs)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((
        inspect_library::fact_column(parts.facts),
        inspect_metadata_view::metadata_link(metadata),
    ));
    widget(
        column(SpacingStep::Xxl)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .max_width(DETAILS_WIDTH),
    )
    .children((
        inspect_metadata_view::metadata_words(metadata),
        facts,
        plugin_block_list(parts.blocks, "preview-plugin"),
        completion::completion_tools(metadata.completion()),
        inspect_metadata_view::metadata_more(metadata),
    ))
    .key("work-details")
    .into_any()
}
