//! 在全部资源库里找时的结果面板。
//!
//! 页头左边是结果数量和搜的是什么，右边是「存为智能文件夹」。下面依次是错误行、搜索中提示、
//! 空状态（NanaUI 的 `EmptyState`：没有资源库 / 等待搜索条件 / 跑完没有命中）和结果列表
//! （行在 `shell/inspect_search_view/hit_view.rs`）。
//!
//! 视图只建一次（[`resident_search_panel`]），只读 [`SearchPanelSignals`]：文案按字段绑定，状态块用
//! `.visible` 显隐，结果行是按「仓库 + 素材」做键的 `each`，再搜一次只换变了的行。
//! 更多条件的视图在 `shell/inspect_search_view/filter_bar_view.rs`，由标题栏的搜索框放进它的浮层。

use std::sync::Arc;

use nana_ui::icons_tabler::{ALERT_CIRCLE, PLUS};
use nana_ui::runtime::view::{
    AnyView, IntoView, Signal, StoreList, callout, fields, untrack, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, EmptyState, JustifySpec, LengthSpec, List, RadiusTier, SemanticColorRole,
    Spinner, Stack,
};
use nana_ui_core::{SpacingStep, StatusTone, TextWeight};

use super::files_view::style as files_style;
use crate::theme_map::tiers::{self, Edge, Hairline};

use super::ShellMessage;
use super::inspect::InspectMessage;

mod facet_state;
mod facet_view;
mod filter_bar_view;
mod filter_state;
mod hit_view;
mod paint;
mod panel_state;
pub(super) mod presenter;
mod widgets;

pub(crate) use filter_bar_view::filter_groups;
pub(crate) use filter_state::{FilterBarSignals, FilterBarView};
use hit_view::result_row;
use panel_state::{HitRow, SearchHead, SearchStatus};
pub(crate) use panel_state::{SearchPanelSignals, SearchPanelView};
pub(crate) use presenter::{SwatchColor, kind_options, swatch_color};

/// 常驻搜索面板（`--radius-2xl`）：只读 `signals`，高度随内容，内容更高时
/// 随页面主体一起滚动。
///
/// 面板不撑满整页：撑满整页的大虚线框违背 DESIGN.md「避免装饰面板」的克制原则，这里保留实际的内容高度。
pub(crate) fn resident_search_panel(signals: SearchPanelSignals) -> AnyView {
    let status = signals.status;
    // 结果行直接是 NanaUI `List` 的子节点，读屏按「搜索结果」列表念。
    let results = signals.hits.keyed(HitRow::key).each(result_row).container(
        widget(
            List::new()
                .label("搜索结果")
                .style(files_style::column(SpacingStep::Lg).node_style()),
        )
        .visible(move || status.with(|status| status.listed))
        .key("search-workbench-results"),
    );
    widget(
        crate::theme_map::tiers::pad_xy(
            files_style::column(SpacingStep::Xxxl),
            SpacingStep::Page,
            SpacingStep::Page,
        )
        .surface(SemanticColorRole::Surface)
        .radius(RadiusTier::Xxl)
        .grow(0.0)
        .shrink(0.0),
    )
    .children((
        header(signals.head),
        error_state(status),
        searching_state(status),
        empty_state(status),
        results,
        more_hits(signals.head),
    ))
    .key("search-workbench-panel")
    .into_any()
}

/// 页头：左边结果数量和搜的是什么，右边「存为智能文件夹」。
fn header(head: Signal<SearchHead>) -> AnyView {
    let title = widget(
        files_style::row(SpacingStep::Lg)
            .align(AlignSpec::Center)
            .min_width(LengthSpec::Px(0.0))
            .grow(1.0)
            .shrink(1.0),
    )
    .children((
        widgets::bound(
            widgets::label(
                String::new(),
                14.0,
                TextWeight::Bold,
                SemanticColorRole::Text,
            ),
            move || head.with(|head| head.title.clone()),
        )
        .key("search-workbench-title"),
        widgets::bound(
            widgets::wrapping_label(
                String::new(),
                13.0,
                TextWeight::Regular,
                SemanticColorRole::Muted,
            ),
            move || head.with(|head| head.summary.clone()),
        )
        .key("search-workbench-summary"),
    ));
    let save = widget(files_style::styled_button(
        "存为智能文件夹",
        Some(PLUS),
        files_style::ButtonLook::TOOLBAR,
    ))
    .visible(move || head.with(|head| head.can_save))
    .key("search-workbench-save")
    .on_cx(|_, _: &Activate, cx| {
        cx.dispatch_program_all(ShellMessage::Inspect(InspectMessage::SaveAsSmartFolder))
    });
    widget(
        Stack::bar(0.0)
            .gap_theme(SpacingStep::Xl)
            .align(AlignSpec::Center)
            .justify(JustifySpec::SpaceBetween),
    )
    .children((title, save))
    .key("search-workbench-header")
    .into_any()
}

