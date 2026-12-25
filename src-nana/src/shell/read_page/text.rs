//! 文字书：打开以后交给排版模块（`book_text.rs`）分成页，页再走和漫画一样的路。
//!
//! 字体、字号、行距、翻法和舞台大小合成一份 [`Setting`]，和手上那份排版不一样了就重新排，一次只有一份在路上；
//! 窗口拖动时中间的大小不会排队，排好以前先放着旧的页。排好以后按记着的位置（第几节第几段第几个字）停回原处。

use std::sync::Arc;

use super::outline::Mark;
use super::pages::ReadEffect;
use super::scroll::{WIDEST, spot_of};
use super::{Book, Layout, ReadState};
use crate::book_text::{Contents, Flow, Paper, Place, Setting, Typeset};
use crate::shell::read_page::ways::PaperPick;

/// 浅色和深色主题下「跟主题」的纸。
const LIGHT: Paper = paper([0xfa, 0xf8, 0xf3], [0x26, 0x24, 0x1f]);
const NIGHT: Paper = paper([0x1b, 0x1c, 0x22], [0xcf, 0xd1, 0xd6]);
const CREAM: Paper = paper([0xf3, 0xea, 0xd7], [0x33, 0x29, 0x1a]);
const GRAY: Paper = paper([0xdf, 0xe2, 0xe6], [0x24, 0x27, 0x2d]);

const fn paper(paper: [u8; 3], ink: [u8; 3]) -> Paper {
    Paper { paper, ink }
}

/// 选的纸是什么颜色。
pub(super) fn paper_of(pick: PaperPick, dark: bool) -> Paper {
    match pick {
        PaperPick::Theme if dark => NIGHT,
        PaperPick::Theme => LIGHT,
        PaperPick::Cream => CREAM,
        PaperPick::Gray => GRAY,
        PaperPick::Dark => NIGHT,
    }
}

/// 一本文字书手上有的。
#[derive(Clone, Debug, Default)]
pub(super) struct Text {
    pub(super) contents: Option<Arc<Contents>>,
    pub(super) set: Option<Arc<Typeset>>,
    /// 在路上的那一份照什么排。
    asked: Option<Setting>,
    /// 手上的画面用的纸，和两页之间有没有书缝的影子。
    paper: Option<(Paper, bool)>,
}

/// 画一页要的：分好的页、纸色和书缝。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Sheet {
    pub typeset: Arc<Typeset>,
    pub paper: Paper,
    pub fold: bool,
}

impl Book {
    pub(super) fn typeset(&self) -> Option<&Arc<Typeset>> {
        self.text.as_ref()?.set.as_ref()
    }

    /// 取页时带上的排版，图片书没有。
    pub(super) fn sheet(&self) -> Option<Sheet> {
        let text = self.text.as_ref()?;
        let (paper, fold) = text.paper?;
        Some(Sheet {
            typeset: text.set.clone()?,
            paper,
            fold,
        })
    }
}

impl ReadState {
    pub(super) fn is_text(&self) -> bool {
        self.book().is_some_and(|book| book.text.is_some())
    }

    /// 现在用的纸。
    pub(super) fn paper(&self) -> Paper {
        paper_of(self.ways.text.paper, self.dark)
    }

    /// 正在看的书带着字体。
    pub(super) fn has_font(&self) -> bool {
        let text = self.book().and_then(|book| book.text.as_ref());
        text.and_then(|text| text.contents.as_ref())
            .is_some_and(|contents| contents.has_font())
    }

    /// 现在该照什么排。
    fn setting(&self) -> Setting {
        let ways = &self.ways.text;
        let (width, height) = self.stage();
        let (flow, page) = match self.ways.text.layout {
            Layout::Double => (Flow::Spread, ((width / 2.0).floor(), height.floor())),
            Layout::Single => (Flow::Single, (width.floor(), height.floor())),
            // 往下读时一页多高和舞台没关系，只有宽变了才重排。
            Layout::Strip => (Flow::Strip, (width.min(WIDEST).floor(), WIDEST)),
        };
        Setting {
            face: ways.face,
            size: f32::from(ways.size(self.full)),
            leading: ways.leading,
            flow,
            page: (page.0.max(120.0), page.1.max(120.0)),
        }
    }

