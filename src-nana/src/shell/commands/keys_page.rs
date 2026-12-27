//! 快捷键页：命令表按栏排成三列，左边名字右边按键，点了按键再按新的就换上。
//!
//! 有哪些行只看命令表，页面只建一次；按键上的字、正在等新的键和换不上的原因按行绑定。换键和冲突的
//! 规则在 `commands/bindings.rs`。

use std::sync::Arc;

use nana_ui::runtime::view::{AnyView, IntoView, Signal, fields, signal, untrack, widget};
use nana_ui::runtime::{
    Activate, AlignSpec, Button, LengthSpec, NodeStyle, RadiusTier, RuntimeDocument,
    SemanticColorRole, Stack, Text,
};
use nana_ui_core::{
    ControlSize, DisplaySpec, GridRepeatAuto, GridTrack, GridTrackListUnsupported, SpacingStep,
    TextWeight,
};

use super::super::field_bind::StyleField;
use super::super::files_view::style;
use super::super::{ShellMessage, ShellViewModel};
use super::table::{Command, Entry, Scope, Section, TABLE};
use super::{CommandMessage, bindings};
use crate::theme_map::tiers;

/// 一列最窄多少，放不下三列就换行。
const COLUMN_MIN: f32 = 280.0;
/// 一行高多少，按键最窄多少。
const ROW_HEIGHT: f32 = 38.0;
const KEY_MIN: f32 = 64.0;

/// 一条命令现在写成什么样。
#[derive(Clone, Debug, Default, PartialEq)]
struct Row {
    /// 按键上的字。
    key: String,
    /// 正在等新的键。
    capturing: bool,
    /// 刚按的键为什么没换上，没有时为空串。
    trouble: String,
}

/// 这一页的常驻信号。
#[derive(Clone, Copy)]
pub(crate) struct KeysSignals {
    /// 和命令表一样的先后，不列出来的也占一格。
    rows: Signal<Vec<Row>>,
    /// 改过几处。
    changed: Signal<usize>,
}

impl KeysSignals {
    pub(crate) fn new(model: &ShellViewModel) -> Self {
        Self {
            rows: signal(project(model)),
            changed: signal(bindings::changed(&model.settings)),
        }
    }

    /// 写入投影，只写变了的。
    pub(crate) fn write(&self, model: &ShellViewModel) {
        self.rows.try_set_if_changed(project(model));
        self.changed
            .try_set_if_changed(bindings::changed(&model.settings));
    }
}

fn project(model: &ShellViewModel) -> Vec<Row> {
    let capture = bindings::capturing(model);
    bindings::bindings(&model.settings)
        .into_iter()
        .map(|(command, keys)| {
            let capture = capture.filter(|capture| capture.command == command);
            let key = match (capture, keys.first()) {
                (Some(_), _) => "按下新的键".to_string(),
                (None, Some(key)) => key.to_string(),
                (None, None) => "没有设".to_string(),
            };
            let trouble = capture.and_then(|capture| capture.trouble.as_ref());
            Row {
                key,
                capturing: capture.is_some(),
                trouble: trouble.map_or_else(
                    || bindings::global_trouble(model, command),
                    bindings::Trouble::text,
                ),
            }
        })
        .collect()
}

/// 整页。
pub(in crate::shell) fn view(signals: KeysSignals) -> AnyView {
    let columns = Section::COLUMNS.into_iter().map(|sections| {
        let sections = sections.iter().map(|part| section(*part, signals.rows));
        widget(style::column(SpacingStep::PageTight))
            .children(sections.collect::<Vec<_>>())
            .into_any()
    });
    let table = Stack::column(0.0).with_layout(|layout| {
        layout.display = Some(DisplaySpec::Grid);
        layout.grid.columns_repeat = Some(
            GridRepeatAuto {
                kind: GridTrackListUnsupported::RepeatAutoFit,
                tracks: vec![GridTrack::MinMax {
                    min_px: COLUMN_MIN,
                    fr: 1.0,
                    max_px: None,
                }],
                ..Default::default()
            }
            .into(),
        );
        layout.align_items = AlignSpec::Start;
        // 列和列之间空两份页边距再加一档（默认 56），一列的按键不会看成下一列的。
        let gap = tiers::space_expr(SpacingStep::Page).scaled(2.0);
        tiers::column_gap_by(layout, gap.plus(tiers::space_expr(SpacingStep::Md)));
        tiers::row_gap(layout, SpacingStep::PageTight);
    });
    let page = widget(style::column(SpacingStep::Page))
        .children((
            header(signals.changed),
            widget(table)
                .children(columns.collect::<Vec<_>>())
                .key("keys-table"),
        ))
        .key("keys-page")
        .into_any();
    super::super::route_home::scroll_route(page, "keys-scroll")
}

