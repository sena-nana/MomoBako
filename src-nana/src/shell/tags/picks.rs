//! 标签页各处浮层里的内容：改名、并到哪个标签、换哪一组、换什么颜色，和改一个组。

use std::sync::Arc;

use nana_ui::runtime::view::{AnyView, IntoView, computed, css, each, untrack, widget};
use nana_ui::runtime::{
    Activate, AlignSpec, Button, LengthSpec, NodeStyle, RadiusTier, SemanticColorRole, Stack,
    TextHorizontalAlignment,
};
use nana_ui_core::{ControlPadding, ControlSize, SpacingStep};

use super::super::ShellMessage;
use super::super::field_bind::StyleField;
use super::super::files_view::style::{self, ButtonLook, Height, Inset, key_part};
use super::super::finder_view::dot;
use super::super::inspect_search_view::swatch_color;
use super::change::{ChangeMessage, change_message};
use super::old_name_view;
use super::page::{TagsSignals, typing};
use super::palette::COLORS;
use super::{TagEditing, TagsMessage, tags_message};

/// 浮层多宽，画板给的尺寸。
pub(super) const WIDTH: f32 = 260.0;
/// 色块多大，选着的外面再留一圈。
const SWATCH: f32 = 18.0;

fn stack() -> Stack {
    style::column(SpacingStep::Xs).width(LengthSpec::Fill)
}

/// 改名。打的是并过的旧名字时，下面问怎么办。
pub(super) fn name_panel(signals: TagsSignals, at: TagEditing) -> AnyView {
    let view = signals.view;
    widget(stack())
        .children((
            typing(signals, &at, "标签的名字", "换个名字"),
            old_name_view::options(move || view.with(|view| view.old_name.clone())),
        ))
        .key("tags-name-panel")
        .into_any()
}

/// 并到哪个标签：打字找，点一个就摆出卡片。
pub(super) fn merge_panel(signals: TagsSignals, at: TagEditing) -> AnyView {
    let view = signals.view;
    let choices = computed(move || view.with(|view| view.aside.merges.clone()));
    let of = at.of.clone();
    let rows = each(choices, String::clone, move |into| {
        let from = of.clone();
        choice(
            format!("tags-merge-{}", key_part(&into)),
            into.clone(),
            || false,
            move || {
                change_message(ChangeMessage::Ask {
                    from: from.clone(),
                    into: Some(into.clone()),
                })
            },
        )
    })
    .css(css! { width: 100%; })
    .key("tags-merge-list");
    widget(stack())
        .children((typing(signals, &at, "并到哪个标签", "找一个标签"), rows))
        .key("tags-merge-panel")
        .into_any()
}

/// 换到哪一组。
pub(super) fn group_choice(signals: TagsSignals, at: TagEditing) -> AnyView {
    let view = signals.view;
    let groups = computed(move || view.with(|view| view.aside.groups.clone()));
    let of = at.of.clone();
    let rows = each(
        groups,
        |(id, _): &(String, String)| id.clone(),
        move |(id, name)| {
            let (now, tag) = (id.clone(), of.clone());
            choice(
                format!("tags-into-group-{}", key_part(&id)),
                name,
                move || view.with(|view| view.aside.group_id == now),
                move || tags_message(TagsMessage::SetGroup(tag.clone(), id.clone())),
            )
        },
    )
    .css(css! { width: 100%; })
    .key("tags-into-group-list");
    widget(stack())
        .children((rows, typing(signals, &at, "新的一组", "放进新的一组")))
        .key("tags-group-choice")
        .into_any()
}

/// 标签自己的颜色，不选就跟着组。
pub(super) fn color_panel(signals: TagsSignals, at: TagEditing) -> AnyView {
    let view = signals.view;
    let (plain, of) = (at.of.clone(), at.of.clone());
    widget(stack())
        .children((
            choice(
                "tags-color-group",
                "跟着组",
                move || view.with(|view| view.aside.color.is_none()),
                move || tags_message(TagsMessage::SetColor(plain.clone(), String::new())),
            ),
            swatches(
                move || view.with(|view| view.aside.color.clone()),
                move |color| tags_message(TagsMessage::SetColor(of.clone(), color.to_string())),
            ),
        ))
        .key("tags-color-panel")
        .into_any()
}

