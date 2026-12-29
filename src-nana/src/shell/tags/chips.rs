//! 一组一行的标签片：前面是组名，点组名改这一组；点标签片在右边说它用在哪，拖到组名上换组，拖到另一个标签上并过去。

use std::sync::Arc;

use nana_ui::runtime::view::{
    AnyView, IntoView, computed, css, each, fields, node_ref, untrack, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, BoxPaint, LayoutBox, LengthSpec, ListItem, NodeStyle, PaintContext,
    Painter, PointerDragged, Radius, RadiusTier, SemanticColorRole, SemanticPaint, Stack,
};
use nana_ui_core::{ControlSize, SpacingStep, TextWeight};

use super::super::ShellViewModel;
use super::super::field_bind::StyleField;
use super::super::files_view::style::{self, key_part};
use super::super::finder_view::plain_dot;
use super::super::inspect_search_view::swatch_color;
use super::change::{self, Left, Standing};
use super::drag::{self, DragSample, Spot};
use super::page::{self, TagsSignals, anchored, editing};
use super::picks;
use super::{TagField, TagsMessage, tags_message};
use crate::theme_map::tiers;

/// 标签片和组名一样高，和大按钮同档。
const CHIP_HEIGHT: ControlSize = ControlSize::Large;
/// 组名一列多宽，色点多大。画板给的尺寸，主题没有对应的档。
const GROUP_WIDTH: f32 = 72.0;
const DOT: f32 = 8.0;
/// 选中的标签片外面一圈有多粗。
const RING: f32 = 2.0;
/// 正拖着的、正要并掉的，和没改完的旧名字有多淡。
const LEAVING: f32 = 0.35;
const UNFINISHED: f32 = 0.55;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ChipView {
    pub name: String,
    pub count: usize,
    pub color: Option<String>,
    /// 选着的，或者正要并到它这里。
    pub ring: bool,
    /// 要没了的淡一些，百分之几。
    pub faded: Option<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct GroupView {
    /// 空的是「没分组」。
    pub id: String,
    pub name: String,
    pub color: Option<String>,
    /// 正拖着标签停在组名上。
    pub over: bool,
    pub chips: Vec<ChipView>,
}

/// 按组排好的标签。「没分组」在最后，里面没有标签就不列。
pub(super) fn project(model: &ShellViewModel) -> Vec<GroupView> {
    let state = &model.tags;
    let Some(list) = state.list() else {
        return Vec::new();
    };
    let card = state.change.card();
    let over = state.drag.over();
    let left_of = |name: &str| {
        let mut unfinished = state.unfinished().iter();
        let change = unfinished.find(|change| change.from.iter().any(|from| from == name))?;
        Some((change, change::standing(model, change)))
    };
    let into_of = |name: &str| {
        let mut unfinished = state.unfinished().iter();
        unfinished.any(|change| {
            change.into.as_deref() == Some(name)
                && change::standing(model, change) == Standing::Stopped
        })
    };
    let chip = |name: &str, count: usize, color: Option<String>| {
        let leaving = state.drag.dragged() == Some(name)
            || card.is_some_and(|card| card.from == name && card.into.is_some());
        let stuck = left_of(name);
        let target = card.and_then(|card| card.into.as_deref()) == Some(name)
            || over == Some(&Spot::Tag(name.to_string()));
        // 有一张卡片在问时，只圈要并进去的那个。
        let chosen = card.is_none()
            && (state.selected() == Some(name) || (state.selected().is_none() && into_of(name)));
        ChipView {
            count: match stuck.map(|(change, standing)| (change::left(model, change), standing)) {
                Some((Left::Assets(left), Standing::Stopped)) => left,
                _ => count,
            },
            name: name.to_string(),
            color,
            ring: target || chosen,
            faded: match (leaving, stuck) {
                (true, _) => Some(LEAVING),
                (_, Some(_)) => Some(UNFINISHED),
                _ => None,
            },
        }
    };
    let row = |id: &str, name: &str, color: Option<String>| {
        let mut tags = list
            .tags
            .iter()
            .filter(|tag| tag.group_id.as_deref().unwrap_or_default() == id)
            .collect::<Vec<_>>();
        super::sort(&mut tags, state.order);
        let chips = tags
            .into_iter()
            .map(|tag| chip(&tag.name, tag.count, tag.color.clone().or(color.clone())));
        GroupView {
            id: id.to_string(),
            name: name.to_string(),
            over: over == Some(&Spot::Group(id.to_string())),
            chips: chips.collect(),
            color,
        }
    };
    let groups = list.groups.iter();
    let mut rows = groups
        .map(|group| row(&group.group_id, &group.name, group.color.clone()))
        .collect::<Vec<_>>();
    let loose = row("", "没分组", None);
    if !loose.chips.is_empty() {
        rows.push(loose);
    }
    rows
}

pub(super) fn groups(signals: TagsSignals) -> AnyView {
    let view = signals.view;
    let ids = computed(move || {
        view.with(|view| {
            let ids = view.groups.iter().map(|group| group.id.clone());
            ids.collect::<Vec<_>>()
        })
    });
    each(ids, String::clone, move |id| group_row(signals, id))
        .css(css! { width: 100%; })
        .key("tags-groups")
        .into_any()
}

fn group_row(signals: TagsSignals, id: String) -> AnyView {
    let view = signals.view;
    let find = {
        let id = id.clone();
        move |view: &page::PageView| view.groups.iter().find(|group| group.id == id).cloned()
    };
    let chips = {
        let find = find.clone();
        computed(move || {
            let group = view.with(&find);
            let chips = group.map(|group| group.chips).unwrap_or_default();
            chips.into_iter().map(|chip| chip.name).collect::<Vec<_>>()
        })
    };
    let chips = each(chips, String::clone, move |name| tag_chip(signals, name))
        .css(css! { flex-direction: row; flex-wrap: wrap; gap: theme(space-md); });
    let chips = widget(
        Stack::row(0.0)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .grow(1.0)
            .shrink(1.0),
    )
    .children((chips,));
    widget(tiers::pad(
        style::row(SpacingStep::Page).width(LengthSpec::Fill),
        &tiers::Edge::Y,
        SpacingStep::Lg,
    ))
    .children((group_name(signals, id.clone(), find), chips))
    .key(format!("tags-group-{}", key_part(&id)))
    .into_any()
}

/// 组名。标签能拖到上面；点了改这一组，「没分组」不能改。
fn group_name(
    signals: TagsSignals,
    id: String,
    find: impl Fn(&page::PageView) -> Option<GroupView> + Clone + Send + 'static,
) -> AnyView {
    let view = signals.view;
    let label = {
        let find = find.clone();
        move || view.with(&find).map(|group| group.name).unwrap_or_default()
    };
    let loose = id.is_empty();
    let (weight, role) = match loose {
        true => (TextWeight::Regular, SemanticColorRole::Muted),
        false => (TextWeight::Bold, SemanticColorRole::Text),
    };
    let mut name = style::wrapping(style::text(
        untrack(&label),
        14.0,
        weight,
        role,
        14.0 * style::LINE_BODY,
    ));
    // 触发器按内容定宽，里面的字要自己写明折行的宽度。
    Arc::make_mut(&mut name.style.layout).width = Some(LengthSpec::Px(GROUP_WIDTH));
    let name = widget(name)
        .prop::<String, fields::text::value>(label)
        .into_any();
    let name = if loose {
        name
    } else {
        let at = editing(TagField::GroupName, &id);
        let key = format!("tags-group-name-{}", key_part(&id));
        anchored(
            signals,
            key,
            "改这一组",
            picks::WIDTH,
            at.clone(),
            widget(Stack::row(0.0)).children((name,)).into_any(),
            move || picks::group_panel(signals, at.clone()),
        )
    };
    let spot = node_ref();
    drag::register(spot, Spot::Group(id.clone()));
    let look = move || {
        let over = view.with(&find).is_some_and(|group| group.over);
        let mut cell = Stack::row(0.0)
            .align(AlignSpec::Center)
            .width(LengthSpec::Px(GROUP_WIDTH))
            .shrink(0.0)
            .radius(RadiusTier::Sm)
            .with_layout(|layout| {
                tiers::control_height(layout, CHIP_HEIGHT, false);
                layout.align_self = Some(AlignSpec::Start);
            })
            .node_style();
        cell.set_background(over.then_some(SemanticColorRole::AccentSoft));
        cell
    };
    widget(Stack::row(0.0).style(untrack(&look)))
        .node_ref(spot)
        .prop::<NodeStyle, StyleField>(look)
        .children((name,))
        .key(format!("tags-group-spot-{}", key_part(&id)))
        .into_any()
}

fn tag_chip(signals: TagsSignals, name: String) -> AnyView {
    let view = signals.view;
    let find = {
        let name = name.clone();
        move |view: &page::PageView| {
            let mut chips = view.groups.iter().flat_map(|group| &group.chips);
            chips.find(|chip| chip.name == name).cloned()
        }
    };
    let color = {
        let find = find.clone();
        move || view.with(&find).and_then(|chip| chip.color)
    };
    // 没有颜色的不画点。显隐和整份样式写在一起，分开绑会互相冲掉。
    let paint = move || {
        let color = color();
        plain_dot(swatch_color(color.as_deref().unwrap_or_default()), DOT)
            .with_layout(|layout| layout.hidden = color.is_none())
            .node_style()
    };
    let ring = {
        let find = find.clone();
        move || view.with(&find).is_some_and(|chip| chip.ring)
    };
    let count = {
        let find = find.clone();
        move || {
            let chip = view.with(&find);
            chip.map(|chip| chip.count.to_string()).unwrap_or_default()
        }
    };
    let look = move || {
        let chip = view.with(&find);
        chip_style(
            chip.as_ref().is_some_and(|chip| chip.ring),
            chip.and_then(|chip| chip.faded),
        )
    };
    let shown = name.clone();
    let label = move |chosen: bool| {
        let weight = match chosen {
            true => TextWeight::Semibold,
            false => TextWeight::Regular,
        };
        style::text(
            shown.clone(),
            14.0,
            weight,
            SemanticColorRole::Text,
            14.0 * style::LINE_BODY,
        )
        .nowrap(true)
    };
    let (first, bold) = (label.clone(), ring.clone());
    let content = widget(
        style::row(SpacingStep::Md)
            .align(AlignSpec::Center)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((
        widget(Stack::row(0.0).style(untrack(&paint))).prop::<NodeStyle, StyleField>(paint),
        widget(first(untrack(&ring))).prop::<NodeStyle, StyleField>(move || label(bold()).style),
        widget(style::small_muted(untrack(&count))).prop::<String, fields::text::value>(count),
    ));
    let node = node_ref();
    drag::register(node, Spot::Tag(name.clone()));
    let (chosen, dragged) = (name.clone(), name.clone());
    widget(ListItem::new(name.clone()).style(untrack(&look)))
        .node_ref(node)
        .prop::<NodeStyle, StyleField>(look)
        .prop::<bool, fields::list_item::selected>(ring)
        .content(content)
        .key(format!("tags-tag-{}", key_part(&name)))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(tags_message(TagsMessage::Select(chosen.clone())));
        })
        .on_cx(move |_, event: &PointerDragged, cx| {
            cx.dispatch_program_all(tags_message(TagsMessage::Drag(DragSample {
                tag: dragged.clone(),
                phase: event.phase,
                x: event.window_x,
                y: event.window_y,
                travel: event.dx.hypot(event.dy),
            })));
        })
        .into_any()
}

