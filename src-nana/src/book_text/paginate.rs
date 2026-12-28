//! 分页，和书里的位置、第几页、全书百分之几互相换。
//!
//! 一段一段往下排：每一段交给引擎断行，一行一行放进这一页，放不下就换页。只记每一页是哪几段的第几行到
//! 第几行，断好的行不留着，画的时候再排一次；几百万字的书也占不了多少内存。

use std::sync::Arc;

use nana_ui::nana_text::{TextEngine, TextKind, TextLayout, TextWorkCounters, lock_text_engine};

use super::compose::{Composed, compose, picture_size, shows};
use super::{Contents, Flow, Place, Setting, chars_of, engine};
use crate::backend::services::mutsuki_host::{BlockKind, TextBlock};

/// 连着往下读时一页最高这么多。
const STRIP_PAGE: f32 = 900.0;
/// 正文一行最长几个字。
const MEASURE: f32 = 38.0;

/// 一页上的一块。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Piece {
    pub section: usize,
    pub block: usize,
    /// 离正文顶上多远。
    pub y: f32,
    pub kind: PieceKind,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum PieceKind {
    /// 这一段的第几行起，每一行从第几个字开始、离这一块顶上多远。
    Lines {
        from: usize,
        lines: Vec<(u32, f32)>,
    },
    Picture {
        size: (f32, f32),
    },
    Rule,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Page {
    pub pieces: Vec<Piece>,
    /// 正文离纸的上边多远，和整页多高。
    pub top: f32,
    pub height: f32,
    start: Place,
    /// 这一页以前有多少字。
    pub(super) before: usize,
}

/// 照 [`Setting`] 分好页的一本书。
#[derive(Debug)]
pub(crate) struct Typeset {
    pub(super) contents: Arc<Contents>,
    pub(crate) setting: Setting,
    pub(super) pages: Vec<Page>,
}

/// 同一份内容照同一个样子排，出来的页就一样。
impl PartialEq for Typeset {
    fn eq(&self, other: &Self) -> bool {
        self.contents == other.contents && self.setting == other.setting
    }
}

/// 正文在一页里占哪一块。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Body {
    /// 离外侧的边（单页时是左边）多远，两页摊开时外侧宽、书缝一侧窄。
    pub outer: f32,
    pub inner: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

/// 按页的大小定页边，正文的宽取整数个字，两端对齐时字距才不会被撑开。
///
/// 画板上量的：416×576 的一页外侧 64、书缝一侧 32；720×900 的一页是 150 和 50。底下留给进度线和两行字。
pub(super) fn body(setting: &Setting) -> Body {
    let (width, height) = setting.page;
    let size = setting.size;
    let whole = |room: f32| (room.min(size * MEASURE) / size).floor().max(4.0) * size;
    let (outer, inner, text) = if setting.flow == Flow::Spread {
        let inner = (32.0 + (width - 416.0) * 0.059).clamp(20.0, 72.0);
        let outer = (64.0 + (width - 416.0) * 0.282).clamp(36.0, 260.0);
        let text = whole(width - outer - inner);
        // 剩下的归外侧。
        (width - inner - text, inner, text)
    } else {
        let side = (width * 0.09).clamp(28.0, 160.0);
        let text = whole(width - side * 2.0);
        let left = ((width - text) / 2.0).round();
        (left, left, text)
    };
    let line = setting.leading.line(size);
    let top = (height * 0.08).clamp(20.0, 72.0).round();
    let bottom = (height * 0.11).clamp(78.0, 110.0).round();
    Body {
        outer,
        inner,
        top,
        width: text,
        height: if setting.flow == Flow::Strip {
            STRIP_PAGE
        } else {
            (height - top - bottom).max(line)
        },
    }
}

/// 断好行的一段。
pub(super) fn lay(composed: &Composed) -> Arc<TextLayout> {
    let shared = engine::engine();
    let mut engine = lock_text_engine(&shared);
    engine.layout(
        TextKind::Paragraph,
        &composed.source,
        &composed.style,
        &composed.constraints,
        &mut TextWorkCounters::default(),
    )
}

/// 正在排的书。
struct Setter<'a> {
    contents: &'a Contents,
    setting: Setting,
    body: Body,
    line: f32,
    pages: Vec<Page>,
    open: Page,
    y: f32,
    /// 排过多少字。
    chars: usize,
}

