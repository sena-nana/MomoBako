//! 视频画面和叠在上面的控制：左上角返回，底下一条深色带里是进度、暂停、下一集、时间，右边是字幕和音轨、铺法、音量和全屏。
//! 读取中、没能播放时原因和「重试」也写在画面上。页面和全屏共用。
//!
//! 压在画面上的东西深浅主题一样，这一片里的控件从看图全屏那套深色取色。

use std::sync::Arc;

use nana_ui::Icon;
use nana_ui::icons_tabler::{
    ARROWS_DIAGONAL, ARROWS_DIAGONAL_MINIMIZE, ASPECT_RATIO, CHEVRON_LEFT,
};
use nana_ui::runtime::view::{
    AnyView, El, IntoView, NodeRef, Signal, computed, dynamic, fields, untrack, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, BoxPaint, IconButton, JustifySpec, LayoutBox, LengthSpec, NodeStyle,
    PaintColor, PaintContext, Painter, RadiusTier, RangeField, SemanticColorRole, Stack,
};
use nana_ui_core::{
    ControlSize, OverflowSpec, PositionSpec, SemanticColorMix, SpacingStep, SquareSize, TextWeight,
};

use super::WatchSignals;
use super::tracks::{self, TracksView};
use crate::shell::field_bind::StyleField;
use crate::shell::files::FilesMessage;
use crate::shell::files_view::bind::fill_container;
use crate::shell::files_view::style::{self, row};
use crate::shell::group_list::{GroupMessage, group_message};
use crate::shell::image_view::{
    BACKDROP, ImageViewMessage, controls_visible, cover, dark_colors, image_message,
};
use crate::shell::inspect::InspectMessage;
use crate::shell::inspect_view::{PreviewSnapshot, circle_path, video_picture};
use crate::shell::page_track::{
    Playhead, TrackState, blocked, control_style, note, playing, retryable, toggle, volume,
};
use crate::shell::player::{PlayerMessage, format_time};
use crate::shell::player_view::bar::BarProps;
use crate::shell::player_view::icons;
use crate::shell::sidebar_view::parts::icon_button_style;
use crate::shell::{ShellMessage, ShellViewModel};
use crate::theme_map::MEDIA_CHIP;
use crate::theme_map::tiers::{self, Edge, Height, Square};

/// 整块画面和点了就开始或暂停的那一层的键，指针在不在上面按它们认（`image_view/input.rs`）。
pub(in crate::shell) const STAGE: &str = "watch-stage";
pub(in crate::shell) const SURFACE: &str = "watch-surface";
/// 画面的宽高比。片子大多是这个比例，别的比例两边留黑。
const RATIO: f32 = 16.0 / 9.0;
/// 返回按钮离画面左上角多远。
const CORNER: SpacingStep = SpacingStep::Xxl;
/// 进度线的粗细，和拖动时那个圆点的直径。
const LINE: f32 = 4.0;
const KNOB: f32 = 12.0;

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
    let back = corner(
        widget(on_picture(CHEVRON_LEFT, "返回"))
            .key("inspect-back")
            .on_cx(|_, _: &Activate, cx| {
                cx.dispatch_program_all(ShellMessage::Files(FilesMessage::ExitPreview));
            }),
    );
    widget(Stack::column(0.0).style(untrack(look)))
        .prop::<NodeStyle, StyleField>(look)
        .theme_colors(dark_colors())
        .children(layers(signals, content, playback, false, back, None))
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
    // 隐去时只是看不见：按钮还在，键盘焦点不丢。
    let look = move || {
        let shown = stage.with(|stage| stage.controls);
        cover()
            .with_layout(|layout| layout.opacity = Some(if shown { 1.0 } else { 0.0 }))
            .node_style()
    };
    let controls = widget(Stack::column(0.0).style(untrack(look)))
        .prop::<NodeStyle, StyleField>(look)
        .children((top, band(signals, playback, full, play)))
        .key("watch-controls")
        .into_any();
    (picture, surface, notice(signals, playback), controls)
}

/// 画面左上角。
fn corner(button: El<IconButton>) -> AnyView {
    widget(Stack::row(0.0).with_layout(|layout| {
        layout.position = PositionSpec::Absolute;
        tiers::offset(layout, &[Edge::Left, Edge::Top], CORNER);
    }))
    .children((button,))
    .into_any()
}

