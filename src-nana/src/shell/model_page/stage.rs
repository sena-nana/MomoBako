//! 画面：宿主画好的那张图、能拖的一层、压在上面的外框和尺寸，以及页面上的返回和单子。

use std::sync::Arc;

use nana_ui::runtime::view::{AnyView, IntoView, Signal, fields, untrack, when, widget};
use nana_ui::runtime::{
    AlignSpec, GpuTextureView, JustifySpec, LengthSpec, NodeStyle, PaintContext, PaintPath,
    Painter, RadiusTier, SemanticColorRole, SizeChanged, Stack,
};
use nana_ui_core::{
    CursorSpec, OverflowSpec, PaintColor, PointerEventsSpec, PositionSpec, SpacingStep, TextWeight,
};

use super::look::{ModelSignals, ModelView};
use super::{ModelMessage, SLOT, model_message, sheet};
use crate::model_view::Outline;
use crate::shell::field_bind::StyleField;
use crate::shell::files_view::style;
use crate::shell::image_view::cover;
use crate::shell::inspect_view::image_stage::drag;
use crate::shell::media_page::on_media::back;
use crate::shell::read_page::paint;
use crate::theme_map::tiers::{self, Edge};

/// 能拖的那一层的键，滚轮和双击按它认（`image_view/input.rs`）。
pub(in crate::shell) const SURFACE: &str = "model-surface";
/// 画面离正文四边多远，和窄窗口里多高。
const INSET: f32 = 28.0;
const STACKED: f32 = 460.0;
/// 尺寸旁边的字占的框。
const LABEL: (f32, f32) = (160.0, 24.0);

/// 模型页左边。
pub(in crate::shell) fn page(signals: ModelSignals, stacked: bool) -> AnyView {
    let view = signals.view;
    let frame = Stack::column(0.0)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0))
        .grow(if stacked { 0.0 } else { 1.0 })
        .shrink(if stacked { 0.0 } else { 1.0 })
        .with_layout(|layout| {
            if !stacked {
                layout.flex_basis = Some(LengthSpec::Px(0.0));
                layout.height = Some(LengthSpec::Fill);
            }
            tiers::pad_px(layout, INSET, INSET, INSET);
        });
    let look = move || {
        Stack::column(0.0)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .radius(RadiusTier::Xl)
            .with_layout(|layout| {
                if stacked {
                    layout.height = Some(LengthSpec::Px(STACKED));
                } else {
                    layout.min_height = Some(LengthSpec::Px(0.0));
                    layout.flex_grow = Some(1.0);
                    layout.flex_shrink = Some(1.0);
                    layout.flex_basis = Some(LengthSpec::Px(0.0));
                }
                layout.position = PositionSpec::Relative;
                layout.overflow_x = OverflowSpec::Hidden;
                layout.overflow_y = OverflowSpec::Hidden;
                layout.paint_colors.background = Some(ground(view));
            })
            .node_style()
    };
    let corner = widget(style::row(SpacingStep::Xs).with_layout(|layout| {
        layout.position = PositionSpec::Absolute;
        tiers::offset(layout, &[Edge::Right, Edge::Bottom], SpacingStep::Xl);
    }))
    .children((sheet::menu(view, false),));
    // 圆底比画面亮一点。
    let disc = move || {
        view.with(|view| {
            let paper = view.paper;
            let dark = super::ways::is_dark(paper.paper);
            paint(if dark { [0x3a, 0x3b, 0x41] } else { [0xff; 3] }, 1.0)
        })
    };
    let stage = widget(Stack::column(0.0).style(untrack(look)))
        .prop::<NodeStyle, StyleField>(look)
        .theme_colors(move || view.with(|view| view.look().colors()))
        .children((scene(signals), back(disc), corner))
        .key("model-stage");
    widget(frame)
        .children((stage,))
        .key("model-page")
        .into_any()
}

/// 还没画出来时垫的底色。
pub(super) fn ground(view: Signal<ModelView>) -> PaintColor {
    view.with(|view| paint(view.paper.paper, 1.0))
}

