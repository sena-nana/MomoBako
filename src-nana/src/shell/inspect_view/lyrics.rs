//! 音频预览的歌词列：左对齐，唱到的那一行放大加粗，其余弱化；有时间的行点一下就跳过去。
//!
//! 滚动区的上下各留半个视口，第一行和最后一行也能停在正中；上下两头渐隐。唱到的那一行由
//! [`follow_active_lyric`] 在排版以后滚到正中，读者自己滚开以后，等下一行唱到再回来。

use nana_ui::runtime::view::{
    AnyView, Computed, IntoView, Signal, computed, dynamic, signal, untrack, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, Button, Entity, InteractionStyle, LengthSpec, NodeStyle, RadiusTier,
    RuntimeDocument, ScrollAxes, ScrollOffset, ScrollView, ScrollViewportChanged,
    SemanticColorRole, SemanticPaint, StableNodeId, Stack, Text, TextHorizontalAlignment,
};
use nana_ui_core::{
    LayoutStyle, OverflowWrapSpec, ScrollEdgeFade, SpacingStep, TextWeight, TypeRole,
    WhiteSpaceSpec,
};

use super::super::ShellMessage;
use super::super::field_bind::StyleField;
use super::super::inspect::InspectMessage;
use super::super::inspect_lyrics::LyricLine;
use super::super::player::PlayerMessage;
use crate::theme_map::tiers::{self, Edge};

const SCROLL: &str = "inspect-audio-lyric-scroll";
const ACTIVE: &str = "inspect-audio-lyric-active";
/// 唱到的那一行 20px，其余 16px，行高是字号的 1.5 倍。
const ACTIVE_ROLE: TypeRole = TypeRole::Title;
const LINE_ROLE: TypeRole = TypeRole::Heading;
const LEADING: f32 = 1.5;
/// 视口量出来以前上下先留这么多。
const INSET: f32 = 104.0;
/// 顶上和底下渐隐的一段占视口高的比例。
const FADE_TOP: f32 = 0.12;
const FADE_BOTTOM: f32 = 0.14;

/// 歌词列，占满给它的一块。没有歌词时是空的，要不要留这一列由调用方定。
pub(in crate::shell) fn lyric_column(
    lines: Signal<Vec<LyricLine>>,
    active: Signal<Option<usize>>,
    live: Computed<bool>,
) -> AnyView {
    let inset = signal(INSET);
    let fade = signal(ScrollEdgeFade::default());
    let rows = dynamic(lines, move |lines: &Vec<LyricLine>| {
        let rows = lines
            .iter()
            .enumerate()
            .map(|(index, line)| lyric_line(index, line.clone(), active, live))
            .collect::<Vec<_>>();
        widget(
            Stack::column(0.0)
                .gap_theme(SpacingStep::Xs)
                .width(LengthSpec::Fill)
                .align(AlignSpec::Stretch)
                .grow(0.0)
                .shrink(0.0),
        )
        .children(rows)
        .key("inspect-audio-lyric-list")
        .into_any()
    });
    let pad = move |key: &'static str| {
        widget(pad_box(INSET))
            .prop::<NodeStyle, StyleField>(move || pad_box(inset.get()).node_style())
            .key(key)
    };
    let track = widget(
        Stack::column(0.0)
            .width(LengthSpec::Fill)
            .grow(0.0)
            .shrink(0.0),
    )
    .children((
        pad("inspect-audio-lyric-pad-top"),
        rows,
        pad("inspect-audio-lyric-pad-bottom"),
    ));
    let scroll = ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
        layout.flex_grow = Some(1.0);
        layout.flex_shrink = Some(1.0);
        layout.flex_basis = Some(LengthSpec::Px(0.0));
        layout.min_height = Some(LengthSpec::Px(0.0));
        layout.min_width = Some(LengthSpec::Px(0.0));
        layout.width = Some(LengthSpec::Fill);
        layout.height = Some(LengthSpec::Fill);
    });
    widget(scroll)
        .children((track,))
        .key(SCROLL)
        .bind(move |view: &mut ScrollView| set_edge_fade(view, fade.get()))
        .on_cx(move |_, event: &ScrollViewportChanged, _| {
            if !event.height.is_finite() || event.height <= 0.0 {
                return;
            }
            inset.set_if_changed((event.height / 2.0).floor());
            // 按整像素取，免得布局的亚像素抖动来回改样式。
            fade.set_if_changed(ScrollEdgeFade::new(
                (event.height * FADE_TOP).round(),
                (event.height * FADE_BOTTOM).round(),
            ));
        })
        .into_any()
}

