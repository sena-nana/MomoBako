//! 看图的舞台、缩放条、左右两个箭头和前后素材那一排。预览页和全屏共用。
//!
//! 图片按 [`StageLook::area`] 绝对定位在裁掉溢出的舞台里，放大只换尺寸和位置，不重新解码。滚轮、双击和
//! 小地图上的点按在 `image_view/input.rs` 里按节点的键认，拖动在这里接。

use nana_ui::icons_tabler::{CHEVRON_LEFT, CHEVRON_RIGHT, MINUS, PLUS};
use nana_ui::runtime::view::{AnyView, IntoView, Signal, dynamic, fields, signal, when, widget};
use nana_ui::runtime::{
    Activate, AlignSpec, BoxPaint, IconButton, IconGlyph, JustifySpec, LayoutBox, LengthSpec,
    ListItem, NodeStyle, PaintContext, Painter, PointerDragPhase, PointerDragged, RadiusTier,
    SemanticColorRole, SemanticPaint, SizeChanged, Stack, ViewContext,
};
use nana_ui_core::{
    ControlSize, CursorSpec, OverflowSpec, PaintColor, PointerEventsSpec, PositionSpec,
    SpacingStep, TextWeight,
};

use super::super::field_bind::StyleField;
use super::super::files_view::style::{self as files_style, ButtonLook};
use super::super::files_view::thumbnail_box;
use super::super::image_view::{
    CELL_GAP_STEP, CELL_WIDTH, ImageViewMessage, MAP, Neighbor, STAGE, SURFACE, StageLook,
    StripView, image_message, showing_image,
};
use super::super::plugin_ui::UiPlace;
use super::super::{ShellMessage, ShellViewModel, files::FilesMessage};
use crate::theme_map::tiers::{self, Edge};

/// 左右箭头的直径和图标；离舞台边 12。
const EDGE_SIZE: f32 = 40.0;
const EDGE_ICON: f32 = 18.0;
/// 缩放条和前后素材那一排的高度。
const BAR_HEIGHT: f32 = 48.0;
const STRIP_HEIGHT: f32 = 56.0;
/// 前后素材一格的高，和右下角小标的直径。
const CELL_HEIGHT: f32 = 48.0;
const BADGE: f32 = 18.0;
/// 百分比占的宽，数字变长变短时两边的按钮不动。
const PERCENT_WIDTH: f32 = 48.0;
/// 小地图和小标压在画面上，深浅主题都用固定的颜色。
const SHADE: [f32; 4] = [0.078, 0.086, 0.11, 0.5];
const BADGE_FILL: [f32; 4] = [0.078, 0.086, 0.11, 0.85];
const WHITE: [f32; 4] = [1.0, 1.0, 1.0, 1.0];

/// 看图的常驻信号。
#[derive(Clone, Copy)]
pub(in crate::shell) struct ImageSignals {
    pub look: Signal<StageLook>,
    pub strip: Signal<StripView>,
    /// 正在预览的是图片：缩放条和箭头露出来。
    pub image: Signal<bool>,
}

impl ImageSignals {
    /// `full` 是给全屏用的那一份。
    pub(in crate::shell) fn new(model: &ShellViewModel, full: bool) -> Self {
        Self {
            look: signal(StageLook::of(model, full)),
            strip: signal(StripView::of(model)),
            image: signal(on_stage(model)),
        }
    }

    pub(in crate::shell) fn write(&self, model: &ShellViewModel, full: bool) {
        self.look.try_set_if_changed(StageLook::of(model, full));
        self.strip.try_set_if_changed(StripView::of(model));
        self.image.try_set_if_changed(on_stage(model));
    }
}

/// 图片画在宿主的舞台上：插件自带预览界面时由它画，这里没有缩放条和箭头。
fn on_stage(model: &ShellViewModel) -> bool {
    showing_image(model) && model.plugin_ui.surface(&UiPlace::Preview).is_none()
}

