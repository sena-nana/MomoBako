//! 视频画面和叠在上面的控制：左上角返回，底下一条深色带里是进度、暂停、下一集、时间，右边是字幕和音轨、铺法、音量和全屏。
//! 读取中、没能播放时原因和「重试」也写在画面上。页面和全屏共用。
//!
//! 压在画面上的东西深浅主题一样，这一片里的控件从看图全屏那套深色取色。

use std::sync::Arc;

use nana_ui::Icon;
use nana_ui::icons_tabler::ASPECT_RATIO;
use nana_ui::runtime::view::{
    AnyView, IntoView, NodeRef, Signal, computed, dynamic, fields, untrack, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, LengthSpec, NodeStyle, RadiusTier, SemanticColorRole, Stack,
};
use nana_ui_core::{OverflowSpec, PositionSpec};

use super::WatchSignals;
use super::tracks::{self, TracksView};
use crate::shell::field_bind::{ButtonTooltip, StyleField};
use crate::shell::files_view::bind::fill_container;
use crate::shell::group_list::{GroupMessage, group_message};
use crate::shell::image_view::{BACKDROP, controls_visible, cover, dark_colors};
use crate::shell::inspect::InspectMessage;
use crate::shell::inspect_view::{PreviewSnapshot, video_picture};
use crate::shell::media_page::on_media::{
    LINE, back, band, chip, clock, controls, line_style, notice, screen, tool,
};
use crate::shell::page_track::{
    Playhead, TrackState, blocked, note, playing, retryable, toggle, volume,
};
use crate::shell::player::{PlayerMessage, format_time};
use crate::shell::player_view::bar::BarProps;
use crate::shell::player_view::icons;
use crate::shell::{ShellMessage, ShellViewModel};

/// 整块画面和点了就开始或暂停的那一层的键，指针在不在上面按它们认（`image_view/input.rs`）。
pub(in crate::shell) const STAGE: &str = "watch-stage";
pub(in crate::shell) const SURFACE: &str = "watch-surface";
/// 画面的宽高比。片子大多是这个比例，别的比例两边留黑。
const RATIO: f32 = 16.0 / 9.0;
/// 播放器的状态和这一刻的毫秒。
#[derive(Clone, Copy)]
pub(super) struct Playback {
    pub bar: Signal<BarProps>,
    pub position: Signal<f64>,
}

/// 画面上的控制要知道的。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct StageView {
    /// 控制露着。
    controls: bool,
    /// 后面那一集：素材编号，和按钮上怎么说。
    next: Option<(String, String)>,
    can_full: bool,
    pub(super) tracks: TracksView,
}

impl StageView {
    pub(super) fn project(model: &ShellViewModel) -> Self {
        if !super::shown(model) {
            return Self::default();
        }
        let (_, rows) = crate::shell::group_list::episode_list(model);
        let unit = crate::shell::group_list::unit(model).unwrap_or("个");
        let next = rows
            .into_iter()
            .skip_while(|row| !row.current)
            .skip(1)
            .find_map(|row| row.asset_id);
        Self {
            controls: controls_visible(model),
            next: next.map(|asset_id| (asset_id, format!("下一{unit}"))),
            can_full: super::can_full(model),
            tracks: TracksView::project(model),
        }
    }
}

/// 页面上的画面：占满左边一栏，窗口矮时不高过 `tallest`。
pub(super) fn framed(
    signals: WatchSignals,
    content: Signal<PreviewSnapshot>,
    playback: Playback,
    tallest: impl Fn() -> Option<f32> + Copy + Send + 'static,
) -> AnyView {
    let look = move || {
        Stack::column(0.0)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .grow(0.0)
            .shrink(0.0)
            .radius(RadiusTier::Xl)
            .with_layout(|layout| {
                layout.aspect_ratio = Some(RATIO);
                layout.max_height = tallest().map(LengthSpec::Px);
                layout.position = PositionSpec::Relative;
                layout.overflow_x = OverflowSpec::Hidden;
                layout.overflow_y = OverflowSpec::Hidden;
            })
            .node_style()
    };
    widget(Stack::column(0.0).style(untrack(look)))
        .prop::<NodeStyle, StyleField>(look)
        .theme_colors(dark_colors())
        .children(layers(signals, content, playback, false, back(chip), None))
        .key(STAGE)
        .into_any()
}

