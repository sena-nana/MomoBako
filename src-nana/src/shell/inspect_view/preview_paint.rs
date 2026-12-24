//! 预览页自绘：插件预览框顶部的 accent-soft 光晕、PDF 页纸的底、音视频准备卡的落影，和正圆的路径。
//!
//! 颜色都取主题角色和角色混色，落影取主题的表面高度档 [`ElevationRole::Surface`]。
//! 准备卡和读取胶囊的进度轨是 NanaUI 的不定进度 `Progress`。

use std::sync::Arc;

use nana_ui::runtime::LengthSpec;
use nana_ui::runtime::view::{AnyView, IntoView, widget};

use nana_ui::runtime::{
    BoxPaint, Gradient, LayoutBox, PaintColor, PaintContext, PaintPath, Painter, Progress,
    SemanticColorRole,
};
use nana_ui_core::{ElevationRole, SemanticColorMix};

use crate::theme_map::tiers;

/// 一根发丝边（默认主题）：预览框和卡片的边框、唱片上的描线都是这一根。
const HAIRLINE: f32 = tiers::hairline_px();

/// 角色的全透明版本：渐变淡出的终点，和起点同色相，只把不透明度收到 0。
const fn clear(role: SemanticColorRole) -> PaintColor {
    PaintColor::Mix(SemanticColorMix::alpha(role, 0.0))
}

/// 插件预览框：bg 底，顶部中间一圈 accent-soft 径向光晕，38% 处淡到透明。
/// 对应 `radial-gradient(circle at 50% 0%, var(--accent-soft), transparent 38%), var(--bg)`。
pub(super) struct PluginGlow;

impl Painter for PluginGlow {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        let [width, height] = cx.size();
        let rect = LayoutBox {
            x: 0.0,
            y: 0.0,
            width,
            height,
        };
        let radius = cx.radius(nana_ui_core::RadiusTier::Xl);
        cx.rounded_rect(rect, radius, BoxPaint::fill(SemanticColorRole::Background));
        // 预览框有一根发丝边宽的透明边，CSS 渐变按内边距盒定位：圆心在内边距盒顶边中点，到最远角为止；
        // 边框那一圈落在重复图块的透明尾部，只剩 bg。
        let inner = LayoutBox {
            x: HAIRLINE,
            y: HAIRLINE,
            width: (width - HAIRLINE * 2.0).max(0.0),
            height: (height - HAIRLINE * 2.0).max(0.0),
        };
        let reach = ((inner.width / 2.0).powi(2) + inner.height.powi(2))
            .sqrt()
            .max(1.0);
        let glow = Gradient::radial([width / 2.0, HAIRLINE], reach)
            .stop(0.0, SemanticColorRole::AccentSoft)
            .stop(0.38, clear(SemanticColorRole::AccentSoft));
        cx.rounded_rect(inner, (radius - HAIRLINE).max(0.0), BoxPaint::fill(glow));
    }

    fn paint_key(&self) -> u64 {
        1
    }
}

/// PDF 页纸滚动区的底：bg 铺满，底边往上 34% 是 bg-subtle 82% 淡到透明。
/// 对应 `linear-gradient(0deg, color-mix(in srgb, var(--bg-subtle) 82%, transparent), transparent 34%), var(--bg)`。
pub(super) struct PageViewerBackdrop;

impl Painter for PageViewerBackdrop {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        let [width, height] = cx.size();
        let rect = LayoutBox {
            x: 0.0,
            y: 0.0,
            width,
            height,
        };
        cx.rounded_rect(rect, 0.0, BoxPaint::fill(SemanticColorRole::Background));
        let fade = Gradient::linear([0.0, height], [0.0, 0.0])
            .stop(
                0.0,
                PaintColor::Mix(SemanticColorMix::alpha(SemanticColorRole::Subtle, 0.82)),
            )
            .stop(0.34, clear(SemanticColorRole::Subtle));
        cx.rounded_rect(rect, 0.0, BoxPaint::fill(fade));
    }

    fn paint_key(&self) -> u64 {
        4
    }
}

