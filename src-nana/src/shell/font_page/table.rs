//! 字表里有哪些字：照插件分好的大类列，或者在这一款里找几个字。

use std::sync::Arc;

use super::FontState;
use super::file::LoadedFace;

/// 一格占的边长，和字表左右留的边。
pub(super) const CELL: f32 = 74.0;
pub(super) const GAP: f32 = 4.0;
pub(super) const INSET: (f32, f32) = (24.0, 32.0);

/// 字表的状态。
#[derive(Clone, Debug, Default)]
pub(super) struct Table {
    /// 看哪一类，没选过时是第一类。
    pub set: Option<String>,
    /// 搜索框里的字。
    pub query: String,
    /// 右边放大看的那个字。
    pub at: Option<char>,
    pub width: f32,
    /// 列出来的字，和它们是照什么列的。
    pub glyphs: Arc<Vec<char>>,
    listed: Option<Listed>,
    /// 找的字里这一款没有的。
    pub lacks: Vec<char>,
}

/// 照什么列的，变了才重新列。
#[derive(Clone, Debug, PartialEq)]
struct Listed {
    path: String,
    face: usize,
    set: Option<String>,
    query: String,
}

impl Table {
    pub(super) fn show(&mut self, title: String) {
        self.set = Some(title);
        self.query.clear();
        self.at = None;
    }

    pub(super) fn find(&mut self, words: String) {
        if self.query != words {
            self.query = words;
            self.at = None;
        }
    }

    /// 一排放几个字。
    pub(super) fn columns(&self) -> usize {
        // 还没排版时先当成设计稿的宽。
        let width = if self.width > 0.0 { self.width } else { 872.0 };
        (((width - INSET.0 - INSET.1) / CELL).floor() as usize).max(1)
    }
}

pub(super) fn change(state: &mut FontState, change: impl FnOnce(&mut Table)) {
    if let Some(table) = &mut state.table {
        change(table);
    }
}

/// 换了字体、类别或者要找的字，重新列一遍。
pub(super) fn settle(state: &mut FontState) {
    let (path, face) = (state.path.clone(), state.pick.face);
    let Some(mut table) = state.table.take() else {
        return;
    };
    if let Some((shown, _)) = state.face() {
        let wanted = Listed {
            path,
            face,
            set: table.set.clone(),
            query: table.query.clone(),
        };
        if table.listed.as_ref() != Some(&wanted) {
            let (glyphs, lacks) = list(shown, table.set.as_deref(), &table.query);
            table.at = table
                .at
                .filter(|one| shown.covers(*one))
                .or_else(|| glyphs.first().copied());
            table.glyphs = Arc::new(glyphs);
            table.lacks = lacks;
            table.listed = Some(wanted);
        }
    }
    state.table = Some(table);
}

/// 要列的字，和找的字里没有的。找的时候照打的次序，不重复。
fn list(face: &LoadedFace, set: Option<&str>, query: &str) -> (Vec<char>, Vec<char>) {
    if !query.trim().is_empty() {
        let mut found = Vec::new();
        for one in wanted(query) {
            if face.covers(one) && !found.contains(&one) {
                found.push(one);
            }
        }
        let asked = wanted(query).into_iter().collect::<String>();
        return (found, face.lacks(&asked));
    }
    let sets = &face.about.sets;
    let shown = sets
        .iter()
        .find(|one| Some(one.title.as_str()) == set)
        .or(sets.first());
    let blocks = shown.into_iter().flat_map(|set| &set.blocks);
    let all = blocks
        .flat_map(|block| &block.ranges)
        .flat_map(|(first, last)| *first..=*last)
        .filter_map(char::from_u32)
        .filter(|one| !one.is_control() && !one.is_whitespace())
        .collect();
    (all, Vec::new())
}

/// 要找的字：写成 `U+6F6E` 的换成那个字，别的一个一个算。
fn wanted(query: &str) -> Vec<char> {
    let mut wanted = Vec::new();
    for part in query.split_whitespace() {
        let code = part
            .strip_prefix("U+")
            .or_else(|| part.strip_prefix("u+"))
            .and_then(|code| u32::from_str_radix(code, 16).ok())
            .and_then(char::from_u32);
        match code {
            Some(one) => wanted.push(one),
            None => wanted.extend(part.chars()),
        }
    }
    wanted
}

/// 这个字在哪个区块。
pub(super) fn block_of(face: &LoadedFace, one: char) -> Option<&str> {
    let code = one as u32;
    let blocks = face.about.sets.iter().flat_map(|set| &set.blocks);
    blocks
        .into_iter()
        .find(|block| {
            let mut ranges = block.ranges.iter();
            ranges.any(|(first, last)| (*first..=*last).contains(&code))
        })
        .map(|block| block.title.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 码位和字混着写都认，写错的码位当成字。
    #[test]
    fn code_points_and_words_are_both_understood() {
        assert_eq!(wanted("U+6F6E 灯塔 u+41"), ['潮', '灯', '塔', 'A']);
        assert_eq!(wanted("U+zz"), ['U', '+', 'z', 'z']);
        assert_eq!(wanted("U+D800"), ['U', '+', 'D', '8', '0', '0']);
        assert!(wanted("  ").is_empty());
    }

    /// 窗口窄了一排少放几个，再窄也有一个。
    #[test]
    fn columns_follow_the_width() {
        let columns = |width| {
            Table {
                width,
                ..Table::default()
            }
            .columns()
        };
        assert_eq!([0.0, 872.0, 600.0, 40.0].map(columns), [11, 11, 7, 1]);
    }
}
