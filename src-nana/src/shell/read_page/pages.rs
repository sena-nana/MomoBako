//! 要取哪几页，取回来的画面留哪几张。
//!
//! 一次只有一批在路上，眼前的在先，再是前后几开；翻得快时中间的那些不会排队。画面照要显示的大小缩好，
//! 进全屏变大了再取一次，取到以前先画小的。离得远的画面丢掉。

use std::collections::BTreeMap;
use std::sync::Arc;

use super::outline::Mark;
use super::spread::{self, Size};
use super::text::{self, Sheet};
use super::ways::Direction;
use super::{Layout, ReadState, scroll};
use crate::book_text::{Contents, Setting};
use crate::shell::PreviewPixels;

/// 一批最多几页：双页的一开。
const BATCH: usize = 2;
/// 悬停小图最多留几张。
const MINIS: usize = 60;
/// 悬停小图最大多大。
pub(super) const MINI: (f32, f32) = (92.0, 130.0);
/// 要的比手上的大出这么多才重取。
const GROWN: f32 = 1.15;

/// 一张纹理最多多少行。很长的条漫页切成几段接着画，每段多带一行压住接缝，加上这一行正好是纹理上限。
const PIECE: u32 = 8191;

/// 这么高的画面切成的几段：从第几行起、有几行。
pub(crate) fn pieces(height: u32) -> impl Iterator<Item = (u32, u32)> {
    (0..height.div_ceil(PIECE).max(1)).map(move |piece| {
        let top = piece * PIECE;
        (top, (height - top).min(PIECE + 1))
    })
}

/// 一张画面：哪一本的第几页，是不是悬停用的小图。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PageSlot {
    pub(crate) book: u64,
    pub(crate) index: usize,
    pub(crate) small: bool,
}

impl PageSlot {
    /// 宿主纹理槽的名字。
    pub(crate) fn name(&self) -> String {
        let size = if self.small { "mini" } else { "page" };
        format!("book-{size}:{}:{}", self.book, self.index)
    }

    /// 切成几段的画面，后面几段的槽名。
    pub(crate) fn piece(&self, piece: usize) -> String {
        match piece {
            0 => self.name(),
            _ => format!("{}+{piece}", self.name()),
        }
    }
}

/// 取回来的一页，已经缩好。产品里像素在归约以前被宿主拿走上传，留在状态里的只有离屏场景。
#[derive(Clone, Debug)]
pub struct PageFrame {
    pub width: u32,
    pub height: u32,
    /// 缩小以前的宽高。
    pub natural: (u32, u32),
    pub rgba: Vec<u8>,
}

/// 要后台做的事。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ReadEffect {
    List {
        book: u64,
        repo_id: String,
        path: String,
        /// 文字书：读出整本的内容，不是列页。
        text: bool,
        /// 忘掉上次的失败，重新打开。
        retry: bool,
    },
    /// 给文字书分页。
    Set {
        book: u64,
        contents: Arc<Contents>,
        setting: Setting,
    },
    Take {
        ask: PageAsk,
        repo_id: String,
        path: String,
        /// 文字书的页自己画。
        sheet: Option<Sheet>,
    },
    /// 记下翻页方式。
    PersistWays,
}

/// 一批要取的页。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PageAsk {
    pub id: u64,
    pub book: u64,
    pub small: bool,
    /// 忘掉这本书以前取不出来的页，重新取。
    pub retry: bool,
    /// 第几页，和在界面上显示多大。
    pub pages: Vec<(usize, (f32, f32))>,
}

/// 一页画什么。
#[derive(Clone, Debug, Default)]
pub(super) enum Face {
    #[default]
    Blank,
    /// 宿主纹理槽里有，画面有这么多行。
    Texture(u32),
    Pixels(Arc<PreviewPixels>),
    Failed(String),
}

impl PartialEq for Face {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Blank, Self::Blank) => true,
            (Self::Texture(left), Self::Texture(right)) => left == right,
            (Self::Pixels(left), Self::Pixels(right)) => Arc::ptr_eq(left, right),
            (Self::Failed(left), Self::Failed(right)) => left == right,
            _ => false,
        }
    }
}

