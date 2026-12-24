//! 作品页的曲目：一行一轨，正在看的那一轨展开成播放器，进度、循环和音量都在它里面。
//!
//! 行本身是同一个 `ListItem`，换到哪一轨只是展开和收起，键盘焦点不丢。

use std::sync::Arc;

use nana_ui::Icon;
use nana_ui::runtime::view::{
    AnyView, FieldWrite, IntoView, Item, Signal, Store, StoreList, StorePath, computed, fields,
    untrack, when, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, IconButton, IconGlyph, LengthSpec, List, ListItem, NodeStyle, Popover,
    PopoverAlignment, PopoverPlacement, RadiusTier, RangeField, RangeInput, SemanticColorRole,
    Stack,
};
use nana_ui_core::{ControlSize, SpacingStep, SquareSize, TextWeight};

use super::head::{blocked, playing, toggle};
use super::view::{PageParts, WorkSignals};
use super::{TrackState, WorkView, wave};
use crate::shell::ShellMessage;
use crate::shell::field_bind::StyleField;
use crate::shell::files_view::style::{self, column, row};
use crate::shell::group_list::{
    GroupMessage, GroupRow, RowMark, cell, filling, group_message, row_mark, row_progress,
};
use crate::shell::inspect::InspectMessage;
use crate::shell::player::PlayerMessage;
use crate::shell::player_view::bar::{BarProps, mode_look};
use crate::shell::player_view::icons;
use crate::shell::sidebar_view::parts::icon_button_style;
use crate::theme_map::tiers::{self, Edge, Square};

/// 一行的高，和次序号、时长两格的宽。
pub(in crate::shell) const ROW: f32 = 46.0;
const NUMBER: f32 = 22.0;
const DURATION: f32 = 52.0;
/// 展开的那一行在页面上的键，换轨以后按它滚到看得见的地方。
pub(in crate::shell) const CURRENT: &str = "work-track-current";

type RowItem = Item<Store<Vec<GroupRow>>, String, GroupRow>;

pub(super) fn row_id(row: &GroupRow) -> String {
    row.key.clone()
}

pub(super) fn track_list(signals: WorkSignals, parts: PageParts) -> AnyView {
    signals
        .rows
        .keyed(row_id)
        .each(move |item| track(item, signals, parts))
        .container(
            widget(
                List::new().label("曲目").style(
                    Stack::column(0.0)
                        .width(LengthSpec::Fill)
                        .min_width(LengthSpec::Px(0.0))
                        .grow(0.0)
                        .shrink(0.0)
                        .node_style(),
                ),
            )
            .key("work-tracks"),
        )
        .into_any()
}

