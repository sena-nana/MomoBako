//! 要密码的包：正中一个密码框。密码只在这次打开时用，不存下来。

use nana_ui::icons_tabler::{CHEVRON_RIGHT, EYE, EYE_OFF, LOCK};
use nana_ui::runtime::view::fields::{self, HiddenWhenEmpty};
use nana_ui::runtime::view::{AnyView, IntoView, Signal, signal, widget};
use nana_ui::runtime::{
    Activate, AlignSpec, IconButton, IconGlyph, JustifySpec, LengthSpec, SemanticColorRole,
    TextChanged, TextInput, TextSubmitted,
};
use nana_ui_core::{ButtonKind, ControlSize, RadiusTier, SpacingStep, TextWeight};

use super::super::ShellViewModel;
use super::super::files_view::{bind::DraftField, style};
use super::{ArchiveMessage, Secret, archive_message};
use crate::theme_map::tiers;

/// 密码框的宽高，和画板一致。
const FIELD_WIDTH: f32 = 340.0;
const FIELD_HEIGHT: f32 = 44.0;
const LOCK_SIZE: f32 = 32.0;

#[derive(Clone, Debug, Default, PartialEq)]
struct LockView {
    revealed: bool,
    busy: bool,
    empty: bool,
    trouble: String,
}

impl LockView {
    fn project(model: &ShellViewModel) -> Self {
        let state = &model.archives;
        let wrong = state.lock().is_some_and(|lock| lock.wrong_password);
        Self {
            revealed: state.revealed,
            busy: state.unlocking,
            empty: state.password.0.is_empty(),
            trouble: if state.unlocking {
                String::new()
            } else if !state.trouble.is_empty() {
                state.trouble.clone()
            } else if wrong {
                "密码不对，再试一次。".into()
            } else {
                String::new()
            },
        }
    }
}

/// 密码框的常驻信号。
#[derive(Clone, Copy)]
pub(in crate::shell) struct LockSignals {
    view: Signal<LockView>,
    password: DraftField,
}

impl LockSignals {
    pub(in crate::shell) fn new(model: &ShellViewModel) -> Self {
        Self {
            view: signal(LockView::project(model)),
            password: DraftField::new(&model.archives.password.0),
        }
    }

    pub(in crate::shell) fn write(&self, model: &ShellViewModel) {
        self.view.try_set_if_changed(LockView::project(model));
        self.password.sync(&model.archives.password.0);
    }
}

/// 列表的位置换成这一页。
pub(in crate::shell) fn lock_page(signals: LockSignals) -> AnyView {
    let view = signals.view;
    let mut input = TextInput::new(signals.password.current())
        .label("压缩包的密码")
        .placeholder("输入密码")
        .secure(!view.with_untracked(|view| view.revealed));
    input.focus_and_select_on_mount = true;
    // 按回车以后还留在框里，错了接着改。
    input.blur_on_submit = false;
    style::bare_input(&mut input);
    // `.style` 才压得过主题给输入框的底色。
    let bare = input.style.clone();
    let input = widget(input.style(bare))
        .model(signals.password.signal())
        .secure(move || view.with(|view| !view.revealed))
        .key("archive-password")
        .on_cx(|_, event: &TextChanged, cx| {
            let password = Secret(event.value.to_string());
            cx.dispatch_program_all(archive_message(ArchiveMessage::SetPassword(password)));
        })
        .on_cx(|_, _: &TextSubmitted, cx| {
            cx.dispatch_program_all(archive_message(ArchiveMessage::Unlock));
        });
    let reveal = widget(IconButton::new(EYE, "显示密码").size(ControlSize::Medium))
        .prop::<nana_ui::Icon, fields::icon_button::icon>(move || {
            view.with(|view| if view.revealed { EYE_OFF } else { EYE })
        })
        .prop::<std::sync::Arc<str>, fields::icon_button::label>(move || {
            let label = view.with(|view| {
                if view.revealed {
                    "藏起密码"
                } else {
                    "显示密码"
                }
            });
            label.into()
        })
        .key("archive-password-reveal")
        .on_cx(|_, _: &Activate, cx| {
            cx.dispatch_program_all(archive_message(ArchiveMessage::RevealPassword));
        });
    let submit = widget(
        IconButton::new(CHEVRON_RIGHT, "打开")
            .kind(ButtonKind::Primary)
            .size(ControlSize::Medium),
    )
    .prop::<bool, fields::icon_button::disabled>(move || view.with(|view| view.busy || view.empty))
    .key("archive-unlock")
    .on_cx(|_, _: &Activate, cx| {
        cx.dispatch_program_all(archive_message(ArchiveMessage::Unlock));
    });
    let field = style::fixed(style::row(SpacingStep::Xs), FIELD_WIDTH, FIELD_HEIGHT)
        .align(AlignSpec::Center)
        .radius(RadiusTier::Lg)
        .surface(SemanticColorRole::Surface)
        .with_layout(|layout| {
            tiers::padding(layout, &[tiers::Edge::Left], SpacingStep::Xxl);
            tiers::padding(layout, &[tiers::Edge::Right], SpacingStep::Sm);
        });
    let line = |color| {
        style::text(
            "",
            13.0,
            TextWeight::Regular,
            color,
            13.0 * style::LINE_BODY,
        )
    };
    widget(
        style::column(SpacingStep::Md)
            .align(AlignSpec::Center)
            .justify(JustifySpec::Center)
            .width(LengthSpec::Fill)
            .grow(1.0)
            .min_height(LengthSpec::Px(0.0)),
    )
    .children((
        widget(
            IconGlyph::new(LOCK)
                .size(LOCK_SIZE)
                .role(SemanticColorRole::Muted),
        ),
        widget(style::text(
            "这个包有密码",
            22.0,
            TextWeight::Bold,
            SemanticColorRole::Text,
            30.0,
        ))
        .key("archive-lock-title"),
        widget(field)
            .children((input, reveal, submit))
            .key("archive-password-field"),
        widget(line(SemanticColorRole::Danger))
            .prop::<String, HiddenWhenEmpty<fields::text::value>>(move || {
                view.with(|view| view.trouble.clone())
            })
            .key("archive-password-trouble"),
        widget({
            let mut hint = line(SemanticColorRole::Muted);
            hint.value = "密码只在这次打开时用，不存下来。".into();
            hint
        })
        .key("archive-password-hint"),
    ))
    .key("archive-lock")
    .into_any()
}
