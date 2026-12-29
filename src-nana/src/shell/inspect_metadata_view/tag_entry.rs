//! 标签片末尾的「加标签」：点了就在原地打字，下面的浮层里放什么由用它的地方定。单个素材的详情和多选都用它。
//!
//! 点外面、Escape 收起由 NanaUI 的 `Popover` 负责，收起时发 [`PopoverToggled`]；开没开、打了什么由归约说了算，
//! 不让开时 `open` 写回假，浮层随即收起。

use nana_ui::runtime::view::fields;
use nana_ui::runtime::view::{
    AnyView, FieldWrite, IntoView, computed, css, dynamic, untrack, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, LengthSpec, NodeStyle, Popover, PopoverAlignment, PopoverToggled,
    SemanticColorRole, Stack, TextChanged, TextInput, TextSubmitted,
};
use nana_ui_core::{ControlSize, RadiusTier, SpacingStep, TextWeight};

use super::super::ShellMessage;
use super::super::files_view::bind::DraftField;
use super::super::files_view::style::{self, ButtonLook, Height, Inset};
use crate::theme_map::tiers;

/// 输入框多宽。
const INPUT_WIDTH: f32 = 120.0;

/// 一处「加标签」：节点键的开头、打到一半的字和各发什么消息。
#[derive(Clone, Copy)]
pub(in crate::shell) struct TagEntry {
    pub prefix: &'static str,
    pub draft: DraftField,
    pub toggled: fn(bool) -> ShellMessage,
    pub typed: fn(String) -> ShellMessage,
    pub submitted: fn(String) -> ShellMessage,
}

impl TagEntry {
    fn key(&self, part: &str) -> String {
        format!("{}-{part}", self.prefix)
    }
}

/// 收着时是一个词，`open` 时换成输入框，`body` 是它下面的浮层。
pub(in crate::shell) fn tag_entry(
    entry: TagEntry,
    open: impl Fn() -> bool + Send + Clone + 'static,
    locked: impl Fn() -> bool + Send + Clone + 'static,
    body: impl IntoView,
) -> AnyView {
    let trigger = dynamic(computed(open.clone()), move |open: &bool| match open {
        true => input(entry, locked.clone()),
        false => word(entry),
    })
    .css(css! { width: auto; });
    let popover = Popover::new()
        .trigger("加标签")
        .bare_trigger(true)
        .toggle_on_activate(false)
        .padding(tiers::space_px(SpacingStep::Md))
        .alignment(PopoverAlignment::Start)
        .width(300.0)
        .trigger_style(trigger_style());
    widget(popover)
        .prop::<bool, MenuOpen>(open)
        .trigger(trigger)
        .children((body.into_any(),))
        .key(entry.key("menu"))
        .on_cx(move |_, _: &Activate, cx| cx.dispatch_program_all((entry.toggled)(true)))
        .on_cx(move |_, toggled: &PopoverToggled, cx| {
            cx.dispatch_program_all((entry.toggled)(toggled.open))
        })
        .into_any()
}

/// 没点开时的「加标签」。
fn word(entry: TagEntry) -> AnyView {
    let word = style::text(
        "加标签",
        12.0,
        TextWeight::Regular,
        SemanticColorRole::Muted,
        12.0 * style::LINE_BODY,
    );
    let room = tiers::pad(
        Stack::row(0.0).align(AlignSpec::Center),
        &tiers::Edge::X,
        SpacingStep::Sm,
    );
    widget(room)
        .children((widget(word.nowrap(true)),))
        .key(entry.key("menu-trigger"))
        .into_any()
}

/// 点开以后就在标签片后面打字：和标签片一样高的胶囊，外面一圈强调色。
fn input(entry: TagEntry, locked: impl Fn() -> bool + Send + Clone + 'static) -> AnyView {
    let mut input = TextInput::new(entry.draft.current())
        .label("加标签")
        .placeholder("输入新标签")
        .disabled(untrack(&locked));
    input.size = ControlSize::Small;
    style::bare_input(&mut input);
    // `.style` 才压得过主题给输入框的底色。
    let bare = input.style.clone();
    let input = widget(input.style(bare))
        .model(entry.draft.signal())
        .auto_focus_select()
        .prop::<bool, fields::text_input::disabled>(locked)
        .key(entry.key("draft"))
        .on_cx(move |_, event: &TextChanged, cx| {
            cx.dispatch_program_all((entry.typed)(event.value.to_string()));
        })
        .on_cx(move |_, event: &TextSubmitted, cx| {
            cx.dispatch_program_all((entry.submitted)(event.value.clone()));
        });
    let pill = tiers::pad(
        Stack::row(0.0).align(AlignSpec::Center),
        &tiers::Edge::X,
        SpacingStep::Lg,
    )
    .width(LengthSpec::Px(INPUT_WIDTH))
    .surface(SemanticColorRole::Background)
    .border(SemanticColorRole::Accent, tiers::hairline_px())
    .radius(RadiusTier::Full)
    .with_layout(|layout| {
        tiers::border(layout, 2);
        tiers::control_height(layout, ControlSize::Small, true);
    });
    widget(pill)
        .children((input,))
        .key(entry.key("draft-group"))
        .into_any()
}

/// 触发器：和标签片一样高的一个词，悬停 `--bg-active` 底。
fn trigger_style() -> NodeStyle {
    let look = ButtonLook {
        height: Height::Control(ControlSize::Small),
        padding_x: Inset::None,
        foreground: SemanticColorRole::Muted,
        hover: Some(SemanticColorRole::Active),
        radius: RadiusTier::Full,
        ..ButtonLook::TOOLBAR
    };
    style::styled_button("", None, look).style
}

/// 浮层开没开着。
struct MenuOpen;

impl FieldWrite<Popover, bool> for MenuOpen {
    const FIELD: &'static str = "Popover.open";

    fn write(target: &mut Popover, open: bool) {
        target.open = open;
    }

    fn differs(target: &Popover, open: &bool) -> bool {
        target.open != *open
    }
}