/// 一轨。没有组的单个文件也是一轨，没有次序号。
fn track(item: RowItem, signals: WorkSignals, parts: PageParts) -> AnyView {
    let view = signals.view;
    let bar = parts.bar.view();
    let shown = item.get_untracked();
    let key = style::key_part(&shown.key);
    let missing = shown.asset_id.is_none() && !shown.current;
    let current = move || item.try_with(|row| row.current).unwrap_or_default();
    let read = move |pick: fn(&GroupRow) -> String| move || item.try_with(pick).unwrap_or_default();
    let number = widget(cell(style::small_muted(""), NUMBER))
        .visible(move || !current())
        .prop::<String, fields::text::value>(read(|row| row.number.clone()))
        .key(format!("work-number-{key}"));
    let glyph = widget(
        row(SpacingStep::Xs)
            .align(AlignSpec::Center)
            .justify(nana_ui::runtime::JustifySpec::End)
            .width(LengthSpec::Px(NUMBER))
            .min_width(LengthSpec::Px(NUMBER))
            .grow(0.0)
            .shrink(0.0),
    )
    .visible(current)
    .children((
        widget(
            IconGlyph::new(icons::PLAY_SOLID)
                .size(16.0)
                .role(SemanticColorRole::Accent),
        )
        .visible(move || !playing(view, bar)),
        widget(
            IconGlyph::new(icons::PAUSE_SOLID)
                .size(16.0)
                .role(SemanticColorRole::Accent),
        )
        .visible(move || playing(view, bar)),
    ));
    let heard = move || {
        item.try_with(|row| row.mark == RowMark::Finished)
            .unwrap_or_default()
    };
    let title_style = move || title(missing || heard(), current()).style;
    let title = widget(title(missing, false))
        .prop::<String, fields::text::value>(read(|row| row.title.clone()))
        .prop::<NodeStyle, StyleField>(title_style)
        .key(format!("work-name-{key}"));
    let trailing = widget(
        row(SpacingStep::Lg)
            .align(AlignSpec::Center)
            .grow(0.0)
            .shrink(0.0),
    )
    .visible(move || !current())
    .children((
        row_progress(item, &key),
        row_mark(item),
        widget(cell(style::small_muted(""), DURATION))
            .prop::<String, fields::text::value>(read(|row| row.duration.clone()))
            .key(format!("work-length-{key}")),
    ));
    let spoken = move || {
        let row = item.try_with(GroupRow::spoken).unwrap_or_default();
        match (current(), playing(view, bar)) {
            (false, _) => row,
            (true, true) => format!("暂停 {row}"),
            (true, false) => format!("播放 {row}"),
        }
    };
    let asset_id = shown.asset_id.clone();
    let line = widget(row_frame(missing))
        .prop::<String, fields::list_item::label>(read(|row| row.title.clone()))
        .prop::<String, fields::list_item::accessible_name>(spoken)
        .leading(widget(row(SpacingStep::Xs)).children((number, glyph)))
        .content(title)
        .trailing(trailing)
        .key(format!("work-track-{key}"))
        .on_cx(move |_, _: &Activate, cx| {
            if untrack(current) {
                if !untrack(move || blocked(view)) {
                    cx.dispatch_program_all(toggle(view, bar));
                }
            } else if let Some(asset_id) = &asset_id {
                cx.dispatch_program_all(group_message(GroupMessage::Open(asset_id.clone())));
            }
        });
    let line = widget(
        row(SpacingStep::Xs)
            .align(AlignSpec::Center)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((line, when(current, move || controls(view, bar))));
    let opened = when(current, move || opened(signals, parts));
    widget(frame(false))
        .prop::<NodeStyle, StyleField>(move || frame(current()).node_style())
        .children((line, opened))
        .key(format!("work-row-{key}"))
        .into_any()
}

/// 展开的一轨铺强调色浅底、大圆角。
fn frame(current: bool) -> Stack {
    let frame = Stack::column(0.0)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0))
        .grow(0.0)
        .shrink(0.0);
    if !current {
        return frame;
    }
    frame
        .surface(SemanticColorRole::AccentSoft)
        .radius(RadiusTier::Xl)
        .with_layout(|layout| tiers::margin(layout, &Edge::Y, SpacingStep::Xs))
}

/// 行：高 46，悬停有底。
fn row_frame(missing: bool) -> ListItem {
    let mut item = ListItem::new(String::new()).read_only(missing);
    let style = &mut item.style;
    style.set_radius(Some(RadiusTier::Lg));
    style.set_control_height(None);
    style.set_control_padding_x(None);
    let layout = Arc::make_mut(&mut style.layout);
    layout.width = Some(LengthSpec::Fill);
    layout.min_width = Some(LengthSpec::Px(0.0));
    layout.height = Some(LengthSpec::Px(ROW));
    layout.min_height = Some(LengthSpec::Px(ROW));
    layout.flex_grow = Some(1.0);
    layout.flex_shrink = Some(1.0);
    layout.flex_basis = Some(LengthSpec::Px(0.0));
    tiers::padding(layout, &[Edge::Left], SpacingStep::Xxl);
    tiers::padding(layout, &[Edge::Right], SpacingStep::Xxxl);
    item
}

