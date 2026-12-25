//! 连着往下读时滚到哪了。
//!
//! 每一行的高照栏宽和页的宽高算好，所以离顶上多远和第几页的第几成互相换得过来（`spread.rs`）。每帧准备时
//! [`follow`] 读滚动区停在哪，换了页或者走出半屏才发一条消息；排法变了（换全屏、栏宽变了、页的真实宽高到了）时
//! 要求滚回原来看的地方，视图在排版以后照 [`target`] 办，办到以前不读位置。

use nana_ui::runtime::{RuntimeDocument, ScrollView, StableNodeId};

use super::pages::{PageSlot, slot};
use super::spread::{self, Spot};
use super::{Book, Layout, ReadMessage, ReadState, place, read_message};
use crate::shell::{ShellMessage, ShellViewModel, page_track};

/// 一栏最宽这么多。
pub(super) const WIDEST: f32 = 720.0;
/// 两本之间那一条有多高。
pub(super) const BETWEEN: f32 = 176.0;
/// 离视口顶上几成的那一页算正在看。
const EYES: f32 = 0.25;
/// 滚动区的键，后面接是不是全屏。
pub(super) const KEYS: [&str; 2] = ["read-strip-page", "read-strip-full"];

/// 一行是哪一本的第几页；下标等于页数的是这一本后面那一条。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Row {
    pub book: usize,
    pub index: usize,
}

/// 排法：这些变了，同样的滚动位置就不是同一处了。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Laid {
    full: bool,
    heights: Vec<f32>,
}

/// 栏宽。
pub(super) fn width(state: &ReadState) -> f32 {
    state.stage().0.min(WIDEST).floor()
}

/// 每一行和它的高。后面接着下一本时，中间有一条。
pub(super) fn rows(state: &ReadState) -> Vec<(Row, f32)> {
    let width = width(state);
    let mut all = Vec::new();
    for (at, book) in state.books.iter().enumerate() {
        let sizes = book.sizes().iter().enumerate();
        all.extend(sizes.map(|(index, size)| {
            let height = (width / spread::aspect(*size)).round();
            (Row { book: at, index }, height)
        }));
        if at + 1 < state.books.len() {
            let index = book.sizes().len();
            all.push((Row { book: at, index }, BETWEEN));
        }
    }
    all
}

fn heights(state: &ReadState) -> Vec<f32> {
    rows(state).into_iter().map(|(_, height)| height).collect()
}

/// 正在看的这一本的一页，在整列里是第几行。
pub(super) fn spot_of(state: &ReadState, page: usize) -> Spot {
    let before = state.books.iter().take(state.at);
    let above = before
        .map(|book: &Book| book.sizes().len() + 1)
        .sum::<usize>();
    Spot {
        row: above + page,
        within: 0.0,
    }
}

/// 归约收尾：排法变了，要求滚回原来看的地方。
///
/// 后面接上一本只是变长，前面的行没动，不用滚。
pub(super) fn relaid(state: &mut ReadState) {
    if state.way.layout != Layout::Strip || !state.ready() {
        state.laid = None;
        return;
    }
    let laid = Laid {
        full: state.full,
        heights: heights(state),
    };
    let kept = state
        .laid
        .as_ref()
        .is_some_and(|old| old.full == laid.full && laid.heights.starts_with(&old.heights));
    if !kept {
        if state.laid.is_none() {
            // 刚换成这种翻法，从正在看的那一页开始。文字书打开时已经停在那一页里的某一行，不动它。
            let top = spot_of(state, state.page);
            if state.spot.row != top.row {
                state.spot = top;
            }
        }
        state.scroll_seq += 1;
    }
    state.laid = Some(laid);
}

/// 要滚动区滚到哪里。
pub(in crate::shell) struct Target {
    /// 第几次要求，视图照办过的不再办。
    pub seq: u64,
    pub y: f32,
    /// 里面的内容排好以后该有多高，还没到时滚了也停不准。
    pub total: f32,
    pub key: &'static str,
}

/// 没有这一列时没有。
pub(in crate::shell) fn target(model: &ShellViewModel) -> Option<Target> {
    let state = &model.read;
    let laid = state.laid.as_ref()?;
    Some(Target {
        seq: state.scroll_seq,
        y: spread::offset_of(&laid.heights, state.spot),
        total: laid.heights.iter().sum::<f32>().max(state.stage().1),
        key: KEYS[usize::from(state.full)],
    })
}

/// 键为 `key` 的滚动区。
pub(in crate::shell) fn strip(document: &RuntimeDocument, key: &str) -> Option<StableNodeId> {
    let context = document.context();
    context
        .world()
        .nodes_of_component(document.document(), crate::component_type::<ScrollView>())
        .find(|id| {
            context
                .assembly_path(*id)
                .is_some_and(|path| path.rsplit('/').next() == Some(key))
        })
}