/// 结果太多时先画一批，这里接着看下一批。
fn more_hits(head: Signal<SearchHead>) -> AnyView {
    widget(widgets::bar_button("", false))
        .prop::<String, fields::button::label>(move || head.with(|head| head.more.clone()))
        .visible(move || head.with(|head| !head.more.is_empty()))
        .key("search-workbench-more")
        .on_cx(|_, _: &Activate, cx| {
            cx.dispatch_program_all(ShellMessage::Inspect(InspectMessage::ShowMoreHits))
        })
        .into_any()
}

/// 搜索进行中的一行提示：NanaUI 的 `Spinner` 转圈，文字写在右边。
fn searching_state(status: Signal<SearchStatus>) -> AnyView {
    widget(
        Hairline::hairline(state_box(), SemanticColorRole::Border)
            .surface(SemanticColorRole::Background),
    )
    .visible(move || status.with(|status| status.searching))
    .children((
        widget(
            Spinner::new("正在执行全局搜索")
                .size(16.0)
                .label_visible(false),
        )
        .key("search-workbench-spinner"),
        widget(widgets::label(
            "正在执行全局搜索",
            14.0,
            TextWeight::Regular,
            SemanticColorRole::Muted,
        ))
        .key("search-workbench-searching-text"),
    ))
    .key("search-workbench-searching")
    .into_any()
}

/// 搜索失败。面板里用危险色调的 NanaUI 提示条写出真实错误，不让失败看起来像「没有结果」。
/// 没有错误时文字为空，整条不占位。
fn error_state(status: Signal<SearchStatus>) -> AnyView {
    widget(state_margin(Stack::column(0.0).width(LengthSpec::Fill)))
        .visible(move || status.with(|status| !status.error.is_empty()))
        .children((callout(ALERT_CIRCLE, StatusTone::Danger, move || {
            status.with(|status| status.error.clone())
        }),))
        .key("search-workbench-error")
        .into_any()
}

/// 状态块上方留 `Xxxl`，左右各留 `PageTight`。
fn state_margin(frame: Stack) -> Stack {
    frame.min_width(LengthSpec::Px(0.0)).with_layout(|layout| {
        tiers::margin(layout, &[Edge::Top], SpacingStep::Xxxl);
        tiers::margin(layout, &Edge::X, SpacingStep::PageTight);
    })
}

/// 搜索中提示框：圆角小框，横排转圈和文字。
fn state_box() -> Stack {
    state_margin(
        crate::theme_map::tiers::pad_xy(
            files_style::row(SpacingStep::Md).align(AlignSpec::Center),
            SpacingStep::Xl,
            SpacingStep::Lg,
        )
        .radius(RadiusTier::Xl)
        .width(LengthSpec::Fill),
    )
}

/// 空状态：NanaUI 的 `EmptyState`，标题和说明按字段绑定（没有资源库 / 等待搜索条件 / 跑完没有命中）。
fn empty_state(status: Signal<SearchStatus>) -> AnyView {
    let title = move || {
        status.with(|status| {
            Arc::<str>::from(status.empty.as_ref().map_or("", |empty| empty.0.as_str()))
        })
    };
    let message = move || {
        status.with(|status| {
            status
                .empty
                .as_ref()
                .map(|empty| Arc::<str>::from(empty.1.as_str()))
        })
    };
    let mut empty = EmptyState::new(untrack(&title));
    empty.message = untrack(&message);
    widget(empty)
        .prop::<Arc<str>, fields::empty_state::title>(title)
        .prop::<Option<Arc<str>>, fields::empty_state::message>(message)
        .visible(move || status.with(|status| status.empty.is_some()))
        .key("search-workbench-empty")
        .into_any()
}

#[cfg(test)]
mod tests;