fn title(faded: bool, current: bool) -> nana_ui::runtime::Text {
    let (weight, role) = if current {
        (TextWeight::Semibold, SemanticColorRole::Accent)
    } else if faded {
        (TextWeight::Regular, SemanticColorRole::Muted)
    } else {
        (TextWeight::Regular, SemanticColorRole::Text)
    };
    filling(style::text("", 14.0, weight, role, 14.0 * style::LINE_BODY).truncating())
}

/// 展开的一轨下半截：进度；还在读取、没能播放或刚接着上次放时，说一句。
fn opened(signals: WorkSignals, parts: PageParts) -> AnyView {
    let view = signals.view;
    let bar = parts.bar.view();
    let note = move || {
        view.with(|view| match &view.state {
            TrackState::Loading => "正在读取…".to_string(),
            TrackState::Failed { reason, .. } => reason.clone(),
            TrackState::Ready if view.live => bar
                .with(|bar| bar.resumed_ms)
                .map(|at| {
                    format!(
                        "上次停在 {}，已接着播放",
                        crate::shell::player::format_time(at)
                    )
                })
                .unwrap_or_default(),
            TrackState::Ready => String::new(),
        })
    };
    let failed = move || view.with(|view| matches!(view.state, TrackState::Failed { .. }));
    let retry =
        move || view.with(|view| matches!(view.state, TrackState::Failed { retry: true, .. }));
    let words = move || {
        let role = if failed() {
            SemanticColorRole::Danger
        } else {
            SemanticColorRole::Muted
        };
        style::wrapping(style::small_muted("").color(role)).style
    };
    let note_row = widget(
        row(SpacingStep::Md)
            .align(AlignSpec::Start)
            .width(LengthSpec::Fill),
    )
    .visible(move || !note().is_empty())
    .children((
        widget(filling_box()).children((widget(style::wrapping(style::small_muted("")))
            .prop::<String, fields::text::value>(note)
            .prop::<NodeStyle, StyleField>(words)
            .key("work-note"),)),
        style::text_action(
            "work-retry",
            || "重试".into(),
            SemanticColorRole::Accent,
            move || retry().then_some(true),
            || Some(ShellMessage::Inspect(InspectMessage::RetryMedia)),
        ),
    ));
    let progress = widget(Stack::column(0.0).width(LengthSpec::Fill))
        .visible(move || !failed())
        .children((wave::progress(
            bar,
            parts.hot.position,
            move || view.with(|view| view.live),
            signals.peaks,
        ),));
    widget(
        column(SpacingStep::Xs)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .with_layout(|layout| {
                // 和上面的标题左对齐：行的左边距、次序号和它后面的空。
                let title = tiers::space_expr(SpacingStep::Xxl)
                    .offset(NUMBER + tiers::space_px(SpacingStep::Md));
                tiers::padding_by(layout, &[Edge::Left], title);
                tiers::padding(layout, &[Edge::Right], SpacingStep::Xxxl);
                tiers::padding(layout, &[Edge::Bottom], SpacingStep::Xxl);
            }),
    )
    .children((progress, note_row))
    .key(CURRENT)
    .into_any()
}

fn filling_box() -> Stack {
    Stack::column(0.0)
        .min_width(LengthSpec::Px(0.0))
        .grow(1.0)
        .shrink(1.0)
        .with_layout(|layout| layout.flex_basis = Some(LengthSpec::Px(0.0)))
}