impl Typeset {
    pub(crate) fn new(contents: Arc<Contents>, setting: Setting) -> Self {
        let mut setter = Setter {
            contents: &contents,
            setting,
            body: body(&setting),
            line: setting.leading.line(setting.size),
            pages: Vec::new(),
            open: Page::default(),
            y: 0.0,
            chars: 0,
        };
        for (section, blocks) in contents.sections.iter().enumerate() {
            if !contents.continues[section] {
                setter.turn(true);
            }
            for (block, one) in blocks.iter().enumerate() {
                if shows(one) {
                    setter.set(section, block, one);
                }
                setter.chars += chars_of(one);
            }
        }
        setter.turn(true);
        let pages = std::mem::take(&mut setter.pages);
        Self {
            contents,
            setting,
            pages,
        }
    }

    /// 每一页的宽高。
    pub(crate) fn sizes(&self) -> Vec<(u32, u32)> {
        let width = self.setting.page.0.round() as u32;
        let page = |page: &Page| (width.max(1), page.height.round().max(1.0) as u32);
        self.pages.iter().map(page).collect()
    }

    pub(crate) fn contents(&self) -> &Arc<Contents> {
        &self.contents
    }

    /// 这个位置在第几页，和这一页的几成处（连着往下读时用）。
    pub(crate) fn find(&self, place: Place) -> (usize, f32) {
        let after = self.pages.partition_point(|page| page.start <= place);
        let index = after.saturating_sub(1);
        let Some(page) = self.pages.get(index) else {
            return (0, 0.0);
        };
        // 头一行就是这一页的顶上，哪怕标题上面还空着一点。
        let mut within = 0.0;
        for (at, y) in page.places().skip(1) {
            if at > place {
                break;
            }
            within = y;
        }
        let within = if within <= 0.0 {
            0.0
        } else {
            within + page.top
        };
        (index, (within / page.height.max(1.0)).clamp(0.0, 1.0))
    }

    /// 第几页的几成处是书里的哪里。
    pub(crate) fn place(&self, index: usize, within: f32) -> Place {
        let Some(page) = self.pages.get(index) else {
            return Place::default();
        };
        let y = within * page.height - page.top;
        let places = page.places();
        let seen = places.take_while(|(_, top)| *top <= y + 0.5);
        seen.last().map_or(page.start, |(place, _)| place)
    }

    /// 读到这一页的开头是全书的几成。
    pub(crate) fn fraction(&self, index: usize) -> f32 {
        let total = self.contents.total.max(1) as f32;
        match self.pages.get(index) {
            Some(page) => page.before as f32 / total,
            None => 1.0,
        }
    }

    /// 全书的几成处在第几页。
    pub(crate) fn page_at(&self, fraction: f64) -> usize {
        let chars = (fraction.clamp(0.0, 1.0) * self.contents.total as f64).round() as usize;
        self.pages
            .partition_point(|page| page.before <= chars)
            .saturating_sub(1)
    }
}

impl Page {
    /// 从上到下，每一行（和每张图）的开头是书里的哪里、离正文顶上多远。
    fn places(&self) -> impl Iterator<Item = (Place, f32)> + '_ {
        self.pieces.iter().flat_map(|piece| {
            let place = |char: u32| Place {
                section: piece.section,
                block: piece.block,
                char: char as usize,
            };
            match &piece.kind {
                PieceKind::Lines { lines, .. } => lines
                    .iter()
                    .map(|(char, y)| (place(*char), piece.y + y))
                    .collect::<Vec<_>>(),
                _ => vec![(place(0), piece.y)],
            }
        })
    }
}

