//! 看图的自绘：小地图上压暗的四周，和当前那一格外面的描边。

use nana_ui::runtime::{BoxPaint, LayoutBox, PaintContext, Painter, RadiusTier, SemanticColorRole};
use nana_ui_core::PaintColor;

use super::super::super::image_view::Area;
use crate::theme_map::tiers;

/// 小地图和小标压在画面上，深浅主题都用固定的颜色。
pub(super) const SHADE: PaintColor = PaintColor::srgb([0.078, 0.086, 0.11, 0.5]);
pub(super) const BADGE_FILL: PaintColor = PaintColor::srgb([0.078, 0.086, 0.11, 0.85]);
pub(super) const WHITE: PaintColor = PaintColor::srgb([1.0, 1.0, 1.0, 1.0]);

/// 小地图上看得到的那一块留亮、描白边，四周压暗。
pub(super) struct MapShade {
    pub seen: Area,
}

impl Painter for MapShade {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        let [width, height] = cx.size();
        let seen = self.seen;
        if width <= 0.0 || height <= 0.0 || seen.width <= 0.0 || seen.height <= 0.0 {
            return;
        }
        let (right, bottom) = (seen.x + seen.width, seen.y + seen.height);
        let sides = [
            (0.0, 0.0, width, seen.y),
            (0.0, bottom, width, height - bottom),
            (0.0, seen.y, seen.x, seen.height),
            (right, seen.y, width - right, seen.height),
        ];
        for (x, y, width, height) in sides {
            if width > 0.0 && height > 0.0 {
                let rect = LayoutBox {
                    x,
                    y,
                    width,
                    height,
                };
                cx.rounded_rect(rect, 0.0, BoxPaint::fill(SHADE));
            }
        }
        cx.rounded_rect(
            LayoutBox {
                x: seen.x,
                y: seen.y,
                width: seen.width,
                height: seen.height,
            },
            0.0,
            BoxPaint::default().border(WHITE, tiers::hairline_px() * 2.0),
        );
    }

    fn paint_key(&self) -> u64 {
        let seen = self.seen;
        [seen.x, seen.y, seen.width, seen.height]
            .iter()
            .fold(7, |key, side| {
                key.wrapping_mul(0x100_0000_01b3) ^ u64::from(side.to_bits())
            })
    }
}

/// 当前那一格外面隔 2px 描一圈强调色；别的只在键盘焦点时描。
pub(super) struct CurrentRing {
    pub current: bool,
}

impl Painter for CurrentRing {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        cx.draw_default();
        if !self.current && !cx.state().focused {
            return;
        }
        let bounds = cx.bounds();
        let width = tiers::hairline_px() * 2.0;
        let outset = width * 2.0;
        let radius = cx.radius(RadiusTier::Sm) + outset;
        cx.rounded_rect(
            LayoutBox {
                x: bounds.x - outset,
                y: bounds.y - outset,
                width: bounds.width + outset * 2.0,
                height: bounds.height + outset * 2.0,
            },
            radius,
            BoxPaint::default().border(SemanticColorRole::Accent, width),
        );
    }

    fn paint_key(&self) -> u64 {
        11 + u64::from(self.current)
    }
}
