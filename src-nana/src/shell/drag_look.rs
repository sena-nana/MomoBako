//! 拖着东西时画在最上面的几样：跟着指针的那一摞图、指针旁边的一句话，和列表里会插进去的那条线。
//!
//! 一句话有四种：从外面拖进来「收进「夏日企划」，记住网址」，拖到文件夹「移到「音声」」，拖到合集「放进「投稿候选」，
//! 文件还在原来的文件夹」，在列表里排「排到「午夜航线」前面」。位置每次拖动都变，和框选矩形一样走热信号，列表不重建。
//! 图和字跟着指针到处走，挂在标题栏下、按窗口定位；线在列表里，挂在列表框上（`files_selection_box.rs`）。

use std::sync::Arc;

use nana_ui::runtime::view::{
    AnyView, FieldWrite, IntoView, Signal, StyledComponent, computed, each, fields, widget,
};
use nana_ui::runtime::{
    BoxPaint, LengthSpec, PaintContext, Painter, PositionSpec, Radius, RadiusTier,
    SemanticColorRole, Stack,
};
use nana_ui_core::{ElevationRole, PaintTransform, PointerEventsSpec, SpacingStep, TextWeight};

use super::ShellViewModel;
use super::files_view::{PreviewLook, style, thumbnail_box};
use crate::theme_map::tiers;

/// 离指针多远，不让指针盖住字。
const BESIDE: f32 = 18.0;
/// 在标题栏和主区上面，和浮层同一档。
const ABOVE: i32 = 100;
/// 一摞里最多几张。
const PILED: usize = 3;
/// 一摞里每张图的大小，和往右下错开多少。
const PILE_CARD: (f32, f32) = (104.0, 120.0);
const PILE_STEP: (f32, f32) = (10.0, 8.0);
/// 只拖一张时大一些。
const SINGLE_CARD: (f32, f32) = (150.0, 170.0);
/// 图外面的一圈白边。
const EDGE: f32 = 3.0;
/// 插入线多高。
const LINE: f32 = 5.0;

/// 写什么、在窗口的哪里。没有字时不画。
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct DropTip {
    pub text: String,
    pub at: (f32, f32),
}

impl DropTip {
    /// 从外面拖着东西停在窗口的 `at`。`from_web` 时会记住网址。
    pub(crate) fn over(model: &ShellViewModel, at: (f32, f32), from_web: bool) -> Self {
        let hovered = model.input.hover_folder.as_deref();
        let folder = hovered.unwrap_or(&model.files.current_path);
        let memory = if from_web { "，记住网址" } else { "" };
        let text = format!("收进「{}」{memory}", folder_name(folder));
        Self { text, at }
    }
}

/// 文件夹叫什么，最外层是「全部」。
pub(crate) fn folder_name(folder: &str) -> &str {
    match folder.rsplit('/').next() {
        Some(name) if !name.is_empty() => name,
        _ => "全部",
    }
}

/// 拖着的那一摞：前几张的图，指针在窗口的哪里。没有图时不画。
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::shell) struct DragPile {
    pub looks: Arc<[PreviewLook]>,
    pub at: (f32, f32),
    /// 找过了。列表里一张也没有时不再每动一下找一遍。
    pub made: bool,
}

impl DragPile {
    /// 拖着列表里的 `paths`：第一张在最上面。折成一组的几件只算一张。
    pub(crate) fn of(model: &ShellViewModel, paths: &[String], at: (f32, f32)) -> Self {
        let looks = super::files_view::card_looks(model, paths, PILED);
        Self {
            looks: looks.into(),
            at,
            made: true,
        }
    }
}

/// 插入线，相对列表框左上角。宽是 0 时不画。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct DropLine {
    pub left: f32,
    pub top: f32,
    pub width: f32,
}

/// 图和字。`tip` 从外面拖进来时也用。
pub(super) fn floating(pile: Signal<DragPile>, tip: Signal<DropTip>) -> (AnyView, AnyView) {
    (pile_view(pile), tip_view(tip))
}

/// 跟着指针、不接点击、按窗口定位的一块。
fn drifting(stack: Stack, level: i32) -> Stack {
    stack.with_layout(|layout| {
        layout.position = PositionSpec::Fixed;
        layout.z_index = Some(level);
        layout.pointer_events = Some(PointerEventsSpec::None);
    })
}

fn tip_view(tip: Signal<DropTip>) -> AnyView {
    let look = tiers::pad_xy(Stack::row(0.0), SpacingStep::Lg, SpacingStep::Md)
        .radius(RadiusTier::Md)
        .with_layout(|layout| {
            layout.paint_colors.background = Some(crate::theme_map::MEDIA_CHIP);
        });
    let words = style::text(
        "",
        13.0,
        TextWeight::Regular,
        SemanticColorRole::OnMedia,
        13.0 * style::LINE_BODY,
    );
    widget(drifting(look, ABOVE + 1))
        .visible(move || tip.with(|tip| !tip.text.is_empty()))
        .prop::<(f32, f32), Beside>(move || tip.with(|tip| tip.at))
        .children((widget(words.nowrap(true))
            .prop::<String, fields::text::value>(move || tip.with(|tip| tip.text.clone())),))
        .key("drop-tip")
        .into_any()
}

/// 一摞图，只有一张时大一些、微微转开。
fn pile_view(pile: Signal<DragPile>) -> AnyView {
    let cards = each(
        computed(move || {
            let total = pile.with(|pile| pile.looks.len());
            // 后画的盖住先画的，第一张最后画。
            (0..total)
                .rev()
                .map(|index| (index, total))
                .collect::<Vec<_>>()
        }),
        |place: &(usize, usize)| *place,
        move |(index, total)| pile_card(pile, index, total),
    );
    widget(drifting(Stack::column(0.0), ABOVE))
        .visible(move || pile.with(|pile| !pile.looks.is_empty()))
        .prop::<(f32, f32), Under>(move || pile.with(|pile| hold_point(pile)))
        .children((cards,))
        .key("drag-pile")
        .into_any()
}

