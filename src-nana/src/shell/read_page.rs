//! 书的预览页：一页一页的画面在左上，控制叠在画面底下，下面是第几卷和各卷的封面，右边是系列和这个文件的信息。
//!
//! 页由取页插件给（清单 `contributes.pageReader`）：先列出有哪几页，再要哪几页取哪几页。这里管开着哪一本、
//! 看到第几页、怎么翻，画面以外的部分和视频页共用（`media_page.rs`）。插件自己画预览的素材不用这一页。
//!
//! 文字书（清单 `contributes.textReader`）的插件给的是一节节段落，宿主排成页（`book_text.rs`），以后就和别的
//! 书一样翻。
//!
//! 连着往下读时，一本完了下面接着下一本：看到下一本的页时，这一页才换到那个素材，画面不动。
//! - `read_page/spread.rs`：摊开和位置的算术；
//! - `read_page/ways.rs`：翻页方式；
//! - `read_page/text.rs`：文字书的排版和纸色；
//! - `read_page/outline.rs`：目录，现在在哪一章；
//! - `read_page/pages.rs`：要取哪几页、取回来的画面留哪几张；
//! - `read_page/place.rs`：翻页、换卷和记到第几页；
//! - `read_page/scroll.rs`：连着往下读时滚到哪了；
//! - `read_page/stage.rs`：画面和叠在上面的控制；
//! - `read_page/looks.rs`：画面上的颜色，文字书跟着纸走；
//! - `read_page/type_menu.rs`：文字书的字体、字号、行距、纸色和翻法；
//! - `read_page/outline_menu.rs`、`read_page/chapters.rs`：目录的单子和舞台下面的几章；
//! - `read_page/strip.rs`：连着往下读的那一列；
//! - `read_page/full.rs`：全屏。

use std::sync::Arc;

use nana_ui::runtime::view::{AnyView, Signal, signal};

use crate::backend::services::repository::AssetDetail;
use crate::book_text::{Contents, Place, Typeset};

use super::media_page::{self, Frame, Medium, PageSignals, TOP};
use super::plugin_ui::UiPlace;
use super::work_page::PageParts;
use super::{ShellMessage, ShellViewModel, files_view};

mod chapters;
mod full;
mod looks;
pub(super) use looks::{Look, paint};
mod outline;
mod outline_menu;
mod pages;
mod place;
mod scroll;
mod spread;
mod stage;
mod strip;
mod text;
mod type_menu;
mod ways;

pub(super) use full::book_full;
use outline::Mark;
pub(super) use outline::{bookish, headline, own_title};
pub(crate) use pages::pieces;
pub use pages::{Listing, PageFrame, PageSlot};
pub(crate) use pages::{PageAsk, ReadEffect};
pub(super) use place::{arrow, clicked, wheel};
pub(crate) use scroll::follow;
pub(super) use scroll::{strip as strip_node, target as scroll_target};
use spread::{Size, Spot, Spread};
pub(super) use stage::{ReadSignals, STAGE, SURFACE};
pub(crate) use text::Sheet;
#[cfg(any(test, feature = "acceptance"))]
pub(crate) use ways::PaperPick;
use ways::{Direction, Way};
pub use ways::{Layout, Pick};
pub(crate) use ways::{Ways, ways_path};

/// 画面下面至少留这么高，名字和一排封面露得出来。
const BELOW: f32 = 256.0;
/// 窗口再矮，画面也不低于这么高。
const LOWEST: f32 = 200.0;
/// 舞台还没排版时先当成这么大。
const STAGE_SIZE: (f32, f32) = (832.0, 576.0);