/// 滚动区连同歌词合成一层淡出。带长没变时不改样式。
fn set_edge_fade(view: &mut ScrollView, fade: ScrollEdgeFade) {
    let next = fade.is_active().then_some(fade);
    if view.style.layout.paint.scroll_edge_fade != next {
        std::sync::Arc::make_mut(&mut view.style.layout)
            .paint
            .scroll_edge_fade = next;
    }
}

fn pad_box(height: f32) -> Stack {
    Stack::column(0.0)
        .width(LengthSpec::Fill)
        .height(LengthSpec::Px(height))
        .min_height(LengthSpec::Px(height))
        .grow(0.0)
        .shrink(0.0)
}

/// 一行歌词。没有时间标签的行只是文字。唱到没唱到换一个键，跟随时按键找当前行。
fn lyric_line(
    index: usize,
    line: LyricLine,
    active: Signal<Option<usize>>,
    live: Computed<bool>,
) -> AnyView {
    let current = computed(move || active.get() == Some(index));
    dynamic(current, move |current: &bool| {
        let key = if *current {
            ACTIVE.to_string()
        } else {
            format!("inspect-audio-lyric-{index}")
        };
        let role = if *current { ACTIVE_ROLE } else { LINE_ROLE };
        let weight = if *current {
            TextWeight::Bold
        } else {
            TextWeight::Regular
        };
        let color = if *current {
            SemanticColorRole::Text
        } else {
            SemanticColorRole::Muted
        };
        let Some(time_ms) = line.time_ms else {
            let mut text = Text::new(line.text.clone())
                .role(role)
                .weight(weight)
                .color(color);
            line_box(std::sync::Arc::make_mut(&mut text.style.layout), role);
            return widget(text).key(key).into_any();
        };
        widget(line_button(&line.text, role, weight, color))
            .key(key)
            .on_cx(move |_, _: &Activate, cx| {
                // 播放器在放别的时不能拖它的进度，先换回这一轨。
                cx.dispatch_program_all(if untrack(move || live.get()) {
                    ShellMessage::Player(PlayerMessage::Seek(time_ms))
                } else {
                    ShellMessage::Inspect(InspectMessage::ReplayMedia)
                });
            })
            .into_any()
    })
    .into_any()
}

/// 有时间的行：没有按钮底，悬停和键盘焦点时字变成正文色，焦点再描一圈边。
fn line_button(
    label: &str,
    role: TypeRole,
    weight: TextWeight,
    color: SemanticColorRole,
) -> Button {
    let mut button = Button::new(label).content_align(TextHorizontalAlignment::Start);
    let style = &mut button.style;
    style.set_background(None);
    style.set_border(None);
    style.set_radius(Some(RadiusTier::Sm));
    style.set_foreground(Some(color));
    style.set_control_height(None);
    style.set_control_padding_x(None);
    let bright = SemanticPaint {
        foreground: Some(SemanticColorRole::Text),
        ..SemanticPaint::default()
    };
    style.interaction = InteractionStyle {
        hovered: bright,
        pressed: bright,
        focused: SemanticPaint {
            border: Some(SemanticColorRole::Accent),
            ..bright
        },
        ..InteractionStyle::default()
    }
    .into();
    let layout = std::sync::Arc::make_mut(&mut style.layout);
    crate::theme_map::control_font(layout, role);
    crate::theme_map::control_weight(layout, weight);
    line_box(layout, role);
    button
}

