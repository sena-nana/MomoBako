//! 全屏看视频：画面铺满整个窗口，控制和页面上的是同一套，左上角多一条标题，右上角「退出全屏」。
//! 播放器自己接着放下一集，或者点「下一集」时留在全屏。

use nana_ui::runtime::view::{AnyView, IntoView, NodeRef, Signal, node_ref, signal, widget};
use nana_ui::runtime::{AppContext, LengthSpec, Stack};
use nana_ui_core::{OverflowSpec, PaintColor, PositionSpec};

use super::WatchSignals;
use super::stage::{self, Playback};
use crate::shell::ShellViewModel;
use crate::shell::hot;
use crate::shell::image_view::{BACKDROP, cover, dark_colors, exit_pill, grab_focus, title_pill};
use crate::shell::inspect_view::{PreviewSnapshot, preview_name};
use crate::shell::player_view::bar::BarSignals;
use crate::shell::view_part_overlay::session::{OverlaySession, register};

/// 浮层块的内容。
pub(in crate::shell) fn video_full(model: &ShellViewModel) -> AnyView {
    let bar = BarSignals::new(model);
    // 骨架里那一份每帧跟着播放器走；测试里单独挂浮层时没有，用现在的位置。
    let position = hot::current(|hot| hot.position)
        .unwrap_or_else(|| signal(model.player.session.current_time_ms as f64));
    let signals = FullSignals {
        watch: WatchSignals::new(model),
        content: signal(PreviewSnapshot::project(model, None)),
        name: signal(preview_name(model)),
        bar,
        playback: Playback {
            bar: bar.view(),
            position,
        },
    };
    let play = node_ref();
    register(FullSession {
        signals,
        play,
        focused: false,
    });
    full_view(signals, play)
}

#[derive(Clone, Copy)]
struct FullSignals {
    watch: WatchSignals,
    content: Signal<PreviewSnapshot>,
    name: Signal<String>,
    bar: BarSignals,
    playback: Playback,
}

struct FullSession {
    signals: FullSignals,
    /// 播放钮，打开时拿焦点。
    play: NodeRef,
    focused: bool,
}

impl OverlaySession for FullSession {
    fn write(&mut self, model: &ShellViewModel) {
        // 退出全屏时预览页接着放，这里停在最后一帧，等浮层块换下。
        if !model.image_view.is_full() {
            return;
        }
        let signals = self.signals;
        signals.watch.write(model);
        signals.bar.write(model);
        let snapshot = signals
            .content
            .with_untracked(|previous| PreviewSnapshot::project(model, Some(previous)));
        signals.content.try_set_if_changed(snapshot);
        signals.name.try_set_if_changed(preview_name(model));
    }

    fn show(&mut self, context: &mut AppContext) {
        self.focused = self.focused || grab_focus(self.play, context);
    }
}

fn full_view(signals: FullSignals, play: NodeRef) -> AnyView {
    let top = widget(cover())
        .children((title_pill(signals.name, None), exit_pill(node_ref())))
        .into_any();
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
    .theme_colors(dark_colors())
    .children(stage::layers(
        signals.watch,
        signals.content,
        signals.playback,
        true,
        top,
        Some(play),
    ))
    .key(stage::STAGE)
    .into_any()
}
