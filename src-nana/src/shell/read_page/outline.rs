//! 目录：现在在哪一章，这一章还剩几页，舞台下面列哪几章。取页插件给的目录和文字书的目录是同一种。

use std::sync::Arc;

use nana_ui_core::SpacingStep;

use super::text::percent;
use super::{Book, ReadState};
use crate::book_text::Place;
use crate::shell::ShellViewModel;
use crate::shell::group_list;
use crate::shell::inspect_metadata_view::current_card_metadata;
use crate::shell::inspect_view::preview_name;
use crate::theme_map::tiers;

/// 舞台下面最多列这么多章，再多的只列现在这一段。
const LISTED: usize = 60;
/// 画面上写的章名最长几个字。
const TITLE: usize = 24;
/// 进度线上最多分成这么多段，再多就挤成一片了。
const TICKS: usize = 60;

/// 目录里的一条。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Mark {
    pub title: String,
    /// 从 1 起，越大越靠里。
    pub level: u8,
    /// 从 0 数。
    pub page: usize,
    /// 文字书里的位置。
    pub place: Option<Place>,
    /// 从全书的百分之几开始。
    pub percent: u32,
}

/// 哪一条是现在这一章：眼前最后一页以前最近的一条，同一页有几条时取后面的。目录不一定照页码排。
pub(super) fn current(marks: &[Mark], last: usize) -> Option<usize> {
    let before = marks.iter().enumerate();
    let before = before.filter(|(_, mark)| mark.page <= last);
    before.max_by_key(|(_, mark)| mark.page).map(|(at, _)| at)
}

/// 当作「章」的那几条（下标）：最外层；最外层只有一条（整本书的名字）时连里面一层也算。
pub(super) fn chapters(marks: &[Mark]) -> Vec<usize> {
    let mut levels = marks.iter().map(|mark| mark.level).collect::<Vec<_>>();
    levels.sort_unstable();
    levels.dedup();
    let within = |level: u8| {
        let kept = marks.iter().enumerate();
        kept.filter(|(_, mark)| mark.level <= level)
            .map(|(index, _)| index)
            .collect::<Vec<_>>()
    };
    let mut found = Vec::new();
    for level in levels {
        found = within(level);
        if found.len() > 1 {
            break;
        }
    }
    found
}

impl ReadState {
    pub(super) fn outline(&self) -> Arc<Vec<Mark>> {
        self.book()
            .filter(|_| self.ready())
            .map_or_else(Arc::default, |book| book.outline.clone())
    }

    /// 读到全书的百分之几：眼前最后一页读完时。
    pub(super) fn read_percent(&self) -> u32 {
        let last = self.showing().1;
        percent(match self.book().and_then(Book::typeset) {
            Some(set) => set.fraction(last + 1),
            None => (last + 1) as f32 / self.sizes().len().max(1) as f32,
        })
    }

    /// 现在这一章叫什么，太长时截短。
    pub(super) fn chapter(&self) -> String {
        let outline = self.outline();
        let Some(at) = current(&outline, self.showing().1) else {
            return String::new();
        };
        let title = outline[at].title.trim();
        match title.char_indices().nth(TITLE) {
            Some((end, _)) => format!("{}…", title[..end].trim_end()),
            None => title.to_string(),
        }
    }

    /// 进度线上从哪几页断开，只有文字书分段。
    pub(super) fn ticks(&self) -> Vec<usize> {
        if !self.is_text() {
            return Vec::new();
        }
        let outline = self.outline();
        let mut pages = chapters(&outline)
            .into_iter()
            .map(|index| outline[index].page)
            .filter(|page| *page > 0)
            .collect::<Vec<_>>();
        pages.sort_unstable();
        pages.dedup();
        if pages.len() > TICKS {
            pages.clear();
        }
        pages
    }
}

/// 照一本书来写名字和选集：文字书和有目录的书。漫画没有目录，照一套里的一卷来写。
pub(in crate::shell) fn bookish(model: &ShellViewModel) -> bool {
    let state = &model.read;
    super::shown(model) && (state.is_text() || !state.outline().is_empty())
}

/// 舞台下面的名字和「读了 26%，这一章还剩 9 页」。不照一本书写时没有。
pub(in crate::shell) fn headline(model: &ShellViewModel) -> Option<(String, String)> {
    bookish(model).then(|| (own_title(model), line(&model.read)))
}