/// 一行的盒子：长句折行，不省略，上下各留一档。
fn line_box(layout: &mut LayoutStyle, role: TypeRole) {
    tiers::line_ratio(layout, role, LEADING);
    tiers::padding(layout, &Edge::Y, SpacingStep::Md);
    layout.padding_left = Some(LengthSpec::Px(0.0));
    layout.padding_right = Some(LengthSpec::Px(0.0));
    layout.theme.padding_left = None;
    layout.theme.padding_right = None;
    layout.height = None;
    layout.min_height = None;
    layout.width = Some(LengthSpec::Fill);
    layout.min_width = Some(LengthSpec::Px(0.0));
    layout.white_space = WhiteSpaceSpec::Normal;
    layout.text_overflow_ellipsis = false;
    layout.text_ext.overflow_wrap = Some(OverflowWrapSpec::Anywhere);
    layout.flex_grow = Some(0.0);
    layout.flex_shrink = Some(0.0);
}

/// 上次把哪一行、在多高的视口里滚到了中间。都没变时不再滚，免得把读者自己滚开的位置拉回去。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LyricFollow {
    scroll: StableNodeId,
    line: StableNodeId,
    /// 视口高和这一行在内容里的位置：歌词换了行高或留白以后要重新对准。
    place: (u32, u32),
}

impl LyricFollow {
    /// 这一行现在的位置，和对准它要滚到哪里。
    fn measure(
        document: &RuntimeDocument,
        scroll: StableNodeId,
        line: StableNodeId,
    ) -> Option<(Self, f32)> {
        let context = document.context();
        let world = context.world();
        let viewport = world.scroll_metrics(scroll)?.viewport_height;
        let (view, item) = (world.layout_box(scroll)?, world.layout_box(line)?);
        let middle = item.y - view.y + item.height / 2.0;
        let target = middle - viewport / 2.0;
        (viewport > 0.0 && target.is_finite()).then(|| {
            let place = (viewport.to_bits(), middle.to_bits());
            let follow = Self {
                scroll,
                line,
                place,
            };
            (follow, target.max(0.0))
        })
    }
}

/// 唱到的那一行滚到视口正中。滚动偏移变了返回真，调用方据此再画一帧。
pub(crate) fn follow_active_lyric(
    document: &mut RuntimeDocument,
    followed: &mut Option<LyricFollow>,
) -> bool {
    // 同一行放着的时候不整棵去找。
    if let Some(state) = *followed
        && key_is(document, state.line, ACTIVE)
        && LyricFollow::measure(document, state.scroll, state.line)
            .is_some_and(|(now, _)| now == state)
    {
        return false;
    }
    let nodes = keyed(document, SCROLL).zip(keyed(document, ACTIVE));
    let Some((now, target)) =
        nodes.and_then(|(scroll, line)| LyricFollow::measure(document, scroll, line))
    else {
        *followed = None;
        return false;
    };
    if followed.replace(now) == Some(now) {
        return false;
    }
    let offset = ScrollOffset { x: 0.0, y: target };
    match document
        .context_mut()
        .scroll_to(Entity::<ScrollView>::from_stable_id(now.scroll), offset)
    {
        Ok(moved) => moved,
        Err(error) => {
            eprintln!("Nana 歌词滚到当前行失败：{error}");
            false
        }
    }
}

/// 节点的键路径最后一段是不是 `key`。
fn key_is(document: &RuntimeDocument, id: StableNodeId, key: &str) -> bool {
    document
        .context()
        .assembly_path(id)
        .is_some_and(|path| path.rsplit('/').next() == Some(key))
}

fn keyed(document: &RuntimeDocument, key: &str) -> Option<StableNodeId> {
    document
        .context()
        .world()
        .document_order(document.document())
        .into_iter()
        .find(|id| key_is(document, *id, key))
}

#[cfg(test)]
mod tests;
