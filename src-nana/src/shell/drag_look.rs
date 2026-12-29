//! 从外面拖东西进来时，指针旁边那句话：「收进「夏日企划」，记住网址」。
//!
//! 位置每次拖动都变，和框选矩形一样走热信号，列表不重建。

use nana_ui::runtime::view::{
    AnyView, FieldWrite, IntoView, Signal, StyledComponent, fields, widget,
};
use nana_ui::runtime::{LengthSpec, PositionSpec, RadiusTier, SemanticColorRole, Stack};
use nana_ui_core::{PointerEventsSpec, SpacingStep, TextWeight};

use super::super::ShellViewModel;
use super::style;
use crate::theme_map::tiers;

/// 离指针多远，不让指针和拖着的图盖住。
const BESIDE: f32 = 18.0;

/// 写什么、在列表的哪里。没有字时不画。
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct DropTip {
    text: String,
    at: (f32, f32),
}

impl DropTip {
    /// 拖着东西停在列表里的 `at`（相对列表左上角）。`from_web` 时会记住网址。
    pub(crate) fn over(model: &ShellViewModel, at: (f32, f32), from_web: bool) -> Self {
        let hovered = model.input.hover_folder.as_deref();
        let folder = hovered.unwrap_or(&model.files.current_path);
        let name = folder.rsplit('/').next().unwrap_or(folder);
        let name = if name.is_empty() { "全部" } else { name };
        let memory = if from_web { "，记住网址" } else { "" };
        Self {
            text: format!("收进「{name}」{memory}"),
            at,
        }
    }
}

pub(crate) fn view(tip: Signal<DropTip>) -> AnyView {
    let look = tiers::pad_xy(Stack::row(0.0), SpacingStep::Lg, SpacingStep::Md)
        .radius(RadiusTier::Md)
        .with_layout(|layout| {
            layout.paint_colors.background = Some(crate::theme_map::MEDIA_CHIP);
            layout.position = PositionSpec::Absolute;
            layout.z_index = Some(4);
            layout.pointer_events = Some(PointerEventsSpec::None);
        });
    let words = style::text(
        "",
        13.0,
        TextWeight::Regular,
        SemanticColorRole::OnMedia,
        13.0 * style::LINE_BODY,
    );
    widget(look)
        .visible(move || tip.with(|tip| !tip.text.is_empty()))
        .prop::<(f32, f32), Place>(move || tip.with(|tip| tip.at))
        .children((widget(words.nowrap(true))
            .prop::<String, fields::text::value>(move || tip.with(|tip| tip.text.clone())),))
        .key("file-drop-tip")
        .into_any()
}

/// 跟着指针走。
struct Place;

impl FieldWrite<Stack, (f32, f32)> for Place {
    const FIELD: &'static str = "Stack.style.layout.drop-tip";

    fn write(target: &mut Stack, (x, y): (f32, f32)) {
        let layout = std::sync::Arc::make_mut(&mut target.node_style_mut().layout);
        layout.offset_left = Some(LengthSpec::Px(x + BESIDE));
        layout.offset_top = Some(LengthSpec::Px(y + BESIDE));
    }

    fn differs(target: &Stack, (x, y): &(f32, f32)) -> bool {
        let layout = &target.node_style().layout;
        layout.offset_left != Some(LengthSpec::Px(x + BESIDE))
            || layout.offset_top != Some(LengthSpec::Px(y + BESIDE))
    }
}