#[derive(Clone, Debug)]
struct Kept {
    face: Face,
    /// 照这么大取的，和原图还有没有更细的。
    size: (f32, f32),
    finer: bool,
}

/// 手上的画面和在路上的那两批（整页一批，小图一批）。
#[derive(Clone, Debug, Default)]
pub(super) struct Shelf {
    kept: BTreeMap<PageSlot, Kept>,
    sent: [Option<PageAsk>; 2],
    /// 用户点了重试，下一批带上。
    retry: bool,
}

impl Shelf {
    pub(super) fn keeps(&self, slot: &PageSlot) -> bool {
        self.kept
            .get(slot)
            .is_some_and(|kept| matches!(kept.face, Face::Texture(_)))
    }

    pub(super) fn asked(&self, id: u64, index: usize) -> Option<PageSlot> {
        let sent = self.sent.iter().flatten().find(|ask| ask.id == id)?;
        sent.pages.iter().find(|(one, _)| *one == index)?;
        Some(PageSlot {
            book: sent.book,
            index,
            small: sent.small,
        })
    }

    /// 现在能画的。
    pub(super) fn face(&self, slot: PageSlot) -> Face {
        self.kept
            .get(&slot)
            .map_or(Face::Blank, |kept| kept.face.clone())
    }

    pub(super) fn fail(&mut self, slot: PageSlot, reason: String) {
        if let Some(kept) = self.kept.get_mut(&slot) {
            kept.face = Face::Failed(reason);
            kept.finer = false;
        }
    }

    /// 还没有，或者要显示得更大了。
    fn lacks(&self, slot: PageSlot, size: (f32, f32)) -> bool {
        match self.kept.get(&slot) {
            None => true,
            Some(kept) => kept.finer && size.1 > kept.size.1 * GROWN,
        }
    }
}

/// 一页在哪张纹理上。
pub(super) fn slot(book: u64, index: usize) -> PageSlot {
    PageSlot {
        book,
        index,
        small: false,
    }
}

fn mini(book: u64, index: usize) -> PageSlot {
    PageSlot {
        small: true,
        ..slot(book, index)
    }
}

/// 悬停的那一页画什么：整页的在手上时用它。
pub(super) fn hovered(state: &ReadState) -> Option<(usize, PageSlot, Face)> {
    let index = state.hover?;
    let book = state.book()?.serial;
    let whole = slot(book, index);
    match state.shelf.face(whole) {
        face @ (Face::Texture(_) | Face::Pixels(_)) => Some((index, whole, face)),
        _ => {
            let small = mini(book, index);
            Some((index, small, state.shelf.face(small)))
        }
    }
}

/// 列出来的一本。
#[derive(Clone, Debug, Default)]
pub struct Listing {
    pub(crate) pages: Vec<Size>,
    /// 目录：叫什么、第几层、第几页。
    pub(crate) outline: Vec<(String, u8, usize)>,
    /// 书自己写的从哪边翻，`rtl` 或 `ltr`。
    pub(crate) direction: Option<String>,
}

pub(super) fn listed(state: &mut ReadState, id: u64, result: Result<Listing, String>) {
    let Some(book) = state.books.iter_mut().find(|book| book.id == id) else {
        eprintln!("Nana 这本书已经不看了，页的清单不用了");
        return;
    };
    let result = result.and_then(|listing| {
        let count = listing.pages.len();
        if count == 0 {
            return Err("里面没有能看的页".to_string());
        }
        let outline = listing.outline.into_iter();
        let marks = outline.map(|(title, level, page)| {
            let page = page.min(count - 1);
            Mark {
                title,
                level,
                page,
                place: None,
                percent: text::percent(page as f32 / count as f32),
            }
        });
        book.outline = Arc::new(marks.collect());
        book.direction = listing.direction.as_deref().and_then(Direction::parse);
        Ok(listing.pages)
    });
    if let Err(error) = &result {
        eprintln!("Nana 列不出书里的页：{}：{error}", book.path);
    }
    book.pages = Some(result);
}