/// 从下往上：画面，点画面的一层，说明，控制。`play` 给播放钮，全屏打开时拿焦点。
pub(super) fn layers(
    signals: WatchSignals,
    content: Signal<PreviewSnapshot>,
    playback: Playback,
    full: bool,
    top: AnyView,
    play: Option<NodeRef>,
) -> (AnyView, AnyView, AnyView, AnyView) {
    let picture = dynamic(content, |snapshot: &PreviewSnapshot| {
        video_picture(&snapshot.content).unwrap_or_else(|| ().into_any())
    })
    .css(fill_container());
    let picture = widget(cover().align(AlignSpec::Stretch).with_layout(|layout| {
        layout.paint_colors.background =
            Some(nana_ui_core::PaintColor::srgb(BACKDROP.as_rgba_array()));
    }))
    .children((picture,))
    .into_any();
    let surface = widget(cover().hittable()).key(SURFACE).into_any();
    let stage = signals.stage;
    let controls = controls(
        move || stage.with(|stage| stage.controls),
        vec![top, controls_band(signals, playback, full, play)],
    );
    (picture, surface, said(signals, playback), controls)
}

/// 画面底下的深色带。
fn controls_band(
    signals: WatchSignals,
    playback: Playback,
    full: bool,
    play: Option<NodeRef>,
) -> AnyView {
    let (track, stage, bar) = (signals.track, signals.stage, playback.bar);
    let head = Playhead::new(bar, playback.position, track);
    let progress = head.range("watch-progress", LINE, move || {
        let total = head.duration();
        let played = if total > 0.0 { head.now() / total } else { 0.0 };
        line_style(played as f32, false)
    });
    let look = move || {
        if playing(track, bar) {
            (icons::PAUSE_SOLID, "暂停")
        } else {
            (icons::PLAY_SOLID, "播放")
        }
    };
    let (icon, label) = untrack(look);
    let mut toggle_button = widget(tool(icon, label))
        .prop::<Icon, fields::icon_button::icon>(move || look().0)
        .prop::<Arc<str>, fields::icon_button::label>(move || Arc::from(look().1))
        .prop::<Arc<str>, ButtonTooltip>(move || Arc::from(look().1))
        .prop::<bool, fields::icon_button::disabled>(move || blocked(track))
        .key("watch-play")
        .on_cx(move |_, _: &Activate, cx| cx.dispatch_program_all(toggle(track, bar)));
    if let Some(target) = play {
        toggle_button = toggle_button.node_ref(target);
    }
    let next = move || stage.with(|stage| stage.next.clone());
    let next_label = move || next().map_or_else(String::new, |(_, label)| label);
    let next_button = widget(tool(icons::SKIP_FORWARD, &untrack(next_label)))
        .visible(move || next().is_some())
        .prop::<Arc<str>, fields::icon_button::label>(move || Arc::from(next_label()))
        .prop::<Arc<str>, ButtonTooltip>(move || Arc::from(next_label()))
        .key("watch-next")
        .on_cx(move |_, _: &Activate, cx| {
            if let Some((asset_id, _)) = untrack(next) {
                cx.dispatch_program_all(group_message(GroupMessage::Open(asset_id)));
            }
        });
    let words = computed(move || {
        let now = format_time(head.now().max(0.0) as u64);
        match head.duration() {
            total if total > 0.0 => format!("{now} / {}", format_time(total as u64)),
            _ => String::new(),
        }
    });
    let fills = move || bar.with(|bar| bar.cover);
    let fit_label = move || {
        if fills() {
            "完整显示画面"
        } else {
            "铺满画面"
        }
    };
    let fit = widget(tool(ASPECT_RATIO, untrack(fit_label)))
        .prop::<Arc<str>, fields::icon_button::label>(move || Arc::from(fit_label()))
        .prop::<Arc<str>, ButtonTooltip>(move || Arc::from(fit_label()))
        .key("watch-fit")
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(ShellMessage::Player(PlayerMessage::SetObjectFit {
                cover: !untrack(fills),
            }));
        });
    band(
        chip,
        progress,
        vec![
            toggle_button.into_any(),
            next_button.into_any(),
            clock(move || words.get()),
        ],
        vec![
            tracks::menu(stage, full),
            fit.into_any(),
            volume(bar, SemanticColorRole::OnMedia),
            screen(full, move || stage.with(|stage| stage.can_full), None),
        ],
    )
}

/// 画面中间的一句话：还在读取、没能播放（能再试时带「重试」），或者接着上次放。
fn said(signals: WatchSignals, playback: Playback) -> AnyView {
    let (track, bar) = (signals.track, playback.bar);
    notice(
        chip,
        move || note(track, bar),
        move || track.with(|track| track.state != TrackState::Ready),
        move || retryable(track),
        || ShellMessage::Inspect(InspectMessage::RetryMedia),
    )
}
