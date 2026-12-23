//! 列表项的键盘焦点环。
//!
//! NanaUI 的 `ListItem` 用聚焦底色表示键盘焦点，不画环；自己写了 `NodeStyle::interaction` 的列表项连这块
//! 底色也没有，键盘走到上面就看不出来（见 `DESIGN.md` 的焦点规则）。这些列表项挂上这里的 painter，
//! 键盘焦点时在盒子外面画一圈主题的焦点环，底色和边框照旧。鼠标点到的焦点不画。

use nana_ui::runtime::{BoxPaint, LayoutBox, PaintContext, Painter, Radius};
use nana_ui_core::{RadiusTier, SemanticColorRole};

/// 圆角是 `radius` 的列表项的焦点环。粗细和间隔取主题的 `focus_ring`，颜色取强调色。
#[derive(Clone, Copy, Debug)]
pub(crate) struct ItemFocusRing {
    pub(crate) radius: RadiusTier,
}

impl Painter for ItemFocusRing {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        cx.draw_default();
        let state = cx.state();
        if !state.focused || state.disabled {
            return;
        }
        let bounds = cx.bounds();
        if !(bounds.width.is_finite() && bounds.height.is_finite()) {
            eprintln!(
                "Nana 列表项焦点环没有可画的盒子：{} x {}",
                bounds.width, bounds.height
            );
            return;
        }
        let ring = cx.metrics().focus_ring;
        let outset = ring.outset();
        // 环和盒子同心：外沿往外扩多少，圆角就加多少。胶囊档按盒子收到短边的一半再加。
        let corner = cx
            .radius(self.radius)
            .min(bounds.width.min(bounds.height) / 2.0);
        cx.rounded_rect(
            LayoutBox {
                x: bounds.x - outset,
                y: bounds.y - outset,
                width: bounds.width + outset * 2.0,
                height: bounds.height + outset * 2.0,
            },
            Radius::Px(corner + outset),
            BoxPaint::default().border(SemanticColorRole::Accent, ring.width),
        );
    }

    fn paint_key(&self) -> u64 {
        self.radius as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nana_ui::runtime::{PaintOp, PaintState, record_paint};
    use nana_ui_core::{FOCUS_RING_METRICS, ThemeAppearance, builtin_theme};

    /// 只在键盘焦点时画环，环整圈在盒子外面。
    #[test]
    fn the_ring_shows_only_on_keyboard_focus() {
        let rings = |state: PaintState| {
            record_paint(
                &ItemFocusRing {
                    radius: RadiusTier::Lg,
                },
                builtin_theme(ThemeAppearance::Dark),
                [40.0, 20.0],
                state,
            )
            .behind_children
            .into_iter()
            .filter_map(|op| match op {
                PaintOp::RoundedRect { rect, border, .. } => Some((rect, border.map(|b| b.1))),
                _ => None,
            })
            .collect::<Vec<_>>()
        };
        assert!(rings(PaintState::default()).is_empty());
        let disabled = PaintState {
            focused: true,
            disabled: true,
            ..PaintState::default()
        };
        assert!(rings(disabled).is_empty());
        let focused = rings(PaintState {
            focused: true,
            ..PaintState::default()
        });
        let outset = FOCUS_RING_METRICS.outset();
        let [(rect, width)] = focused.as_slice() else {
            panic!("要正好一圈：{focused:?}");
        };
        assert_eq!(*width, Some(FOCUS_RING_METRICS.width));
        assert_eq!((rect.x, rect.y), (-outset, -outset));
        assert_eq!(
            (rect.width, rect.height),
            (40.0 + outset * 2.0, 20.0 + outset * 2.0)
        );
    }
}