/// 准备卡的落影：主题的表面高度档。
pub(super) const CARD_ELEVATION: ElevationRole = ElevationRole::Surface;

/// `rect` 里的正圆。
///
/// 只有一段 `ellipse` 的路径，NanaUI（cd651e9）按圆角收到一半的方块画，主题的圆角形状选「平滑」时
/// 圆会变成超椭圆。前面多一个不画东西的 `move_to`，走普通路径，形状和主题无关。
pub(crate) fn circle_path(rect: LayoutBox) -> PaintPath {
    let mut path = PaintPath::new();
    path.move_to(rect.x + rect.width, rect.y + rect.height / 2.0)
        .ellipse(rect);
    path
}

/// 音视频准备卡的落影：主题的表面高度档，跟着卡片的 md 圆角。
/// 底色和 border-soft 细边仍走外壳自己的外观。
pub(super) struct LoadingCardShadow;

impl Painter for LoadingCardShadow {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        let [width, height] = cx.size();
        if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
            eprintln!("Nana 准备卡没有可画的盒子：{width} x {height}");
            return;
        }
        let radius = cx.radius(nana_ui_core::RadiusTier::Md);
        let rect = LayoutBox {
            x: 0.0,
            y: 0.0,
            width,
            height,
        };
        cx.rounded_rect(rect, radius, BoxPaint::default().shadow(CARD_ELEVATION));
        cx.draw_default();
    }

    fn paint_key(&self) -> u64 {
        6
    }
}

/// 视频画面的底：主题的媒体遮罩色，深浅主题都是近黑。画面本身（节点的内容图或纹理子节点）盖在上面。
pub(super) struct MediaBackdrop;

impl Painter for MediaBackdrop {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        let [width, height] = cx.size();
        let rect = LayoutBox {
            x: 0.0,
            y: 0.0,
            width,
            height,
        };
        let scrim = cx.theme().effects().media_scrim.as_rgba_array();
        cx.rounded_rect(rect, 0.0, BoxPaint::fill(PaintColor::Rgba(scrim)));
        cx.draw_default();
    }

    fn paint_key(&self) -> u64 {
        7
    }
}

/// 准备卡上的进度轨：NanaUI 的不定进度 `Progress`，铺满准备卡宽。
/// 扫动是组件自己的循环时间线，减弱动态效果时换成整条淡填充。
pub(super) fn loading_progress() -> AnyView {
    widget(sweep_track(LengthSpec::Fill))
        .key("inspect-media-loading-progress")
        .into_any()
}

/// 图片读取胶囊里的进度轨：同一种不定进度，宽 132，在状态胶囊里固定宽度。
pub(super) fn status_progress() -> AnyView {
    widget(sweep_track(LengthSpec::Px(132.0)))
        .key("inspect-status-progress")
        .into_any()
}

/// 不知道还要多久的进度轨，轨道是 `--border-soft`，填充走主题的指示色。粗细不写，取 NanaUI 进度条的
/// 默认粗细：装上主题的 `Sm` 间距档（默认 6）。
fn sweep_track(width: LengthSpec) -> Progress {
    let mut track = Progress::new(0.0, 1.0)
        .indeterminate(true)
        .track(SemanticColorRole::BorderSoft);
    let layout = Arc::make_mut(&mut track.style.layout);
    layout.width = Some(width);
    layout.flex_grow = Some(0.0);
    layout.flex_shrink = Some(0.0);
    track
}

#[cfg(test)]
mod loading_card_tests;

#[cfg(test)]
mod status_pill_tests;

#[cfg(test)]
mod circle_tests {
    use super::*;

    /// 唱片的圆不走 NanaUI 的圆角方块，「平滑」圆角下仍是正圆。
    #[test]
    fn circles_do_not_follow_the_theme_corner_shape() {
        let rect = LayoutBox {
            x: 2.0,
            y: 4.0,
            width: 10.0,
            height: 10.0,
        };
        let circle = circle_path(rect);
        assert!(!circle.is_empty());
        assert_eq!(circle.as_circle(), None);
    }
}
