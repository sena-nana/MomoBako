//! 动图的画法：看图页压在图片底部的播放钮、进度线和帧号，全屏底部浮条里和缩放并成一行的同一组，以及卡片上会动的那一层。
//!
//! 图片够大时控制压在图片里面，底下垫一片往上淡掉的暗色；图片太小放不下时改成一条深色小条，挨着图片。
//! 深浅主题一样，图本来就不跟主题变。

use std::sync::Arc;

use nana_ui::Icon;
use nana_ui::runtime::view::{
    AnyView, FieldWrite, IntoView, Signal, computed, fields, untrack, when, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, BoxPaint, ContentFit, Gradient, LengthSpec, NodeStyle, PaintColor,
    PaintContext, Painter, RadiusTier, RangeChanged, RangeDragging, RangeField, RangeInput, Stack,
    Thumbnail,
};
use nana_ui_core::{ControlSize, PointerEventsSpec, PositionSpec, SpacingStep};

use super::{MotionLook, MotionMessage, motion_message};
use crate::frame_host::CARD_SLOT;
use crate::shell::field_bind::{ButtonTooltip, StyleField};
use crate::shell::files_view::style::row;
use crate::shell::hot;
use crate::shell::image_view::{StageLook, cover};
use crate::shell::inspect_view::image_stage::rule;
use crate::shell::media_page::on_media::{LINE, LineLook, clock, controls, line_look, tool};
use crate::shell::player_view::icons;
use crate::theme_map::MEDIA_CHIP;
use crate::theme_map::tiers::{self, Edge};

/// 图片底部那片暗色有多高，最深的地方是什么颜色。
const SHADE_HEIGHT: f32 = 110.0;
const SHADE: [f32; 3] = [0.047, 0.063, 0.11];
const SHADE_ALPHA: f32 = 0.7;
/// 露出来的画面至少这么宽，控制才压在里面；至少要有一片暗色那么高。
const ROOM: f32 = 240.0;
/// 小条多宽多高。
const PILL_WIDTH: f32 = 300.0;
const PILL_HEIGHT: f32 = tiers::control_px(ControlSize::Medium) + 4.0;
/// 矮图的小条放在图片下面，百分比那一片的下面；高图的压在图片里，百分比那一片的上面。
const PILL_BELOW: f32 = 28.0;
const PILL_ABOVE: f32 = 16.0;
/// 图片比舞台大时，百分比停在舞台右下角，控制给它让出这么宽。
const CHIP_ROOM: f32 = 76.0;
/// 全屏浮条里控制最宽、最窄多少；同一行别的东西和窗口两边一共占多少；窗口至少多宽才写得下按钮上的字。
const FULL_WIDTH: f32 = 420.0;
const FULL_LEAST: f32 = 200.0;
const FULL_REST: f32 = 340.0;
const FULL_ROOM: f32 = 840.0;
const PLAY_ICON: f32 = 20.0;
/// 一次翻页键走几帧。
const PAGE_FRAMES: f64 = 10.0;

/// 控制放在舞台的哪里：离左边、底边多远，多宽。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::shell) enum MotionPlace {
    /// 压在图片里，`chip` 是右边要不要给百分比让位。
    Inside {
        left: f32,
        bottom: f32,
        width: f32,
        chip: bool,
    },
    /// 一条深色小条。
    Pill { left: f32, bottom: f32, width: f32 },
}

impl MotionPlace {
    /// 照图片露在舞台里的那一块排。舞台还没排版时没有。
    pub(in crate::shell) fn of(look: &StageLook) -> Option<Self> {
        let area = look.area?;
        let [stage_width, stage_height] = look.stage;
        let left = area.x.max(0.0);
        let width = (area.x + area.width).min(stage_width) - left;
        let top = area.y.max(0.0);
        let end = (area.y + area.height).min(stage_height);
        let (height, below) = (end - top, stage_height - end);
        if width >= ROOM && height >= SHADE_HEIGHT {
            return Some(Self::Inside {
                left,
                bottom: below,
                width,
                chip: below <= 0.0,
            });
        }
        let pill = PILL_WIDTH.min(stage_width);
        let bottom = if height >= SHADE_HEIGHT {
            below + PILL_ABOVE
        } else {
            below - PILL_BELOW - PILL_HEIGHT
        };
        Some(Self::Pill {
            left: (left + (width - pill) / 2.0).clamp(0.0, (stage_width - pill).max(0.0)),
            bottom: bottom.max(0.0),
            width: pill,
        })
    }
}

/// 现在在不在放。
fn playing(motion: Signal<Option<MotionLook>>) -> bool {
    motion.with(|look| look.is_some_and(|look| look.playing))
}

