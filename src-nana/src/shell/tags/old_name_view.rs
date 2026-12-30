//! 打的是并过的旧名字时，输入框下面的两个选择：用现在的名字，还是另建一个。单件详情、多选和标签页改名都用它，
//! 摆在各自的浮层里，规则见 [`super::old_name`]。

use nana_ui::runtime::view::{AnyView, IntoView, computed, dynamic, widget};
use nana_ui::runtime::{
    Activate, LengthSpec, ListItem, NodeStyle, RadiusTier, SemanticColorRole, SemanticPaint, Stack,
};
use nana_ui_core::{SpacingStep, TextWeight};

use super::super::ShellViewModel;
use super::super::files_view::style;
use super::old_name::{OldNameMessage, Place, old_name_message};
use crate::theme_map::tiers;

/// 问着的那个旧名字。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OldNameView {
    typed: String,
    now: String,
    /// 点「用现在的名字」会怎样，接在「已经并进它了」后面。
    then: &'static str,
}

impl OldNameView {
    fn new(model: &ShellViewModel) -> Option<(Self, &Place)> {
        let asked = model.tags.old_name.waiting()?;
        let now = asked.now.clone()?;
        let has =
            matches!(asked.place, Place::Asset(_)) && model.inspect.draft_tags().contains(&now);
        let view = Self {
            typed: asked.typed.clone(),
            then: match asked.place {
                Place::Rename(_) => "，会并过去",
                _ if has => "，这一项已经有了",
                _ => "",
            },
            now,
        };
        Some((view, &asked.place))
    }

    /// 标签页改名时问的。
    pub(super) fn project(model: &ShellViewModel) -> Option<Self> {
        let (view, place) = Self::new(model)?;
        matches!(place, Place::Rename(_)).then_some(view)
    }

    /// 单件详情里问的。
    pub(crate) fn asset(model: &ShellViewModel) -> Option<Self> {
        let (view, place) = Self::new(model)?;
        matches!(place, Place::Asset(_)).then_some(view)
    }

    /// 多选时问的。
    pub(crate) fn selection(model: &ShellViewModel) -> Option<Self> {
        let (view, place) = Self::new(model)?;
        matches!(place, Place::Selection(_)).then_some(view)
    }
}

/// 两个选择。没有在问时不占位。
pub(crate) fn options(asked: impl Fn() -> Option<OldNameView> + Send + 'static) -> AnyView {
    dynamic(computed(asked), |asked: &Option<OldNameView>| {
        let Some(OldNameView { typed, now, then }) = asked else {
            return ().into_any();
        };
        widget(Stack::column(0.0).width(LengthSpec::Fill))
            .children((
                option(
                    "old-name-use",
                    format!("用「{now}」"),
                    format!("「{typed}」已经并进它了{then}"),
                    true,
                    || OldNameMessage::UseCurrent,
                ),
                option(
                    "old-name-keep",
                    format!("另建一个「{typed}」"),
                    format!("以后不再自动换成「{now}」"),
                    false,
                    || OldNameMessage::KeepTyped,
                ),
            ))
            .key("old-name")
            .into_any()
    })
    .into_any()
}

/// 一个选择：上面是做什么，下面小字说为什么。`first` 是按回车就用的那个。
fn option(
    key: &'static str,
    title: String,
    note: String,
    first: bool,
    message: fn() -> OldNameMessage,
) -> AnyView {
    let weight = match first {
        true => TextWeight::Bold,
        false => TextWeight::Regular,
    };
    let content = widget(style::column(SpacingStep::Xxs).width(LengthSpec::Fill)).children((
        widget(style::wrapping(style::text(
            title.clone(),
            14.0,
            weight,
            SemanticColorRole::Text,
            14.0 * style::LINE_BODY,
        ))),
        widget(style::wrapping(style::small_muted(note))),
    ));
    let shape = tiers::inset(Stack::row(0.0), SpacingStep::Lg).width(LengthSpec::Fill);
    let mut look = NodeStyle::default();
    look.layout = shape.node_style().layout;
    look.set_radius(Some(RadiusTier::Md));
    look.set_background(first.then_some(SemanticColorRole::AccentSoft));
    look.interaction.hovered = SemanticPaint {
        background: Some(match first {
            true => SemanticColorRole::AccentSoft,
            false => SemanticColorRole::Hover,
        }),
        ..SemanticPaint::default()
    };
    look.painter = Some(
        crate::shell::focus_ring::ItemFocusRing {
            radius: RadiusTier::Md,
        }
        .into(),
    );
    widget(ListItem::new(title).style(look))
        .content(content)
        .key(key)
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(old_name_message(message()));
        })
        .into_any()
}
