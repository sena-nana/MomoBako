//! 键盘移动选择、全选、取消选择，和要先确认的删除。

use super::super::ShellViewModel;
use super::super::files_view::RowSlot;
use super::super::pointer_gesture::listed_slots;
use super::{FileContext, FilesState};

/// 往哪边移。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavigationKey {
    Up,
    Down,
    Left,
    Right,
    First,
    Last,
}

/// 一次键盘移动。`extend` 时从锚点扩成一段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MoveStep {
    pub direction: NavigationKey,
    pub extend: bool,
}

/// 从现在的主选中项移一步到哪一行。没有主选中项时是第一行，到头了或列表空时为 `None`。
///
/// 位置按虚拟列表的排法算，还没建出来的行也能到，各种展示方式都一样。
/// 主选中项折在一组里时从那张卡片出发。
pub(super) fn target(model: &ShellViewModel, direction: NavigationKey) -> Option<String> {
    let slots = listed_slots(model);
    let ctx = FileContext::from_model(model);
    // 主选中项可能不是领头的那个，换成它所在卡片的位置。
    let current = model.files.primary.as_ref().and_then(|path| {
        let members = model.files.group_paths(&ctx, path);
        slots
            .iter()
            .find(|slot| members.contains(&slot.path))
            .map(|slot| slot.path.as_str())
    });
    next_slot(&slots, current, direction)
}

/// 从 `current` 往一个方向移到哪一格，规则见 [`target`]。
pub(in crate::shell) fn next_slot(
    slots: &[RowSlot],
    current: Option<&str>,
    direction: NavigationKey,
) -> Option<String> {
    let current = current.and_then(|path| slots.iter().position(|slot| slot.path == path));
    let next = match (current, direction) {
        (_, NavigationKey::Last) => slots.last(),
        (None, _) | (_, NavigationKey::First) => slots.first(),
        (Some(index), direction) => nearest(slots, index, direction),
    }?;
    (current.map(|index| &slots[index].path) != Some(&next.path)).then(|| next.path.clone())
}

/// 那个方向上最近的卡片。
///
/// 算法：只看整张落在那一侧的卡片，按「沿方向的间隔 + 2 × 横向偏离」取最小。横向偏离加倍，上下移动
/// 时留在同一列，瀑布流里也不会跳到隔壁更近的一张。左右移动时这一行没有了就接到阅读顺序的前后一张。
fn nearest(slots: &[RowSlot], index: usize, direction: NavigationKey) -> Option<&RowSlot> {
    let from = &slots[index];
    let center = |slot: &RowSlot| (slot.x + slot.width / 2.0, slot.y + slot.height / 2.0);
    let (cx, cy) = center(from);
    let sideways = matches!(direction, NavigationKey::Left | NavigationKey::Right);
    let best = slots
        .iter()
        .filter_map(|slot| {
            let (x, y) = center(slot);
            let along = match direction {
                NavigationKey::Up => from.y - (slot.y + slot.height),
                NavigationKey::Down => slot.y - (from.y + from.height),
                NavigationKey::Left => from.x - (slot.x + slot.width),
                _ => slot.x - (from.x + from.width),
            };
            let across = if sideways {
                (y - cy).abs()
            } else {
                (x - cx).abs()
            };
            // 左右只在同一行里找：另一张的中线要落在这一张的高度里。
            let reachable = along > -1.0 && (!sideways || across < from.height / 2.0);
            reachable.then_some((along + across * 2.0, slot))
        })
        .min_by(|left, right| left.0.total_cmp(&right.0))
        .map(|(_, slot)| slot);
    match direction {
        NavigationKey::Left => best.or_else(|| slots.get(index.checked_sub(1)?)),
        NavigationKey::Right => best.or_else(|| slots.get(index + 1)),
        _ => best,
    }
}

impl FilesState {
    /// 选中列表里已经读到的全部条目。主选中项还在就不换，右侧详情写数目。
    pub(in crate::shell) fn select_all(&mut self, ctx: &FileContext) {
        if self.mutating {
            eprintln!("Nana 文件变更进行中，不能全选");
            return;
        }
        let previous = self.primary.clone();
        let paths = self
            .listed_rows(ctx)
            .into_iter()
            .map(|row| row.path.clone())
            .collect::<Vec<_>>();
        if !previous.as_ref().is_some_and(|path| paths.contains(path)) {
            self.primary = paths.first().cloned();
            self.anchor = self.primary.clone();
        }
        self.selected = paths;
        self.clear_rename_if_needed(previous);
    }

    /// 取消选择。
    pub(in crate::shell) fn clear_selection(&mut self) {
        let previous = self.primary.take();
        self.selected.clear();
        self.anchor = None;
        self.clear_rename_if_needed(previous);
    }

    /// 状态条和 Delete 键的删除。平时进回收站，直接删；回收站里是彻底删除，第一次只等确认，选择没变
    /// 再来一次才删。
    pub(super) fn request_delete(&mut self, ctx: &FileContext) {
        if ctx.trash && !self.delete_armed() {
            if self.can_delete(ctx) {
                self.delete_armed = Some(self.selected.clone());
            } else {
                eprintln!("Nana 当前选择不能删除");
            }
            return;
        }
        self.delete_armed = None;
        self.delete_selected(ctx);
    }

    /// 彻底删除在等第二次确认，而且选择还是那时的。
    pub(in crate::shell) fn delete_armed(&self) -> bool {
        self.delete_armed.as_ref() == Some(&self.selected) && !self.selected.is_empty()
    }

    /// 布局回报的列表内容宽，还没回报时为 `None`。
    pub(in crate::shell) fn list_width(&self) -> Option<f32> {
        self.list_width
    }

    /// 键盘移动过几次选择。视图比上次多就把主选中项露出来。
    pub(in crate::shell) fn reveal_seq(&self) -> u64 {
        self.reveal_seq
    }

    pub(in crate::shell) fn primary_path(&self) -> Option<&str> {
        self.primary.as_deref()
    }
}