impl Setter<'_> {
    /// 这一页到此为止。`section` 是一节完了，连着往下读时留一段空。
    fn turn(&mut self, section: bool) {
        if self.open.pieces.is_empty() {
            self.y = 0.0;
            return;
        }
        let mut page = std::mem::take(&mut self.open);
        let strip = self.setting.flow == Flow::Strip;
        if strip {
            page.height = page.top + self.y + if section { self.line * 3.0 } else { 0.0 };
        } else {
            page.top = self.body.top;
            page.height = self.setting.page.1;
            // 一页只有一张图（封面、插页）时放在正中。
            if let [only] = page.pieces.as_mut_slice()
                && let PieceKind::Picture { size } = only.kind
            {
                only.y = ((self.body.height - size.1) / 2.0).max(0.0);
            }
        }
        self.pages.push(page);
        // 连着往下读时，一节的头一页上面也留空。
        if strip && section {
            self.open.top = self.body.top;
        }
        self.y = 0.0;
    }

    /// 还放不放得下这么高。一页的头一块总放得下。
    fn fits(&self, height: f32) -> bool {
        self.open.pieces.is_empty() || self.y + height <= self.body.height + 0.5
    }

    fn push(&mut self, piece: Piece, start: Place, chars: usize) {
        if self.open.pieces.is_empty() {
            if self.pages.is_empty() {
                self.open.top = self.body.top;
            }
            self.open.start = start;
            self.open.before = self.chars + chars;
        }
        self.open.pieces.push(piece);
    }

    fn set(&mut self, section: usize, block: usize, one: &TextBlock) {
        let start = Place {
            section,
            block,
            char: 0,
        };
        match one.kind {
            BlockKind::Image => {
                let Some(size) = picture_size(one) else {
                    return;
                };
                let size = fit_picture(size, (self.body.width, self.body.height));
                if !self.fits(size.1) {
                    self.turn(false);
                }
                let piece = Piece {
                    section,
                    block,
                    y: self.y,
                    kind: PieceKind::Picture { size },
                };
                self.push(piece, start, 0);
                self.y = self.snap(self.y + size.1);
            }
            BlockKind::Rule => {
                if !self.fits(self.line * 2.0) {
                    self.turn(false);
                }
                let piece = Piece {
                    section,
                    block,
                    y: self.y,
                    kind: PieceKind::Rule,
                };
                self.push(piece, start, 0);
                self.y += self.line * 2.0;
            }
            _ => self.text(section, block, one),
        }
    }

    /// 往下取整到行上，图后面的正文还落在原来的行上。
    fn snap(&self, y: f32) -> f32 {
        (y / self.line - 0.01).ceil() * self.line
    }

    fn text(&mut self, section: usize, block: usize, one: &TextBlock) {
        let composed = compose(self.contents, one, &self.setting, self.body.width);
        let layout = lay(&composed);
        // 标题占整数行：字上下居中，前面空一行，章和节的标题后面也空一行。
        let tall = layout
            .lines
            .iter()
            .map(|line| line.bounds.height)
            .sum::<f32>();
        let mut after = 0.0;
        if let Some(level) = composed.heading {
            let whole = self.snap(tall + composed.style.font_size_px * 0.9);
            if !self.open.pieces.is_empty() {
                self.y += self.line;
            }
            // 标题下面至少跟得下两行，不留在页底。
            if !self.fits(whole + self.line * 2.0) {
                self.turn(false);
            }
            let above = ((whole - tall) / 2.0).round();
            self.y += above;
            after = whole - tall - above + if level <= 2 { self.line } else { 0.0 };
        }
        let text = composed.source.text();
        let mut chars = 0;
        let mut counted = composed.indent;
        let mut piece: Option<Piece> = None;
        for (index, line) in layout.lines.iter().enumerate() {
            let height = line.bounds.height;
            let from = line.source.start.max(composed.indent);
            chars += text
                .get(counted..from)
                .map_or(0, |part| part.chars().count());
            counted = counted.max(from);
            let above = piece.as_ref().is_some();
            if (above || !self.open.pieces.is_empty()) && self.y + height > self.body.height + 0.5 {
                self.close(piece.take());
                self.turn(false);
            }
            let started = piece.get_or_insert_with(|| Piece {
                section,
                block,
                y: self.y,
                kind: PieceKind::Lines {
                    from: index,
                    lines: Vec::new(),
                },
            });
            if let PieceKind::Lines { lines, .. } = &mut started.kind {
                lines.push((chars as u32, self.y - started.y));
            }
            self.y += height;
        }
        self.close(piece);
        self.y += after;
    }

    fn close(&mut self, piece: Option<Piece>) {
        let Some(piece) = piece else {
            return;
        };
        let char = match &piece.kind {
            PieceKind::Lines { lines, .. } => lines.first().map_or(0, |(char, _)| *char as usize),
            _ => 0,
        };
        let start = Place {
            section: piece.section,
            block: piece.block,
            char,
        };
        self.push(piece, start, char);
    }
}

/// 图照原大放，超出正文的缩小。
fn fit_picture((width, height): (f32, f32), room: (f32, f32)) -> (f32, f32) {
    let scale = (room.0 / width).min(room.1 / height).min(1.0);
    (
        (width * scale).round().max(1.0),
        (height * scale).round().max(1.0),
    )
}