#[derive(Clone, Debug)]
pub enum ReadMessage {
    /// 列好了一本有哪几页。
    Listed {
        book: u64,
        result: Result<Listing, String>,
    },
    /// 读出了一本文字书的内容。
    #[doc(hidden)]
    Opened {
        book: u64,
        result: Result<TextContents, String>,
    },
    /// 文字书分好了页。
    #[doc(hidden)]
    Set {
        book: u64,
        result: Result<TextPages, String>,
    },
    /// 主题换成了深色或浅色，「跟主题」的纸跟着变。
    Dark(bool),
    /// 目录开或关。
    Outline(bool),
    /// 到目录里的第几条。
    Jump(usize),
    /// 取回了几页，每一页各有成败。
    Taken {
        ask: u64,
        pages: Vec<(usize, Result<PageFrame, String>)>,
    },
    /// 画面传不进显卡。
    Unusable(Vec<PageSlot>),
    /// 舞台排版后的宽高。
    Sized {
        full: bool,
        width: f32,
        height: f32,
    },
    /// 往后（正）或往前翻一开。
    Step(i32),
    /// 进度线上点了哪一页。
    Go(usize),
    /// 指针停在进度线的哪一页上。
    Hover(Option<usize>),
    /// 连着往下读时滚到了别处。
    Scrolled {
        at_end: bool,
        /// 这一本的最后一页露出了底边。
        ended: bool,
    },
    Pick(Pick),
    Retry,
}

/// 一本文字书的内容，和分好的页。模块外面只转交。
#[derive(Clone, Debug)]
pub struct TextContents(pub(crate) Arc<Contents>);
#[derive(Clone, Debug)]
pub struct TextPages(pub(crate) Arc<Typeset>);

pub(crate) fn read_message(message: ReadMessage) -> ShellMessage {
    ShellMessage::Read(message)
}

/// 开着的一本。
#[derive(Clone, Debug)]
struct Book {
    /// 每打开一次一个新号，旧的结果按它认出来。
    id: u64,
    /// 这一批画面的号。文字书重新排过、换了纸就换一个，旧画面不会当成新的。
    serial: u64,
    path: String,
    /// 素材编号，读到详情以前是空的。
    asset_id: String,
    /// 「第 3 卷」。
    name: String,
    thumbnail: Option<String>,
    /// 每一页的宽高，还没列好时没有。
    pages: Option<Result<Vec<Size>, String>>,
    outline: Arc<Vec<Mark>>,
    /// 书自己写的从哪边翻。
    direction: Option<Direction>,
    /// 文字书才有。
    text: Option<text::Text>,
}

impl Book {
    fn sizes(&self) -> &[Size] {
        match &self.pages {
            Some(Ok(pages)) => pages,
            _ => &[],
        }
    }
}

/// 阅读页的状态。
#[derive(Clone, Debug, Default)]
pub struct ReadState {
    ways: Ways,
    way: Way,
    repo_id: String,
    /// 这一套书的身份，方向按它记。
    series: String,
    /// 开着的书，次序和组里一样。连着往下读时后面接着下一本，别的时候只有一本。
    books: Vec<Book>,
    /// 正在看的是第几本。
    at: usize,
    /// 文件的修改时间，变了要重新列。
    stamp: String,
    /// 正在看的那一页。双页时是这一开的第一页。
    page: usize,
    /// 文字书看到了哪里，重新排过以后停回这里。
    place: Option<Place>,
    /// 现在是深色主题。
    dark: bool,
    /// 开着的单子是目录，不是翻页方式。
    outline_open: bool,
    /// 从哪一页看起还没定：要等列出有几页，也等素材详情里的进度。
    start: Option<Start>,
    /// 连着往下读时自己换到的下一本，换过去时画面不动。
    following: Option<String>,
    shelf: pages::Shelf,
    hover: Option<usize>,
    /// 页面上和全屏的舞台各多大。
    stages: [Option<(f32, f32)>; 2],
    full: bool,
    spot: Spot,
    /// 上次报告滚动时离顶上多远。
    noted: f32,
    /// 连着往下读时，这一本已经看到了末尾。
    ended: bool,
    /// 第几次要求滚到 `spot`，和上次要求时的排法。
    scroll_seq: u64,
    laid: Option<scroll::Laid>,
    /// 滚轮攒下的，够一格才翻。
    turned: f32,
    serial: u64,
    effects: Vec<ReadEffect>,
}

