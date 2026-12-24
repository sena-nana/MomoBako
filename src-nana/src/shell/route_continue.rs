//! 「继续」路由（常驻）：没看完的影片、没听完的音频、没读完的书，一行一条，点了从上次的位置接着来。
//!
//! 页头左边是标题，右边按类型分段；每行是封面、标题、路径和进度条，右边是位置、最后打开的时间和按钮。
//! 分支只在进入路由时建一次，之后同步只写 [`ContinueSignals`]：行按素材编号做键，播放当中只改那一行的字和进度。
//! 状态和动作在 `continue_list.rs`。

use nana_ui::icons_tabler::{ALERT_CIRCLE, BOOK, CHECK, PLAYER_PLAY, RELOAD};
use nana_ui::runtime::view::{
    AnyView, IntoView, Item, Signal, Store, StoreList, StorePath, callout, computed, fields,
    signal, store, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, EmptyState, JustifySpec, LengthSpec, List, ListItem, NodeStyle, Progress,
    RadiusTier, ScrollAxes, ScrollView, SecondaryPress, SegmentedControl, SegmentedOption,
    SegmentedOptionChosen, SemanticColorRole, Spinner, Stack, TrailingAlign,
};
use nana_ui_core::{ControlPadding, ControlSize, SpacingStep, StatusTone, TextWeight};
use serde_json::Value;

use super::ShellViewModel;
use super::context_menu::{MenuAction, MenuChrome, MenuEntry, MenuView, context_menu};
use super::continue_list::{
    ContinueFilter, ContinueKind, ContinueMark, ContinueMessage, continue_message,
};
use super::field_bind::StyleField;
use super::files_view::style::{self, ButtonLook, Height, Inset};
use super::inspect_search_view::{FilterBarSignals, resident_filter_bar};
use super::player_view::cover::{cover_image, local_cover_url};
use super::player_view::key_part;
use super::route_home::home_page;
use super::row_sync::sync_rows;
use super::view_part_overlay::session::Projected;
use crate::backend::services::repository::{AssetProgress, ContinueEntry};
use crate::theme_map::tiers::{self, Edge};

/// 封面边长。图块尺寸不是间距，照写像素。
const COVER: f32 = 64.0;
/// 位置和时间那一列的宽度：写得下「1:12:08 / 1:30:00」，各行的进度条右端对齐。
const META_WIDTH: f32 = 130.0;
/// 进度条粗细。
const BAR: f32 = 4.0;

/// 行尾按钮：弱强调底、强调色字，中号控件高。
const ACTION: ButtonLook = ButtonLook {
    height: Height::Control(ControlSize::Medium),
    padding_x: Inset::Control(ControlPadding::Standard),
    foreground: SemanticColorRole::Accent,
    background: Some(SemanticColorRole::AccentSoft),
    hover: Some(SemanticColorRole::Active),
    radius: RadiusTier::Sm,
    icon_size: 14.0,
    gap: SpacingStep::Sm,
};

/// 一行要显示的东西。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ContinueRow {
    pub asset_id: String,
    pub kind: ContinueKind,
    pub title: String,
    pub path: String,
    /// 封面的本地路径；没有封面时方块里写 `mark`。
    pub cover: Option<String>,
    pub mark: String,
    pub percent: f64,
    pub position: String,
    pub opened: String,
}

impl ContinueRow {
    fn project(item: &ContinueEntry, now: i64) -> Option<Self> {
        let entry = &item.entry;
        let asset_id = entry.asset_id.clone()?;
        let extension = extension(item);
        let title = entry
            .metadata
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|title| !title.is_empty() && *title != entry.name)
            .map(str::to_string)
            .unwrap_or_else(|| stem(&entry.name).to_string());
        Some(Self {
            asset_id,
            kind: ContinueKind::of(&extension),
            title,
            path: entry.path.clone(),
            cover: entry.thumbnail_path.clone(),
            mark: extension.to_uppercase(),
            percent: item.progress.percent.clamp(0.0, 100.0),
            position: position_label(&item.progress),
            opened: super::files::local_time::format_recent(&item.progress.last_opened_at, now)
                .unwrap_or_default(),
        })
    }

    fn key(row: &Self) -> String {
        row.asset_id.clone()
    }
}