pub(super) fn taken(
    state: &mut ReadState,
    id: u64,
    pages: Vec<(usize, Result<PageFrame, String>)>,
) {
    let sent = state.shelf.sent.iter_mut();
    let Some(ask) = sent
        .filter(|sent| sent.as_ref().is_some_and(|ask| ask.id == id))
        .find_map(Option::take)
    else {
        eprintln!("Nana 这几页已经不看了，画面不用了");
        return;
    };
    for (index, size) in ask.pages {
        let slot = PageSlot {
            book: ask.book,
            index,
            small: ask.small,
        };
        let result = pages.iter().find(|(one, _)| *one == index);
        let (face, finer) = match result.map(|(_, result)| result) {
            Some(Ok(frame)) => {
                measured(state, ask.book, index, frame.natural);
                let finer = frame.natural.1 > frame.height;
                (face_of(frame), finer)
            }
            failed => {
                let reason = match failed {
                    Some(Err(error)) => error.clone(),
                    _ => "没有这一页".to_string(),
                };
                eprintln!("Nana 第 {} 页取不出来：{reason}", index + 1);
                // 手上已经有小一点的，接着用它，也不再要更大的。
                if let Some(kept) = state.shelf.kept.get_mut(&slot)
                    && matches!(kept.face, Face::Texture(_) | Face::Pixels(_))
                {
                    kept.finer = false;
                    continue;
                }
                (Face::Failed(reason), false)
            }
        };
        state.shelf.kept.insert(slot, Kept { face, size, finer });
    }
}

/// 像素被宿主拿走的画在纹理上。
fn face_of(frame: &PageFrame) -> Face {
    if frame.rgba.is_empty() {
        return Face::Texture(frame.height);
    }
    Face::Pixels(Arc::new(PreviewPixels {
        width: frame.width,
        height: frame.height,
        rgba: frame.rgba.clone(),
        natural: None,
    }))
}

/// 真的宽高到了，以它为准。
fn measured(state: &mut ReadState, serial: u64, index: usize, natural: (u32, u32)) {
    let book = state.books.iter_mut().find(|book| book.serial == serial);
    let Some(Ok(pages)) = book.and_then(|book| book.pages.as_mut()) else {
        return;
    };
    if let Some(size) = pages.get_mut(index) {
        *size = Some(natural);
    }
}

/// 整本读不出来时重新列；只是有几页取不出来时，这本书没成的都再取一次。
pub(super) fn retry(state: &mut ReadState) {
    let repo_id = state.repo_id.clone();
    let Some(book) = state.books.get_mut(state.at) else {
        return;
    };
    if matches!(book.pages, Some(Err(_))) {
        book.pages = None;
        book.text = book.text.is_some().then(Default::default);
        state.effects.push(ReadEffect::List {
            book: book.id,
            repo_id,
            path: book.path.clone(),
            text: book.text.is_some(),
            retry: true,
        });
        return;
    }
    let serial = book.serial;
    state
        .shelf
        .kept
        .retain(|slot, kept| slot.book != serial || !matches!(kept.face, Face::Failed(_)));
    state.shelf.retry = true;
}

/// 丢掉离得远的画面，没有在路上的就排下一批。
pub(super) fn schedule(state: &mut ReadState) {
    let wanted = wanted(state);
    let sent = state.shelf.sent[0].clone();
    state.shelf.kept.retain(|slot, _| {
        slot.small
            || wanted.iter().any(|(one, _)| one == slot)
            || sent.as_ref().is_some_and(|ask| {
                ask.book == slot.book && ask.pages.iter().any(|(index, _)| *index == slot.index)
            })
    });
    drop_minis(state);
    if state.shelf.sent[0].is_none() {
        let lacking = wanted
            .into_iter()
            .filter(|(slot, size)| state.shelf.lacks(*slot, *size))
            .collect::<Vec<_>>();
        ask(state, false, lacking);
    }
    let hovered = hovered(state).filter(|(_, slot, _)| slot.small);
    if let (None, Some((_, slot, Face::Blank))) = (&state.shelf.sent[1], hovered) {
        ask(state, true, vec![(slot, MINI)]);
    }
}