/// 看图页压在图片上的控制。`shown` 是现在露不露着。
pub(in crate::shell) fn on_picture(
    motion: Signal<Option<MotionLook>>,
    look: Signal<StageLook>,
    shown: Signal<bool>,
) -> AnyView {
    let place = computed(move || look.with(MotionPlace::of));
    let moving = move || motion.with(Option::is_some) && place.with(Option::is_some);
    // 不是动图时一个节点都不建。
    when(moving, move || {
        let shade = move || shade_style(place.get());
        let shade = widget(Stack::column(0.0).style(untrack(shade)))
            .prop::<NodeStyle, StyleField>(shade)
            .key("motion-shade")
            .into_any();
        let band = move || band_style(place.get());
        let band = widget(Stack::row(0.0).style(untrack(band)))
            .prop::<NodeStyle, StyleField>(band)
            .children(parts(motion))
            .key("motion-band")
            .into_any();
        // 这一层自己不挡指针，图片照样能拖、能连点。
        controls(move || shown.get(), vec![shade, band])
    })
    .into_any()
}

/// 全屏浮条里控制有多宽：窗口窄时进度线先短下来。舞台还没排版时按最宽的。
fn full_width(stage: f32) -> f32 {
    if stage <= 0.0 {
        return FULL_WIDTH;
    }
    (stage - FULL_REST).clamp(FULL_LEAST, FULL_WIDTH)
}

/// 全屏时窗口窄得放不下整排：「适合窗口」「原始大小」只剩图标。
pub(in crate::shell) fn full_narrow(motion: bool, look: &StageLook) -> bool {
    let [width, _] = look.stage;
    motion && width > 0.0 && width < FULL_ROOM
}

/// 全屏时底部浮条里的播放钮、进度线和帧号，和缩放同一行，中间隔一条竖线。
pub(in crate::shell) fn full_controls(
    motion: Signal<Option<MotionLook>>,
    look: Signal<StageLook>,
) -> AnyView {
    when(
        move || motion.with(Option::is_some),
        move || {
            let style = move || {
                let width = look.with(|look| full_width(look.stage[0]));
                row(SpacingStep::Lg)
                    .align(AlignSpec::Center)
                    .grow(0.0)
                    .shrink(0.0)
                    .width(LengthSpec::Px(width))
                    .node_style()
            };
            let controls = widget(Stack::row(0.0).style(untrack(style)))
                .prop::<NodeStyle, StyleField>(style)
                .children(parts(motion))
                .key("motion-full");
            widget(
                row(SpacingStep::Xs)
                    .align(AlignSpec::Center)
                    .grow(0.0)
                    .shrink(0.0),
            )
            .children((controls, rule()))
        },
    )
    .into_any()
}

fn band_style(place: Option<MotionPlace>) -> NodeStyle {
    let stack = row(SpacingStep::Lg)
        .hittable()
        .align(AlignSpec::Center)
        .grow(0.0)
        .shrink(0.0);
    let set = |stack: Stack, left: f32, bottom: f32, width: f32| {
        stack.width(LengthSpec::Px(width)).with_layout(|layout| {
            layout.position = PositionSpec::Absolute;
            layout.offset_left = Some(LengthSpec::Px(left));
            layout.offset_bottom = Some(LengthSpec::Px(bottom));
        })
    };
    match place {
        Some(MotionPlace::Inside {
            left,
            bottom,
            width,
            chip,
        }) => set(
            stack,
            left,
            bottom,
            if chip { width - CHIP_ROOM } else { width },
        )
        .with_layout(|layout| {
            tiers::padding(layout, &Edge::X, SpacingStep::PageTight);
            tiers::padding(layout, &[Edge::Bottom], SpacingStep::Lg);
        })
        .node_style(),
        Some(MotionPlace::Pill {
            left,
            bottom,
            width,
        }) => set(stack, left, bottom, width)
            .height(LengthSpec::Px(PILL_HEIGHT))
            .radius(RadiusTier::Full)
            .with_layout(|layout| {
                tiers::padding(layout, &[Edge::Left], SpacingStep::Sm);
                tiers::padding(layout, &[Edge::Right], SpacingStep::Xl);
                layout.paint_colors.background = Some(MEDIA_CHIP);
            })
            .node_style(),
        None => stack.node_style(),
    }
}

/// 图片底部那片暗色；小条自己有底，不用它。
fn shade_style(place: Option<MotionPlace>) -> NodeStyle {
    let stack = Stack::column(0.0);
    let Some(MotionPlace::Inside {
        left,
        bottom,
        width,
        ..
    }) = place
    else {
        return stack
            .with_layout(|layout| layout.hidden = true)
            .node_style();
    };
    stack
        .painter(Shade)
        .with_layout(|layout| {
            layout.position = PositionSpec::Absolute;
            layout.offset_left = Some(LengthSpec::Px(left));
            layout.offset_bottom = Some(LengthSpec::Px(bottom));
            layout.width = Some(LengthSpec::Px(width));
            layout.height = Some(LengthSpec::Px(SHADE_HEIGHT));
            layout.pointer_events = Some(PointerEventsSpec::None);
        })
        .node_style()
}

/// 从上往下渐渐压暗，字和进度线在什么图上都看得清。
#[derive(Clone, Copy, Debug)]
struct Shade;