/// 展开的一轨右上角：循环方式和音量。
fn controls(view: Signal<WorkView>, bar: Signal<BarProps>) -> AnyView {
    let mode = move || bar.with(|bar| mode_look(bar.mode));
    let look = untrack(mode);
    let mut cycle = IconButton::new(look.0, look.1).size(ControlSize::Medium);
    cycle.style = quiet();
    let cycle = widget(cycle.colors_from_style())
        .prop::<Icon, fields::icon_button::icon>(move || mode().0)
        .prop::<&'static str, CycleLabel>(move || mode().1)
        .key("work-cycle")
        .on_cx(|_, _: &Activate, cx| {
            cx.dispatch_program_all(ShellMessage::Player(PlayerMessage::CycleMode));
        });
    widget(
        row(SpacingStep::Xs)
            .align(AlignSpec::Center)
            .grow(0.0)
            .shrink(0.0)
            .with_layout(|layout| tiers::padding(layout, &[Edge::Right], SpacingStep::Lg)),
    )
    .visible(move || view.with(|view| view.live))
    .children((cycle, volume(bar)))
    .key("work-controls")
    .into_any()
}

/// 强调色的小图标钮，浅底上悬停不另铺底。
fn quiet() -> NodeStyle {
    let mut style = icon_button_style(
        Square::Tier(SquareSize::Control(ControlSize::Medium)),
        RadiusTier::Md,
        SemanticColorRole::Accent,
        None,
    );
    let hover = nana_ui::runtime::SemanticPaint {
        background: Some(SemanticColorRole::AccentSoftHover),
        foreground: Some(SemanticColorRole::Accent),
        ..Default::default()
    };
    style.interaction.hovered = hover;
    style.interaction.pressed = hover;
    style
}

/// 循环方式的名字，读屏和悬停提示都用它。
struct CycleLabel;

impl FieldWrite<IconButton, &'static str> for CycleLabel {
    const FIELD: &'static str = "IconButton.label+tooltip";

    fn write(target: &mut IconButton, label: &'static str) {
        target.label = Arc::from(label);
        *target = target.clone().with_tooltip(label);
    }

    fn differs(target: &IconButton, label: &&'static str) -> bool {
        target.label.as_ref() != *label
            || target
                .tooltip
                .as_ref()
                .is_none_or(|tooltip| tooltip.label.as_ref() != *label)
    }
}

/// 音量：图标钮，点开是一条滑杆。
fn volume(bar: Signal<BarProps>) -> AnyView {
    let level = computed(move || bar.with(|bar| f64::from(bar.volume) * 100.0));
    let silent = move || level.get() <= 0.0;
    let glyph = |icon| {
        widget(
            IconGlyph::new(icon)
                .size(16.0)
                .role(SemanticColorRole::Accent),
        )
    };
    let trigger = widget(row(SpacingStep::Xs).align(AlignSpec::Center)).children((
        glyph(icons::VOLUME_2).visible(move || !silent()),
        glyph(icons::VOLUME_X).visible(silent),
    ));
    let mut popover = Popover::new()
        .trigger("音量")
        .bare_trigger(true)
        .placement(PopoverPlacement::Top)
        .alignment(PopoverAlignment::End)
        .width(200.0);
    popover.trigger_style = Some(quiet());
    let mut range = RangeField::new(untrack(move || level.get()), 0.0, 100.0, 1.0)
        .label("音量")
        .show_label(false)
        .show_value(false)
        .page_step(10.0);
    {
        let layout = Arc::make_mut(&mut range.style.layout);
        layout.width = Some(LengthSpec::Fill);
        layout.min_width = Some(LengthSpec::Px(0.0));
        layout.height = Some(LengthSpec::Px(16.0));
    }
    let slider = widget(range)
        .prop::<f64, fields::slider::value>(move || level.get())
        .key("work-volume-level")
        .on_cx(|_, event: &RangeInput, cx| {
            let volume = (event.value / 100.0).clamp(0.0, 1.0) as f32;
            cx.dispatch_program_all(ShellMessage::Player(PlayerMessage::SetVolume(volume)));
        });
    widget(row(SpacingStep::Xs).grow(0.0).shrink(0.0))
        .visible(move || bar.with(|bar| bar.supports_volume))
        .children((widget(popover)
            .trigger(trigger)
            .children((slider,))
            .key("work-volume"),))
        .into_any()
}