/// 标题和一句话；改过才说改过几处，后面能全部恢复。
fn header(changed: Signal<usize>) -> AnyView {
    let count = move || changed.with(|count| *count);
    let sentence = move || match count() {
        0 => "点右边的键，按下新的就换。".to_string(),
        count => format!("点右边的键，按下新的就换。改过 {count} 处，"),
    };
    widget(style::column(SpacingStep::Xs))
        .children((
            widget(style::page_title("快捷键")).key("keys-title"),
            widget(Stack::row(0.0).align(AlignSpec::Center)).children((
                widget(style::sentence(untrack(sentence)))
                    .prop::<String, fields::text::value>(sentence)
                    .key("keys-sentence"),
                style::word_action(
                    "keys-restore",
                    "全部恢复原样",
                    move || (count() > 0).then_some(true),
                    || Some(ShellMessage::Command(CommandMessage::RestoreKeys)),
                ),
            )),
        ))
        .into_any()
}

/// 一栏：标题和下面的几行。
fn section(section: Section, rows: Signal<Vec<Row>>) -> AnyView {
    let title = style::text(
        section.label(),
        15.0,
        TextWeight::Bold,
        SemanticColorRole::Text,
        22.0,
    );
    let listed = TABLE
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.listed && entry.section == section)
        .map(|(index, entry)| row(index, entry, rows))
        .collect::<Vec<_>>();
    widget(style::column(SpacingStep::Xs))
        .children((widget(title), widget(Stack::column(0.0)).children(listed)))
        .into_any()
}

/// 一条命令的按键按钮的键。
fn key_id(command: Command) -> String {
    format!("keys-key-{}", command.entry().id)
}

/// 焦点在不在这条命令的按键上。
pub(super) fn on_key(document: &RuntimeDocument, command: Command) -> bool {
    let context = document.context();
    let focused = context.world().focused(document.document());
    let path = focused.and_then(|node| context.assembly_path(node));
    path.is_some_and(|path| path.split('/').any(|part| part == key_id(command)))
}

/// 一条命令：名字，下面是没换上的原因，右边是按键。
fn row(index: usize, entry: &'static Entry, rows: Signal<Vec<Row>>) -> AnyView {
    let read = move |rows: &Vec<Row>| rows.get(index).cloned().unwrap_or_default();
    let key = move || rows.with(|rows| read(rows).key);
    let look = move || key_button(rows.with(|rows| read(rows).capturing)).style;
    let trouble = move || rows.with(|rows| read(rows).trouble);
    let command = entry.command;
    let label = match entry.scope {
        Scope::Global => format!("{}，在别的软件里也能用", entry.label),
        _ => entry.label.to_string(),
    };
    let words = widget(Stack::column(0.0).with_layout(|layout| {
        layout.flex_grow = Some(1.0);
        layout.flex_shrink = Some(1.0);
        layout.flex_basis = Some(LengthSpec::Px(0.0));
        layout.min_width = Some(LengthSpec::Px(0.0));
    }))
    .children((
        widget(line(label, SemanticColorRole::Text)),
        widget(style::wrapping(line("", SemanticColorRole::Danger)))
            .visible(move || !trouble().is_empty())
            .prop::<String, fields::text::value>(trouble)
            .key(format!("keys-trouble-{}", entry.id)),
    ));
    let button = widget(key_button(false))
        .prop::<NodeStyle, StyleField>(look)
        .prop::<String, fields::button::label>(key)
        .key(key_id(command))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(ShellMessage::Command(CommandMessage::CaptureKey(command)));
        });
    widget(
        Stack::bar(0.0)
            .gap_theme(SpacingStep::Lg)
            .align(AlignSpec::Center)
            .with_layout(|layout| layout.min_height = Some(LengthSpec::Px(ROW_HEIGHT))),
    )
    .children((words, button))
    .into_any()
}

fn line(text: impl Into<String>, role: SemanticColorRole) -> Text {
    style::text(text, 13.0, TextWeight::Regular, role, 19.0)
}

/// 右边的按键：灰底；正在等新的键时去掉底，换成强调色的字和粗一点的边。
fn key_button(capturing: bool) -> Button {
    let role = if capturing {
        SemanticColorRole::Accent
    } else {
        SemanticColorRole::Text
    };
    let look = style::ButtonLook {
        height: style::Height::Control(ControlSize::Small),
        padding_x: style::Inset::Step(SpacingStep::Md),
        foreground: role,
        background: (!capturing).then_some(SemanticColorRole::Hover),
        hover: Some(SemanticColorRole::Active),
        radius: RadiusTier::Md,
        ..style::ButtonLook::TOOLBAR
    };
    let mut button = style::styled_button("", None, look);
    button.style.set_border(capturing.then_some(role));
    let layout = Arc::make_mut(&mut button.style.layout);
    layout.min_width = Some(LengthSpec::Px(KEY_MIN));
    if capturing {
        tiers::border(layout, 2);
    }
    crate::theme_map::control_weight(layout, TextWeight::Regular);
    button
}
