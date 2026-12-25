//! 视频页和阅读页共用的骨架：画面在左上，下面是名字一行和缩略图选集，右边是系列和这个文件的信息。
//!
//! 画面里放什么、怎么控制由两种页面自己管（`watch_page.rs`、`read_page.rs`），这里只管画面以外的部分和
//! 压在画面上的公用控件。
//! - `media_page/on_media.rs`：压在画面上的圆钮、深色带、进度线和一句话；
//! - `media_page/menu.rs`：深色带上的单子；
//! - `media_page/name_line.rs`：名字那一行；
//! - `media_page/strip.rs`：选集；
//! - `media_page/aside.rs`：右边一栏。

use nana_ui::Icon;
use nana_ui::runtime::view::{AnyView, IntoView, Signal, Store, signal, store, widget};
use nana_ui::runtime::{AlignSpec, LengthSpec, ScrollAxes, ScrollView, SizeChanged, Stack};
use nana_ui_core::SpacingStep;

use super::ShellViewModel;
use super::files::FileRow;
use super::files_view::style::column;
use super::group_list::{self, GroupHead};
use super::inspect_metadata_view::unlisted_entry;
use super::player_view::icons;
use super::row_sync::sync_rows;
use super::work_page::PageParts;
use super::{read_page, watch_page};
use crate::theme_map::tiers::{self, Edge};

mod aside;
pub(super) mod controls;
pub(super) mod menu;
mod name_line;
pub(super) mod on_media;
mod strip;

use aside::AsideView;
use name_line::{NameView, name_line};
use strip::{Episode, strip};

/// 滚动区的键，后面接这个系列的身份。
pub(super) const SCROLL: &str = "watch-scroll-";
/// 右边一栏的宽，不算它右边的页边。
const ASIDE: f32 = 284.0;
/// 右边一栏离主区右边多远。
const ASIDE_RIGHT: f32 = 36.0;
/// 画面离主区左边和上边多远。
const LEFT: f32 = 28.0;
pub(super) const TOP: f32 = 28.0;
const BOTTOM: f32 = 48.0;

/// 页面上放的是什么。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Medium {
    Video,
    Book,
}

impl Medium {
    /// 还没有缩略图的格子里画什么。
    fn icon(self) -> Icon {
        match self {
            Self::Video => icons::FILE_VIDEO,
            Self::Book => nana_ui::icons_tabler::BOOK,
        }
    }

    /// 选集一格的宽高：视频是一帧，书是封面。
    fn cell(self) -> (f32, f32) {
        match self {
            Self::Video => (122.0, 69.0),
            Self::Book => (76.0, 107.0),
        }
    }

    /// 选集放在右边一栏时一格的宽高，一行放得下三格。
    fn small_cell(self) -> (f32, f32) {
        match self {
            Self::Video => self.cell(),
            Self::Book => (64.0, 90.0),
        }
    }

    /// 右栏系列封面的宽高。
    fn cover(self) -> (f32, f32) {
        match self {
            Self::Video => (ASIDE, 200.0),
            Self::Book => (142.0, 200.0),
        }
    }
}

/// 正在预览的用哪一种；两种都不是时没有。
pub(super) fn medium(model: &ShellViewModel) -> Option<Medium> {
    if watch_page::shown(model) {
        Some(Medium::Video)
    } else if read_page::shown(model) {
        Some(Medium::Book)
    } else {
        None
    }
}

/// 选集和系列封面要解码的图。
pub(super) fn pictures(model: &ShellViewModel) -> Vec<String> {
    if medium(model).is_none() {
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
    if medium(model).is_none() || !model.group_list.take_fresh() {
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

/// 画面以外那些部分的常驻信号。
#[derive(Clone, Copy)]
pub(super) struct PageSignals {
    name: Signal<NameView>,
    group: Signal<Option<GroupHead>>,
    episodes: Store<Vec<Episode>>,
    aside: Signal<AsideView>,
    /// 照一本书来写：选集不在画面下面，在右边一栏。
    bookish: Signal<bool>,
}

impl PageSignals {
    pub(super) fn new(model: &ShellViewModel) -> Self {
        let (group, episodes) = strip::list(model);
        Self {
            name: signal(NameView::project(model)),
            group: signal(group),
            episodes: store(episodes),
            aside: signal(AsideView::project(model)),
            bookish: signal(read_page::bookish(model)),
        }
    }

    /// 写入投影，只写变了的。
    pub(super) fn write(&self, model: &ShellViewModel) {
        let (group, episodes) = strip::list(model);
        self.name.try_set_if_changed(NameView::project(model));
        self.group.try_set_if_changed(group);
        sync_rows(self.episodes, strip::id, episodes);
        self.aside.try_set_if_changed(AsideView::project(model));
        self.bookish.try_set_if_changed(read_page::bookish(model));
    }
}

/// 页面怎么排。
pub(super) struct Frame<'a> {
    pub medium: Medium,
    /// 右边一栏排到选集下面，整页一起滚。
    pub stacked: bool,
    /// 滚动区的键，换一个系列时回到顶上。
    pub scope: &'a str,
}

/// 整页。`stage` 是画面；`below` 接在名字那一行下面（书的章节）；`room` 收这一页有多高，窗口矮的时候画面照它让一让。
pub(super) fn page(
    signals: PageSignals,
    stage: AnyView,
    below: AnyView,
    room: Signal<f32>,
    parts: PageParts,
    frame: Frame<'_>,
) -> AnyView {
    let Frame {
        medium,
        stacked,
        scope,
    } = frame;
    let bookish = signals.bookish;
    let episodes = strip(signals, medium.cell(), move || !bookish.get());
    let main = vec![stage, name_line(signals, parts), below, episodes];
    let aside = aside::aside(signals, parts, medium);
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
