//! 写成一句话的设置：弱色的字里夹着能点的词，点了在下面改。智能文件夹的条件和导出用同一套。

use std::sync::Arc;

use nana_ui::runtime::view::{AnyView, IntoView, fields, untrack, widget};
use nana_ui::runtime::{AlignSpec, LengthSpec, NodeStyle, SemanticColorRole, Stack, Text};
use nana_ui_core::{ControlSize, SpacingStep, TextWeight};

use super::super::field_bind::StyleField;
use super::{style, toolbar};
use crate::theme_map::tiers::{self, Edge};

/// 一句话的字号和行高。主题没有这几档，照写像素。
#[derive(Clone, Copy, Debug)]
pub(in crate::shell) struct Words {
    size: f32,
    line: f32,
}

impl Words {
    /// 标题下面的一段，词和词之间看得清。
    pub(in crate::shell) const PAGE: Self = Self {
        size: 16.0,
        line: 32.0,
    };
    /// 详情和对话框里的一句。
    pub(in crate::shell) const CARD: Self = Self {
        size: 15.0,
        line: 31.0,
    };

    /// 句子里不能点的字。
    pub(in crate::shell) fn plain(self, text: impl Into<String>) -> Text {
        style::text(
            text.into(),
            self.size,
            TextWeight::Regular,
            SemanticColorRole::Muted,
            self.line,
        )
        .nowrap(true)
    }

    /// 能点的词：粗体，下面一条细线；正在改时浅蓝底、线换成强调色。
    pub(in crate::shell) fn word(
        self,
        label: impl Fn() -> String + Send + Clone + 'static,
        on: impl Fn() -> bool + Send + Clone + 'static,
    ) -> AnyView {
        let look = move || {
            let on = on();
            let mut look = style::underlined()
                .with_layout(|layout| {
                    tiers::height(layout, style::Height::Control(ControlSize::Medium));
                    tiers::padding(layout, &Edge::X, SpacingStep::Xxs);
                })
                .node_style();
            look.set_background(on.then_some(SemanticColorRole::AccentSoft));
            look.set_border(Some(if on {
                SemanticColorRole::Accent
            } else {
                SemanticColorRole::BorderStrong
            }));
            let layout = Arc::make_mut(&mut look.layout);
            tiers::border_side(layout, Edge::Bottom, if on { 2 } else { 1 });
            look
        };
        let text = style::text(
            untrack(&label),
            self.size,
            TextWeight::Bold,
            SemanticColorRole::Text,
            self.line - 6.0,
        )
        .nowrap(true);
        widget(Stack::row(0.0).style(untrack(&look)))
            .prop::<NodeStyle, StyleField>(look)
            .children((widget(text).prop::<String, fields::text::value>(label),))
            .into_any()
    }
}

/// 一句话占的那一格，排不下就折行。
pub(in crate::shell) fn row() -> Stack {
    Stack::row(0.0)
        .wrap(true)
        .align(AlignSpec::Center)
        .min_width(LengthSpec::Px(0.0))
}

/// 触发器不加自己的底和边，左右和旁边的字隔开一点；悬停时垫一点底。
pub(in crate::shell) fn trigger_style() -> NodeStyle {
    spaced_trigger_style(&Edge::X)
}

/// 同上，只在说到的几边和旁边的字隔开；挨着标点的那边不用。
pub(in crate::shell) fn spaced_trigger_style(apart: &[Edge]) -> NodeStyle {
    let mut look = toolbar::trigger_style();
    let layout = Arc::make_mut(&mut look.layout);
    tiers::height(layout, style::Height::Control(ControlSize::Medium));
    tiers::no_padding(layout);
    tiers::margin(layout, apart, SpacingStep::Xxs);
    look
}
