//! 看图的舞台、百分比，和前后素材。
//!
//! 预览页里前后两张从正文两边露出一截（[`peeks`]），图下面写第几项，图的右下角压着百分比，点开选大小
//! （[`zoom_chip`]）。全屏的左右箭头、缩放和前后素材那一排也在这里，画在 `image_view/full.rs` 的浮条上。
//!
//! 图片按 [`StageLook::area`] 绝对定位在裁掉溢出的舞台里，放大只换尺寸和位置，不重新解码。滚轮、双击和
//! 小地图上的点按在 `image_view/input.rs` 里按节点的键认，拖动在这里接。

use nana_ui::icons_tabler::{
    ASPECT_RATIO, CHEVRON_LEFT, CHEVRON_RIGHT, MINUS, PLUS, RELATION_ONE_TO_ONE,
};
use nana_ui::runtime::view::{
    AnyView, El, IntoView, Signal, computed, dynamic, fields, signal, untrack, when, widget,
};
use nana_ui::runtime::{
    ActionMenu, ActionMenuItem, Activate, AlignSpec, Divider, IconButton, IconGlyph, JustifySpec,
    LengthSpec, ListItem, NodeStyle, PointerDragPhase, PointerDragged, PopoverAlignment,
    PopoverPlacement, RadiusTier, SemanticColorRole, SemanticPaint, SizeChanged, Stack,
    ViewContext,
};
use nana_ui_core::{
    ControlSize, CursorSpec, OverflowSpec, PointerEventsSpec, PositionSpec, SpacingStep, TextWeight,
};

use super::super::design_page::{BoardsView, over_boards};
use super::super::field_bind::StyleField;
use super::super::files_view::style::{self as files_style, ButtonLook};
use super::super::files_view::{ItemChecked, thumbnail_box};
use super::super::group_list::GroupSignals;
use super::super::hot;
use super::super::image_view::{
    Badge, CELL_GAP_STEP, CELL_WIDTH, ImageViewMessage, MAP, Neighbor, PAGE_INSET, PEEK, STAGE,
    SURFACE, StageLook, StripView, controls_visible, image_message, showing_image,
};
use super::super::launch_page::{LaunchMessage, launch_message};
use super::super::motion::{MotionLook, on_picture};
use super::super::plugin_ui::UiPlace;
use super::super::{ShellMessage, ShellViewModel, files::FilesMessage};
use crate::theme_map::tiers::{self, Edge};

mod paint;

pub(in crate::shell) use paint::CurrentRing;
use paint::MapShade;

/// 左右箭头的直径和图标；离舞台边 12。
const EDGE_SIZE: f32 = 40.0;
const EDGE_ICON: f32 = 18.0;
/// 百分比离图片右边多远、压在图片下沿里多少，和它至少离舞台底边多远。
const CHIP_INSET: f32 = 12.0;
const CHIP_OVERLAP: f32 = 10.0;
const CHIP_FLOOR: f32 = 20.0;
/// 设计稿铺开时，百分比离舞台右边和底边多远。
const CHIP_CORNER: f32 = 24.0;
/// 点开百分比的菜单宽。
const CHIP_MENU: f32 = 160.0;
/// 第几项离正文底边多远。
const POSITION_BOTTOM: f32 = 22.0;
/// 露出来的前后素材有多淡。
const PEEK_OPACITY: f32 = 0.5;
/// 前后素材一格的高，和右下角小标的直径。
const CELL_HEIGHT: f32 = 48.0;
const BADGE: f32 = 18.0;
/// 百分比占的宽，数字变长变短时两边的按钮不动。
const PERCENT_WIDTH: f32 = 48.0;

/// 看图的常驻信号。
#[derive(Clone, Copy)]
pub(in crate::shell) struct ImageSignals {
    pub look: Signal<StageLook>,
    pub strip: Signal<StripView>,
    /// 正在预览的是图片：铺满正文，露出百分比和箭头。
    pub image: Signal<bool>,
    /// 设计稿铺开的画板。
    pub boards: Signal<BoardsView>,
    /// 动图放到第几帧；不是动图时没有。
    pub motion: Signal<Option<MotionLook>>,
    /// 动图的控制露着。
    pub controls: Signal<bool>,
}

impl ImageSignals {
    /// `full` 是给全屏用的那一份。
    pub(in crate::shell) fn new(model: &ShellViewModel, full: bool) -> Self {
        Self {
            look: signal(StageLook::of(model, full)),
            strip: signal(StripView::of(model)),
            image: signal(on_stage(model, full)),
            boards: signal(BoardsView::project(model)),
            motion: signal(model.motion.look()),
            controls: signal(controls_visible(model)),
        }
    }

