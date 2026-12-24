//! 搜索面板和更多条件的自绘：颜色芯片前的色块、结果行的文件图标块。
//!
//! 色块要画元数据里的真实颜色，不能折成语义色，所以用 `PaintColor::Rgba`；
//! 色块外圈是 70% 的 `--border-strong`。结果图标块是
//! 135° 渐变底加 lucide `FileImage` 线框：渐变从弱化色往主题的媒体遮罩色压暗，线框是媒体前景色，
//! 深浅主题里都是暗底白线。

use std::hash::{Hash, Hasher};

use nana_ui::runtime::{
    BoxPaint, Gradient, LayoutBox, LineCap, LineJoin, PaintContext, PaintPath, Painter, StrokeStyle,
};
use nana_ui_core::{RadiusTier, SemanticColorMix, SemanticColorRole};

use super::presenter::SwatchColor;
use crate::theme_map::mix_rgb;

/// 色块直径 9px：色块尺寸不是间距，照写像素。
pub(crate) const SWATCH_SIZE: f32 = 9.0;
/// 色块外圈宽度：一根发丝边，对应 `box-shadow: 0 0 0 1px`。
const SWATCH_RING: f32 = crate::theme_map::tiers::hairline_px();

/// 颜色芯片：先画芯片自己的外观，再在左内边距里画色块。色块左缘是芯片的发丝边框加主题的小号控件内边距。
#[derive(Clone, Copy, Debug)]
pub(crate) struct SwatchChipPainter {
    pub color: SwatchColor,
}

impl Painter for SwatchChipPainter {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        cx.draw_default();
    }

    fn paint_over_children(&self, cx: &mut PaintContext<'_>) {
        let [_, height] = cx.size();
        let inset = nana_ui_core::HAIRLINE + cx.metrics().small_control_padding_x();
        let top = ((height - SWATCH_SIZE) * 0.5).max(0.0);
        let ring = LayoutBox {
            x: inset - SWATCH_RING,
            y: top - SWATCH_RING,
            width: SWATCH_SIZE + SWATCH_RING * 2.0,
            height: SWATCH_SIZE + SWATCH_RING * 2.0,
        };
        let dot = LayoutBox {
            x: inset,
            y: top,
            width: SWATCH_SIZE,
            height: SWATCH_SIZE,
        };
        let fill = match self.color {
            SwatchColor::Rgb([red, green, blue]) => nana_ui::runtime::PaintColor::Rgba([
                f32::from(red) / 255.0,
                f32::from(green) / 255.0,
                f32::from(blue) / 255.0,
                1.0,
            ]),
            SwatchColor::Accent => nana_ui::runtime::PaintColor::Role(SemanticColorRole::Accent),
        };
        // 全圆角矩形走和控件相同的圆角着色，平滑圆角设置下是超椭圆。
        // 外圈按 70% 在 sRGB 里混进芯片底色。
        let ring_color = SemanticColorMix::new(
            SemanticColorRole::BorderStrong,
            SemanticColorRole::Background,
            0.7,
        );
        cx.rounded_rect(ring, RadiusTier::Full, BoxPaint::fill(ring_color));
        cx.rounded_rect(dot, RadiusTier::Full, BoxPaint::fill(fill));
    }

    fn paint_key(&self) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        match self.color {
            SwatchColor::Rgb(rgb) => rgb.hash(&mut hasher),
            SwatchColor::Accent => 0u8.hash(&mut hasher),
        }
        hasher.finish()
    }
}

/// 图标块渐变两端压进媒体遮罩色的比例：左上浅、右下深。
const TILE_SHADE_FROM: f32 = 0.2;
const TILE_SHADE_TO: f32 = 0.65;

/// 结果行左侧 40px 图标块：`Lg` 圆角的 135° 渐变底，上面是白色 18px 文件图片线框（lucide `FileImage`）。
#[derive(Clone, Copy, Debug)]
pub(crate) struct HitIconPainter;

/// lucide 图标的视框边长。
const ICON_VIEWBOX: f32 = 24.0;
/// 图标绘制尺寸，对应 `<FileImage :size="18" />`。
const ICON_SIZE: f32 = 18.0;

