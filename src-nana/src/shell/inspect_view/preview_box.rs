//! 预览框：外框常驻，里面是宿主的预览，或者插件自带的预览界面。图片画在能缩放的舞台里，
//! 不套框，右下角叠着百分比（`image_stage.rs`）。
//!
//! 插件的界面占满预览框，里面用 `ImageViewport`、`MediaPlayer`、`ModelViewport` 放回宿主的画法；
//! 模板画不出来时整框退回宿主的预览。

use std::rc::Rc;

use nana_ui::runtime::view::{AnyView, IntoView, Signal, dynamic, provide, widget};
use nana_ui::runtime::{LengthSpec, NodeStyle, RadiusTier, SemanticColorRole, Stack};

use super::super::files_view::bind::{StyleField, fill_container};
use super::super::image_view::PAGE_INSET;
use super::super::plugin_ui::{self, HostBody, PreviewContext, SurfaceView};
use super::body::{self, PreviewSnapshot};
use super::image_stage::{self, ImageSignals};
use crate::theme_map::tiers;

/// 预览框：bg 底、12px 圆角。`height` 有值时是固定高，下面留给同组列表。没有预览的类型在顶部多一圈 accent-soft 径向光晕。框里的内容按身份换。
pub(super) fn preview_box(
    content: Signal<PreviewSnapshot>,
    surface: Signal<Option<SurfaceView>>,
    height: Signal<Option<f32>>,
    image: ImageSignals,
) -> AnyView {
    let image = image.live();
    provide(PreviewContext(Rc::new(move |host: HostBody| {
        host_view(content, Some(host), image)
    })));
    let plugin = content.with_untracked(|snapshot| snapshot.content.plugin);
    let inner = plugin_ui::surface(surface, true, "inspect-plugin-preview", None, move || {
        host_view(content, None, image)
    });
    widget(Stack::column(0.0).style(box_style(
        plugin,
        image.image.get_untracked(),
        height.get_untracked(),
    )))
    .prop::<NodeStyle, StyleField>(move || {
        let plugin = content.with(|snapshot| snapshot.content.plugin);
        box_style(plugin, image.image.get(), height.get())
    })
    .children((inner, image_stage::zoom_chip(image)))
    .key("inspect-preview-box")
    .into_any()
}

/// 宿主的预览内容。`host` 有值时是模板里的一个组件：内容不归它画就空着，图片按比例铺满它的框。
fn host_view(
    content: Signal<PreviewSnapshot>,
    host: Option<HostBody>,
    image: ImageSignals,
) -> AnyView {
    dynamic(content, move |snapshot: &PreviewSnapshot| {
        let Some(host) = host else {
            return match body::picture(&snapshot.content) {
                Some(picture) => image_stage::stage(image, false, picture),
                None => inset(image, body::content_view(&snapshot.content)),
            };
        };
        if snapshot.content.drawn_by(host) {
            body::content_view(&snapshot.content)
        } else {
            ().into_any()
        }
    })
    .css(fill_container())
    .into_any()
}

/// 图片还没解出来或者读不出来时，这一栏没有留边：状态自己留出放返回按钮的空。
fn inset(image: ImageSignals, content: AnyView) -> AnyView {
    if !image.image.get_untracked() {
        return content;
    }
    widget(
        Stack::fill_column(0.0)
            .min_width(LengthSpec::Px(0.0))
            .min_height(LengthSpec::Px(0.0))
            .with_layout(|layout| {
                tiers::pad_px(layout, PAGE_INSET.x, PAGE_INSET.top, PAGE_INSET.bottom);
            }),
    )
    .children((content,))
    .into_any()
}

/// 预览框占满剩下的高度；图片（`bleed`）没有框。给了 `height` 时按它，窗口放不下再往里压。
fn box_style(plugin: bool, bleed: bool, height: Option<f32>) -> NodeStyle {
    let frame = Stack::fill_column(0.0)
        .min_width(LengthSpec::Px(0.0))
        .min_height(LengthSpec::Px(0.0))
        .with_layout(|layout| {
            layout.flex_basis = Some(LengthSpec::Px(height.unwrap_or_default()));
            // 百分比按这个框定位。
            layout.position = nana_ui_core::PositionSpec::Relative;
            if height.is_some() {
                layout.flex_grow = Some(0.0);
                layout.flex_shrink = Some(1.0);
            }
            layout.overflow_x = nana_ui_core::OverflowSpec::Hidden;
            layout.overflow_y = nana_ui_core::OverflowSpec::Hidden;
            if !bleed {
                tiers::padding_by(layout, &tiers::Edge::ALL, tiers::hairline_expr(1.0));
            }
        });
    if bleed {
        return frame.node_style();
    }
    let frame = frame.radius(RadiusTier::Xl);
    let frame = if plugin {
        frame.painter(super::preview_paint::PluginGlow)
    } else {
        frame.surface(SemanticColorRole::Background)
    };
    frame.node_style()
}