    /// 挂载时换上逐帧更新的帧号：动图换帧时不整体同步，只写热信号。
    pub(in crate::shell) fn live(mut self) -> Self {
        if let Some(motion) = hot::current(|hot| hot.motion) {
            self.motion = motion;
        }
        self
    }

    pub(in crate::shell) fn write(&self, model: &ShellViewModel, full: bool) {
        self.look.try_set_if_changed(StageLook::of(model, full));
        self.strip.try_set_if_changed(StripView::of(model));
        self.image.try_set_if_changed(on_stage(model, full));
        self.boards.try_set_if_changed(BoardsView::project(model));
        self.motion.try_set_if_changed(model.motion.look());
        self.controls.try_set_if_changed(controls_visible(model));
    }
}

/// 图片画在宿主的舞台上：插件自带预览界面时预览页由它画，没有百分比和箭头；全屏总是宿主画。
fn on_stage(model: &ShellViewModel, full: bool) -> bool {
    showing_image(model) && (full || model.plugin_ui.surface(&UiPlace::Preview).is_none())
}

/// 画一张图。舞台和小地图各画一次，参数是节点的键。
pub(in crate::shell) type Picture = std::sync::Arc<dyn Fn(&'static str) -> AnyView + Send + Sync>;

/// 舞台：能拖的画面，和右下角的小地图。
pub(in crate::shell) fn stage(signals: ImageSignals, full: bool, picture: Picture) -> AnyView {
    let look = signals.look;
    let picture = over_boards(signals.boards, picture);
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
    .on_cx(drag(|dx, dy| {
        Some(image_message(ImageViewMessage::Pan { dx, dy }))
    }));
    // 全屏时动图的控制在底部的浮条里。
    let controls = (!full).then(|| on_picture(signals.motion, look, signals.controls));
    widget(fill())
        .children((surface, controls, minimap(look, picture)))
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
pub(in crate::shell) fn drag(
    message: impl Fn(f32, f32) -> Option<ShellMessage> + 'static,
) -> impl FnMut(&mut Stack, &PointerDragged, &mut ViewContext<'_, Stack>) + 'static {
    let mut last = (0.0_f32, 0.0_f32);
    move |_, event, cx| match event.phase {
        PointerDragPhase::Started => last = (0.0, 0.0),
        PointerDragPhase::Moved | PointerDragPhase::Ended => {
            let (dx, dy) = (event.dx - last.0, event.dy - last.1);
            last = (event.dx, event.dy);
            let moved = dx != 0.0 || dy != 0.0;
            if let Some(message) = moved.then(|| message(dx, dy)).flatten() {
                cx.dispatch_program_all(message);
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
    .on_cx(drag(move |dx, dy| {
        // 小地图上走一格，画面往反方向走放大以后的那么多。
        let ratio = look.with_untracked(|look| match (look.map, look.area) {
            (Some((map, _)), Some(area)) if map[0] > 0.0 => area.width / map[0],
            _ => 0.0,
        });
        Some(image_message(ImageViewMessage::Pan {
            dx: -dx * ratio,
            dy: -dy * ratio,
        }))
    }));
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
                tiers::offset(layout, &[Edge::Right], SpacingStep::Xxxl);
                // 下面是贴着舞台底边的百分比。
                layout.offset_bottom = Some(LengthSpec::Px(MAP_BOTTOM));
                tiers::padding_by(layout, &Edge::ALL, tiers::hairline_expr(2.0));
                layout.paint_colors.background = Some(paint::WHITE);
            }),
    )
    .children((map,))
    .key("image-map-frame")
    .into_any()
}

/// 小地图离舞台底边多远。
const MAP_BOTTOM: f32 = CHIP_FLOOR + tiers::control_px(ControlSize::Medium) + CHIP_INSET;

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

/// 全屏时左右边上的「上一项」「下一项」。没有前后素材时不画。
pub(in crate::shell) fn edges(signals: ImageSignals) -> (AnyView, AnyView) {
    let edge = |icon, label: &'static str, step: i32, side: Edge, key: &'static str| {
        let there = move || {
            signals.strip.with(|strip| {
                if step < 0 {
                    strip.previous.is_some()
                } else {
                    strip.next.is_some()
                }
            })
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

/// 图片右下角的百分比，一半压在图上，点开选「适合窗口」「原始大小」「放大」「缩小」。图片比舞台大时
/// 停在舞台右下角。
pub(super) fn zoom_chip(signals: ImageSignals) -> AnyView {
    let look = signals.look;
    let percent = move || {
        look.with(|look| {
            look.percent
                .map_or(String::new(), |value| format!("{value}%"))
        })
    };
    let mut menu = ActionMenu::new()
        .trigger("缩放")
        .bare_trigger(true)
        .width(CHIP_MENU)
        .trigger_style(chip_style());
    menu.popover.placement = PopoverPlacement::Top;
    menu.popover.alignment = PopoverAlignment::End;
    let label = widget(
        files_style::text(
            "",
            13.0,
            TextWeight::Regular,
            SemanticColorRole::OnMedia,
            13.0 * files_style::LINE_BODY,
        )
        .nowrap(true),
    )
    .prop::<String, fields::text::value>(percent)
    .key("image-percent");
    let label = widget(Stack::row(0.0).align(AlignSpec::Center)).children((label,));
    let menu = widget(menu)
        .trigger(label.into_any())
        .children((
            size_item("适合窗口", look, |look| look.fits, ImageViewMessage::Fit)
                .key("image-chip-fit"),
            size_item(
                "原始大小",
                look,
                |look| look.actual,
                ImageViewMessage::Actual,
            )
            .key("image-chip-actual"),
            widget(Divider::horizontal()),
            step_item(
                "放大",
                look,
                |look| look.can_enlarge,
                ImageViewMessage::Enlarge,
            )
            .key("image-chip-enlarge"),
            step_item(
                "缩小",
                look,
                |look| look.can_shrink,
                ImageViewMessage::Shrink,
            )
            .key("image-chip-shrink"),
        ))
        .key("image-chip");
    let place = move || look.with(|look| chip_place(look, signals.image.get()));
    widget(Stack::column(0.0).style(untrack(place)))
        .prop::<NodeStyle, StyleField>(place)
        .children((menu,))
        .key("image-chip-place")
        .into_any()
}

fn size_item(
    label: &'static str,
    look: Signal<StageLook>,
    chosen: fn(&StageLook) -> bool,
    message: ImageViewMessage,
) -> El<ActionMenuItem> {
    widget(ActionMenuItem::new(label))
        .prop::<bool, ItemChecked>(move || look.with(chosen))
        .on_cx(move |_, _: &Activate, cx| cx.dispatch_program_all(image_message(message)))
}

fn step_item(
    label: &'static str,
    look: Signal<StageLook>,
    enabled: fn(&StageLook) -> bool,
    message: ImageViewMessage,
) -> El<ActionMenuItem> {
    widget(ActionMenuItem::new(label))
        .prop::<bool, fields::action_menu_item::disabled>(move || !look.with(enabled))
        .on_cx(move |_, _: &Activate, cx| cx.dispatch_program_all(image_message(message)))
}

/// 深色小片，深浅主题一样。
fn chip_style() -> NodeStyle {
    let look = ButtonLook {
        height: files_style::Height::Control(ControlSize::Medium),
        padding_x: files_style::Inset::Step(SpacingStep::Xl),
        foreground: SemanticColorRole::OnMedia,
        hover: None,
        radius: RadiusTier::Full,
        ..ButtonLook::TOOLBAR
    };
    let mut style = files_style::styled_button("", None, look).style;
    std::sync::Arc::make_mut(&mut style.layout)
        .paint_colors
        .background = Some(paint::BADGE_FILL);
    style
}

/// 百分比放在哪：右边离图片右边一点，上沿压进图片下沿；都不超出舞台。不是图片、还不知道百分比时不画。
fn chip_place(look: &StageLook, image: bool) -> NodeStyle {
    let area = look.area.unwrap_or_default();
    let [width, height] = look.stage;
    let right = width - (area.x + area.width).min(width) + CHIP_INSET;
    let below = height - (area.y + area.height).min(height);
    let chip = tiers::control_px(ControlSize::Medium);
    let bottom = (below + CHIP_OVERLAP - chip).max(CHIP_FLOOR);
    let (right, bottom) = if look.spread {
        (CHIP_CORNER, CHIP_CORNER)
    } else {
        (right, bottom)
    };
    Stack::column(0.0)
        .with_layout(|layout| {
            layout.position = PositionSpec::Absolute;
            layout.offset_right = Some(LengthSpec::Px(right));
            layout.offset_bottom = Some(LengthSpec::Px(bottom));
            layout.width = Some(LengthSpec::Shrink);
            layout.z_index = Some(2);
            layout.hidden = !image || look.area.is_none() || look.percent.is_none();
        })
        .node_style()
}

/// 预览页两边露出来的前一张和后一张，点一下就换过去。图片放大到盖住两边时、有同组列表时不画。
pub(super) fn peeks(signals: ImageSignals, group: GroupSignals) -> (AnyView, AnyView) {
    let clear = move || {
        !group.shown()
            && signals.look.with(|look| match look.area {
                Some(area) if signals.image.get() => area.x >= PEEK,
                _ => true,
            })
    };
    let side = |left: bool| {
        let item = computed(move || {
            signals.strip.with(|strip| {
                let item = if left { &strip.previous } else { &strip.next };
                item.clone()
                    .filter(|_| strip.peek > 0.0)
                    .map(|item| (item, strip.peek))
            })
        });
        let place = Stack::column(0.0)
            .width(LengthSpec::Px(PEEK))
            .justify(JustifySpec::Center)
            .with_layout(|layout| {
                layout.position = PositionSpec::Absolute;
                let edge = if left {
                    &mut layout.offset_left
                } else {
                    &mut layout.offset_right
                };
                *edge = Some(LengthSpec::Px(0.0));
                layout.offset_top = Some(LengthSpec::Px(PAGE_INSET.top));
                layout.offset_bottom = Some(LengthSpec::Px(PAGE_INSET.bottom));
            });
        widget(place)
            .visible(clear)
            .children((dynamic(item, move |item: &Option<(Neighbor, f32)>| {
                item.as_ref()
                    .map_or_else(|| ().into_any(), |(item, height)| peek(item, *height, left))
            }),))
            .key(if left { "image-previous" } else { "image-next" })
            .into_any()
    };
    (side(true), side(false))
}

/// 露出来的一截。有缩略图时画整张的靠里那一条，没有时在露出来的宽里画类型图标。
fn peek(item: &Neighbor, height: f32, left: bool) -> AnyView {
    let look = item.look.clone();
    let width = if look.texture.is_some() {
        (height * look.aspect).max(PEEK)
    } else {
        PEEK
    };
    let picture = thumbnail_box(
        move || look.clone(),
        width,
        height,
        RadiusTier::Lg,
        if left { "peek-previous" } else { "peek-next" },
    );
    let picture = widget(Stack::column(0.0).with_layout(|layout| {
        layout.position = PositionSpec::Absolute;
        layout.offset_top = Some(LengthSpec::Px(0.0));
        let edge = if left {
            &mut layout.offset_right
        } else {
            &mut layout.offset_left
        };
        *edge = Some(LengthSpec::Px(0.0));
        layout.opacity = Some(PEEK_OPACITY);
    }))
    .children((picture,));
    let label = if left { "上一项" } else { "下一项" };
    let mut entry = ListItem::new(String::new()).accessible_name(format!("{label}，{}", item.name));
    entry.style = files_style::fixed(Stack::column(0.0), PEEK, height)
        .painter(CurrentRing { current: false })
        .with_layout(|layout| {
            layout.position = PositionSpec::Relative;
            layout.overflow_x = OverflowSpec::Hidden;
            layout.overflow_y = OverflowSpec::Hidden;
            layout.cursor = Some(CursorSpec::Pointer);
        })
        .node_style();
    let step = if left { -1 } else { 1 };
    widget(entry)
        .content(
            widget(
                files_style::fixed(Stack::column(0.0), PEEK, height)
                    .with_layout(|layout| layout.position = PositionSpec::Relative),
            )
            .children((picture, item.badge.map(badge))),
        )
        .key(if left {
            "image-peek-previous"
        } else {
            "image-peek-next"
        })
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(image_message(ImageViewMessage::Step(step)));
        })
        .into_any()
}

/// 正文底下居中的「5 / 128」。图片盖到那里时、有同组列表时不写。
pub(super) fn page_position(signals: ImageSignals, group: GroupSignals) -> AnyView {
    let clear = move || {
        !group.shown()
            && signals.look.with(|look| match look.area {
                Some(area) if signals.image.get() => {
                    area.y + area.height <= look.stage[1] - PAGE_INSET.bottom + 1.0
                }
                _ => true,
            })
    };
    widget(
        Stack::row(0.0)
            .justify(JustifySpec::Center)
            .with_layout(|layout| {
                layout.position = PositionSpec::Absolute;
                layout.offset_left = Some(LengthSpec::Px(0.0));
                layout.width = Some(LengthSpec::Percent(100.0));
                layout.offset_bottom = Some(LengthSpec::Px(POSITION_BOTTOM));
                layout.pointer_events = Some(PointerEventsSpec::None);
            }),
    )
    .visible(clear)
    .children((position(signals.strip),))
    .key("image-page-position")
    .into_any()
}

/// 「5 / 128」。
pub(in crate::shell) fn position(strip: Signal<StripView>) -> AnyView {
    widget(files_style::small_muted("").nowrap(true))
        .prop::<String, fields::text::value>(move || strip.with(|strip| strip.position.clone()))
        .key("image-position")
        .into_any()
}

/// 浮条里隔开两组控件的短竖线。
pub(in crate::shell) fn rule() -> AnyView {
    widget(
        files_style::fixed(Stack::column(0.0), tiers::hairline_px(), 18.0)
            .surface(SemanticColorRole::BorderSoft)
            .with_layout(|layout| tiers::margin(layout, &Edge::X, SpacingStep::Md)),
    )
    .into_any()
}

/// 全屏时的缩小、百分比、放大，和「适合窗口」「原始大小」。`narrow` 时后两个只剩图标。
pub(in crate::shell) fn zoom_controls(
    look: Signal<StageLook>,
    narrow: impl Fn() -> bool + Copy + Send + 'static,
) -> AnyView {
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
        rule(),
        size_button(look, narrow, &FIT),
        size_button(look, narrow, &ACTUAL),
    ))
    .key("image-zoom")
    .into_any()
}

/// 换一种大小的按钮。
struct SizeChoice {
    label: &'static str,
    icon: nana_ui::Icon,
    chosen: fn(&StageLook) -> bool,
    message: ImageViewMessage,
    key: &'static str,
}

const FIT: SizeChoice = SizeChoice {
    label: "适合窗口",
    icon: ASPECT_RATIO,
    chosen: |look| look.fits,
    message: ImageViewMessage::Fit,
    key: "image-fit",
};
const ACTUAL: SizeChoice = SizeChoice {
    label: "原始大小",
    icon: RELATION_ONE_TO_ONE,
    chosen: |look| look.actual,
    message: ImageViewMessage::Actual,
    key: "image-actual",
};

/// 「适合窗口」「原始大小」：现在用的那个铺弱强调底。`narrow` 时换成图标，名字写在悬停提示里。
fn size_button(
    look: Signal<StageLook>,
    narrow: impl Fn() -> bool + Copy + Send + 'static,
    choice: &'static SizeChoice,
) -> AnyView {
    let chosen = choice.chosen;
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
        files_style::styled_button(choice.label, None, look)
    };
    let narrow = computed(narrow);
    when(
        move || narrow.get(),
        move || {
            widget(
                IconButton::new(choice.icon, choice.label)
                    .size(ControlSize::Medium)
                    .with_tooltip(choice.label),
            )
            .prop::<bool, fields::icon_button::selected>(move || look.with(chosen))
            .key(format!("{}-icon", choice.key))
            .on_cx(|_, _: &Activate, cx| cx.dispatch_program_all(image_message(choice.message)))
        },
    )
    .otherwise(move || {
        widget(button(look.with_untracked(chosen)))
            .prop::<NodeStyle, StyleField>(move || button(look.with(chosen)).style)
            .key(choice.key)
            .on_cx(|_, _: &Activate, cx| cx.dispatch_program_all(image_message(choice.message)))
    })
    .into_any()
}

/// 全屏时一格一格的缩略图。
pub(in crate::shell) fn neighbors(strip: Signal<StripView>) -> AnyView {
    let items = computed(move || strip.with(|strip| strip.items.clone()));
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
    let badge = item.badge.map(badge);
    let current = item.current;
    let mut entry = ListItem::new(String::new())
        .accessible_name(item.name.clone())
        .selected(current);
    entry.style = files_style::fixed(Stack::column(0.0), CELL_WIDTH, CELL_HEIGHT)
        .radius(RadiusTier::Sm)
        .painter(CurrentRing { current })
        .node_style();
    let (path, inner) = (item.path.clone(), item.inner);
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
                cx.dispatch_program_all(match inner {
                    true => launch_message(LaunchMessage::Stage(path.clone())),
                    false => ShellMessage::Files(FilesMessage::OpenRow(path.clone())),
                });
            }
        })
        .into_any()
}

/// 缩略图右下角写明不是图片的小标。
fn badge(badge: Badge) -> AnyView {
    widget(
        files_style::fixed(Stack::column(0.0), BADGE, BADGE)
            .align(AlignSpec::Center)
            .justify(JustifySpec::Center)
            .radius(RadiusTier::Full)
            .with_layout(|layout| {
                layout.position = PositionSpec::Absolute;
                tiers::offset(layout, &[Edge::Right, Edge::Bottom], SpacingStep::Xxs);
                layout.paint_colors.background = Some(paint::BADGE_FILL);
                layout.pointer_events = Some(PointerEventsSpec::None);
            }),
    )
    .children((widget(
        IconGlyph::new(badge.icon())
            .size(11.0)
            .role(SemanticColorRole::OnMedia),
    ),))
    .into_any()
}