/// 画一张图。舞台和小地图各画一次，参数是节点的键。
pub(in crate::shell) type Picture = std::sync::Arc<dyn Fn(&'static str) -> AnyView + Send + Sync>;

/// 舞台：能拖的画面，和右下角的小地图。
pub(in crate::shell) fn stage(look: Signal<StageLook>, full: bool, picture: Picture) -> AnyView {
    let image = widget(Stack::column(0.0).style(look.with_untracked(picture_style)))
        .prop::<NodeStyle, StyleField>(move || look.with(picture_style))
        .children((picture("inspect-image"),))
        .key("inspect-image-frame");
    let surface = widget(
        Stack::column(0.0)
            .hittable()
            .style(look.with_untracked(surface_style)),
    )
    .prop::<NodeStyle, StyleField>(move || look.with(surface_style))
    .children((image,))
    .key(SURFACE)
    .on_cx(drag(|dx, dy, _| ImageViewMessage::Pan { dx, dy }, look));
    // 预览页里垫一层底色，不透出预览框的光晕；全屏的底色在它自己的外框上。
    let frame = if full {
        fill()
    } else {
        fill().surface(SemanticColorRole::Background)
    };
    widget(frame)
        .children((surface, minimap(look, picture)))
        .key(STAGE)
        .on_cx(move |_, event: &SizeChanged, cx| {
            cx.dispatch_program_all(image_message(ImageViewMessage::StageSized {
                full,
                width: event.width,
                height: event.height,
            }));
        })
        .into_any()
}

/// 铺满父级、裁掉溢出的一块。
fn fill() -> Stack {
    Stack::fill_column(0.0)
        .min_width(LengthSpec::Px(0.0))
        .min_height(LengthSpec::Px(0.0))
        .with_layout(|layout| {
            layout.flex_basis = Some(LengthSpec::Px(0.0));
            layout.width = Some(LengthSpec::Fill);
            layout.position = PositionSpec::Relative;
            layout.overflow_x = OverflowSpec::Hidden;
            layout.overflow_y = OverflowSpec::Hidden;
        })
}

fn surface_style(look: &StageLook) -> NodeStyle {
    let draggable = look.draggable;
    fill()
        .with_layout(|layout| {
            layout.cursor = draggable.then_some(CursorSpec::Grab);
        })
        .node_style()
}

/// 图片的框：照算好的位置放；还不知道舞台多大时铺满，由画面自己按比例缩放。
fn picture_style(look: &StageLook) -> NodeStyle {
    let area = look.area;
    Stack::fill_column(0.0)
        .with_layout(|layout| {
            layout.position = PositionSpec::Absolute;
            let (x, y) = area.map_or((0.0, 0.0), |area| (area.x, area.y));
            layout.offset_left = Some(LengthSpec::Px(x));
            layout.offset_top = Some(LengthSpec::Px(y));
            let (width, height) = area.map_or(
                (LengthSpec::Percent(100.0), LengthSpec::Percent(100.0)),
                |area| (LengthSpec::Px(area.width), LengthSpec::Px(area.height)),
            );
            layout.width = Some(width);
            layout.height = Some(height);
            layout.pointer_events = Some(PointerEventsSpec::None);
        })
        .node_style()
}

/// 拖动换成一次次位移。NanaUI 报的是从按下点起的总位移，这里取两次之间的差。
fn drag(
    message: impl Fn(f32, f32, &StageLook) -> ImageViewMessage + 'static,
    look: Signal<StageLook>,
) -> impl FnMut(&mut Stack, &PointerDragged, &mut ViewContext<'_, Stack>) + 'static {
    let mut last = (0.0_f32, 0.0_f32);
    move |_, event, cx| match event.phase {
        PointerDragPhase::Started => last = (0.0, 0.0),
        PointerDragPhase::Moved | PointerDragPhase::Ended => {
            let (dx, dy) = (event.dx - last.0, event.dy - last.1);
            last = (event.dx, event.dy);
            if dx != 0.0 || dy != 0.0 {
                let message = look.with_untracked(|look| message(dx, dy, look));
                cx.dispatch_program_all(image_message(message));
            }
        }
        PointerDragPhase::Cancelled => {}
    }
}

/// 右下角的小地图：整张图，框外压暗。点哪里看哪里，按住能拖。
fn minimap(look: Signal<StageLook>, picture: Picture) -> AnyView {
    // 只在放大到看不全时才建，免得图片再编一遍。
    when(
        move || look.with(|look| look.map.is_some()),
        move || map_card(look, picture("image-map-picture")),
    )
    .into_any()
}

fn map_card(look: Signal<StageLook>, picture: AnyView) -> AnyView {
    let shade = move || look.with(|look| look.map.unwrap_or_default().1);
    let marker = widget(overlay_fill().painter(MapShade {
        seen: nana_ui::runtime::view::untrack(shade),
    }))
    .prop::<NodeStyle, StyleField>(move || {
        overlay_fill()
            .painter(MapShade { seen: shade() })
            .node_style()
    })
    .key("image-map-seen");
    let map = widget(
        Stack::column(0.0)
            .hittable()
            .style(look.with_untracked(map_style)),
    )
    .prop::<NodeStyle, StyleField>(move || look.with(map_style))
    .children((picture, marker))
    .key(MAP)
    .on_cx(drag(
        |dx, dy, look| {
            // 小地图上走一格，画面往反方向走放大以后的那么多。
            let ratio = match (look.map, look.area) {
                (Some((map, _)), Some(area)) if map[0] > 0.0 => area.width / map[0],
                _ => 0.0,
            };
            ImageViewMessage::Pan {
                dx: -dx * ratio,
                dy: -dy * ratio,
            }
        },
        look,
    ));
    // 外面一圈白边，在深色画面上也看得出边界。
    widget(
        Stack::column(0.0)
            .width(LengthSpec::Shrink)
            .radius(RadiusTier::Sm)
            .painter(tiers::Elevated::rounded(
                nana_ui_core::ElevationRole::Surface,
                RadiusTier::Sm,
            ))
            .with_layout(|layout| {
                layout.position = PositionSpec::Absolute;
                tiers::offset(layout, &[Edge::Right, Edge::Bottom], SpacingStep::Xxxl);
                tiers::padding_by(layout, &Edge::ALL, tiers::hairline_expr(2.0));
                layout.paint_colors.background = Some(PaintColor::srgb(WHITE));
            }),
    )
    .children((map,))
    .key("image-map-frame")
    .into_any()
}

fn map_style(look: &StageLook) -> NodeStyle {
    let size = look.map.unwrap_or_default().0;
    files_style::fixed(Stack::column(0.0), size[0], size[1])
        .with_layout(|layout| {
            layout.position = PositionSpec::Relative;
            layout.overflow_x = OverflowSpec::Hidden;
            layout.overflow_y = OverflowSpec::Hidden;
            layout.cursor = Some(CursorSpec::Pointer);
        })
        .node_style()
}

/// 盖在小地图上的一层，自己不接指针。
fn overlay_fill() -> Stack {
    Stack::column(0.0).with_layout(|layout| {
        layout.position = PositionSpec::Absolute;
        layout.offset_left = Some(LengthSpec::Px(0.0));
        layout.offset_top = Some(LengthSpec::Px(0.0));
        layout.width = Some(LengthSpec::Percent(100.0));
        layout.height = Some(LengthSpec::Percent(100.0));
        layout.pointer_events = Some(PointerEventsSpec::None);
    })
}

/// 小地图上看得到的那一块留亮、描白边，四周压暗。
struct MapShade {
    seen: super::super::image_view::Area,
}

impl Painter for MapShade {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        let [width, height] = cx.size();
        let seen = self.seen;
        if width <= 0.0 || height <= 0.0 || seen.width <= 0.0 || seen.height <= 0.0 {
            return;
        }
        let (right, bottom) = (seen.x + seen.width, seen.y + seen.height);
        let sides = [
            (0.0, 0.0, width, seen.y),
            (0.0, bottom, width, height - bottom),
            (0.0, seen.y, seen.x, seen.height),
            (right, seen.y, width - right, seen.height),
        ];
        for (x, y, width, height) in sides {
            if width > 0.0 && height > 0.0 {
                let rect = LayoutBox {
                    x,
                    y,
                    width,
                    height,
                };
                cx.rounded_rect(rect, 0.0, BoxPaint::fill(PaintColor::srgb(SHADE)));
            }
        }
        cx.rounded_rect(
            LayoutBox {
                x: seen.x,
                y: seen.y,
                width: seen.width,
                height: seen.height,
            },
            0.0,
            BoxPaint::default().border(PaintColor::srgb(WHITE), tiers::hairline_px() * 2.0),
        );
    }

    fn paint_key(&self) -> u64 {
        let seen = self.seen;
        [seen.x, seen.y, seen.width, seen.height]
            .iter()
            .fold(7, |key, side| {
                key.wrapping_mul(0x100_0000_01b3) ^ u64::from(side.to_bits())
            })
    }
}

/// 舞台左右边上的「上一项」「下一项」。没有前后素材时不画。
pub(in crate::shell) fn edges(signals: ImageSignals) -> (AnyView, AnyView) {
    let edge = |icon, label: &'static str, step: i32, side: Edge, key: &'static str| {
        let there = move || {
            signals
                .strip
                .with(|strip| if step < 0 { strip.previous } else { strip.next })
        };
        let place = move |stage: f32| {
            let mut button = IconButton::new(icon, label)
                .icon_size(EDGE_ICON)
                .with_tooltip(label)
                .colors_from_style();
            button.style.interaction.hovered = SemanticPaint {
                background: Some(SemanticColorRole::Hover),
                ..SemanticPaint::default()
            };
            button.style.set_shape(None);
            button.style.set_square(None);
            button.style.set_radius(Some(RadiusTier::Full));
            button.style.set_foreground(Some(SemanticColorRole::Text));
            button
                .style
                .set_background(Some(SemanticColorRole::Background));
            button.style.set_border(Some(SemanticColorRole::BorderSoft));
            let layout = std::sync::Arc::make_mut(&mut button.style.layout);
            tiers::border(layout, 1);
            for side in [
                &mut layout.width,
                &mut layout.height,
                &mut layout.min_width,
                &mut layout.min_height,
            ] {
                *side = Some(LengthSpec::Px(EDGE_SIZE));
            }
            layout.position = PositionSpec::Absolute;
            layout.offset_top = Some(LengthSpec::Px(((stage - EDGE_SIZE) / 2.0).max(0.0)));
            tiers::offset(layout, &[side], SpacingStep::Xl);
            button
        };
        let height = move || signals.look.with(|look| look.stage[1]);
        widget(place(nana_ui::runtime::view::untrack(height)))
            .prop::<NodeStyle, StyleField>(move || place(height()).style)
            .visible(move || signals.image.get() && height() > 0.0 && there())
            .key(key)
            .on_cx(move |_, _: &Activate, cx| {
                cx.dispatch_program_all(image_message(ImageViewMessage::Step(step)));
            })
            .into_any()
    };
    (
        edge(CHEVRON_LEFT, "上一项", -1, Edge::Left, "image-previous"),
        edge(CHEVRON_RIGHT, "下一项", 1, Edge::Right, "image-next"),
    )
}

/// 舞台底部一行：第几项在左，缩放在中间。
pub(super) fn zoom_bar(signals: ImageSignals) -> AnyView {
    let side = || {
        Stack::row(0.0)
            .grow(1.0)
            .shrink(1.0)
            .min_width(LengthSpec::Px(0.0))
            .with_layout(|layout| layout.flex_basis = Some(LengthSpec::Px(0.0)))
    };
    let frame = Stack::bar(0.0)
        .align(AlignSpec::Center)
        .width(LengthSpec::Fill)
        .height(LengthSpec::Px(BAR_HEIGHT))
        .grow(0.0)
        .shrink(0.0)
        .with_layout(|layout| tiers::padding(layout, &Edge::X, SpacingStep::Xxl));
    let line = widget(
        Stack::column(0.0)
            .width(LengthSpec::Fill)
            .height(LengthSpec::Px(tiers::hairline_px()))
            .grow(0.0)
            .shrink(0.0)
            .surface(SemanticColorRole::BorderSoft),
    );
    let bar = widget(frame).children((
        widget(side()).children((position(signals.strip),)),
        zoom_controls(signals.look),
        widget(side()),
    ));
    widget(
        Stack::column(0.0)
            .width(LengthSpec::Fill)
            .grow(0.0)
            .shrink(0.0),
    )
    .visible(move || signals.image.get())
    .children((line, bar))
    .key("image-zoom-bar")
    .into_any()
}

/// 「5 / 128」。
pub(in crate::shell) fn position(strip: Signal<StripView>) -> AnyView {
    widget(files_style::small_muted("").nowrap(true))
        .prop::<String, fields::text::value>(move || strip.with(|strip| strip.position.clone()))
        .key("image-position")
        .into_any()
}

/// 缩小、百分比、放大，和「适合窗口」「原始大小」。
pub(in crate::shell) fn zoom_controls(look: Signal<StageLook>) -> AnyView {
    let step = |icon, label: &'static str, enlarge: bool, key: &'static str| {
        let disabled = move || {
            look.with(|look| {
                !if enlarge {
                    look.can_enlarge
                } else {
                    look.can_shrink
                }
            })
        };
        widget(
            IconButton::new(icon, label)
                .size(ControlSize::Medium)
                .with_tooltip(label),
        )
        .prop::<bool, fields::icon_button::disabled>(disabled)
        .key(key)
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(image_message(if enlarge {
                ImageViewMessage::Enlarge
            } else {
                ImageViewMessage::Shrink
            }));
        })
        .into_any()
    };
    let percent = widget(
        files_style::text(
            "",
            13.0,
            TextWeight::Regular,
            SemanticColorRole::Text,
            13.0 * files_style::LINE_BODY,
        )
        .nowrap(true),
    )
    .prop::<String, fields::text::value>(move || {
        look.with(|look| {
            look.percent
                .map_or(String::new(), |value| format!("{value}%"))
        })
    })
    .key("image-percent");
    let percent = widget(
        Stack::row(0.0)
            .width(LengthSpec::Px(PERCENT_WIDTH))
            .justify(JustifySpec::Center)
            .grow(0.0)
            .shrink(0.0),
    )
    .children((percent,));
    let rule = widget(
        files_style::fixed(Stack::column(0.0), tiers::hairline_px(), 18.0)
            .surface(SemanticColorRole::BorderSoft)
            .with_layout(|layout| tiers::margin(layout, &Edge::X, SpacingStep::Md)),
    );
    widget(
        files_style::row(SpacingStep::Xs)
            .align(AlignSpec::Center)
            .grow(0.0)
            .shrink(0.0),
    )
    .children((
        step(MINUS, "缩小", false, "image-shrink"),
        percent,
        step(PLUS, "放大", true, "image-enlarge"),
        rule,
        size_button(
            look,
            "适合窗口",
            |look| look.fits,
            ImageViewMessage::Fit,
            "image-fit",
        ),
        size_button(
            look,
            "原始大小",
            |look| look.actual,
            ImageViewMessage::Actual,
            "image-actual",
        ),
    ))
    .key("image-zoom")
    .into_any()
}

