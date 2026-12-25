//! 全屏试排：整页一张纸，字从左上角写起，点一下就能改；左下写着是哪一款，右下是单子。

use nana_ui::runtime::view::{AnyView, IntoView, NodeRef, node_ref, untrack, widget};
use nana_ui::runtime::{AlignSpec, AppContext, LengthSpec, NodeStyle, SemanticColorRole, Stack};
use nana_ui_core::{OverflowSpec, PositionSpec, SpacingStep};

use super::look::{FontSignals, FontView};
use super::{sample, sheet};
use crate::shell::ShellViewModel;
use crate::shell::field_bind::StyleField;
use crate::shell::files_view::style;
use crate::shell::image_view::{cover, grab_focus};
use crate::shell::media_page::on_media::{band, clock, screen};
use crate::shell::read_page::Look;
use crate::shell::view_part_overlay::session::{OverlaySession, register};
use crate::theme_map::tiers;

/// 字离窗口左右、顶上和底下多远：底下让开控件。
const MARGIN: (f32, f32, f32) = (76.0, 72.0, 84.0);

fn look(view: &FontView) -> Look {
    Look {
        paper: Some(view.paper),
        strip: false,
    }
}

/// 浮层块的内容。
pub(in crate::shell) fn font_full(model: &ShellViewModel) -> AnyView {
    let signals = FontSignals::new(model, true);
    let view = signals.view;
    let exit = node_ref();
    register(FullSession {
        signals,
        exit,
        focused: false,
    });
    let looks = move || view.with(look);
    let text = widget(cover().with_layout(|layout| {
        tiers::pad_px(layout, MARGIN.0, MARGIN.1, MARGIN.2);
    }))
    .children((sample::note(view), sample::editor(signals)));
    let left = widget(style::row(SpacingStep::Xxl).align(AlignSpec::Center)).children((
        clock(move || view.with(|view| view.words.clone())),
        sample::lacking_words(view, SemanticColorRole::OnMedia),
    ));
    let controls = band(
        move || looks().band(),
        ().into_any(),
        vec![left.into_any()],
        vec![sheet::all(view), screen(true, || true, Some(exit))],
    );
    let page = move || -> NodeStyle {
        let paper = looks().desk();
        Stack::fill_column(0.0)
            .hittable()
            .width(LengthSpec::Fill)
            .with_layout(|layout| {
                layout.position = PositionSpec::Relative;
                layout.overflow_x = OverflowSpec::Hidden;
                layout.overflow_y = OverflowSpec::Hidden;
                layout.paint_colors.background = Some(paper);
            })
            .node_style()
    };
    widget(Stack::column(0.0).hittable().style(untrack(page)))
        .prop::<NodeStyle, StyleField>(page)
        .theme_colors(move || looks().colors())
        .children((text, controls))
        .key("font-full")
        .into_any()
}

struct FullSession {
    signals: FontSignals,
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