/// 从哪一页看起。
#[derive(Clone, Debug, PartialEq)]
enum Start {
    /// 接着上次看，看完了的和没看过的从头。
    Resume,
    /// 从后一本翻回来，停在最后一页。
    Last,
    /// 文件变过，还停在这一页。
    At(usize),
    /// 文字书的文件变过，还停在这里。
    Place(Place),
}

impl ReadState {
    pub(crate) fn load_ways(&mut self, ways: Ways) {
        self.ways = ways;
    }

    pub(crate) fn ways(&self) -> &Ways {
        &self.ways
    }

    pub(crate) fn take_effects(&mut self) -> Vec<ReadEffect> {
        std::mem::take(&mut self.effects)
    }

    /// 在路上的那一批里的一页是哪张画面。
    pub(crate) fn asked(&self, ask: u64, index: usize) -> Option<PageSlot> {
        self.shelf.asked(ask, index)
    }

    /// 这一页的画面还要不要。
    pub(crate) fn keeps(&self, slot: &PageSlot) -> bool {
        self.shelf.keeps(slot)
    }

    /// 验收场景停在这一页的几成处。
    pub(super) fn rest_at(&mut self, within: f32) {
        self.spot.within = within;
        self.scroll_seq += 1;
    }

    /// 归约知道的主题深浅。
    pub(crate) fn dark(&self) -> bool {
        self.dark
    }

    fn book(&self) -> Option<&Book> {
        self.books.get(self.at)
    }

    /// 正在看的这一本每一页的宽高。
    fn sizes(&self) -> &[Size] {
        self.book().map_or(&[], Book::sizes)
    }

    /// 列好了，也知道从哪一页看起。
    fn ready(&self) -> bool {
        self.start.is_none() && !self.sizes().is_empty()
    }

    fn spreads(&self) -> Vec<Spread> {
        let paired = self.way.layout == Layout::Double;
        if self.is_text() {
            // 每一页都一样大，照左右页排好了，宽过高也不是横着印的一整开。
            return spread::spreads(
                &vec![None; self.sizes().len()],
                paired,
                self.way.cover_alone,
            );
        }
        spread::spreads(self.sizes(), paired, self.way.cover_alone)
    }

    /// 眼前这几页：第一页和最后一页。
    fn showing(&self) -> (usize, usize) {
        if self.way.layout != Layout::Double {
            return (self.page, self.page);
        }
        let all = self.spreads();
        match all.get(spread::spread_at(&all, self.page)) {
            Some((first, second)) => (*first, second.unwrap_or(*first)),
            None => (self.page, self.page),
        }
    }

    fn stage(&self) -> (f32, f32) {
        self.stages[usize::from(self.full)].unwrap_or(STAGE_SIZE)
    }

    fn next_serial(&mut self) -> u64 {
        self.serial += 1;
        self.serial
    }
}

/// 取页插件或文字书插件读这种文件。普通压缩包要元数据里有页数才算。
fn readable(model: &ShellViewModel, extension: &str, counted: bool) -> bool {
    declares(model, "pageReader", extension, counted)
        || declares(model, "textReader", extension, false)
}

/// 这个文件由文字书插件读。
fn text_book(model: &ShellViewModel, path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, extension)| declares(model, "textReader", extension, false))
}

/// 开着的插件有没有在清单的 `reader` 里写着这种扩展名。`counted` 时压缩包也算。
pub(super) fn declares(
    model: &ShellViewModel,
    reader: &str,
    extension: &str,
    counted: bool,
) -> bool {
    model
        .admin
        .plugins
        .iter()
        .filter(|plugin| plugin.enabled)
        .filter_map(|plugin| plugin.contributes.get(reader))
        .any(|reader| {
            let lists = |key: &str| {
                let listed = reader.get(key).and_then(serde_json::Value::as_array);
                listed.into_iter().flatten().any(|item| {
                    let item = item.as_str().unwrap_or_default();
                    item.trim_start_matches('.').eq_ignore_ascii_case(extension)
                })
            };
            lists("extensions") || counted && lists("archives")
        })
}

