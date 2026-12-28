//! 「平时用 Photoshop 打开」：点软件的名字，在下面换一个。
//!
//! 单子里第一个是平时用的，后面是系统登记的。选了就打开，并且记住这种文件以后都用它，除非点了「只用这一次」。
//! 系统图标还取不到，每行前面先画名字的头一个字。

use nana_ui::runtime::view::{
    AnyView, FieldWrite, IntoView, Signal, computed, each, fields, signal, untrack, when, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, JustifySpec, LengthSpec, ListItem, Popover, PopoverAlignment,
    PopoverToggled, RadiusTier, SemanticColorRole, Stack,
};
use nana_ui_core::{ControlSize, SpacingStep, TextWeight};

use super::super::sidebar_view::parts::{self, ActiveTone, PopoverOpen};
use super::super::take::{AppRow, OpenMessage, OpenView, TakeMessage, message};
use super::super::{ShellMessage, ShellViewModel};
use super::style;
use super::toolbar;
use crate::theme_map::tiers;

/// 单子的宽，和每个软件前面那一格的边长。主题没有这两档，照写像素。
const WIDTH: f32 = 290.0;
const TILE: f32 = 24.0;

/// 「平时用什么打开」的常驻信号。
#[derive(Clone, Copy)]
pub(super) struct OpenLineSignals(Signal<OpenView>);

impl OpenLineSignals {
    pub(super) fn new(model: &ShellViewModel) -> Self {
        Self(signal(OpenView::project(model)))
    }

    pub(super) fn write(&self, model: &ShellViewModel) {
        self.0.try_set_if_changed(OpenView::project(model));
    }
}

fn send(open: OpenMessage) -> ShellMessage {
    message(TakeMessage::OpenWith(open))
}

/// 触发器的读屏名跟着软件换。
struct TriggerName;

impl FieldWrite<Popover, String> for TriggerName {
    const FIELD: &'static str = "Popover.trigger";

    fn write(target: &mut Popover, name: String) {
        target.trigger = name.into();
    }

    fn differs(target: &Popover, name: &String) -> bool {
        *target.trigger != **name
    }
}

/// 这一行。选中的不是一个文件时不占位。
pub(super) fn open_line(signals: OpenLineSignals) -> AnyView {
    let view = signals.0;
    let name = move || view.with(|view| view.name.clone());
    let open = move || view.with(|view| view.open);
    let title = move || format!("平时用 {} 打开，换一个", name());
    let words = |text: &'static str| {
        widget(style::text(
            text,
            13.0,
            TextWeight::Regular,
            SemanticColorRole::Muted,
            13.0 * style::LINE_BODY,
        ))
    };
    let popover = Popover::new()
        .trigger(untrack(title))
        .bare_trigger(true)
        .alignment(PopoverAlignment::Start)
        .gap(tiers::space_px(SpacingStep::Sm))
        .padding(tiers::space_px(SpacingStep::Md))
        .trigger_style(toolbar::trigger_style())
        .width(WIDTH);
    // 整行都是触发器：单子和这一行左边对齐，窄栏里不会顶到窗口边上。
    let line = widget(style::row(SpacingStep::Xs).align(AlignSpec::Center)).children((
        words("平时用"),
        toolbar::word_trigger("file-open-with-name", name),
        words("打开"),
    ));
    let popover = widget(popover)
        .prop::<bool, PopoverOpen>(open)
        .prop::<String, TriggerName>(title)
        .trigger(line)
        .children((when(open, move || panel(view)),))
        .key("file-open-with")
        .on_cx(move |_, toggled: &PopoverToggled, cx| {
            if toggled.open != untrack(open) {
                cx.dispatch_program_all(send(OpenMessage::Toggle(toggled.open)));
            }
        });
    widget(Stack::row(0.0).min_width(LengthSpec::Px(0.0)))
        .visible(move || view.with(|view| view.shown))
        .children((popover,))
        .key("file-open-line")
        .into_any()
}

fn panel(view: Signal<OpenView>) -> AnyView {
    let rows = each(
        computed(move || view.with(|view| view.rows.clone())),
        AppRow::clone,
        app_row,
    )
    .key("file-open-with-apps");
    let link = |key: &'static str, label: fn(bool) -> &'static str, message: OpenMessage| {
        let once = move || view.with(|view| view.once);
        style::text_action(
            key,
            move || label(once()).into(),
            SemanticColorRole::Accent,
            || Some(true),
            move || Some(send(message.clone())),
        )
    };
    let links = widget(style::top_rule(
        style::row(SpacingStep::Xl)
            .align(AlignSpec::Center)
            .width(LengthSpec::Fill),
        SpacingStep::Md,
    ))
    .children((
        link("file-open-with-find", |_| "找别的软件", OpenMessage::Find),
        link(
            "file-open-with-once",
            |once| {
                if once {
                    "这一次不记住"
                } else {
                    "只用这一次"
                }
            },
            OpenMessage::ToggleOnce,
        ),
    ));
    widget(style::column(SpacingStep::Md).width(LengthSpec::Fill))
        .children((rows, links))
        .key("file-open-with-panel")
        .into_any()
}

/// 一个软件：小方格、名字、右边写「PNG 都用它」或「系统默认」。
fn app_row(row: AppRow) -> AnyView {
    let initial = row.app.name.chars().next().map(String::from);
    let tile = widget(
        style::fixed(Stack::row(0.0), TILE, TILE)
            .align(AlignSpec::Center)
            .justify(JustifySpec::Center)
            .surface(SemanticColorRole::Subtle)
            .radius(RadiusTier::Sm),
    )
    .children((widget(style::text(
        initial.unwrap_or_default(),
        12.0,
        TextWeight::Semibold,
        SemanticColorRole::Muted,
        TILE,
    )),));
    let mut name = style::text(
        row.app.name.clone(),
        13.0,
        if row.usual {
            TextWeight::Bold
        } else {
            TextWeight::Regular
        },
        SemanticColorRole::Text,
        13.0 * style::LINE_BODY,
    )
    .truncating();
    {
        let layout = std::sync::Arc::make_mut(&mut name.style.layout);
        layout.flex_grow = Some(1.0);
        layout.flex_shrink = Some(1.0);
        layout.flex_basis = Some(LengthSpec::Px(0.0));
        layout.min_width = Some(LengthSpec::Px(0.0));
    }
    let content = widget(
        Stack::fill_row(0.0)
            .gap_step(SpacingStep::Lg)
            .align(AlignSpec::Center),
    )
    .children((
        tile,
        widget(name),
        widget(style::small_muted(row.note.clone()).nowrap(true))
            .prop::<String, fields::HiddenWhenEmpty<fields::text::value>>(move || row.note.clone()),
    ));
    let mut look = parts::row_style(
        style::Height::Control(ControlSize::Large),
        Some(SpacingStep::Lg),
        Some(SpacingStep::Lg),
        Some(SpacingStep::Lg),
        ActiveTone::Accent,
        false,
    );
    look.interaction.selected.foreground = Some(SemanticColorRole::Text);
    look.interaction.selected_hovered = look.interaction.selected;
    look.interaction.selected_pressed = look.interaction.selected;
    let app = row.app;
    widget(
        ListItem::new(format!("用 {} 打开", app.name))
            .selected(row.usual)
            .style(look),
    )
    .content(content)
    .key(format!("file-open-app-{}", style::key_part(&app.id)))
    .on_cx(move |_, _: &Activate, cx| {
        cx.dispatch_program_all(send(OpenMessage::Use(app.clone())));
    })
    .into_any()
}