/// 压在画面上的圆钮。
fn on_picture(icon: Icon, label: &'static str) -> IconButton {
    let mut button = IconButton::new(icon, label)
        .size(ControlSize::Large)
        .with_tooltip(label);
    button.style = icon_button_style(
        Square::Tier(SquareSize::Control(ControlSize::Large)),
        RadiusTier::Full,
        SemanticColorRole::OnMedia,
        None,
    );
    button.style.interaction.hovered = Default::default();
    button.style.interaction.pressed = Default::default();
    button.style.interaction.focused = Default::default();
    button.style.painter = Some(Disc.into());
    button.colors_from_style()
}

/// 圆钮的底：深色正圆，悬停浅一档，键盘焦点描一圈。
#[derive(Clone, Copy, Debug)]
struct Disc;

impl Painter for Disc {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        let state = cx.state();
        let disc = circle_path(cx.bounds());
        cx.fill_path(&disc, MEDIA_CHIP);
        if state.hovered || state.pressed {
            cx.fill_path(&disc, faded(0.18));
        }
        if state.focused {
            let width = cx.metrics().focus_ring.width;
            cx.stroke_path(&disc, width, SemanticColorRole::OnMedia);
        }
        cx.draw_default();
    }

    fn paint_key(&self) -> u64 {
        2
    }
}

/// 淡下来的画面字色。
fn faded(alpha: f32) -> PaintColor {
    PaintColor::Mix(SemanticColorMix::alpha(SemanticColorRole::OnMedia, alpha))
}

/// 控制条里的图标钮。
fn tool(icon: Icon, label: &str) -> IconButton {
    let mut button = IconButton::new(icon, label.to_string())
        .with_tooltip(label.to_string())
        .icon_size(16.0);
    button.style = control_style(SemanticColorRole::OnMedia);
    button.colors_from_style()
}

/// 画面底下的深色带。
fn band(signals: WatchSignals, playback: Playback, full: bool, play: Option<NodeRef>) -> AnyView {
    let (track, stage, bar) = (signals.track, signals.stage, playback.bar);
    let head = Playhead::new(bar, playback.position, track);
    let progress = head.range("watch-progress", LINE, move || {
        let total = head.duration();
        let played = if total > 0.0 { head.now() / total } else { 0.0 };
        line_style(played as f32)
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
        .key("watch-next")
        .on_cx(move |_, _: &Activate, cx| {
            if let Some((asset_id, _)) = untrack(next) {
                cx.dispatch_program_all(group_message(GroupMessage::Open(asset_id)));
            }
        });
    let clock = computed(move || {
        let now = format_time(head.now().max(0.0) as u64);
        match head.duration() {
            total if total > 0.0 => format!("{now} / {}", format_time(total as u64)),
            _ => String::new(),
        }
    });
    let clock = widget(
        style::text(
            "",
            13.0,
            TextWeight::Regular,
            SemanticColorRole::OnMedia,
            13.0 * style::LINE_BODY,
        )
        .nowrap(true),
    )
    .prop::<String, fields::text::value>(move || clock.get())
    .key("watch-clock");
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
        .key("watch-fit")
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(ShellMessage::Player(PlayerMessage::SetObjectFit {
                cover: !untrack(fills),
            }));
        });
    let (icon, label, message) = if full {
        (
            ARROWS_DIAGONAL_MINIMIZE,
            "退出全屏",
            ImageViewMessage::LeaveFull,
        )
    } else {
        (ARROWS_DIAGONAL, "全屏", ImageViewMessage::EnterFull)
    };
    let screen = widget(tool(icon, label))
        .prop::<bool, fields::icon_button::disabled>(move || {
            !full && !stage.with(|stage| stage.can_full)
        })
        .key("watch-full")
        .on_cx(move |_, _: &Activate, cx| cx.dispatch_program_all(image_message(message)));
    let group = |children: Vec<AnyView>| {
        widget(
            row(SpacingStep::Xs)
                .align(AlignSpec::Center)
                .grow(0.0)
                .shrink(0.0),
        )
        .children(children)
    };
    let tools = widget(
        row(SpacingStep::Md)
            .align(AlignSpec::Center)
            .justify(JustifySpec::SpaceBetween)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((
        group(vec![
            toggle_button.into_any(),
            next_button.into_any(),
            clock.into_any(),
        ]),
        group(vec![
            tracks::menu(stage, full),
            fit.into_any(),
            volume(bar, SemanticColorRole::OnMedia),
            screen.into_any(),
        ]),
    ));
    widget(
        Stack::column(0.0)
            .hittable()
            .gap_theme(SpacingStep::Xs)
            .width(LengthSpec::Percent(100.0))
            .with_layout(|layout| {
                layout.position = PositionSpec::Absolute;
                layout.offset_left = Some(LengthSpec::Px(0.0));
                layout.offset_bottom = Some(LengthSpec::Px(0.0));
                layout.paint_colors.background = Some(MEDIA_CHIP);
                tiers::padding(layout, &Edge::X, SpacingStep::Xxxl);
                tiers::padding(layout, &[Edge::Top], SpacingStep::Sm);
                tiers::padding(layout, &[Edge::Bottom], SpacingStep::Md);
            }),
    )
    .children((progress, tools))
    .key("watch-band")
    .into_any()
}

/// 进度线：放过的是实的，其余淡下来；悬停、拖动或键盘焦点时当前位置多一个圆点。
fn line_style(played: f32) -> NodeStyle {
    let mut look = RangeField::new(0.0, 0.0, 1.0, 1.0).style;
    let layout = Arc::make_mut(&mut look.layout);
    tiers::height(layout, Height::Control(ControlSize::Small));
    layout.width = Some(LengthSpec::Fill);
    layout.min_width = Some(LengthSpec::Px(0.0));
    layout.flex_grow = Some(0.0);
    layout.flex_shrink = Some(0.0);
    look.painter = Some(
        Line {
            played: played.clamp(0.0, 1.0),
        }
        .into(),
    );
    look
}

#[derive(Clone, Copy, Debug)]
struct Line {
    played: f32,
}

impl Painter for Line {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        let bounds = cx.bounds();
        if bounds.width <= 0.0 || bounds.height <= 0.0 {
            return;
        }
        let state = cx.state();
        let done = bounds.width * self.played;
        let middle = bounds.y + bounds.height / 2.0;
        let mut bar = |width: f32, color: PaintColor| {
            let rect = LayoutBox {
                x: bounds.x,
                y: middle - LINE / 2.0,
                width,
                height: LINE,
            };
            cx.rounded_rect(rect, LINE / 2.0, BoxPaint::fill(color));
        };
        bar(bounds.width, faded(0.32));
        if done > 0.0 {
            bar(done.max(LINE), PaintColor::Role(SemanticColorRole::OnMedia));
        }
        if !state.disabled && (state.hovered || state.pressed || state.focused) {
            let x = (bounds.x + done - KNOB / 2.0)
                .clamp(bounds.x, (bounds.x + bounds.width - KNOB).max(bounds.x));
            let knob = circle_path(LayoutBox {
                x,
                y: middle - KNOB / 2.0,
                width: KNOB,
                height: KNOB,
            });
            cx.fill_path(&knob, SemanticColorRole::OnMedia);
        }
    }

    fn paint_key(&self) -> u64 {
        u64::from(self.played.to_bits())
    }
}

