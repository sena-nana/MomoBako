//! 两种页面都用的播放控件：播放按钮发什么、进度条、音量，和读取中、没能播放时的一句话。

use std::sync::Arc;

use nana_ui::runtime::view::{
    AnyView, FieldWrite, IntoView, Signal, computed, fields, signal, untrack, widget,
};
use nana_ui::runtime::{
    AlignSpec, IconGlyph, LengthSpec, NodeStyle, Popover, PopoverAlignment, PopoverPlacement,
    RadiusTier, RangeChanged, RangeDragging, RangeField, RangeInput, SemanticColorRole,
};
use nana_ui_core::{ControlSize, SpacingStep, SquareSize};

use super::{PageTrack, TrackState};
use crate::shell::ShellMessage;
use crate::shell::field_bind::StyleField;
use crate::shell::files_view::style::row;
use crate::shell::inspect::InspectMessage;
use crate::shell::player::{PlayerMessage, format_time};
use crate::shell::player_view::bar::BarProps;
use crate::shell::player_view::icons;
use crate::shell::sidebar_view::parts::icon_button_style;
use crate::theme_map::tiers::Square;

/// 键盘左右键一步 5 秒，翻页键一步 30 秒。
pub(super) const STEP_MS: f64 = 5_000.0;
const PAGE_MS: f64 = 30_000.0;

/// 点播放时发什么：播放器里就是这一项时开始或暂停，不是时重新装这一项，装好了自己放。
pub(in crate::shell) fn toggle(track: Signal<PageTrack>, bar: Signal<BarProps>) -> ShellMessage {
    if track.with_untracked(|track| track.live) {
        let playing = bar.with_untracked(|bar| bar.playing);
        ShellMessage::Player(PlayerMessage::SetPlaying(!playing))
    } else {
        ShellMessage::Inspect(InspectMessage::ReplayMedia)
    }
}

/// 播放器正在放这一项。
pub(in crate::shell) fn playing(track: Signal<PageTrack>, bar: Signal<BarProps>) -> bool {
    track.with(|track| track.live) && bar.with(|bar| bar.playing)
}

/// 播放现在点不了：还在读取，或者失败了又没法重试。
pub(in crate::shell) fn blocked(track: Signal<PageTrack>) -> bool {
    track.with(|track| match &track.state {
        TrackState::Loading => true,
        TrackState::Failed { retry, .. } => !retry,
        TrackState::Ready => false,
    })
}

/// 没能播放，但能重新准备播放源。
pub(in crate::shell) fn retryable(track: Signal<PageTrack>) -> bool {
    track.with(|track| matches!(track.state, TrackState::Failed { retry: true, .. }))
}

/// 还在读取、没能播放或刚接着上次放时的一句话，平时是空的。
pub(in crate::shell) fn note(track: Signal<PageTrack>, bar: Signal<BarProps>) -> String {
    track.with(|track| match &track.state {
        TrackState::Loading => "正在读取…".to_string(),
        TrackState::Failed { reason, .. } => reason.clone(),
        TrackState::Ready if track.live => bar
            .with(|bar| bar.resumed_ms)
            .map(|at| format!("上次停在 {}，已接着播放", format_time(at)))
            .unwrap_or_default(),
        TrackState::Ready => String::new(),
    })
}

/// 放到哪里了：平时跟着播放器，拖动时跟着手。播放器在放别的时停在开头。
#[derive(Clone, Copy)]
pub(in crate::shell) struct Playhead {
    bar: Signal<BarProps>,
    /// 播放器这一刻的毫秒。
    position: Signal<f64>,
    track: Signal<PageTrack>,
    drag: Signal<Option<f64>>,
}

impl Playhead {
    pub(in crate::shell) fn new(
        bar: Signal<BarProps>,
        position: Signal<f64>,
        track: Signal<PageTrack>,
    ) -> Self {
        Self {
            bar,
            position,
            track,
            drag: signal(None),
        }
    }

    fn live(self) -> bool {
        self.track.with(|track| track.live)
    }

    /// 总长，毫秒；还不知道时是 0。
    pub(in crate::shell) fn duration(self) -> f64 {
        if self.live() {
            self.bar.with(|bar| bar.duration_ms) as f64
        } else {
            0.0
        }
    }

    /// 现在的位置，毫秒。
    pub(in crate::shell) fn now(self) -> f64 {
        match self.drag.get() {
            Some(value) => value,
            None if self.live() => self.position.get(),
            None => 0.0,
        }
    }