/// 每帧准备时读滚动区停在哪。`done` 是视图照办过的最后一次要求；还没办到时不读，免得把旧位置当成用户滚的。
pub(crate) fn follow(
    model: &mut ShellViewModel,
    document: &RuntimeDocument,
    done: u64,
) -> Option<ShellMessage> {
    let Target { seq, key, .. } = target(model)?;
    if seq != done {
        return None;
    }
    let held = page_track::held(model);
    let world = document.context().world();
    let node = strip(document, key)?;
    let (metrics, offset) = (world.scroll_metrics(node)?, world.scroll_offset(node)?);
    let view = world.layout_box(node)?.height;
    let state = &mut model.read;
    let heights = &state.laid.as_ref()?.heights;
    let before = spread::offset_of(heights, state.spot);
    // 停下时差不到一个点的不算滚过，文字书的位置重排多少次都不走样。慢慢滚的攒够一个点再算。
    if (offset.y - before).abs() > 1.0 {
        state.spot = spread::spot_at(heights, offset.y);
        state.note_place();
    }
    let at_end = offset.y > 0.0 && offset.y + view + 1.0 >= metrics.content_height;
    let (at, page) = seen(state, at_end);
    let ended = ended(state, view);
    // 正在改字段或开着菜单时先不换到下一本，不然每一帧都要再换一次。
    let turned = at != state.at && !held || at == state.at && page != state.page;
    // 看到末尾只说正在看的这一本；换不过去时不能每帧都报。
    let ended_changed = at == state.at && ended != state.ended;
    if !turned && !ended_changed && (offset.y - state.noted).abs() <= view * 0.5 {
        return None;
    }
    state.noted = offset.y;
    Some(read_message(ReadMessage::Scrolled { at_end, ended }))
}

/// 视线落在哪一本的第几页。滚到底时是最后一页，哪怕它太矮够不到视线；刚好停在一页的顶上时就是那一页。
fn seen(state: &ReadState, at_end: bool) -> (usize, usize) {
    let rows = rows(state);
    let heights = rows.iter().map(|(_, height)| *height).collect::<Vec<_>>();
    let y = spread::offset_of(&heights, state.spot);
    let row = if at_end {
        rows.len().saturating_sub(1)
    } else if state.spot.within * heights.get(state.spot.row).unwrap_or(&0.0) < 1.0 {
        state.spot.row
    } else {
        spread::spot_at(&heights, y + state.stage().1 * EYES).row
    };
    let Some((row, _)) = rows.get(row) else {
        return (state.at, state.page);
    };
    // 两本之间的那一条算前一本的最后一页。
    let last = state.books[row.book].sizes().len().saturating_sub(1);
    (row.book, row.index.min(last))
}

/// 正在看的这一本的最后一页露出了底边。很长的条漫页要滚完才算读完；还不知道多高的不算。
fn ended(state: &ReadState, view: f32) -> bool {
    let sizes = state.sizes();
    let Some(Some(_)) = sizes.last() else {
        return false;
    };
    let heights = heights(state);
    let end = Spot {
        within: 1.0,
        ..spot_of(state, sizes.len() - 1)
    };
    spread::offset_of(&heights, end) <= spread::offset_of(&heights, state.spot) + view + 2.0
}

/// 往前翻一页到哪里：停在一页中间时先回到它的顶上。落在正在看的这一本以外时没有。
pub(super) fn above(state: &ReadState) -> Option<usize> {
    let rows = rows(state);
    let (_, height) = rows.get(state.spot.row)?;
    let row = if state.spot.within * height >= 1.0 {
        state.spot.row
    } else {
        state.spot.row.checked_sub(1)?
    };
    let (row, _) = rows.get(row)?;
    (row.book == state.at).then_some(row.index)
}

/// 换了页或者看到了末尾：记下，滚到下一本时换过去。
pub(super) fn scrolled(model: &mut ShellViewModel, at_end: bool, ended: bool) {
    let state = &mut model.read;
    if state.laid.is_none() {
        return;
    }
    let (at, page) = seen(state, at_end);
    if at != state.at {
        place::follow(model, at, page);
        return;
    }
    let (turned, finished) = (page != state.page, ended && !state.ended);
    state.page = page;
    state.ended = ended;
    if turned || finished {
        place::record(model, at, ended);
    }
}

/// 该在手上的页：从眼前往下两屏多，往上一屏，眼前的在先。
pub(super) fn wanted(state: &ReadState) -> Vec<(PageSlot, (f32, f32))> {
    let rows = rows(state);
    let width = width(state);
    let view = state.stage().1;
    let heights = rows.iter().map(|(_, height)| *height).collect::<Vec<_>>();
    let top = spread::offset_of(&heights, state.spot);
    let (from, to) = (top - view, top + view * 3.0);
    let mut y = 0.0;
    let mut near = Vec::new();
    for (row, height) in rows {
        let (start, end) = (y, y + height);
        y = end;
        let sizes = state.books[row.book].sizes();
        if end <= from || start >= to || row.index >= sizes.len() {
            continue;
        }
        // 往下的按次序，上面的放到最后。
        let order = if end > top {
            start - top
        } else {
            to + top - end
        };
        let slot = slot(state.books[row.book].serial, row.index);
        near.push((order, slot, (width, height)));
    }
    near.sort_by(|left, right| left.0.total_cmp(&right.0));
    near.into_iter()
        .map(|(_, slot, size)| (slot, size))
        .collect()
}
