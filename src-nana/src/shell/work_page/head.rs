//! 作品页的开头：左边封面，右边作品名、社团和年月、声优，来源里查到还没记下的信息，和几个动作。

use std::sync::Arc;

use nana_ui::Icon;
use nana_ui::icons_tabler::{ARROWS_SHUFFLE, FILE_MUSIC, PLUS};
use nana_ui::runtime::view::fields::{self, HiddenWhenEmpty};
use nana_ui::runtime::view::{AnyView, IntoView, Signal, computed, widget};
use nana_ui::runtime::{
    Activate, AlignSpec, IconButton, IconGlyph, JustifySpec, LengthSpec, NodeStyle, PaintContext,
    Painter, RadiusTier, SemanticColorRole, Stack,
};
use nana_ui_core::{ControlSize, OverflowSpec, SpacingStep, SquareSize, TextWeight};

use super::view::{PageParts, WorkSignals};
use super::{Spread, TrackState, WorkView};
use crate::shell::ShellMessage;
use crate::shell::completion;
use crate::shell::field_bind::StyleField;
use crate::shell::files_view::style::{self, column, row};
use crate::shell::group_list::{GroupMessage, group_message, playlist_menu};
use crate::shell::inspect::InspectMessage;
use crate::shell::inspect_view::{circle_path, file_actions};
use crate::shell::player::PlayerMessage;
use crate::shell::player_view::bar::BarProps;
use crate::shell::player_view::cover::{cover_image, local_cover_url};
use crate::shell::player_view::icons;
use crate::shell::sidebar_view::parts::icon_button_style;
use crate::theme_map::tiers::{self, Square};

/// 播放钮的直径。
const PLAY: f32 = 46.0;
/// 封面和文字之间的空。
const COVER_GAP: f32 = 30.0;

/// 封面边长。
fn cover_edge(spread: Spread) -> f32 {
    match spread {
        Spread::Wide => 236.0,
        Spread::Medium | Spread::Stacked => 180.0,
        Spread::Narrow => 132.0,
    }
}