/// 这一本自己的名字；文件上写的就是一整套的名字时写第几本。
pub(in crate::shell) fn own_title(model: &ShellViewModel) -> String {
    let metadata = current_card_metadata(model);
    let title = metadata.get("title").and_then(|title| title.as_str());
    let title = title.map(str::trim).filter(|title| !title.is_empty());
    let series = group_list::shown_heading(model).map(|(series, _)| series);
    match title {
        Some(title) if series.as_deref() != Some(title) => title.to_string(),
        _ => group_list::volume_heading(model)
            .map(|(name, _)| name)
            .or_else(|| title.map(str::to_string))
            .unwrap_or_else(|| preview_name(model)),
    }
}

fn line(state: &ReadState) -> String {
    if !state.ready() {
        return String::new();
    }
    let read = format!("读了 {}%", state.read_percent());
    let (last, count) = (state.showing().1, state.sizes().len());
    if last + 1 >= count {
        return "读到最后一页了".into();
    }
    let outline = state.outline();
    let chapters = chapters(&outline);
    if !chapters.iter().any(|index| outline[*index].page <= last) {
        return read;
    }
    let next = chapters.iter().map(|index| outline[*index].page);
    let next = next.filter(|page| *page > last).min().unwrap_or(count);
    match next - last - 1 {
        0 => format!("{read}，这一章最后一页"),
        left => format!("{read}，这一章还剩 {left} 页"),
    }
}

/// 舞台下面的一章。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Chapter {
    /// 目录里的下标。
    pub index: usize,
    pub title: String,
    /// 「22%」，按页的书是第几页。
    pub at: String,
}

/// 舞台下面列的那几章。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct ChapterList {
    pub rows: Vec<Chapter>,
    /// 一共几章；都列出来了时是 0。
    pub all: usize,
    /// 正在看的是目录里的第几条。
    pub current: Option<usize>,
    pub columns: usize,
}

/// 一栏最窄这么宽，和栏间的空。
const COLUMN: f32 = 220.0;
pub(super) const COLUMN_GAP: SpacingStep = SpacingStep::Xxxl;

impl ChapterList {
    pub(super) fn project(state: &ReadState) -> Self {
        let outline = state.outline();
        let chapters = chapters(&outline);
        if chapters.len() < 2 {
            return Self::default();
        }
        let last = state.showing().1;
        let before = chapters.iter().enumerate();
        let before = before.filter(|(_, index)| outline[**index].page <= last);
        let at = before.max_by_key(|(_, index)| outline[**index].page);
        let at = at.map(|(at, _)| at);
        let from = match chapters.len() > LISTED {
            true => at.unwrap_or(0) / LISTED * LISTED,
            false => 0,
        };
        let text = state.is_text();
        let rows = chapters.iter().skip(from).take(LISTED).map(|index| {
            let mark = &outline[*index];
            Chapter {
                index: *index,
                title: mark.title.clone(),
                at: match text {
                    true => format!("{}%", mark.percent),
                    false => (mark.page + 1).to_string(),
                },
            }
        });
        let width = state.stages[0].map_or(super::STAGE_SIZE.0, |stage| stage.0);
        let gap = tiers::space_px(COLUMN_GAP);
        let columns = ((width + gap) / (COLUMN + gap)).floor();
        Self {
            rows: rows.collect(),
            all: match chapters.len() > LISTED {
                true => chapters.len(),
                false => 0,
            },
            current: at.map(|at| chapters[at]),
            columns: (columns as usize).clamp(1, 3),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(title: &str, level: u8, page: usize) -> Mark {
        Mark {
            title: title.into(),
            level,
            page,
            place: None,
            percent: 0,
        }
    }

    /// 最外层只有书名时往里看一层；正在看的是眼前最后一页以前最近的一条。
    #[test]
    fn chapters_come_from_the_outermost_level() {
        let marks = [
            mark("书", 1, 0),
            mark("一", 2, 1),
            mark("一之一", 3, 2),
            mark("二", 2, 9),
        ];
        assert_eq!(chapters(&marks), [0, 1, 3]);
        assert_eq!(chapters(&marks[1..]), [0, 2]);
        assert!(chapters(&[]).is_empty());
        assert_eq!(current(&marks, 8), Some(2));
        assert_eq!(current(&marks[1..], 0), None);
    }
}
