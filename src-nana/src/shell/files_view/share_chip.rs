//! 详情里的小片：标签、合集，后面淡一点写着选中的里几分之几。标签和合集两排用同一个样子。

use nana_ui::icons_tabler::X;
use nana_ui::runtime::{
    AlignSpec, IconButton, LengthSpec, RadiusTier, SemanticColorRole, Stack, Text,
};
use nana_ui_core::{SpacingStep, TextWeight};

use super::super::sidebar_view::parts::icon_button_style;
use super::style;
use crate::theme_map::tiers::{self, Edge, Square};

const HEIGHT: f32 = 28.0;
const CROSS: f32 = 11.0;

/// 小片的底。末尾是叉时右边收窄。
pub(super) fn frame(crossed: bool) -> Stack {
    let end = match crossed {
        true => SpacingStep::Xs,
        false => SpacingStep::Lg,
    };
    style::row(SpacingStep::Sm)
        .align(AlignSpec::Center)
        .surface(SemanticColorRole::Subtle)
        .radius(RadiusTier::Full)
        .height(LengthSpec::Px(HEIGHT))
        .shrink(0.0)
        .with_layout(|layout| {
            tiers::padding(layout, &[Edge::Left], SpacingStep::Lg);
            tiers::padding(layout, &[Edge::Right], end);
        })
}

/// 片上的字：名字是正文色，几分之几淡一点。
pub(super) fn words(text: String, role: SemanticColorRole) -> Text {
    let line = 12.0 * style::LINE_BODY;
    style::text(text, 12.0, TextWeight::Regular, role, line).nowrap(true)
}

/// 片尾的叉，`label` 说点了会怎样。
pub(super) fn cross(label: String) -> IconButton {
    let mut button = IconButton::new(X, label.clone())
        .icon_size(CROSS)
        .with_tooltip(label);
    button.style = icon_button_style(
        Square::Px(HEIGHT - 8.0),
        RadiusTier::Full,
        SemanticColorRole::Muted,
        None,
    );
    button.colors_from_style()
}