pub(super) fn work_head(signals: WorkSignals, parts: PageParts, spread: Spread) -> AnyView {
    let view = signals.view;
    let read = |pick: fn(&WorkView) -> &String| move || view.with(|view| pick(view).clone());
    let size = match spread {
        Spread::Wide => 32.0,
        Spread::Medium | Spread::Stacked => 26.0,
        Spread::Narrow => 22.0,
    };
    let title = style::wrapping(style::text(
        "",
        size,
        TextWeight::Bold,
        SemanticColorRole::Text,
        size * 1.35,
    ));
    let names = widget(
        column(SpacingStep::Xs)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((
        widget(title)
            .prop::<String, fields::text::value>(read(|view| &view.title))
            .key("work-title"),
        widget(style::wrapping(style::body("")))
            .prop::<String, HiddenWhenEmpty<fields::text::value>>(read(|view| &view.byline))
            .key("work-byline"),
        widget(style::subline(""))
            .prop::<String, HiddenWhenEmpty<fields::text::value>>(read(|view| &view.people))
            .key("work-people"),
    ));
    let side = widget(
        column(SpacingStep::Lg)
            .min_width(LengthSpec::Px(0.0))
            .grow(1.0)
            .shrink(1.0)
            .justify(JustifySpec::End)
            .min_height(LengthSpec::Px(cover_edge(spread)))
            .with_layout(|layout| layout.flex_basis = Some(LengthSpec::Px(0.0))),
    )
    .children((
        names,
        completion::completion_found(parts.metadata.completion()),
        actions(signals, parts),
    ))
    .key("work-heading");
    widget(
        Stack::row(0.0)
            .align(AlignSpec::Stretch)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .grow(0.0)
            .shrink(0.0)
            .with_layout(|layout| {
                // 和封面的边长成套，不是间距档。
                let step = SpacingStep::Page;
                let gap = tiers::space_expr(step).offset(COVER_GAP - tiers::space_px(step));
                tiers::gap_by(layout, gap);
            }),
    )
    .children((cover(view, cover_edge(spread)), side))
    .key("work-head")
    .into_any()
}

/// 封面；没有图时是一格浅底和音乐图标。
fn cover(view: Signal<WorkView>, edge: f32) -> AnyView {
    let path = computed(move || view.with(|view| view.cover.clone()));
    let url = computed(move || path.with(|path| local_cover_url(path.as_deref(), "作品封面")));
    let glyph = widget(
        IconGlyph::new(FILE_MUSIC)
            .size(edge / 5.0)
            .role(SemanticColorRole::Faint),
    )
    .visible(move || url.with(Option::is_none));
    widget(style::fixed(Stack::column(0.0), edge, edge))
        .prop::<NodeStyle, StyleField>(move || {
            style::fixed(Stack::column(0.0), edge, edge)
                .align(AlignSpec::Center)
                .justify(JustifySpec::Center)
                .surface(SemanticColorRole::Subtle)
                .radius(RadiusTier::Xl)
                .with_layout(|layout| {
                    layout.overflow_x = OverflowSpec::Hidden;
                    layout.overflow_y = OverflowSpec::Hidden;
                    layout.paint.content_image = url.get().map(cover_image);
                })
                .node_style()
        })
        .children((glyph,))
        .key("work-cover")
        .into_any()
}

/// 播放、随机播放、加入播放集，和这个文件的菜单。
fn actions(signals: WorkSignals, parts: PageParts) -> AnyView {
    let (view, group) = (signals.view, signals.group);
    let shuffle = widget(plain(ARROWS_SHUFFLE, "随机播放"))
        .visible(move || group.with(|head| head.as_ref().is_some_and(|head| head.shuffle)))
        .key("work-shuffle")
        .on_cx(|_, _: &Activate, cx| {
            cx.dispatch_program_all(group_message(GroupMessage::Shuffle));
        });
    let add = widget(row(SpacingStep::Xs).grow(0.0).shrink(0.0))
        .visible(move || group.with(Option::is_some))
        .children((playlist_menu(
            group,
            plain(PLUS, "加入播放集").style,
            widget(plus_face())
                .children((widget(
                    IconGlyph::new(PLUS)
                        .size(18.0)
                        .role(SemanticColorRole::Text),
                ),))
                .into_any(),
        ),));
    widget(
        row(SpacingStep::Lg)
            .align(AlignSpec::Center)
            .width(LengthSpec::Fill)
            .grow(0.0)
            .shrink(0.0),
    )
    .children((
        play_button(view, parts.bar.view()),
        shuffle,
        add,
        file_actions(parts.head),
    ))
    .key("work-actions")
    .into_any()
}

/// 菜单触发器里放加号的方块，和旁边的图标钮一样大，加号居中。
fn plus_face() -> Stack {
    let mut style = row(SpacingStep::Xs)
        .align(AlignSpec::Center)
        .justify(JustifySpec::Center)
        .node_style();
    tiers::square(
        &mut style,
        Square::Tier(SquareSize::Control(ControlSize::Large)),
    );
    Stack::row(0.0).style(style)
}

/// 没有底的图标钮。
fn plain(icon: Icon, label: &'static str) -> IconButton {
    let mut button = IconButton::new(icon, label)
        .size(ControlSize::Large)
        .with_tooltip(label);
    button.style = icon_button_style(
        Square::Tier(SquareSize::Control(ControlSize::Large)),
        RadiusTier::Lg,
        SemanticColorRole::Text,
        None,
    );
    button.colors_from_style()
}

/// 点播放时发什么：播放器里就是这一轨时开始或暂停，不是时重新装这一轨，装好了自己放。
pub(super) fn toggle(view: Signal<WorkView>, bar: Signal<BarProps>) -> ShellMessage {
    if view.with_untracked(|view| view.live) {
        let playing = bar.with_untracked(|bar| bar.playing);
        ShellMessage::Player(PlayerMessage::SetPlaying(!playing))
    } else {
        ShellMessage::Inspect(InspectMessage::ReplayMedia)
    }
}

/// 播放器正在放这一轨。
pub(super) fn playing(view: Signal<WorkView>, bar: Signal<BarProps>) -> bool {
    view.with(|view| view.live) && bar.with(|bar| bar.playing)
}

/// 播放现在点不了：还在读取，或者失败了又没法重试。
pub(super) fn blocked(view: Signal<WorkView>) -> bool {
    view.with(|view| match &view.state {
        TrackState::Loading => true,
        TrackState::Failed { retry, .. } => !retry,
        TrackState::Ready => false,
    })
}

/// 实心圆的播放 / 暂停。
fn play_button(view: Signal<WorkView>, bar: Signal<BarProps>) -> AnyView {
    let look = move || {
        if playing(view, bar) {
            (icons::PAUSE_SOLID, "暂停")
        } else {
            (icons::PLAY_SOLID, "播放")
        }
    };
    let mut button = IconButton::new(look().0, look().1)
        .size(ControlSize::Large)
        .icon_size(20.0);
    button.style = icon_button_style(
        Square::Px(PLAY),
        RadiusTier::Full,
        SemanticColorRole::AccentText,
        None,
    );
    button.style.interaction.hovered = Default::default();
    button.style.interaction.pressed = Default::default();
    button.style.interaction.focused = Default::default();
    button.style.painter = Some(Disc.into());
    widget(button.colors_from_style())
        .prop::<Icon, fields::icon_button::icon>(move || look().0)
        .prop::<Arc<str>, fields::icon_button::label>(move || Arc::from(look().1))
        .prop::<bool, fields::icon_button::disabled>(move || blocked(view))
        .key("work-play")
        .on_cx(move |_, _: &Activate, cx| cx.dispatch_program_all(toggle(view, bar)))
        .into_any()
}

/// 播放钮的底：正圆，悬停和按下深一档，不能点时淡下去，键盘焦点在外面多一圈。
#[derive(Clone, Copy, Debug)]
struct Disc;

impl Painter for Disc {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        let state = cx.state();
        let fill = if state.disabled {
            SemanticColorRole::Faint
        } else if state.hovered || state.pressed {
            SemanticColorRole::AccentStrong
        } else {
            SemanticColorRole::Accent
        };
        let bounds = cx.bounds();
        let disc = circle_path(bounds);
        cx.fill_path(&disc, fill);
        if state.focused && !state.disabled {
            let width = cx.metrics().focus_ring.width;
            let ring = circle_path(nana_ui::runtime::LayoutBox {
                x: bounds.x - width * 1.5,
                y: bounds.y - width * 1.5,
                width: bounds.width + width * 3.0,
                height: bounds.height + width * 3.0,
            });
            cx.stroke_path(&ring, width, SemanticColorRole::Accent);
        }
        cx.draw_default();
    }

    fn paint_key(&self) -> u64 {
        1
    }
}
