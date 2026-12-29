//! 拖着东西停在侧栏的合集上，还是停在列表的哪张卡片上；会插进去的地方画在哪。
//!
//! 停在两张之间的缝里算在近的那张上；哪张也不挨着、下面没有卡片了，就是列表的最后。

use nana_ui::runtime::{LayoutBox, RuntimeDocument, StableNodeId};

use super::super::ShellViewModel;
use super::super::collections::order::Slot;
use super::super::drag_look::DropLine;
use super::super::input::{Placing, Spot};
use super::targets;

/// 离卡片这么近还算停在它上面，比卡片之间的缝宽一点。
const NEAR: f32 = 24.0;
/// 线离它前面那张卡片的上沿多远，画在上下两张的缝里。
const ABOVE: f32 = 8.0;

/// 指针停在哪。不在合集和列表上时没有。
pub(super) fn spot(document: &RuntimeDocument, x: f32, y: f32, over_browser: bool) -> Option<Spot> {
    if let Some(targets::Hit::Collection(id)) = targets::hit_at(document, x, y, "") {
        return Some(Spot::Collection(id));
    }
    if !over_browser {
        return None;
    }
    let cards = targets::cards(document);
    let (reference, _, _) = cards.first()?;
    let world = document.context().world();
    let (x, y) = world.pointer_layout_position(*reference, x, y)?;
    list_spot(&cards, x, y)
}

fn list_spot(cards: &[(StableNodeId, String, LayoutBox)], x: f32, y: f32) -> Option<Spot> {
    let away = |bounds: &LayoutBox| {
        let dx = (bounds.x - x).max(x - bounds.x - bounds.width).max(0.0);
        let dy = (bounds.y - y).max(y - bounds.y - bounds.height).max(0.0);
        (dx, dy)
    };
    let nearest = cards
        .iter()
        .map(|(_, path, bounds)| (path, bounds, away(bounds)))
        .min_by(|(_, _, a), (_, _, b)| a.0.hypot(a.1).total_cmp(&b.0.hypot(b.1)));
    if let Some((path, bounds, (dx, dy))) = nearest
        && dx.max(dy) <= NEAR
    {
        return Some(Spot::List {
            target: Some(path.clone()),
            after: y > bounds.y + bounds.height / 2.0,
        });
    }
    let below = cards.iter().any(|(_, _, bounds)| {
        let (dx, _) = away(bounds);
        dx <= NEAR && bounds.y > y
    });
    let above = cards.iter().any(|(_, _, bounds)| bounds.y < y);
    (above && !below).then_some(Spot::List {
        target: None,
        after: true,
    })
}

/// 松手会插进去的地方。那张卡片没挂着时不画。
pub(super) fn line(model: &ShellViewModel, document: &RuntimeDocument) -> DropLine {
    let Some(Placing::Order(slot)) = &model.input.placing else {
        return DropLine::default();
    };
    drawn(document, slot).unwrap_or_default()
}

fn drawn(document: &RuntimeDocument, slot: &Slot) -> Option<DropLine> {
    let cards = targets::cards(document);
    let (id, bounds, y) = match slot {
        Slot::Before { path, .. } => {
            let (id, _, bounds) = cards.iter().find(|(_, card, _)| card == path)?;
            (*id, *bounds, bounds.y - ABOVE)
        }
        Slot::Last { after } => {
            let (id, _, bounds) = cards.iter().find(|(_, card, _)| card == after)?;
            (*id, *bounds, bounds.y + bounds.height + ABOVE)
        }
    };
    let (_, list) = targets::browser(document)?;
    let world = document.context().world();
    let (x, y) = world.layout_pointer_position(id, bounds.x, y)?;
    // 顶上第一排的线贴着列表上沿，不被裁掉。
    Some(DropLine {
        left: x - list.x,
        top: (y - list.y).max(ABOVE / 2.0),
        width: bounds.width,
    })
}