impl Painter for HitIconPainter {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        cx.draw_default();
        let [width, height] = cx.size();
        let muted = cx.color(SemanticColorRole::Muted);
        let scrim = cx.theme().effects().media_scrim.as_rgba_array();
        // 135°：从左上角到右下角；正方形的渐变线就是对角线。
        let tile = Gradient::linear([0.0, 0.0], [width, height])
            .stop(0.0, mix_rgb(muted, scrim, TILE_SHADE_FROM))
            .stop(1.0, mix_rgb(muted, scrim, TILE_SHADE_TO));
        cx.rounded_rect(
            LayoutBox {
                x: 0.0,
                y: 0.0,
                width,
                height,
            },
            RadiusTier::Lg,
            BoxPaint::fill(tile),
        );
        let scale = ICON_SIZE / ICON_VIEWBOX;
        let origin = [(width - ICON_SIZE) * 0.5, (height - ICON_SIZE) * 0.5];
        let stroke = StrokeStyle::new(2.0 * scale)
            .cap(LineCap::Round)
            .join(LineJoin::Round);
        for path in file_image_paths(origin, scale) {
            cx.stroke_path(&path, stroke.clone(), SemanticColorRole::OnMedia);
        }
    }

    fn paint_key(&self) -> u64 {
        1
    }
}

/// lucide `file-image`（v1.24）四段路径，按视框坐标缩放到 `origin` 起的 18px 方块。
fn file_image_paths(origin: [f32; 2], scale: f32) -> Vec<PaintPath> {
    let point = |x: f32, y: f32| (origin[0] + x * scale, origin[1] + y * scale);
    let mut sheet = PaintPath::new();
    // M6 22 a2 2 0 0 1-2-2 V4 a2 2 0 0 1 2-2 h8 a2.4 2.4 … l3.588 3.588 A2.4 2.4 0 0 1 20 8 v12 a2 2 0 0 1-2 2 z
    let (x, y) = point(6.0, 22.0);
    sheet.move_to(x, y);
    let (cx1, cy1) = point(4.0, 22.0);
    let (x2, y2) = point(4.0, 20.0);
    sheet.arc_to(cx1, cy1, x2, y2, 2.0 * scale);
    let (cx2, cy2) = point(4.0, 2.0);
    let (x3, y3) = point(6.0, 2.0);
    sheet.arc_to(cx2, cy2, x3, y3, 2.0 * scale);
    let (cx3, cy3) = point(15.0, 2.0);
    let (x4, y4) = point(19.292, 6.294);
    sheet.arc_to(cx3, cy3, x4, y4, 2.4 * scale);
    let (cx4, cy4) = point(20.0, 7.0);
    let (x5, y5) = point(20.0, 20.0);
    sheet.arc_to(cx4, cy4, x5, y5, 2.4 * scale);
    let (cx5, cy5) = point(20.0, 22.0);
    let (x6, y6) = point(18.0, 22.0);
    sheet.arc_to(cx5, cy5, x6, y6, 2.0 * scale);
    sheet.close();

    let mut fold = PaintPath::new();
    // M14 2 v5 a1 1 0 0 0 1 1 h5
    let (x, y) = point(14.0, 2.0);
    fold.move_to(x, y);
    let (cx1, cy1) = point(14.0, 8.0);
    let (x2, y2) = point(20.0, 8.0);
    fold.arc_to(cx1, cy1, x2, y2, scale);
    fold.line_to(x2, y2);

    let mut sun = PaintPath::new();
    let (left, top) = point(8.0, 10.0);
    // 先落一笔：单独一段 `ellipse` 会按主题的圆角形状画，见 `preview_paint` 的 `circle_path`。
    sun.move_to(left, top).ellipse(LayoutBox {
        x: left,
        y: top,
        width: 4.0 * scale,
        height: 4.0 * scale,
    });

    let mut ridge = PaintPath::new();
    // m20 17 -1.296-1.296 a2.41 2.41 0 0 0-3.408 0 L9 22
    let (x, y) = point(20.0, 17.0);
    ridge.move_to(x, y);
    let (cx1, cy1) = point(17.0, 14.0);
    let (x2, y2) = point(9.0, 22.0);
    ridge.arc_to(cx1, cy1, x2, y2, 2.41 * scale);
    ridge.line_to(x2, y2);

    vec![sheet, fold, sun, ridge]
}
