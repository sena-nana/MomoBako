//! 框选框住哪些条目。
//!
//! 挂着的卡片按布局盒算；虚拟列表还没建出来的行按行位置补上，用一张挂着的卡片对齐坐标系。
//! 卡片的布局盒停在滚动前的内容坐标，指针的窗口坐标先按卡片所在滚动区换过去再比。

use nana_ui::runtime::{LayoutBox, RuntimeDocument, StableNodeId};

use super::ShellViewModel;
use super::targets;

/// 内容坐标里的框选矩形。
#[derive(Clone, Copy, Debug)]
struct Rect {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

impl Rect {
    fn hits(&self, x: f32, y: f32, width: f32, height: f32) -> bool {
        x + width >= self.left && x <= self.right && y + height >= self.top && y <= self.bottom
    }
}

/// 从窗口里的 `origin` 拖到 `point` 框住的条目路径。挂着的卡片在前，补上的虚拟行在后。
pub(super) fn paths(
    model: &ShellViewModel,
    document: &RuntimeDocument,
    origin: (f32, f32),
    point: (f32, f32),
) -> Vec<String> {
    let cards = targets::cards(document);
    let Some(rect) = content_rect(document, &cards, origin, point) else {
        return Vec::new();
    };
    let mut paths = cards
        .iter()
        .filter(|(_, _, bounds)| rect.hits(bounds.x, bounds.y, bounds.width, bounds.height))
        .map(|(_, path, _)| path.clone())
        .collect::<Vec<_>>();
    extend_virtual_rows(model, &cards, &mut paths, rect);
    paths
}

/// 两个窗口点换到卡片的内容坐标后围成的矩形。没有挂着的卡片时无从换算。
fn content_rect(
    document: &RuntimeDocument,
    cards: &[(StableNodeId, String, LayoutBox)],
    origin: (f32, f32),
    point: (f32, f32),
) -> Option<Rect> {
    let world = document.context().world();
    let (reference, _, _) = cards.first()?;
    let (x0, y0) = world.pointer_layout_position(*reference, origin.0, origin.1)?;
    let (x1, y1) = world.pointer_layout_position(*reference, point.0, point.1)?;
    Some(Rect {
        left: x0.min(x1),
        top: y0.min(y1),
        right: x0.max(x1),
        bottom: y0.max(y1),
    })
}

/// 按虚拟行的位置补上还没建出来的卡片。已经命中的路径保持在前面。
fn extend_virtual_rows(
    model: &ShellViewModel,
    cards: &[(StableNodeId, String, LayoutBox)],
    paths: &mut Vec<String>,
    rect: Rect,
) {
    let slots = listed_slots(model);
    if slots.is_empty() {
        return;
    }
    let Some((dx, dy)) = slot_origin(cards, &slots) else {
        eprintln!("Nana 框选没有挂上的卡片可对齐，未建行的位置对不上");
        return;
    };
    for slot in slots {
        let hits = rect.hits(slot.x + dx, slot.y + dy, slot.width, slot.height);
        if hits && !paths.iter().any(|path| path == &slot.path) {
            paths.push(slot.path);
        }
    }
}

/// 列表里全部条目的位置，包括还没建出来的行。封面视图里是各组的。
pub(crate) fn listed_slots(model: &ShellViewModel) -> Vec<super::super::files_view::RowSlot> {
    if model.library_views.shows_groups() {
        return super::super::files_view::group_slots(model);
    }
    super::super::files_view::timeline_slots(model).unwrap_or_else(|| packed_slots(model, None))
}

/// 列表内容宽是 `width` 时全部条目的位置。时间线不按这个宽度排，返回空。
pub(crate) fn listed_slots_at(
    model: &ShellViewModel,
    width: f32,
) -> Vec<super::super::files_view::RowSlot> {
    if super::super::files_view::timeline_slots(model).is_some() {
        return Vec::new();
    }
    packed_slots(model, Some(width))
}

fn packed_slots(
    model: &ShellViewModel,
    width: Option<f32>,
) -> Vec<super::super::files_view::RowSlot> {
    let ctx = super::super::files::FileContext::from_model(model);
    let rows = super::super::files::fold(model.files.listed_rows(&ctx), model.files.folds_groups());
    let mut packing = super::super::files_view::Packing::of(model, &ctx);
    if let Some(width) = width {
        packing.set_width(width);
    }
    super::super::files_view::row_slots(&rows, &packing, !ctx.is_virtual())
}

/// 列表滚动区，和把 `path` 那一行滚到视口顶上要的偏移。没有挂着的卡片可对齐时为 `None`。
pub(crate) fn row_offset(
    model: &ShellViewModel,
    document: &RuntimeDocument,
    path: &str,
) -> Option<(StableNodeId, f32)> {
    let cards = targets::cards(document);
    let slots = listed_slots(model);
    let (_, dy) = slot_origin(&cards, &slots)?;
    let slot = slots.iter().find(|slot| slot.path == path)?;
    let world = document.context().world();
    let mut current = cards.first().map(|(id, _, _)| *id);
    while let Some(id) = current {
        if world.scroll_offset(id).is_some() {
            let top = world.layout_box(id)?.y;
            return Some((id, (slot.y + dy - top).max(0.0)));
        }
        current = world.parent_id(id);
    }
    None
}

/// 用一张已经挂上的卡片，把虚拟行的内容坐标平移到布局盒的坐标系。
fn slot_origin(
    cards: &[(StableNodeId, String, LayoutBox)],
    slots: &[super::super::files_view::RowSlot],
) -> Option<(f32, f32)> {
    cards.iter().find_map(|(_, path, bounds)| {
        let slot = slots.iter().find(|slot| &slot.path == path)?;
        Some((bounds.x - slot.x, bounds.y - slot.y))
    })
}