/// 改一组：名字、颜色，或者拆掉它。
pub(super) fn group_panel(signals: TagsSignals, at: TagEditing) -> AnyView {
    let view = signals.view;
    let color = {
        let id = at.of.clone();
        move || {
            view.with(|view| {
                let group = view.groups.iter().find(|group| group.id == id);
                group.and_then(|group| group.color.clone())
            })
        }
    };
    let plain = color.clone();
    let (none, some, gone) = (at.of.clone(), at.of.clone(), at.of.clone());
    widget(stack())
        .children((
            typing(signals, &at, "这一组的名字", "换个名字"),
            choice(
                "tags-group-plain",
                "不上色",
                move || plain().is_none(),
                move || tags_message(TagsMessage::SetGroupColor(none.clone(), String::new())),
            ),
            swatches(color, move |color| {
                tags_message(TagsMessage::SetGroupColor(some.clone(), color.to_string()))
            }),
            choice(
                "tags-group-delete",
                "拆掉这一组，标签留着",
                || false,
                move || tags_message(TagsMessage::DeleteGroup(gone.clone())),
            ),
        ))
        .key("tags-group-panel")
        .into_any()
}

/// 一排色块，选着的外面一圈。
fn swatches(
    current: impl Fn() -> Option<String> + Clone + Send + 'static,
    message: impl Fn(&'static str) -> ShellMessage + Clone + Send + 'static,
) -> AnyView {
    let swatch = |(name, hex): (&'static str, &'static str)| {
        let (current, message) = (current.clone(), message.clone());
        let on = move || current().is_some_and(|now| now.eq_ignore_ascii_case(hex));
        let look = move || dot(swatch_color(hex), SWATCH, Some(on())).node_style();
        let mut button = Button::new(name);
        button.style = untrack(&look);
        widget(button)
            .prop::<NodeStyle, StyleField>(look)
            .key(format!("tags-color-{}", hex.trim_start_matches('#')))
            .on_cx(move |_, _: &Activate, cx| cx.dispatch_program_all(message(hex)))
            .into_any()
    };
    widget(crate::theme_map::tiers::pad_xy(
        style::row(SpacingStep::Md).align(AlignSpec::Center),
        SpacingStep::Sm,
        SpacingStep::Xs,
    ))
    .children(Vec::from(COLORS.map(swatch)))
    .into_any()
}

/// 浮层里的一行选择，选着的垫一层强调色。
fn choice(
    key: impl Into<String>,
    label: impl Into<String>,
    on: impl Fn() -> bool + Send + Clone + 'static,
    message: impl Fn() -> ShellMessage + Send + 'static,
) -> AnyView {
    let label = label.into();
    let shown = label.clone();
    let button = row_button(&label, untrack(on.clone()));
    let look = move || row_button(&shown, on()).style;
    widget(button)
        .prop::<NodeStyle, StyleField>(look)
        .key(key.into())
        .on_cx(move |_, _: &Activate, cx| cx.dispatch_program_all(message()))
        .into_any()
}

fn row_button(label: &str, on: bool) -> Button {
    let look = ButtonLook {
        height: Height::Control(ControlSize::Medium),
        padding_x: Inset::Control(ControlPadding::Standard),
        background: on.then_some(SemanticColorRole::AccentSoft),
        radius: RadiusTier::Md,
        ..ButtonLook::TOOLBAR
    };
    let mut button =
        style::styled_button(label, None, look).content_align(TextHorizontalAlignment::Start);
    Arc::make_mut(&mut button.style.layout).width = Some(LengthSpec::Fill);
    button
}