/// 这一摞的左上角：指针捏在图的右下部分，字才不压在图中间。
fn hold_point(pile: &DragPile) -> (f32, f32) {
    let (width, height) = if pile.looks.len() == 1 {
        SINGLE_CARD
    } else {
        PILE_CARD
    };
    (pile.at.0 - width * 0.5, pile.at.1 - height * 0.8)
}

fn pile_card(pile: Signal<DragPile>, index: usize, total: usize) -> AnyView {
    let (width, height) = if total == 1 { SINGLE_CARD } else { PILE_CARD };
    // 最上面的一张最靠右下，底下的往左上错开。
    let depth = total - 1 - index;
    let degrees = if total == 1 {
        -3.0
    } else {
        (depth as f32 - 1.0) * 4.0
    };
    let picture = thumbnail_box(
        move || pile.with(|pile| pile.looks.get(index).cloned().unwrap_or_default()),
        width,
        height,
        RadiusTier::Lg,
        &format!("drag-{index}"),
    );
    let card = style::fixed(
        Stack::column(0.0).painter(Lifted),
        width + EDGE * 2.0,
        height + EDGE * 2.0,
    )
    .with_layout(|layout| {
        layout.position = PositionSpec::Absolute;
        tiers::pad_px(layout, EDGE, EDGE, EDGE);
        layout.offset_left = Some(LengthSpec::Px(depth as f32 * PILE_STEP.0));
        layout.offset_top = Some(LengthSpec::Px(depth as f32 * PILE_STEP.1));
        layout.transforms.transform = Some(turned(degrees));
    });
    widget(card)
        .children((picture,))
        .key(format!("drag-card-{index}"))
        .into_any()
}

/// 绕自己的中心转 `degrees` 度。
fn turned(degrees: f32) -> PaintTransform {
    let (sin, cos) = degrees.to_radians().sin_cos();
    PaintTransform {
        a: cos,
        b: sin,
        c: -sin,
        d: cos,
        ..PaintTransform::IDENTITY
    }
}

/// 拿起来的样子：一圈白边和投影，两个主题里都是白的。
#[derive(Clone, Copy, Debug, PartialEq)]
struct Lifted;

impl Painter for Lifted {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        let paint = BoxPaint::fill(SemanticColorRole::OnMedia).shadow(ElevationRole::Menu);
        let bounds = cx.bounds();
        cx.rounded_rect(bounds, Radius::Tier(RadiusTier::Lg), paint);
    }

    fn paint_key(&self) -> u64 {
        0x4c49_4654_4544
    }
}

/// 会插进去的地方：和卡片一样宽的一条强调色。
pub(super) fn line_view(line: Signal<DropLine>) -> AnyView {
    let bar = Stack::column(0.0)
        .surface(SemanticColorRole::Accent)
        .radius(RadiusTier::Xs)
        .with_layout(|layout| {
            layout.position = PositionSpec::Absolute;
            layout.z_index = Some(3);
            layout.pointer_events = Some(PointerEventsSpec::None);
            layout.height = Some(LengthSpec::Px(LINE));
        });
    widget(bar)
        .visible(move || line.with(|line| line.width > 0.0))
        .prop::<DropLine, LineAt>(line)
        .key("file-drop-line")
        .into_any()
}

fn offset(layout: &nana_ui_core::LayoutStyle) -> (Option<LengthSpec>, Option<LengthSpec>) {
    (layout.offset_left, layout.offset_top)
}

fn place(target: &mut Stack, (x, y): (f32, f32)) {
    let layout = Arc::make_mut(&mut target.node_style_mut().layout);
    layout.offset_left = Some(LengthSpec::Px(x));
    layout.offset_top = Some(LengthSpec::Px(y));
}

fn placed(target: &Stack, (x, y): (f32, f32)) -> bool {
    offset(&target.node_style().layout) == (Some(LengthSpec::Px(x)), Some(LengthSpec::Px(y)))
}

/// 在指针的右下方。
struct Beside;

impl FieldWrite<Stack, (f32, f32)> for Beside {
    const FIELD: &'static str = "Stack.style.layout.drop-tip";

    fn write(target: &mut Stack, (x, y): (f32, f32)) {
        place(target, (x + BESIDE, y + BESIDE));
    }

    fn differs(target: &Stack, (x, y): &(f32, f32)) -> bool {
        !placed(target, (x + BESIDE, y + BESIDE))
    }
}

/// 在指针底下。
struct Under;

impl FieldWrite<Stack, (f32, f32)> for Under {
    const FIELD: &'static str = "Stack.style.layout.drag-pile";

    fn write(target: &mut Stack, at: (f32, f32)) {
        place(target, at);
    }

    fn differs(target: &Stack, at: &(f32, f32)) -> bool {
        !placed(target, *at)
    }
}

/// 插入线的位置和宽。
struct LineAt;

impl FieldWrite<Stack, DropLine> for LineAt {
    const FIELD: &'static str = "Stack.style.layout.drop-line";

    fn write(target: &mut Stack, line: DropLine) {
        place(target, (line.left, line.top - LINE / 2.0));
        let layout = Arc::make_mut(&mut target.node_style_mut().layout);
        layout.width = Some(LengthSpec::Px(line.width));
    }

    fn differs(target: &Stack, line: &DropLine) -> bool {
        !placed(target, (line.left, line.top - LINE / 2.0))
            || target.node_style().layout.width != Some(LengthSpec::Px(line.width))
    }
}