/// 「适合窗口」「原始大小」：现在用的那个铺弱强调底。
fn size_button(
    look: Signal<StageLook>,
    label: &'static str,
    chosen: fn(&StageLook) -> bool,
    message: ImageViewMessage,
    key: &'static str,
) -> AnyView {
    let button = move |chosen: bool| {
        let look = if chosen {
            ButtonLook {
                foreground: SemanticColorRole::AccentOnSoft,
                background: Some(SemanticColorRole::AccentSoft),
                hover: Some(SemanticColorRole::AccentSoftHover),
                height: files_style::TOOLBAR_INNER,
                ..ButtonLook::TOOLBAR
            }
        } else {
            ButtonLook {
                height: files_style::TOOLBAR_INNER,
                ..ButtonLook::TOOLBAR
            }
        };
        files_style::styled_button(label, None, look)
    };
    widget(button(look.with_untracked(chosen)))
        .prop::<NodeStyle, StyleField>(move || button(look.with(chosen)).style)
        .key(key)
        .on_cx(move |_, _: &Activate, cx| cx.dispatch_program_all(image_message(message)))
        .into_any()
}

/// 前后素材那一排，跟着预览框的宽放得下几格放几格。
pub(super) fn neighbor_strip(strip: Signal<StripView>) -> AnyView {
    widget(
        Stack::row(0.0)
            .align(AlignSpec::Center)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .height(LengthSpec::Px(STRIP_HEIGHT))
            .grow(0.0)
            .shrink(0.0)
            .with_layout(|layout| {
                layout.overflow_x = OverflowSpec::Hidden;
                layout.overflow_y = OverflowSpec::Hidden;
                tiers::padding(layout, &Edge::X, SpacingStep::Xs);
            }),
    )
    // 只有这一个素材时没有可切的。
    .visible(move || strip.with(|strip| strip.previous || strip.next))
    .children((neighbors(strip),))
    .key("image-neighbors")
    .on_cx(|_, event: &SizeChanged, cx| {
        cx.dispatch_program_all(image_message(ImageViewMessage::StripSized(
            event.width - tiers::space_px(SpacingStep::Xs) * 2.0,
        )));
    })
    .into_any()
}