/// 条目的扩展名，后端没给时从文件名取，不带点。
fn extension(item: &ContinueEntry) -> String {
    item.entry
        .extension
        .as_deref()
        .map(|extension| extension.trim_start_matches('.'))
        .filter(|extension| !extension.is_empty())
        .or_else(|| item.entry.name.rsplit_once('.').map(|(_, suffix)| suffix))
        .unwrap_or_default()
        .to_lowercase()
}

/// 去掉扩展名的文件名；点开头的文件名原样。
fn stem(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => name,
    }
}

/// 停在哪里：有章节一类的位置名就写它，音视频写「已放 / 总长」，都没有时写百分比。
fn position_label(progress: &AssetProgress) -> String {
    if let Some(label) = progress
        .position_label
        .as_deref()
        .map(str::trim)
        .filter(|label| !label.is_empty())
    {
        return label.to_string();
    }
    match (progress.position_ms, progress.duration_ms) {
        (Some(position), Some(duration)) if duration > 0 => {
            format!("{} / {}", clock(position), clock(duration))
        }
        _ => format!("{}%", progress.percent.round()),
    }
}

/// 毫秒写成「分:秒」，满一小时写「时:分:秒」。
fn clock(ms: u64) -> String {
    let seconds = ms / 1000;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// 列表以外的状态。
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ContinueStatus {
    pub filter: ContinueFilter,
    /// 读取失败的原因；空时不显示。
    pub error: String,
    /// 正在读，而且还没有东西可列。
    pub loading: bool,
    /// 空状态的标题和说明。
    pub empty: Option<(String, &'static str)>,
    /// 有行可列。
    pub listed: bool,
}

/// 「继续」页的投影。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ContinueView {
    pub status: ContinueStatus,
    pub rows: Vec<ContinueRow>,
}

impl ContinueView {
    pub(crate) fn project(model: &ShellViewModel) -> Self {
        let state = &model.continues;
        let now = state.now();
        let rows = state
            .entries()
            .iter()
            .filter_map(|item| ContinueRow::project(item, now))
            .filter(|row| state.filter.accepts(row.kind))
            .collect::<Vec<_>>();
        let listed = !rows.is_empty();
        let nothing = state.count() == 0;
        let loading = nothing && state.loading;
        // 读取失败又没有旧内容时只写错误，不说「没有未完成的内容」。
        let empty = (!listed && !loading && !(nothing && !state.error.is_empty())).then(|| {
            if nothing || state.filter == ContinueFilter::All {
                (
                    "没有未完成的内容".to_string(),
                    "影片或音频放到一半，会列在这里。",
                )
            } else {
                (
                    format!("没有未完成的{}", state.filter.label()),
                    "换到「全部」看别的。",
                )
            }
        });
        Self {
            status: ContinueStatus {
                filter: state.filter,
                error: state.error.clone(),
                loading,
                empty,
                listed,
            },
            rows,
        }
    }
}

/// 「继续」路由的常驻信号。
#[derive(Clone, Copy)]
pub(crate) struct ContinueSignals {
    status: Signal<ContinueStatus>,
    rows: Store<Vec<ContinueRow>>,
}

impl ContinueSignals {
    pub(crate) fn new(model: &ShellViewModel) -> Self {
        let view = ContinueView::project(model);
        Self {
            status: signal(view.status),
            rows: store(view.rows),
        }
    }

    pub(crate) fn write(&self, model: &ShellViewModel) {
        let view = ContinueView::project(model);
        self.status.try_set_if_changed(view.status);
        sync_rows(self.rows, ContinueRow::key, view.rows);
    }
}

/// 路由的分支：上面是常驻筛选栏，下面一张占满的面板，页头不动、列表自己滚。
pub(super) fn view(filter: FilterBarSignals, signals: ContinueSignals) -> AnyView {
    let status = signals.status;
    let rows = signals
        .rows
        .keyed(ContinueRow::key)
        .each(row_view)
        .container(
            widget(
                List::new()
                    .label("继续")
                    .style(style::column(SpacingStep::Xl).node_style()),
            )
            .visible(move || status.with(|status| status.listed))
            .key("continue-rows"),
        );
    let note = widget(style::small_muted(
        "看完或听完的自动移走。右键可以标为已完成或从头开始。",
    ))
    .visible(move || status.with(|status| status.listed))
    .key("continue-note");
    let body = widget(ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
        layout.flex_grow = Some(1.0);
        layout.flex_shrink = Some(1.0);
        layout.flex_basis = Some(LengthSpec::Px(0.0));
        layout.min_height = Some(LengthSpec::Px(0.0));
    }))
    .children((widget(style::column(SpacingStep::Xl))
        .children((loading_line(status), empty_state(status), rows, note))
        .key("continue-content"),))
    .key("continue-scroll");
    let panel = widget(
        tiers::pad_xy(
            Stack::fill_column(0.0).gap_theme(SpacingStep::Xl),
            SpacingStep::PageTight,
            SpacingStep::PageTight,
        )
        .min_height(LengthSpec::Px(0.0))
        .surface(SemanticColorRole::Surface)
        .radius(RadiusTier::Lg),
    )
    .children((header(status), error_line(status), body))
    .key("continue-panel")
    .into_any();
    home_page(Some(resident_filter_bar(filter)), panel)
}

