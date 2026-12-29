//! 拖标签：拖到组名上换组，拖到另一个标签上问要不要并过去。
//!
//! 标签片接 NanaUI 的 `PointerDragged`，采样先记下（[`DragState::note`]），准备帧里拿着文档找指针底下是什么
//! （[`settle`]）。NanaUI 自己的 `DragSource` / `DropTarget` 按布局盒找目标，页面往下滚以后盒子还停在滚动前的
//! 位置，会放错，所以这里从指针命中的节点往上找登记过的标签片和组名。

use std::cell::RefCell;
use std::collections::HashMap;

use nana_ui::runtime::view::{NodeRef, on_cleanup, on_mount};
use nana_ui::runtime::{PointerDragPhase, RuntimeDocument, StableNodeId};

use super::super::ShellViewModel;
use super::super::pointer_gesture::ENTRY_DRAG_PX;
use super::change::{self, ChangeMessage};

/// 能放下的地方。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Spot {
    Tag(String),
    /// 组的编号，空的是「没分组」。
    Group(String),
}

/// 一次采样。位置是窗口坐标，`travel` 是离按下点多远。
#[derive(Clone, Debug)]
pub struct DragSample {
    pub tag: String,
    pub phase: PointerDragPhase,
    pub x: f32,
    pub y: f32,
    pub travel: f32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct DragState {
    sample: Option<DragSample>,
    /// 正拖着的标签，走够远了才算。
    dragged: Option<String>,
    over: Option<Spot>,
}

impl DragState {
    pub(super) fn note(&mut self, sample: DragSample) {
        self.sample = Some(sample);
    }

    /// 正拖着哪个标签。
    pub(crate) fn dragged(&self) -> Option<&str> {
        self.dragged.as_deref()
    }

    /// 指针底下能放的地方。
    pub(crate) fn over(&self) -> Option<&Spot> {
        self.over.as_ref()
    }
}

thread_local! {
    /// 登记的标签片和组名。连着组装路径记，同一线程里别的文档用了同一个编号时认得出来。
    static SPOTS: RefCell<HashMap<StableNodeId, (String, Spot)>> = RefCell::new(HashMap::new());
}

/// `target` 建好后登记成 `spot`，跟着它的作用域销毁。
pub(super) fn register(target: NodeRef, spot: Spot) {
    on_mount(move |cx| {
        let node = target.get_untracked();
        let Some((id, assembly)) = node.and_then(|id| Some((id, cx.assembly_path(id)?))) else {
            eprintln!("Nana 标签的放下目标没有建出来：{spot:?}");
            return;
        };
        let entry = (assembly.clone(), spot);
        SPOTS.with(|spots| spots.borrow_mut().insert(id, entry));
        on_cleanup(move || {
            SPOTS.with(|spots| {
                let mut spots = spots.borrow_mut();
                if spots.get(&id).is_some_and(|(path, _)| *path == assembly) {
                    spots.remove(&id);
                }
            });
        });
    });
}

/// 指针底下登记过的地方。
fn spot_at(document: &RuntimeDocument, x: f32, y: f32) -> Option<Spot> {
    let context = document.context();
    let world = context.world();
    let mut node = world.hit_test(document.document(), x, y);
    while let Some(id) = node {
        let known = SPOTS.with(|spots| spots.borrow().get(&id).cloned());
        if let Some((assembly, spot)) = known
            && context.assembly_path(id).as_deref() == Some(assembly.as_str())
        {
            return Some(spot);
        }
        node = world.parent_id(id);
    }
    None
}

/// 准备帧里结算：走够远才起步，松手时放到指针底下的地方，取消时什么也不做。
pub(crate) fn settle(model: &mut ShellViewModel, document: &RuntimeDocument) {
    let Some(sample) = model.tags.drag.sample.take() else {
        return;
    };
    // 目标放在自己身上、放回原来的组都不算。
    let home = model.tags.tag(&sample.tag);
    let home = home.map(|tag| tag.group_id.clone().unwrap_or_default());
    let over = spot_at(document, sample.x, sample.y).filter(|spot| match spot {
        Spot::Tag(name) => *name != sample.tag,
        Spot::Group(group_id) => home.as_ref() != Some(group_id),
    });
    let state = &mut model.tags.drag;
    if state.dragged.is_none() && sample.travel >= ENTRY_DRAG_PX {
        state.dragged = Some(sample.tag.clone());
    }
    state.over = over.filter(|_| state.dragged.is_some());
    if matches!(
        sample.phase,
        PointerDragPhase::Ended | PointerDragPhase::Cancelled
    ) {
        let dropped = std::mem::take(state);
        if sample.phase == PointerDragPhase::Ended {
            drop_on(model, dropped);
        }
    }
    model.mark_surface_dirty();
}

fn drop_on(model: &mut ShellViewModel, dropped: DragState) {
    match (dropped.dragged, dropped.over) {
        (Some(tag), Some(Spot::Group(group_id))) => super::set_group(model, tag, group_id),
        (Some(from), Some(Spot::Tag(into))) => {
            let into = Some(into);
            change::reduce(model, ChangeMessage::Ask { from, into });
        }
        _ => {}
    }
}