/// 一格一格的缩略图。
pub(in crate::shell) fn neighbors(strip: Signal<StripView>) -> AnyView {
    let items = nana_ui::runtime::view::computed(move || strip.with(|strip| strip.items.clone()));
    dynamic(items, |items: &Vec<Neighbor>| {
        widget(
            files_style::row(CELL_GAP_STEP)
                .align(AlignSpec::Center)
                .grow(0.0)
                .shrink(0.0),
        )
        .children(items.iter().map(cell).collect::<Vec<_>>())
        .key("image-neighbor-cells")
        .into_any()
    })
    .into_any()
}

fn cell(item: &Neighbor) -> AnyView {
    let key = files_style::key_part(&item.path);
    let look = item.look.clone();
    let picture = thumbnail_box(
        move || look.clone(),
        CELL_WIDTH,
        CELL_HEIGHT,
        RadiusTier::Sm,
        &format!("neighbor-{key}"),
    );
    let badge = item.badge.map(|badge| {
        widget(
            files_style::fixed(Stack::column(0.0), BADGE, BADGE)
                .align(AlignSpec::Center)
                .justify(JustifySpec::Center)
                .radius(RadiusTier::Full)
                .with_layout(|layout| {
                    layout.position = PositionSpec::Absolute;
                    tiers::offset(layout, &[Edge::Right, Edge::Bottom], SpacingStep::Xxs);
                    layout.paint_colors.background = Some(PaintColor::srgb(BADGE_FILL));
                    layout.pointer_events = Some(PointerEventsSpec::None);
                }),
        )
        .children((widget(
            IconGlyph::new(badge.icon())
                .size(11.0)
                .role(SemanticColorRole::OnMedia),
        ),))
        .key(format!("image-neighbor-badge-{key}"))
        .into_any()
    });
    let current = item.current;
    let mut entry = ListItem::new(String::new())
        .accessible_name(item.name.clone())
        .selected(current);
    entry.style = files_style::fixed(Stack::column(0.0), CELL_WIDTH, CELL_HEIGHT)
        .radius(RadiusTier::Sm)
        .painter(CurrentRing { current })
        .node_style();
    let path = item.path.clone();
    widget(entry)
        .content(
            widget(
                files_style::fixed(Stack::column(0.0), CELL_WIDTH, CELL_HEIGHT)
                    .with_layout(|layout| layout.position = PositionSpec::Relative),
            )
            .children((picture, badge)),
        )
        .key(format!("image-neighbor-{key}"))
        .on_cx(move |_, _: &Activate, cx| {
            if !current {
                cx.dispatch_program_all(ShellMessage::Files(FilesMessage::OpenRow(path.clone())));
            }
        })
        .into_any()
}

/// 当前那一格外面隔 2px 描一圈强调色；别的只在键盘焦点时描。
struct CurrentRing {
    current: bool,
}

impl Painter for CurrentRing {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        cx.draw_default();
        if !self.current && !cx.state().focused {
            return;
        }
        let bounds = cx.bounds();
        let width = tiers::hairline_px() * 2.0;
        let outset = width * 2.0;
        let radius = cx.radius(RadiusTier::Sm) + outset;
        cx.rounded_rect(
            LayoutBox {
                x: bounds.x - outset,
                y: bounds.y - outset,
                width: bounds.width + outset * 2.0,
                height: bounds.height + outset * 2.0,
            },
            radius,
            BoxPaint::default().border(SemanticColorRole::Accent, width),
        );
    }

    fn paint_key(&self) -> u64 {
        11 + u64::from(self.current)
    }
}
