//! 缩略图盒：卡片、详情和别的页面里固定大小的一张小图。

use std::sync::Arc;

use nana_ui::TextureSlotName;
use nana_ui::runtime::view::{AnyView, IntoView, fields, untrack, widget};
use nana_ui::runtime::{ContentFit, LengthSpec, NodeStyle, RadiusTier, Stack, Thumbnail};

use super::super::bind::StyleField;
use super::super::style::{self, PreviewPainter};
use super::{PreviewLook, THUMBNAIL_ICON};

/// 别处用的缩略图盒，尺寸固定。
pub(in crate::shell) fn thumbnail_box(
    look: impl Fn() -> PreviewLook + Clone + Send + 'static,
    width: f32,
    height: f32,
    radius: RadiusTier,
    key: &str,
) -> AnyView {
    preview_box(look, Some(width), height, THUMBNAIL_ICON, radius, key)
}

/// 缩略图盒：已有纹理用 cover 铺满；只有像素时自绘 cover；都没有时按类型画白色图标。
///
/// 盒子的自绘和纹理节点都绑在 `look` 上：缩略图到达时只换这两样，盒子不重建。没有纹理时纹理节点
/// 藏着、不占布局。`width` 为空时撑满所在列宽（详情卡片用）。
pub(in crate::shell::files_view) fn preview_box<F>(
    look: F,
    width: Option<f32>,
    height: f32,
    icon_size: f32,
    radius: RadiusTier,
    key: &str,
) -> AnyView
where
    F: Fn() -> PreviewLook + Clone + Send + 'static,
{
    let current = untrack(&look);
    let frame_look = look.clone();
    let thumb_look = look.clone();
    let resource_look = look.clone();
    let mut thumb = Thumbnail::new(current.resource())
        .fit(ContentFit::Cover)
        .aspect(current.aspect);
    {
        let layout = Arc::make_mut(&mut thumb.style.layout);
        layout.width = Some(width.map_or(LengthSpec::Fill, LengthSpec::Px));
        layout.height = Some(LengthSpec::Px(height));
        thumb.style.set_radius(Some(radius));
    }
    let thumb = widget(thumb)
        .visible(move || thumb_look().texture.is_some())
        .prop::<TextureSlotName, fields::thumbnail::resource>(move || resource_look().resource())
        .prop::<f32, fields::thumbnail::aspect>(move || look().aspect);
    let frame = Stack::column(0.0).style(preview_frame_style(
        &current, width, height, icon_size, radius,
    ));
    widget(frame)
        .prop::<NodeStyle, StyleField>(move || {
            preview_frame_style(&frame_look(), width, height, icon_size, radius)
        })
        .children((thumb,))
        .key(format!("file-preview-{}", style::key_part(key)))
        .into_any()
}

/// 缩略图盒的样式：固定宽高（或撑满列宽）、底色和图标的自绘、裁掉溢出。
fn preview_frame_style(
    look: &PreviewLook,
    width: Option<f32>,
    height: f32,
    icon_size: f32,
    radius: RadiusTier,
) -> NodeStyle {
    let painter = PreviewPainter {
        tone: look.tone,
        icon: look.icon,
        icon_size,
        radius,
    };
    let frame = match width {
        Some(width) => style::fixed(Stack::column(0.0), width, height),
        None => Stack::column(0.0)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .height(LengthSpec::Px(height))
            .min_height(LengthSpec::Px(height)),
    };
    frame
        .painter(painter)
        .with_layout(|layout| {
            layout.overflow_x = nana_ui_core::OverflowSpec::Hidden;
            layout.overflow_y = nana_ui_core::OverflowSpec::Hidden;
        })
        .node_style()
}
