//! 全屏看模型：整个窗口都是画面，左下写着是什么、多少个面，右下是单子和退出全屏。

use nana_ui::runtime::view::{AnyView, IntoView, NodeRef, node_ref, untrack, widget};
use nana_ui::runtime::{AppContext, LengthSpec, NodeStyle, Stack};
use nana_ui_core::{OverflowSpec, PositionSpec};

use super::look::ModelSignals;
use super::{sheet, stage};
use crate::shell::ShellViewModel;
use crate::shell::field_bind::StyleField;
use crate::shell::image_view::grab_focus;
use crate::shell::media_page::on_media::{band, clock, screen};
use crate::shell::view_part_overlay::session::{OverlaySession, register};

/// 浮层块的内容。
pub(in crate::shell) fn model_full(model: &ShellViewModel) -> AnyView {
    let signals = ModelSignals::new(model, true);
    let view = signals.view;
    let exit = node_ref();
    register(FullSession {
        signals,
        exit,
        focused: false,
    });
    let looks = move || view.with(|view| view.look());
    let controls = band(
        move || looks().band(),
        ().into_any(),
        vec![clock(move || view.with(|view| view.name.clone()))],
        vec![sheet::menu(view, true), screen(true, || true, Some(exit))],
    );
    let page = move || -> NodeStyle {
        Stack::fill_column(0.0)
            .hittable()
            .width(LengthSpec::Fill)
            .with_layout(|layout| {
                layout.position = PositionSpec::Relative;
                layout.overflow_x = OverflowSpec::Hidden;
                layout.overflow_y = OverflowSpec::Hidden;
                layout.paint_colors.background = Some(stage::ground(view));
            })
            .node_style()
    };
    widget(Stack::column(0.0).hittable().style(untrack(page)))
        .prop::<NodeStyle, StyleField>(page)
        .theme_colors(move || looks().colors())
        .children((stage::scene(signals), controls))
        .key("model-full")
        .into_any()
}

struct FullSession {
    signals: ModelSignals,
    /// 「退出全屏」，打开时拿焦点。
    exit: NodeRef,
    focused: bool,
}

impl OverlaySession for FullSession {
    fn write(&mut self, model: &ShellViewModel) {
        // 退出全屏时停在最后的样子，等浮层块换下。
        if model.image_view.is_full() {
            self.signals.write(model);
        }
    }

    fn show(&mut self, context: &mut AppContext) {
        self.focused = self.focused || grab_focus(self.exit, context);
    }
}