impl Painter for Shade {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        let bounds = cx.bounds();
        let [red, green, blue] = SHADE;
        let fill = Gradient::linear([bounds.x, bounds.y], [bounds.x, bounds.y + bounds.height])
            .stop(0.0, PaintColor::Rgba([red, green, blue, 0.0]))
            .stop(1.0, PaintColor::Rgba([red, green, blue, SHADE_ALPHA]));
        cx.rounded_rect(bounds, 0.0, BoxPaint::fill(fill));
        cx.draw_default();
    }

    fn paint_key(&self) -> u64 {
        1
    }
}

/// 播放钮、进度线和「第 15 / 36 帧」。
fn parts(motion: Signal<Option<MotionLook>>) -> Vec<AnyView> {
    let now = move || motion.with(|look| look.unwrap_or_default());
    let look = move || {
        if playing(motion) {
            (icons::PAUSE_SOLID, "停住")
        } else {
            (icons::PLAY_SOLID, "播放")
        }
    };
    let (icon, label) = untrack(look);
    let play = widget(tool(icon, label).icon_size(PLAY_ICON))
        .prop::<Icon, fields::icon_button::icon>(move || look().0)
        .prop::<Arc<str>, fields::icon_button::label>(move || Arc::from(look().1))
        .prop::<Arc<str>, ButtonTooltip>(move || Arc::from(look().1))
        .key("motion-play")
        .on_cx(|_, _: &Activate, cx| {
            cx.dispatch_program_all(motion_message(MotionMessage::Toggle));
        })
        .into_any();
    let words = move || {
        let look = now();
        format!("第 {} / {} 帧", look.index + 1, look.total)
    };
    vec![play, progress(now), clock(words)]
}

/// 能拖的进度线，一格一帧。拖着的时候停在手底下那一帧，松手照原来的样子接着放或停着。
fn progress(now: impl Fn() -> MotionLook + Copy + Send + 'static) -> AnyView {
    let last = move || now().total.saturating_sub(1).max(1) as f64;
    let style = move || {
        let mut style = line_look(LineLook {
            played: (now().index as f64 / last()) as f32,
            knob: true,
            ..LineLook::default()
        });
        Arc::make_mut(&mut style.layout).flex_shrink = Some(1.0);
        style
    };
    let mut range = RangeField::new(0.0, 0.0, untrack(last), 1.0)
        .flush_track(true)
        .rail(LINE)
        .show_label(false)
        .show_value(false)
        .label("第几帧")
        .page_step(PAGE_FRAMES);
    range.style = untrack(style);
    let frame = |value: f64| value.round().max(0.0) as usize;
    widget(range)
        .prop::<NodeStyle, StyleField>(style)
        .prop::<f64, Last>(last)
        .prop::<f64, fields::slider::value>(move || now().index as f64)
        .key("motion-progress")
        .on_cx(move |_, event: &RangeInput, cx| {
            let index = frame(event.value);
            cx.dispatch_program_all(motion_message(MotionMessage::Scrub(index)));
        })
        .on_cx(|_, _: &RangeChanged, cx| {
            cx.dispatch_program_all(motion_message(MotionMessage::Release));
        })
        .on_cx(|_, event: &RangeDragging, cx| {
            if !event.dragging {
                cx.dispatch_program_all(motion_message(MotionMessage::Release));
            }
        })
        .into_any()
}

/// 进度线的最后一帧。后面的帧解不出来时会变小。
struct Last;

impl FieldWrite<RangeField, f64> for Last {
    const FIELD: &'static str = "RangeField.max";

    fn write(target: &mut RangeField, last: f64) {
        target.maximum = last;
    }

    fn differs(target: &RangeField, last: &f64) -> bool {
        target.maximum != *last
    }
}

/// 正在放动图的卡片是哪一张，由文件列交给里面的卡片。
#[derive(Clone, Copy)]
pub(in crate::shell) struct CardMotion(pub Signal<Option<Arc<str>>>);

/// 卡片上会动的那一层，盖在封面上，和封面一样铺。没轮到这一张时不建。
pub(in crate::shell) fn card_layer(
    path: Arc<str>,
    (width, height): (f32, f32),
    radius: RadiusTier,
    aspect: impl Fn() -> f32 + Copy + Send + 'static,
    hover: Signal<bool>,
) -> AnyView {
    // 不在文件列里的卡片没有这个信号，一直是封面。
    let Some(CardMotion(playing)) = nana_ui::runtime::view::use_context::<CardMotion>()
        .or_else(|| hot::current(|hot| hot.motion_card).map(CardMotion))
    else {
        return ().into_any();
    };
    let on = move || hover.get() && playing.with(|playing| playing.as_ref() == Some(&path));
    when(on, move || {
        let mut picture = Thumbnail::new(CARD_SLOT)
            .fit(ContentFit::Cover)
            .aspect(untrack(aspect));
        let layout = Arc::make_mut(&mut picture.style.layout);
        layout.width = Some(LengthSpec::Px(width));
        layout.height = Some(LengthSpec::Px(height));
        picture.style.set_radius(Some(radius));
        widget(cover().with_layout(|layout| {
            layout.pointer_events = Some(PointerEventsSpec::None);
        }))
        .children((widget(picture),))
    })
    .into_any()
}