    /// 能拖的进度条，`look` 是它的样子，`rail` 是线的粗细。松手才跳过去。
    pub(in crate::shell) fn range(
        self,
        key: &'static str,
        rail: f32,
        look: impl Fn() -> NodeStyle + Copy + Send + 'static,
    ) -> AnyView {
        let drag = self.drag;
        let disabled = move || self.duration() <= 0.0 || !self.bar.with(|bar| bar.supports_seek);
        let mut range = RangeField::new(0.0, 0.0, 1.0, STEP_MS)
            .flush_track(true)
            .rail(rail)
            .show_label(false)
            .show_value(false)
            .label("进度")
            .page_step(PAGE_MS);
        range.style = untrack(look);
        widget(range)
            .prop::<NodeStyle, StyleField>(look)
            .prop::<(f64, bool), Limits>(move || (self.duration().max(1.0), disabled()))
            .prop::<f64, fields::slider::value>(move || self.now())
            .key(key)
            .on_cx(move |_, event: &RangeInput, _| drag.set(Some(event.value)))
            .on_cx(move |_, event: &RangeChanged, cx| {
                drag.set(None);
                cx.dispatch_program_all(ShellMessage::Player(PlayerMessage::Seek(
                    event.value.max(0.0).round() as u64,
                )));
            })
            .on_cx(move |_, event: &RangeDragging, _| {
                if !event.dragging {
                    drag.set(None);
                }
            })
            .into_any()
    }
}

/// 滑杆的总长（毫秒）和能不能拖。
struct Limits;

impl FieldWrite<RangeField, (f64, bool)> for Limits {
    const FIELD: &'static str = "RangeField.max+disabled";

    fn write(target: &mut RangeField, (max, disabled): (f64, bool)) {
        target.maximum = max;
        target.disabled = disabled;
    }

    fn differs(target: &RangeField, (max, disabled): &(f64, bool)) -> bool {
        target.maximum != *max || target.disabled != *disabled
    }
}

/// 小图标钮，颜色是 `role`；底下已经有颜色，悬停时铺浅一点的底。
pub(in crate::shell) fn control_style(role: SemanticColorRole) -> NodeStyle {
    let mut style = icon_button_style(
        Square::Tier(SquareSize::Control(ControlSize::Medium)),
        RadiusTier::Md,
        role,
        None,
    );
    let hover = nana_ui::runtime::SemanticPaint {
        background: Some(SemanticColorRole::AccentSoftHover),
        foreground: Some(role),
        ..Default::default()
    };
    style.interaction.hovered = hover;
    style.interaction.pressed = hover;
    style
}

/// 音量：图标钮，点开是一条滑杆。
pub(in crate::shell) fn volume(bar: Signal<BarProps>, role: SemanticColorRole) -> AnyView {
    let level = computed(move || bar.with(|bar| f64::from(bar.volume) * 100.0));
    let silent = move || level.get() <= 0.0;
    let glyph = |icon| widget(IconGlyph::new(icon).size(16.0).role(role));
    let trigger = widget(row(SpacingStep::Xs).align(AlignSpec::Center)).children((
        glyph(icons::VOLUME_2).visible(move || !silent()),
        glyph(icons::VOLUME_X).visible(silent),
    ));
    let mut popover = Popover::new()
        .trigger("音量")
        .bare_trigger(true)
        .placement(PopoverPlacement::Top)
        .alignment(PopoverAlignment::End)
        .width(200.0);
    popover.trigger_style = Some(control_style(role));
    let mut range = RangeField::new(untrack(move || level.get()), 0.0, 100.0, 1.0)
        .label("音量")
        .show_label(false)
        .show_value(false)
        .page_step(10.0);
    {
        let layout = Arc::make_mut(&mut range.style.layout);
        layout.width = Some(LengthSpec::Fill);
        layout.min_width = Some(LengthSpec::Px(0.0));
        layout.height = Some(LengthSpec::Px(16.0));
    }
    let slider = widget(range)
        .prop::<f64, fields::slider::value>(move || level.get())
        .key("page-volume-level")
        .on_cx(|_, event: &RangeInput, cx| {
            let volume = (event.value / 100.0).clamp(0.0, 1.0) as f32;
            cx.dispatch_program_all(ShellMessage::Player(PlayerMessage::SetVolume(volume)));
        });
    widget(row(SpacingStep::Xs).grow(0.0).shrink(0.0))
        .visible(move || bar.with(|bar| bar.supports_volume))
        .children((widget(popover)
            .trigger(trigger)
            .children((slider,))
            .key("page-volume"),))
        .into_any()
}
