//! 列表换了宽度、重新分列以后，把正在看的那张卡片留在原来的高度上。
//!
//! 选中一项右边才出现详情，列表因此变窄；改窗口宽度也一样。只换列数不动滚动位置时，看着的卡片会跑到
//! 几屏以外。
//!
//! 键盘移动选择时另有 `view_requests.rs` 把选中项滚进视口。那次滚动以后几帧里列表又变窄的话，留住的是
//! 选中项，不是滚动以前看着的那一张。

use nana_ui::runtime::{RuntimeDocument, StableNodeId};

use super::ShellViewModel;
use super::files_view::RowSlot;

/// 滚过去最多试几帧：新的内容高度下一帧才量出来。
const SETTLE_FRAMES: u8 = 4;

/// 键盘露出选中项以后，这么多帧里换宽度都以选中项为准。
const REVEAL_FRAMES: u8 = 8;

/// 上一帧列表的宽度和滚动位置。
#[derive(Clone, Debug, Default)]
pub(super) struct ScrollAnchor {
    scroll: Option<StableNodeId>,
    width: Option<f32>,
    offset: f32,
    /// 还没到位的滚动位置，和还能试几帧。
    pending: Option<(f32, u8)>,
    /// 上次看到的「露出选中项」请求，和还按它算几帧。
    reveal: u64,
    revealing: u8,
}

impl ScrollAnchor {
    /// 每帧布局以后看一次。滚动了返回真。
    ///
    /// 算法：宽度变了就按新旧两个宽度各排一遍，取选中的那一项（原来在视口里才算）或视口最上面的那一项，
    /// 它在两遍里的高度差就是滚动位置要补的量。目标定下来就当作新的滚动位置记住：拖窗口时宽度每帧都变，
    /// 下一次要从这一次的目标接着算，不能从还没滚到的旧位置算。
    pub(super) fn settle(
        &mut self,
        document: &mut RuntimeDocument,
        model: &ShellViewModel,
    ) -> bool {
        let scroll = super::view_requests::files_scroll(document);
        let width = model.files.list_width();
        let Some(id) = scroll else {
            *self = Self::default();
            return false;
        };
        let offset = document
            .context()
            .world()
            .scroll_offset(id)
            .unwrap_or_default()
            .y;
        if self.scroll != scroll || self.width.is_none() {
            *self = Self {
                scroll,
                width,
                offset,
                pending: None,
                reveal: model.files.reveal_seq(),
                revealing: 0,
            };
            return false;
        }
        if self.reveal != model.files.reveal_seq() {
            self.reveal = model.files.reveal_seq();
            self.revealing = REVEAL_FRAMES;
            self.pending = None;
        }
        let revealing = self.revealing > 0;
        self.revealing = self.revealing.saturating_sub(1);
        if revealing {
            self.offset = offset;
        }
        if self.width != width {
            let viewport = document
                .context()
                .world()
                .scroll_metrics(id)
                .map_or(0.0, |metrics| metrics.viewport_height);
            let target = if revealing {
                self.revealed(model, viewport)
            } else {
                self.target(model, viewport)
            };
            self.width = width;
            self.pending = target.map(|target| (target, SETTLE_FRAMES));
            if let Some(target) = target {
                self.offset = target;
            }
        }
        let Some((target, frames)) = self.pending else {
            self.offset = offset;
            return false;
        };
        if (offset - target).abs() < 1.0 || frames == 0 {
            self.pending = None;
            self.offset = offset;
            return false;
        }
        self.pending = Some((target, frames - 1));
        super::view_requests::scroll_to(document, id, target)
    }

    /// 键盘刚选中的那一项在新的排法里要滚到哪才整张露着；已经露着时不动。
    fn revealed(&self, model: &ShellViewModel, viewport: f32) -> Option<f32> {
        let primary = selected(model)?;
        let slots = slots_at(model, model.files.list_width()?);
        let slot = slots.iter().find(|slot| slot.path == primary)?;
        let bottom = slot.y + slot.height;
        if slot.y < self.offset {
            Some(slot.y)
        } else if bottom > self.offset + viewport {
            Some((bottom - viewport).clamp(0.0, slot.y))
        } else {
            None
        }
    }

    /// 重新分列以后应该滚到哪。列表还在顶上、选中的也不在视口里时不动。
    fn target(&self, model: &ShellViewModel, viewport: f32) -> Option<f32> {
        let before = slots_at(model, self.width?);
        let seen =
            |slot: &&RowSlot| slot.y + slot.height > self.offset && slot.y < self.offset + viewport;
        let primary = selected(model);
        let anchor = before
            .iter()
            .filter(seen)
            .find(|slot| Some(slot.path.as_str()) == primary)
            .or_else(|| {
                (self.offset > 0.0)
                    .then(|| before.iter().find(seen))
                    .flatten()
            })?;
        let after = slots_at(model, model.files.list_width()?);
        let moved = after.iter().find(|slot| slot.path == anchor.path)?;
        // 列表在顶上、重排以后那一项也整张露着，就不动，免得顶上那几项滚出去一截。
        if self.offset <= 0.0 && moved.y + moved.height <= viewport {
            return None;
        }
        Some((self.offset + moved.y - anchor.y).max(0.0))
    }
}

/// 选中的那一项：封面视图里是组，别的时候是文件。
fn selected(model: &ShellViewModel) -> Option<&str> {
    match model.library_views.selected_group() {
        Some(group) => Some(group.group_id.as_str()),
        None => model.files.primary_path(),
    }
}

/// 列表内容宽是 `width` 时各项的位置，封面视图里是各组的。
fn slots_at(model: &ShellViewModel, width: f32) -> Vec<RowSlot> {
    if model.library_views.groups().is_empty() {
        super::pointer_gesture::listed_slots_at(model, width)
    } else {
        super::files_view::group_slots_at(model, width)
    }
}