/// 标签片：浅底的胶囊，选着的换强调色的底、外面一圈。
fn chip_style(ring: bool, faded: Option<f32>) -> NodeStyle {
    let shape = tiers::pad(
        Stack::row(0.0).align(AlignSpec::Center),
        &tiers::Edge::X,
        SpacingStep::Lg,
    );
    let mut look = NodeStyle::default();
    look.layout = shape.node_style().layout;
    let layout = Arc::make_mut(&mut look.layout);
    tiers::control_height(layout, CHIP_HEIGHT, true);
    layout.opacity = faded;
    look.set_radius(Some(RadiusTier::Full));
    look.set_foreground(Some(SemanticColorRole::Text));
    let rest = match ring {
        true => SemanticColorRole::AccentSoft,
        false => SemanticColorRole::Surface,
    };
    look.set_background(Some(rest));
    let paint = |role| SemanticPaint {
        background: Some(role),
        ..SemanticPaint::default()
    };
    look.interaction.hovered = paint(match ring {
        true => SemanticColorRole::AccentSoft,
        false => SemanticColorRole::Hover,
    });
    look.interaction.pressed = look.interaction.hovered;
    look.interaction.selected = paint(SemanticColorRole::AccentSoft);
    look.interaction.selected_hovered = look.interaction.selected;
    look.interaction.selected_pressed = look.interaction.selected;
    look.painter = Some(ChipRing { on: ring }.into());
    look
}

/// 选着的外面一圈强调色；键盘走到时画主题的焦点环。
#[derive(Clone, Copy, Debug)]
struct ChipRing {
    on: bool,
}

impl Painter for ChipRing {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        cx.draw_default();
        let state = cx.state();
        let focus = cx.metrics().focus_ring;
        let (outset, width) = match (state.focused && !state.disabled, self.on) {
            (true, _) => (focus.outset(), focus.width),
            (_, true) => (RING, RING),
            _ => return,
        };
        let bounds = cx.bounds();
        let around = LayoutBox {
            x: bounds.x - outset,
            y: bounds.y - outset,
            width: bounds.width + outset * 2.0,
            height: bounds.height + outset * 2.0,
        };
        let corner = Radius::Px(around.height / 2.0);
        let line = BoxPaint::default().border(SemanticColorRole::Accent, width);
        cx.rounded_rect(around, corner, line);
    }

    fn paint_key(&self) -> u64 {
        u64::from(self.on)
    }
}