/// 小图留得下最近这几十张，多了丢掉离指针最远的。
fn drop_minis(state: &mut ReadState) {
    let near = state.hover.unwrap_or_default();
    let minis = state.shelf.kept.keys().filter(|slot| slot.small);
    let mut minis = minis.copied().collect::<Vec<_>>();
    if minis.len() > MINIS {
        minis.sort_unstable_by_key(|slot| slot.index.abs_diff(near));
        for slot in minis.drain(MINIS..) {
            state.shelf.kept.remove(&slot);
        }
    }
}

/// 排一批：同一本里最要紧的几页。
fn ask(state: &mut ReadState, small: bool, lacking: Vec<(PageSlot, (f32, f32))>) {
    let Some(serial) = lacking.first().map(|(slot, _)| slot.book) else {
        return;
    };
    let Some(book) = state.books.iter().find(|book| book.serial == serial) else {
        return;
    };
    let (path, repo_id) = (book.path.clone(), state.repo_id.clone());
    let sheet = book.sheet();
    let ask = PageAsk {
        id: state.next_serial(),
        book: serial,
        small,
        retry: std::mem::take(&mut state.shelf.retry),
        pages: lacking
            .into_iter()
            .filter(|(slot, _)| slot.book == serial)
            .take(BATCH)
            .map(|(slot, size)| (slot.index, size))
            .collect(),
    };
    state.shelf.sent[usize::from(small)] = Some(ask.clone());
    state.effects.push(ReadEffect::Take {
        ask,
        repo_id,
        path,
        sheet,
    });
}

/// 该在手上的页和各显示多大，要紧的在前。
fn wanted(state: &ReadState) -> Vec<(PageSlot, (f32, f32))> {
    if !state.ready() {
        return Vec::new();
    }
    if state.way.layout == Layout::Strip {
        return scroll::wanted(state);
    }
    let Some(book) = state.book() else {
        return Vec::new();
    };
    let all = state.spreads();
    let at = spread::spread_at(&all, state.page);
    // 眼前、后一开、前一开，再往后两开。
    [
        Some(at),
        Some(at + 1),
        at.checked_sub(1),
        Some(at + 2),
        Some(at + 3),
    ]
    .into_iter()
    .flatten()
    .filter_map(|index| all.get(index))
    .flat_map(|spread| fitted(book.sizes(), *spread, state.stage(), book.text.is_some()))
    .map(|(index, size)| (slot(book.serial, index), size))
    .collect()
}

/// 一开里的几页，各显示多大。`exact` 时不放大：文字书的页照舞台排的，差一两个点就会把字拉糊。
pub(super) fn fitted(
    sizes: &[Size],
    (first, second): spread::Spread,
    room: (f32, f32),
    exact: bool,
) -> Vec<(usize, (f32, f32))> {
    let pages = [Some(first), second]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    if exact {
        let own = pages.iter().filter_map(|index| {
            let (width, height) = sizes.get(*index).copied().flatten()?;
            Some((*index, (width as f32, height as f32)))
        });
        let own = own.collect::<Vec<_>>();
        let width = own.iter().map(|(_, size)| size.0).sum::<f32>();
        if own.len() == pages.len() && width <= room.0 && own.iter().all(|one| one.1.1 <= room.1) {
            return own;
        }
    }
    let aspects = pages
        .iter()
        .map(|index| spread::aspect(sizes.get(*index).copied().flatten()))
        .collect::<Vec<_>>();
    pages.into_iter().zip(spread::fit(&aspects, room)).collect()
}

/// 测试用：当成这一页正在路上。
#[cfg(test)]
pub(super) fn expect(state: &mut ReadState, id: u64, slot: PageSlot) {
    state.shelf.sent[usize::from(slot.small)] = Some(PageAsk {
        id,
        book: slot.book,
        small: slot.small,
        retry: false,
        pages: vec![(slot.index, (1.0, 1.0))],
    });
}
