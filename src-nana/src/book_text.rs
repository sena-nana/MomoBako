//! 文字书的排版：把插件交出的一节节段落照字体、字号、行距和页的大小分成页，再把一页画成像素。
//!
//! 分页和画页都在任务线程里做，画出来的页和漫画、PDF 的页走同一条路（`shell/read_page/`），所以翻页、双页、
//! 连着往下读、全屏都不用另写。看到哪里记的是第几节第几段第几个字（[`Place`]），换字号、换窗口大小都还在。
//! - `book_text/engine.rs`：排字用的引擎和字体；
//! - `book_text/compose.rs`：一段怎么排；
//! - `book_text/paginate.rs`：分页，位置和页互相换；
//! - `book_text/draw.rs`：把一页画成像素。

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::backend::services::mutsuki_host::{TextBlock, TextBook, TextHeading};

mod compose;
mod draw;
mod engine;
mod paginate;

pub(crate) use draw::draw;
pub(crate) use paginate::Typeset;

/// 用什么字体。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Typeface {
    /// 宋体。
    #[default]
    Serif,
    /// 黑体。
    Sans,
    /// 书里带的，没有带时照宋体。
    Own,
}

/// 行距。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Leading {
    Tight,
    #[default]
    Normal,
    Loose,
}

impl Leading {
    /// 这个字号下一行多高，取整像素，行才落得齐。
    pub(crate) fn line(self, size: f32) -> f32 {
        let ratio = match self {
            Self::Tight => 1.6,
            Self::Normal => 1.875,
            Self::Loose => 2.2,
        };
        (size * ratio).round()
    }
}

/// 纸和字的颜色。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Paper {
    pub paper: [u8; 3],
    pub ink: [u8; 3],
}

/// 页怎么摆。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Flow {
    /// 两页摊开：双数页（从 0 数）在左，单数页在右，中间是书缝。
    Spread,
    Single,
    /// 连着往下读：上一页的末行接着下一页的头一行。
    Strip,
}

/// 照什么排。变了就要重新分页。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Setting {
    pub face: Typeface,
    pub size: f32,
    pub leading: Leading,
    pub flow: Flow,
    /// 一页的宽高。连着往下读时高是一屏，页随内容高矮。
    pub page: (f32, f32),
}

/// 书里的一个位置：第几节第几段第几个字，都从 0 数。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Place {
    pub section: usize,
    pub block: usize,
    pub char: usize,
}

impl Place {
    /// 记进度的写法：「第 3 节第 12 段第 40 字」，从 1 数。
    pub(crate) fn label(&self) -> String {
        format!(
            "第 {} 节第 {} 段第 {} 字",
            self.section + 1,
            self.block + 1,
            self.char + 1
        )
    }

    /// 认 [`Place::label`] 写下的，别的写法没有。
    pub(crate) fn parse(label: &str) -> Option<Self> {
        let rest = label.trim().strip_prefix('第')?;
        let (section, rest) = rest.split_once("节第")?;
        let (block, rest) = rest.split_once("段第")?;
        let char = rest.strip_suffix('字')?;
        let number = |text: &str| text.trim().parse::<usize>().ok()?.checked_sub(1);
        Some(Self {
            section: number(section)?,
            block: number(block)?,
            char: number(char)?,
        })
    }
}

/// 读进来的一本书，一打开就不再变。
pub(crate) struct Contents {
    /// 每读一次一个新号，书里的字体按它登记。
    id: u64,
    sections: Vec<Vec<TextBlock>>,
    /// 从很长的一节里切出来的后半截，不另起一页。
    continues: Vec<bool>,
    pub(crate) outline: Vec<TextHeading>,
    language: Option<String>,
    font: Option<Arc<Vec<u8>>>,
    /// 一共多少字。
    total: usize,
    /// 正文主要是中文或日文：段首空两格，两端对齐。
    cjk: bool,
}

impl std::fmt::Debug for Contents {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "Contents({}, {} 字)", self.id, self.total)
    }
}

/// 每读一次一个新号，号一样就是同一份。
impl PartialEq for Contents {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Contents {
    /// `sections` 的次序和 `book.sections` 一样。一个字一张图都没有时打不开。
    pub(crate) fn new(
        book: TextBook,
        sections: Vec<Vec<TextBlock>>,
        font: Option<Vec<u8>>,
    ) -> Result<Self, String> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let blocks = || sections.iter().flatten();
        if !blocks().any(|block| compose::shows(block)) {
            return Err("书里没有文字".into());
        }
        let total = blocks().map(chars_of).sum();
        let mut continues = book.sections.iter().map(|one| one.continues);
        Ok(Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            cjk: mostly_cjk(&sections),
            continues: sections
                .iter()
                .map(|_| continues.next().unwrap_or_default())
                .collect(),
            sections,
            outline: book.outline,
            language: book.language,
            font: font.map(Arc::new),
            total,
        })
    }

    pub(crate) fn has_font(&self) -> bool {
        self.font.is_some()
    }

    fn block(&self, section: usize, block: usize) -> Option<&TextBlock> {
        self.sections.get(section)?.get(block)
    }
}

/// 一段有多少字，注音不算。
fn chars_of(block: &TextBlock) -> usize {
    block
        .spans
        .iter()
        .map(|span| span.text.chars().count())
        .sum()
}

/// 看开头一截里汉字和假名占不占到三成。书上写的语言常常不对，不看它。
fn mostly_cjk(sections: &[Vec<TextBlock>]) -> bool {
    const SAMPLE: usize = 4000;
    let blocks = sections.iter().flatten();
    let letters = blocks
        .flat_map(|block| block.spans.iter())
        .flat_map(|span| span.text.chars())
        .filter(|letter| letter.is_alphabetic())
        .take(SAMPLE);
    let (mut all, mut wide) = (0_usize, 0_usize);
    for letter in letters {
        all += 1;
        let cjk = matches!(letter, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}'
            | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}');
        wide += usize::from(cjk);
    }
    wide * 10 >= all * 3 && wide > 0
}

#[cfg(test)]
pub(crate) mod tests;