/// 页头：左边标题，右边按类型分段。
fn header(status: Signal<ContinueStatus>) -> AnyView {
    let options = ContinueFilter::ALL
        .into_iter()
        .map(|filter| {
            widget(SegmentedOption::new(filter.label()))
                .selected(move || status.with(|status| status.filter == filter))
                .key(format!("continue-filter-{filter:?}"))
                .on_cx(move |_, _: &SegmentedOptionChosen, cx| {
                    cx.dispatch_program_all(continue_message(ContinueMessage::SetFilter(filter)));
                })
        })
        .collect::<Vec<_>>();
    widget(
        Stack::bar(0.0)
            .align(AlignSpec::Center)
            .justify(JustifySpec::SpaceBetween)
            .shrink(0.0),
    )
    .children((
        widget(style::text(
            "继续",
            18.0,
            TextWeight::Bold,
            SemanticColorRole::Text,
            18.0 * style::LINE_BODY,
        ))
        .key("continue-title"),
        widget(SegmentedControl::new().label("按类型筛选"))
            .children(options)
            .key("continue-filter"),
    ))
    .key("continue-header")
    .into_any()
}

/// 读取失败：写原因，后面给「重试」。已经列着的内容留着。
fn error_line(status: Signal<ContinueStatus>) -> AnyView {
    let retry = widget(style::styled_button(
        "重试",
        Some(RELOAD),
        ButtonLook::QUIET,
    ))
    .key("continue-retry")
    .on_cx(|_, _: &Activate, cx| {
        cx.dispatch_program_all(continue_message(ContinueMessage::Reload));
    });
    widget(Stack::column(0.0).width(LengthSpec::Fill).shrink(0.0))
        .visible(move || status.with(|status| !status.error.is_empty()))
        .children((callout(ALERT_CIRCLE, StatusTone::Danger, move || {
            status.with(|status| format!("读取「继续」列表失败：{}", status.error))
        })
        .trailing(retry),))
        .key("continue-error")
        .into_any()
}

/// 第一次读取当中的提示。
fn loading_line(status: Signal<ContinueStatus>) -> AnyView {
    let loading = move || status.with(|status| status.loading);
    widget(style::row(SpacingStep::Md).align(AlignSpec::Center))
        .visible(loading)
        .children((widget(Spinner::new("正在读取").size(16.0)).visible(loading),))
        .key("continue-loading")
        .into_any()
}

fn empty_state(status: Signal<ContinueStatus>) -> AnyView {
    let title = move || {
        status.with(|status| {
            std::sync::Arc::<str>::from(status.empty.as_ref().map_or("", |empty| empty.0.as_str()))
        })
    };
    let message = move || status.with(|status| status.empty.as_ref().map(|empty| empty.1.into()));
    widget(EmptyState::new(""))
        .prop::<std::sync::Arc<str>, fields::empty_state::title>(title)
        .prop::<Option<std::sync::Arc<str>>, fields::empty_state::message>(message)
        .visible(move || status.with(|status| status.empty.is_some()))
        .key("continue-empty")
        .into_any()
}

