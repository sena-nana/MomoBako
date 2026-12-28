//! 全屏看书：画面铺满整个窗口，控制和页面上的是同一套，没有别的浮条。翻到下一本时留在全屏。

use nana_ui::runtime::view::{AnyView, IntoView, NodeRef, node_ref, widget};
use nana_ui::runtime::{AppContext, LengthSpec, Stack};
use nana_ui_core::{OverflowSpec, PaintColor, PositionSpec};

use super::stage::{self, ReadSignals};
use crate::shell::ShellViewModel;
use crate::shell::image_view::{BACKDROP, cover, grab_focus};
use crate::shell::view_part_overlay::session::{OverlaySession, register};

/// 浮层块的内容。
pub(in crate::shell) fn book_full(model: &ShellViewModel) -> AnyView {
    let signals = ReadSignals::new(model, true);
    let exit = node_ref();
    register(FullSession {
        signals,
        exit,
        focused: false,
    });
    let look = move || signals.stage.with(|stage| stage.look);
    // 浮层块的根没有自己的键，舞台放在里面一层，指针才认得出来。
    let stage = widget(cover().hittable())
        .children(stage::layers(signals, ().into_any(), Some(exit)))
        .key(stage::STAGE)
        .on_cx(stage::sized(true));
    widget(
        Stack::fill_column(0.0)
            .hittable()
            .width(LengthSpec::Fill)
            .with_layout(|layout| {
                layout.position = PositionSpec::Relative;
                layout.overflow_x = OverflowSpec::Hidden;
                layout.overflow_y = OverflowSpec::Hidden;
                layout.paint_colors.background = Some(PaintColor::srgb(BACKDROP.as_rgba_array()));
            }),
    )
    .theme_colors(move || look().colors())
    .children((stage,))
    .into_any()
}

struct FullSession {
    signals: ReadSignals,
    /// 「退出全屏」，打开时拿焦点。
    exit: NodeRef,
    focused: bool,
}

impl OverlaySession for FullSession {
    fn write(&mut self, model: &ShellViewModel) {
        // 退出全屏时停在最后的样子，等浮层块换下。
        self.signals.write(model);
    }

    fn show(&mut self, context: &mut AppContext) {
        self.focused = self.focused || grab_focus(self.exit, context);
    }
}
