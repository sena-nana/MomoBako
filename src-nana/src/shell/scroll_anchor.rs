//! 列表换了宽度、重新分列以后，把正在看的那张卡片留在原来的高度上。
//!
//! 选中一项右边才出现详情，列表因此变窄；改窗口宽度也一样。只换列数不动滚动位置时，看着的卡片会跑到
//! 几屏以外。

use nana_ui::runtime::{RuntimeDocument, StableNodeId};

use super::ShellViewModel;
use super::files_view::RowSlot;

/// 滚过去最多试几帧：新的内容高度下一帧才量出来。
const SETTLE_FRAMES: u8 = 4;

/// 上一帧列表的宽度和滚动位置。
#[derive(Clone, Debug, Default)]
pub(super) struct ScrollAnchor {
    scroll: Option<StableNodeId>,
    width: Option<f32>,
    offset: f32,
    /// 还没到位的滚动位置，和还能试几帧。
    pending: Option<(f32, u8)>,
}

impl ScrollAnchor {
    /// 每帧布局以后看一次。滚动了返回真。
    ///
    /// 算法：宽度变了就按新旧两个宽度各排一遍，取选中的那一项（原来在视口里才算）或视口最上面的那一项，
    /// 它在两遍里的高度差就是滚动位置要补的量。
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
            };
            return false;
        }
        if self.width != width {
            let viewport = document
                .context()
                .world()
                .scroll_metrics(id)
                .map_or(0.0, |metrics| metrics.viewport_height);
            let target = self.target(model, viewport);
            self.width = width;
            self.pending = target.map(|target| (target, SETTLE_FRAMES));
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

    /// 重新分列以后应该滚到哪。列表还在顶上、选中的也不在视口里时不动。
    fn target(&self, model: &ShellViewModel, viewport: f32) -> Option<f32> {
        let before = super::pointer_gesture::listed_slots_at(model, self.width?);
        let seen =
            |slot: &&RowSlot| slot.y + slot.height > self.offset && slot.y < self.offset + viewport;
        let primary = model.files.primary_path();
        let anchor = before
            .iter()
            .filter(seen)
            .find(|slot| Some(slot.path.as_str()) == primary)
            .or_else(|| {
                (self.offset > 0.0)
                    .then(|| before.iter().find(seen))
                    .flatten()
            })?;
        let after = super::pointer_gesture::listed_slots_at(model, model.files.list_width()?);
        let moved = after.iter().find(|slot| slot.path == anchor.path)?;
        // 列表在顶上、重排以后那一项也整张露着，就不动，免得顶上那几项滚出去一截。
        if self.offset <= 0.0 && moved.y + moved.height <= viewport {
            return None;
        }
        Some((self.offset + moved.y - anchor.y).max(0.0))
    }
}