/// 画面中间的一句话：还在读取、没能播放（能再试时带「重试」），或者接着上次放。
fn notice(signals: WatchSignals, playback: Playback) -> AnyView {
    let (track, bar) = (signals.track, playback.bar);
    let words = move || note(track, bar);
    let stuck = move || track.with(|track| track.state != TrackState::Ready);
    let text = widget(style::text(
        "",
        14.0,
        TextWeight::Regular,
        SemanticColorRole::OnMedia,
        14.0 * style::LINE_BODY,
    ))
    .prop::<String, fields::text::value>(words)
    .key("watch-note");
    let retry = style::text_action(
        "watch-retry",
        || "重试".into(),
        SemanticColorRole::Accent,
        move || retryable(track).then_some(true),
        || Some(ShellMessage::Inspect(InspectMessage::RetryMedia)),
    );
    let pill = widget(
        row(SpacingStep::Lg)
            .align(AlignSpec::Center)
            .grow(0.0)
            .shrink(1.0)
            .min_width(LengthSpec::Px(0.0))
            .radius(RadiusTier::Lg)
            .with_layout(|layout| {
                layout.max_width = Some(LengthSpec::Percent(80.0));
                layout.paint_colors.background = Some(MEDIA_CHIP);
                tiers::padding_xy(layout, SpacingStep::Xxl, SpacingStep::Md);
            }),
    )
    .children((text, retry));
    // 接着上次放只说一声，靠上不挡画面；放不了的原因在正中间。
    let place = move || {
        cover()
            .align(AlignSpec::Center)
            .justify(if stuck() {
                JustifySpec::Center
            } else {
                JustifySpec::Start
            })
            .with_layout(|layout| tiers::padding(layout, &[Edge::Top], CORNER))
            .node_style()
    };
    widget(Stack::column(0.0).style(untrack(place)))
        .prop::<NodeStyle, StyleField>(place)
        .visible(move || !words().is_empty())
        .children((pill,))
        .key("watch-notice")
        .into_any()
}
