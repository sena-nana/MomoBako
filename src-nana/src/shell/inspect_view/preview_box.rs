//! 预览框：外框常驻，里面是宿主的预览，或者插件自带的预览界面。图片画在能缩放的舞台里，
//! 左右各一个箭头，底下一行缩放条（`image_stage.rs`）。
//!
//! 插件的界面占满预览框，里面用 `ImageViewport`、`MediaPlayer`、`ModelViewport` 放回宿主的画法；
//! 模板画不出来时整框退回宿主的预览。

use std::rc::Rc;

use nana_ui::runtime::view::{AnyView, IntoView, Signal, dynamic, provide, widget};
use nana_ui::runtime::{LengthSpec, NodeStyle, RadiusTier, SemanticColorRole, Stack};

use super::super::files_view::bind::{StyleField, fill_container};
use super::super::plugin_ui::{self, HostBody, PreviewContext, SurfaceView};
use super::body::{self, PreviewSnapshot};
use super::image_stage::{self, ImageSignals};

/// 预览框：bg 底、12px 圆角。`height` 有值时是固定高，下面留给同组列表。没有预览的类型在顶部多一圈 accent-soft 径向光晕。框里的内容按身份换。
pub(super) fn preview_box(
    content: Signal<PreviewSnapshot>,
    surface: Signal<Option<SurfaceView>>,
    height: Signal<Option<f32>>,
    image: ImageSignals,
) -> AnyView {
    provide(PreviewContext(Rc::new(move |host: HostBody| {
        host_view(content, Some(host), image)
    })));
    let plugin = content.with_untracked(|snapshot| snapshot.content.plugin);
    let inner = plugin_ui::surface(surface, true, "inspect-plugin-preview", None, move || {
        host_view(content, None, image)
    });
    let (previous, next) = image_stage::edges(image);
    widget(Stack::column(0.0).style(box_style(plugin, height.get_untracked())))
        .prop::<NodeStyle, StyleField>(move || {
            let plugin = content.with(|snapshot| snapshot.content.plugin);
            box_style(plugin, height.get())
        })
        .children((inner, previous, next, image_stage::zoom_bar(image)))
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
                Some(picture) => image_stage::stage(image.look, false, picture),
                None => body::content_view(&snapshot.content),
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

/// 预览框占满剩下的高度；给了 `height` 时按它，窗口放不下再往里压。
fn box_style(plugin: bool, height: Option<f32>) -> NodeStyle {
    let frame = Stack::fill_column(0.0)
        .radius(RadiusTier::Xl)
        .min_width(LengthSpec::Px(0.0))
        .min_height(LengthSpec::Px(0.0))
        .with_layout(|layout| {
            layout.flex_basis = Some(LengthSpec::Px(height.unwrap_or_default()));
            // 左右箭头按这个框定位。
            layout.position = nana_ui_core::PositionSpec::Relative;
            if height.is_some() {
                layout.flex_grow = Some(0.0);
                layout.flex_shrink = Some(1.0);
            }
            layout.overflow_x = nana_ui_core::OverflowSpec::Hidden;
            layout.overflow_y = nana_ui_core::OverflowSpec::Hidden;
            crate::theme_map::tiers::padding_by(
                layout,
                &crate::theme_map::tiers::Edge::ALL,
                crate::theme_map::tiers::hairline_expr(1.0),
            );
        });
    let frame = if plugin {
        frame.painter(super::preview_paint::PluginGlow)
    } else {
        frame.surface(SemanticColorRole::Background)
    };
    frame.node_style()
}