/// 这个文件是不是书。`metadata` 用来看有没有页数。
pub(super) fn is_book(
    model: &ShellViewModel,
    path: &str,
    metadata: impl Fn(&str) -> Option<serde_json::Value>,
) -> bool {
    let Some((_, extension)) = path.rsplit_once('.') else {
        return false;
    };
    let counted = || {
        metadata("pageCount")
            .and_then(|count| count.as_f64())
            .is_some_and(|count| count > 0.0)
    };
    readable(model, extension, false) || readable(model, extension, true) && counted()
}

/// 刚读回详情的这个文件是书，而且没有插件要自己画。
pub(super) fn is_book_detail(model: &ShellViewModel, detail: &AssetDetail) -> bool {
    model.plugin_ui.surface(&UiPlace::Preview).is_none()
        && is_book(model, &detail.summary.path, |key| {
            let entry = detail.metadata.iter().find(|entry| entry.key == key);
            entry.map(|entry| entry.value.clone())
        })
}

/// 正在预览的书用这一页。
pub(super) fn shown(model: &ShellViewModel) -> bool {
    files_view::previewing(model)
        && model.plugin_ui.surface(&UiPlace::Preview).is_none()
        && model.inspect.open_path().is_some_and(|path| {
            is_book(model, path, |key| {
                super::inspect_metadata_view::current_card_metadata(model).remove(key)
            }) || turning_to(model, path)
        })
}

/// 从一本换到同一套的另一本，详情还没回来，不知道有没有页数：先接着当书，免得闪回压缩包的目录。
fn turning_to(model: &ShellViewModel, path: &str) -> bool {
    let extension = path.rsplit_once('.').map_or("", |(_, extension)| extension);
    !model.read.books.is_empty()
        && model.inspect.current_asset_id().is_none()
        && readable(model, extension, true)
}

/// 有页可看，画面上的控制停一会儿会隐去。
pub(super) fn turning(model: &ShellViewModel) -> bool {
    model.read.ready() && shown(model)
}

/// 能全屏看：还在读取时先全屏等着，读不出来时不行。
pub(super) fn can_full(model: &ShellViewModel) -> bool {
    let failed = model
        .read
        .book()
        .is_some_and(|book| matches!(book.pages, Some(Err(_))));
    shown(model) && !failed
}

pub(super) fn reduce(model: &mut ShellViewModel, message: ReadMessage) {
    match message {
        ReadMessage::Listed { book, result } => pages::listed(&mut model.read, book, result),
        ReadMessage::Opened { book, result } => {
            text::opened(&mut model.read, book, result.map(|contents| contents.0));
        }
        ReadMessage::Set { book, result } => {
            text::set(&mut model.read, book, result.map(|pages| pages.0));
        }
        ReadMessage::Dark(dark) => model.read.dark = dark,
        ReadMessage::Outline(open) => open_outline(model, open),
        ReadMessage::Jump(index) => place::jump(model, index),
        ReadMessage::Taken { ask, pages } => pages::taken(&mut model.read, ask, pages),
        ReadMessage::Unusable(slots) => {
            for slot in slots {
                model.read.shelf.fail(slot, "画面太大，显示不了".into());
            }
        }
        ReadMessage::Sized {
            full,
            width,
            height,
        } => {
            // 藏起来的舞台量出来是 0，不是新尺寸。
            if width > 0.0 && height > 0.0 {
                model.read.stages[usize::from(full)] = Some((width, height));
            }
        }
        ReadMessage::Step(step) => place::step(model, step),
        ReadMessage::Go(page) => place::go(model, page),
        ReadMessage::Hover(page) => model.read.hover = page,
        ReadMessage::Scrolled { at_end, ended } => scroll::scrolled(model, at_end, ended),
        ReadMessage::Pick(pick) => {
            let state = &mut model.read;
            let (text, full) = (state.is_text(), state.full);
            if state.ways.pick(&state.series, pick, text, full) {
                state.effects.push(ReadEffect::PersistWays);
            }
        }
        ReadMessage::Retry => pages::retry(&mut model.read),
    }
}

