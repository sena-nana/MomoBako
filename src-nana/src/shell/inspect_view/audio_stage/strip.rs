//! 矮的音频预览：下面排着同组列表时，左边一块方形封面，右边歌词。标题已经在页头上，这里不重复。
//!
//! 没有封面时方块里放一张小唱片，直径按这一条的高度算，不会被切掉。

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use nana_ui::runtime::view::{AnyView, IntoView, widget};
use nana_ui::runtime::{
    AlignSpec, ImageFit, JustifySpec, LayoutBox, LengthSpec, PaintContext, Painter,
    SemanticColorRole, Stack,
};
use nana_ui_core::SpacingStep;

use super::files_style;
use crate::theme_map::tiers;

/// 唱片离方块边的距离档。
const DISC_INSET: SpacingStep = SpacingStep::PageTight;

pub(super) fn strip_view(height: f32, art: Option<&str>, lyrics: AnyView) -> AnyView {
    let square = files_style::fixed(
        Stack::column(0.0)
            .align(AlignSpec::Center)
            .justify(JustifySpec::Center)
            .shrink(0.0),
        height,
        height,
    );
    let cover = match art {
        Some(art) => widget(square.painter(CoverSquare::new(art)))
            .key("inspect-audio-cover")
            .into_any(),
        None => {
            let size = (height - tiers::space_px(DISC_INSET) * 2.0).max(0.0);
            widget(square)
                .children((super::record(None, LengthSpec::Px(size)),))
                .key("inspect-audio-cover")
                .into_any()
        }
    };
    widget(
        Stack::fill_row(0.0)
            .align(AlignSpec::Stretch)
            .surface(SemanticColorRole::Surface)
            .min_height(LengthSpec::Px(0.0))
            .with_layout(|layout| {
                layout.overflow_x = nana_ui_core::OverflowSpec::Hidden;
                layout.overflow_y = nana_ui_core::OverflowSpec::Hidden;
            }),
    )
    .children((cover, lyrics))
    .key("inspect-player-mount")
    .into_any()
}

/// 铺满方块的封面，按短边裁。
struct CoverSquare {
    art: Arc<str>,
    key: u64,
}

impl CoverSquare {
    fn new(art: &str) -> Self {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        art.hash(&mut hasher);
        Self {
            art: art.into(),
            key: hasher.finish(),
        }
    }
}

impl Painter for CoverSquare {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        let [width, height] = cx.size();
        let rect = LayoutBox {
            x: 0.0,
            y: 0.0,
            width,
            height,
        };
        cx.image(rect, Arc::clone(&self.art), ImageFit::Cover, 0.0);
    }

    fn paint_key(&self) -> u64 {
        self.key
    }
}