/// 从下往上：画、能拖的一层、外框和尺寸、看不到时的一句话。
pub(super) fn scene(signals: ModelSignals) -> AnyView {
    let (view, full) = (signals.view, signals.full);
    let ready = move || view.with(|view| view.ready);
    // 画面只有一张，全屏开着时页面上的这份不挂。
    let picture = when(ready, move || {
        let mut picture = GpuTextureView::new(SLOT).label("3D 模型，拖动转，滚轮放大缩小");
        let layout = Arc::make_mut(&mut picture.style.layout);
        layout.width = Some(LengthSpec::Percent(100.0));
        layout.height = Some(LengthSpec::Percent(100.0));
        widget(picture).key("model-picture").into_any()
    });
    let look = move || {
        cover()
            .hittable()
            .with_layout(|layout| layout.cursor = ready().then_some(CursorSpec::Grab))
            .node_style()
    };
    let surface = widget(Stack::column(0.0).hittable().style(untrack(look)))
        .prop::<NodeStyle, StyleField>(look)
        .key(SURFACE)
        .on_cx(drag(|dx, dy| {
            Some(model_message(ModelMessage::Turn { dx, dy }))
        }));
    let note = widget(
        cover()
            .align(AlignSpec::Center)
            .justify(JustifySpec::Center)
            .gap_theme(SpacingStep::Sm),
    )
    .visible(move || view.with(|view| !view.note.is_empty()))
    .children((
        widget(style::body("").color(SemanticColorRole::Muted))
            .prop::<String, fields::text::value>(move || view.with(|view| view.note.clone()))
            .key("model-note"),
        style::text_action(
            "model-retry",
            || "重试".into(),
            SemanticColorRole::Accent,
            move || view.with(|view| view.retry).then_some(true),
            || Some(model_message(ModelMessage::Retry)),
        ),
    ));
    widget(cover())
        .children((
            widget(cover()).children((picture,)),
            surface,
            frame(view),
            note,
        ))
        .key("model-scene")
        .on_cx(move |_, event: &SizeChanged, cx| {
            cx.dispatch_program_all(model_message(ModelMessage::Sized {
                full,
                width: event.width,
                height: event.height,
            }));
        })
        .into_any()
}

/// 外框和三边的长。
fn frame(view: Signal<ModelView>) -> AnyView {
    let shown = move || view.with(|view| view.outline.is_some());
    let look = move || {
        let outline = view.with(|view| view.outline.clone());
        let lines = outline.map(|outline| outline.lines).unwrap_or_default();
        through(cover()).painter(Lines { lines }).node_style()
    };
    let lines = widget(Stack::column(0.0).style(untrack(look)))
        .prop::<NodeStyle, StyleField>(look)
        .key("model-outline");
    let label = |at: usize, spoken: &'static str| {
        let place = move || {
            let (x, y) = view.with(|view| {
                let outline = view.outline.as_ref();
                outline.map_or((0.0, 0.0), |outline: &Outline| outline.labels[at])
            });
            through(style::fixed(Stack::column(0.0), LABEL.0, LABEL.1))
                .align(AlignSpec::Center)
                .justify(JustifySpec::Center)
                .with_layout(|layout| {
                    layout.position = PositionSpec::Absolute;
                    layout.offset_left = Some(LengthSpec::Px(x - LABEL.0 / 2.0));
                    layout.offset_top = Some(LengthSpec::Px(y - LABEL.1 / 2.0));
                })
                .node_style()
        };
        let words = move || view.with(|view| view.sides[at].clone());
        let text = style::text(
            "",
            15.0,
            TextWeight::Bold,
            SemanticColorRole::OnMedia,
            15.0 * style::LINE_BODY,
        )
        .nowrap(true);
        widget(Stack::column(0.0).style(untrack(place)))
            .prop::<NodeStyle, StyleField>(place)
            .children((widget(text).prop::<String, fields::text::value>(words),))
            .key(spoken)
    };
    widget(through(cover()))
        .visible(shown)
        .children((
            lines,
            label(0, "model-width"),
            label(1, "model-depth"),
            label(2, "model-height"),
        ))
        .into_any()
}

/// 指针照样落到底下能拖的那一层。
fn through(stack: Stack) -> Stack {
    stack.with_layout(|layout| layout.pointer_events = Some(PointerEventsSpec::None))
}

/// 外框的十二条边。
#[derive(Clone, Debug)]
struct Lines {
    lines: Vec<[(f32, f32); 2]>,
}

impl Painter for Lines {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        let bounds = cx.bounds();
        for [from, to] in &self.lines {
            let mut path = PaintPath::new();
            path.move_to(bounds.x + from.0, bounds.y + from.1)
                .line_to(bounds.x + to.0, bounds.y + to.1);
            cx.stroke_path(&path, 1.5, BLUE);
        }
    }

    fn paint_key(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        for (x, y) in self.lines.iter().flatten() {
            (x.to_bits(), y.to_bits()).hash(&mut hasher);
        }
        hasher.finish()
    }
}

/// 外框的蓝，深色浅色的底上都看得清。
const BLUE: PaintColor = PaintColor::srgb([0.36, 0.55, 0.77, 1.0]);