/// 目录和翻页方式的单子只开一个。先开后关的两条消息次序不定，关的只管自己那一个。
fn open_outline(model: &mut ShellViewModel, open: bool) {
    if !open && !model.read.outline_open {
        return;
    }
    model.read.outline_open = open;
    model.image_view.open_menu(open);
}

/// 翻页方式的单子要开或关：目录开着时，关的消息不是给它的。返回照不照办。
pub(super) fn menu_toggled(model: &mut ShellViewModel, open: bool) -> bool {
    if !open && model.read.outline_open {
        return false;
    }
    model.read.outline_open = false;
    true
}

/// 归约收尾：换了书重新打开，定下从哪一页看起，排下要取的页。
pub(super) fn settle(model: &mut ShellViewModel) {
    if !shown(model) {
        if !model.read.books.is_empty() {
            model.read.close();
        }
        return;
    }
    place::open(model);
    model.read.way = way(model);
    model.read.full = model.image_view.is_full();
    if !model.image_view.menu_open() {
        model.read.outline_open = false;
    }
    text::arrange(&mut model.read);
    place::begin(model);
    place::reach_on(model);
    scroll::relaid(&mut model.read);
    pages::schedule(&mut model.read);
}

/// 选过的方向在先，再看文件上写的。
fn way(model: &ShellViewModel) -> Way {
    let state = &model.read;
    if state.is_text() {
        // 竖排的书也排成了横的，都从左往右。
        return Way {
            layout: state.ways.text.layout,
            cover_alone: false,
            direction: Direction::Ltr,
        };
    }
    let written = || {
        let metadata = super::inspect_metadata_view::current_card_metadata(model);
        Direction::parse(metadata.get("readingDirection")?.as_str()?)
    };
    Way {
        layout: state.ways.layout,
        cover_alone: state.ways.cover_alone,
        direction: state
            .ways
            .direction(&state.series)
            .or_else(written)
            .or_else(|| state.book()?.direction)
            .unwrap_or_default(),
    }
}

impl ReadState {
    /// 不看书了。翻页方式和舞台多大留着，在路上的结果回来时认不出号，不要了。
    fn close(&mut self) {
        self.books.clear();
        self.shelf = pages::Shelf::default();
        self.start = None;
        self.following = None;
        self.place = None;
        self.outline_open = false;
        self.hover = None;
        self.laid = None;
        self.turned = 0.0;
        self.ended = false;
        self.effects
            .retain(|effect| matches!(effect, ReadEffect::PersistWays));
    }
}

/// 整页。画面以外的部分见 `media_page.rs`。
pub(super) fn page(
    signals: ReadSignals,
    page: PageSignals,
    parts: PageParts,
    stacked: bool,
    scope: &str,
) -> AnyView {
    // 这一页有多高：窗口矮的时候画面让一让，名字和封面要露得出来。
    let room: Signal<f32> = signal(0.0);
    let tallest = move || match room.get() {
        height if height > 0.0 => Some((height - TOP - BELOW).max(LOWEST)),
        _ => None,
    };
    let frame = Frame {
        medium: Medium::Book,
        stacked,
        scope,
    };
    let stage = stage::framed(signals, tallest);
    let below = chapters::chapters(signals);
    media_page::page(page, stage, below, room, parts, frame)
}

#[cfg(test)]
mod book_tests;
#[cfg(test)]
mod tests;