    /// 用户翻页或滚动以后，记下看到书里的哪里。图片书没有。
    pub(super) fn note_place(&mut self) {
        let Some(set) = self.book().and_then(Book::typeset).cloned() else {
            self.place = None;
            return;
        };
        if self.way.layout != Layout::Strip {
            self.place = Some(set.place(self.page, 0.0));
            return;
        }
        let first = spot_of(self, 0).row;
        let count = self.sizes().len();
        // 视口顶上还在前一本或两本之间时，算这一本的开头；已经到了后面时算末尾那一页。
        self.place = Some(match self.spot.row.checked_sub(first) {
            None => set.place(0, 0.0),
            Some(row) if row < count => set.place(row, self.spot.within),
            Some(_) => set.place(count.saturating_sub(1), 0.0),
        });
    }

    /// 停到书里的这个位置。图片书和还没排好的不动。
    pub(super) fn settle_on(&mut self, place: Place) {
        let Some(set) = self.book().and_then(Book::typeset) else {
            return;
        };
        let (page, within) = set.find(place);
        self.place = Some(place);
        self.page = page;
        self.page = self.showing().0;
        self.spot = spot_of(self, page);
        self.spot.within = within;
    }
}

/// 打开了：先留着，排好才有页。
pub(super) fn opened(state: &mut ReadState, id: u64, result: Result<Arc<Contents>, String>) {
    let Some(book) = state.books.iter_mut().find(|book| book.id == id) else {
        eprintln!("Nana 这本书已经不看了，内容不用了");
        return;
    };
    match result {
        Ok(contents) => book.text.get_or_insert_default().contents = Some(contents),
        Err(error) => {
            eprintln!("Nana 打不开书：{}：{error}", book.path);
            book.pages = Some(Err(error));
        }
    }
}

/// 归约收尾：换了纸就重画，要照别的样子排时叫后台排。
pub(super) fn arrange(state: &mut ReadState) {
    if state.books.iter().all(|book| book.text.is_none()) {
        return;
    }
    let wanted = state.setting();
    // 页面上像摊开的一本书，全屏时纸铺满窗口，没有缝。
    let paper = (state.paper(), !state.full);
    for at in 0..state.books.len() {
        let serial = state.next_serial();
        let book = &mut state.books[at];
        let Some(text) = &mut book.text else {
            continue;
        };
        if text.paper != Some(paper) {
            text.paper = Some(paper);
            book.serial = serial;
        }
        let Some(contents) = text.contents.clone() else {
            continue;
        };
        let same = text.set.as_ref().is_some_and(|set| set.setting == wanted);
        if text.asked.is_none() && !same && !matches!(book.pages, Some(Err(_))) {
            text.asked = Some(wanted);
            state.effects.push(ReadEffect::Set {
                book: book.id,
                contents,
                setting: wanted,
            });
        }
    }
}

/// 排好了：换上新的页，停回原来看的地方。
pub(super) fn set(state: &mut ReadState, id: u64, result: Result<Arc<Typeset>, String>) {
    let Some(at) = state.books.iter().position(|book| book.id == id) else {
        eprintln!("Nana 这本书已经不看了，排好的页不用了");
        return;
    };
    let ready = state.ready();
    // 正在看的那一页在整列里是这一本的第几行，前面的书变长变短以后还是它。
    let row = state.spot.row.saturating_sub(spot_of(state, 0).row);
    let serial = state.next_serial();
    let book = &mut state.books[at];
    let Some(text) = &mut book.text else {
        return;
    };
    text.asked = None;
    match result {
        Ok(typeset) => {
            book.serial = serial;
            book.pages = Some(Ok(typeset.sizes().into_iter().map(Some).collect()));
            book.outline = Arc::new(marks(&typeset));
            text.set = Some(typeset);
        }
        Err(error) => {
            eprintln!("Nana 书排不了版：{}：{error}", book.path);
            book.pages = Some(Err(error));
            return;
        }
    }
    if !ready {
        return;
    }
    if at == state.at {
        state.settle_on(state.place.unwrap_or_default());
    } else if at < state.at {
        state.spot.row = spot_of(state, 0).row + row;
    }
}

/// 目录里的每一条在第几页。
fn marks(typeset: &Typeset) -> Vec<Mark> {
    let outline = typeset.contents().outline.iter();
    outline
        .map(|heading| {
            let place = Place {
                section: heading.section,
                block: heading.block,
                char: 0,
            };
            let page = typeset.find(place).0;
            Mark {
                title: heading.title.clone(),
                level: heading.level,
                page,
                place: Some(place),
                percent: percent(typeset.fraction(page)),
            }
        })
        .collect()
}

/// 四舍五入到百分之几。
pub(super) fn percent(fraction: f32) -> u32 {
    (fraction.clamp(0.0, 1.0) * 100.0).round() as u32
}