type RowItem = Item<Store<Vec<ContinueRow>>, String, ContinueRow>;

/// 行内一段文字：行已经删掉时读空值。
fn row_text(item: RowItem, pick: fn(&ContinueRow) -> &String) -> impl Fn() -> String + Send {
    move || item.try_with(|row| pick(row).clone()).unwrap_or_default()
}

/// 行的键。菜单收起后焦点按它还回来。
pub(super) fn row_key(asset_id: &str) -> String {
    format!("continue-row-{}", key_part(asset_id))
}

/// 一行：封面、标题、路径、进度条、位置和时间、按钮。点整行和点按钮一样，右键出菜单。
fn row_view(item: RowItem) -> AnyView {
    let row = item.get_untracked();
    let (asset_id, kind) = (row.asset_id, row.kind);
    let key = key_part(&asset_id);
    let (open_id, button_id, menu_id) = (asset_id.clone(), asset_id.clone(), asset_id.clone());
    let icon = match kind {
        ContinueKind::Book => BOOK,
        ContinueKind::Video | ContinueKind::Audio => PLAYER_PLAY,
    };
    let body = widget(
        style::column(SpacingStep::Xs)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .grow(1.0)
            .shrink(1.0),
    )
    .children((
        widget(
            style::text(
                "",
                14.0,
                TextWeight::Bold,
                SemanticColorRole::Text,
                14.0 * style::LINE_BODY,
            )
            .truncating(),
        )
        .prop::<String, fields::text::value>(row_text(item, |row| &row.title))
        .key(format!("continue-title-{key}")),
        widget(style::small_muted("").truncating())
            .prop::<String, fields::text::value>(row_text(item, |row| &row.path))
            .key(format!("continue-path-{key}")),
        widget(Progress::new(0.0, 100.0).track(SemanticColorRole::Active))
            .value(move || item.try_with(|row| row.percent).unwrap_or_default())
            .thickness(BAR)
            .key(format!("continue-progress-{key}")),
    ))
    .key(format!("continue-body-{key}"));
    let meta = widget(style::column(SpacingStep::Xxs).with_layout(|layout| {
        layout.width = Some(LengthSpec::Px(META_WIDTH));
        layout.min_width = Some(LengthSpec::Px(META_WIDTH));
        layout.flex_grow = Some(0.0);
        layout.flex_shrink = Some(0.0);
    }))
    .children((
        widget(style::small_muted("").truncating())
            .prop::<String, fields::text::value>(row_text(item, |row| &row.position))
            .key(format!("continue-position-{key}")),
        widget(style::small_muted("").truncating())
            .prop::<String, fields::text::value>(row_text(item, |row| &row.opened))
            .key(format!("continue-opened-{key}")),
    ))
    .key(format!("continue-meta-{key}"));
    let action = widget(style::styled_button(kind.action(), Some(icon), ACTION))
        .key(format!("continue-open-{key}"))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(continue_message(ContinueMessage::Open(button_id.clone())));
        });
    let trailing = widget(
        style::row(SpacingStep::Xl)
            .align(AlignSpec::Center)
            .grow(0.0)
            .shrink(0.0),
    )
    .children((meta, action))
    .key(format!("continue-side-{key}"));
    widget(row_card())
        .prop::<String, fields::list_item::label>(row_text(item, |row| &row.title))
        .leading(cover(item, &key))
        .content(body)
        .trailing(trailing)
        .key(row_key(&asset_id))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(continue_message(ContinueMessage::Open(open_id.clone())));
        })
        .on_cx(move |_, event: &SecondaryPress, cx| {
            cx.dispatch_program_all(continue_message(ContinueMessage::OpenMenu {
                asset_id: menu_id.clone(),
                x: event.x,
                y: event.y,
            }));
        })
        .into_any()
}

/// 行的底：白底大圆角，悬停换底色，高度随内容。
fn row_card() -> ListItem {
    let mut item = ListItem::new(String::new())
        .auto_height(true)
        .trailing_align(TrailingAlign::Center)
        .gap(tiers::space_px(SpacingStep::Xl));
    let style = &mut item.style;
    style.set_background(Some(SemanticColorRole::Background));
    style.set_radius(Some(RadiusTier::Lg));
    style.set_control_height(None);
    style.set_control_padding_x(None);
    style.interaction.hovered.background = Some(SemanticColorRole::Hover);
    let layout = std::sync::Arc::make_mut(&mut style.layout);
    layout.width = Some(LengthSpec::Fill);
    layout.min_width = Some(LengthSpec::Px(0.0));
    layout.min_height = None;
    tiers::padding(layout, &Edge::ALL, SpacingStep::Xl);
    item
}

/// 封面方块：有本地封面时铺满，没有时居中写扩展名。封面路径变了才重新读图。
fn cover(item: RowItem, key: &str) -> AnyView {
    let path = computed(move || item.try_with(|row| row.cover.clone()).flatten());
    let url = computed(move || path.with(|path| local_cover_url(path.as_deref(), "「继续」封面")));
    let mark = widget(style::centered(style::text(
        "",
        12.0,
        TextWeight::Bold,
        SemanticColorRole::Muted,
        12.0 * style::LINE_BODY,
    )))
    .prop::<String, fields::text::value>(move || {
        if url.with(Option::is_some) {
            String::new()
        } else {
            item.try_with(|row| row.mark.clone()).unwrap_or_default()
        }
    });
    widget(Stack::column(0.0))
        .prop::<NodeStyle, StyleField>(move || cover_style(url.get()))
        .children((mark,))
        .key(format!("continue-cover-{key}"))
        .into_any()
}

fn cover_style(url: Option<String>) -> NodeStyle {
    style::fixed(Stack::column(0.0), COVER, COVER)
        .align(AlignSpec::Center)
        .justify(JustifySpec::Center)
        .radius(RadiusTier::Sm)
        .surface(SemanticColorRole::Active)
        .with_layout(|layout| {
            layout.overflow_x = nana_ui_core::OverflowSpec::Hidden;
            layout.overflow_y = nana_ui_core::OverflowSpec::Hidden;
            layout.pointer_events = Some(nana_ui_core::PointerEventsSpec::None);
            layout.paint.content_image = url.map(cover_image);
        })
        .node_style()
}

const MENU: MenuChrome = MenuChrome {
    prefix: "continue",
    close: || continue_message(ContinueMessage::CloseMenu),
    branch: None,
    arm: None,
};

/// 右键菜单的投影：接着来、标为已完成、从头开始。对着的条目不在了时为 `None`。
fn menu_view(model: &ShellViewModel) -> Option<MenuView> {
    let menu = model.continues.menu.as_ref()?;
    let item = model.continues.entry(&menu.asset_id)?;
    let kind = ContinueKind::of(&extension(item));
    let id = || menu.asset_id.clone();
    let mark = |mark| {
        MenuAction::Continue(ContinueMessage::Mark {
            asset_id: id(),
            mark,
        })
    };
    let icon = match kind {
        ContinueKind::Book => BOOK,
        ContinueKind::Video | ContinueKind::Audio => PLAYER_PLAY,
    };
    Some(MenuView::new(
        vec![
            MenuEntry::new("open", kind.action(), Some(icon))
                .message(MenuAction::Continue(ContinueMessage::Open(id()))),
            MenuEntry::new("finish", "标为已完成", Some(CHECK))
                .message(mark(ContinueMark::Finished)),
            MenuEntry::new("restart", "从头开始", Some(RELOAD))
                .message(mark(ContinueMark::Restart)),
        ],
        None,
    ))
}

/// 一行的右键菜单，和文件、文件夹的右键菜单是同一份实现（`context_menu.rs`）。
pub(super) fn menu(model: &ShellViewModel) -> Option<AnyView> {
    let menu = model.continues.menu.clone()?;
    let view = signal(menu_view(model)?);
    Projected::register(view, menu_view);
    Some(context_menu(view, menu.x, menu.y, MENU))
}

#[cfg(test)]
mod tests;
