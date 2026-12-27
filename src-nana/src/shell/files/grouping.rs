//! 成组素材在列表里折成一张卡片：专辑、番剧系列这些（后端给的 `assetGroup`）。
//!
//! 成员仍是独立文件。折起来的卡片用最先出现的成员当「领头」，点它等于选中全组已经读到的成员；
//! 列表模式要逐个比较字段，不折。

use std::collections::{HashMap, HashSet};

use super::super::files_view::collected_day;
use super::library_rows::LibraryRows;
use super::{DisplayMode, FileContext, FileRow, FilesState};

/// 列表里的一张卡片：领头的条目，和折在里面的全部成员（按组内次序，含领头）。没折的只有自己。
#[derive(Clone, Debug)]
pub(in crate::shell) struct Folded<'a> {
    pub lead: &'a FileRow,
    pub members: Vec<&'a FileRow>,
}

impl Folded<'_> {
    /// 折了不止一个成员。
    pub fn grouped(&self) -> bool {
        self.members.len() > 1
    }
}

/// 按出现的先后折成卡片。整组只有一个素材时不折，和普通素材一样显示。
pub(in crate::shell) fn fold<'a>(
    rows: impl IntoIterator<Item = &'a FileRow>,
    folding: bool,
) -> Vec<Folded<'a>> {
    let mut cards: Vec<Folded<'a>> = Vec::new();
    let mut known: HashMap<&str, usize> = HashMap::new();
    for row in rows {
        let group = row
            .asset_group
            .as_ref()
            .filter(|group| folding && group.count > 1);
        if let Some(group) = group {
            if let Some(&index) = known.get(group.key.as_str()) {
                cards[index].members.push(row);
                continue;
            }
            known.insert(&group.key, cards.len());
        }
        cards.push(Folded {
            lead: row,
            members: vec![row],
        });
    }
    for card in cards.iter_mut().filter(|card| card.grouped()) {
        card.members
            .sort_by_key(|row| row.asset_group.as_ref().map_or(0, |group| group.position));
    }
    cards
}

impl FilesState {
    /// 折起来的组只能整组选中：选中了其中一个就补上其余成员。补上的排在原有选择后面。
    ///
    /// 预览页开着时只选正在看的那一个，回到列表才补齐。
    ///
    /// 只看现在列着的条目：分类视图里没有的成员不能跟着选中，不然会删掉看不见的文件。
    pub(in crate::shell) fn complete_groups(&mut self, ctx: &FileContext) {
        let alone = self.previewing_alone && self.selected.len() == 1;
        if alone || !self.folds_groups() || self.selected.is_empty() {
            return;
        }
        let mut chosen: HashSet<String> = self.selected.iter().cloned().collect();
        let mut added = Vec::new();
        for card in fold(self.listed_rows(ctx), true)
            .iter()
            .filter(|card| card.grouped())
        {
            if card.members.iter().any(|row| chosen.contains(&row.path)) {
                for row in &card.members {
                    if chosen.insert(row.path.clone()) {
                        added.push(row.path.clone());
                    }
                }
            }
        }
        self.selected.extend(added);
    }

    /// 画面上从头到尾的卡片，每张给出全部成员的路径，领头的在最前。范围选择按它取一段。
    ///
    /// 普通目录和回收站先画文件夹；段落布局按收集的那一天重排，和 `files_view/segments.rs` 一样。
    /// 分类视图和智能文件夹不把文件夹提前，库类型视图照视图自己的顺序。
    pub(super) fn screen_cards(&self, ctx: &FileContext) -> Vec<Vec<String>> {
        let mut cards = fold(self.listed_rows(ctx), self.folds_groups());
        if self.layout() == DisplayMode::Timeline && self.library_rows == LibraryRows::Off {
            cards.sort_by_key(|card| {
                std::cmp::Reverse(collected_day(card.lead, DisplayMode::Timeline))
            });
        }
        if !ctx.is_virtual() {
            cards.sort_by_key(|card| card.lead.kind != "directory");
        }
        cards
            .iter()
            .map(|card| {
                let others = card
                    .members
                    .iter()
                    .filter(|row| row.path != card.lead.path)
                    .copied();
                std::iter::once(card.lead)
                    .chain(others)
                    .map(|row| row.path.clone())
                    .collect()
            })
            .collect()
    }

    /// 只选中了一张卡片时，要打开的那个条目：主选中项，没有时是第一个。
    pub(in crate::shell) fn single_card(&self, ctx: &FileContext) -> Option<String> {
        let first = self.selected.first()?;
        let members = self.group_paths(ctx, first);
        self.selected
            .iter()
            .all(|path| members.contains(path))
            .then(|| self.primary.clone().unwrap_or_else(|| first.clone()))
    }

    /// 和 `path` 折在同一张卡片里的全部成员的路径；没有折时只有它自己。
    pub(super) fn group_paths(&self, ctx: &FileContext, path: &str) -> Vec<String> {
        fold(self.listed_rows(ctx), self.folds_groups())
            .into_iter()
            .find(|card| card.members.iter().any(|row| row.path == path))
            .map(|card| card.members.iter().map(|row| row.path.clone()).collect())
            .unwrap_or_else(|| vec![path.to_string()])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::services::repository::AssetGroup;

    fn row(path: &str, group: Option<(&str, usize, usize)>) -> FileRow {
        FileRow {
            asset_group: group.map(|(key, position, count)| AssetGroup {
                noun: None,
                key: key.into(),
                label: "专辑".into(),
                title: key.into(),
                subtitle: None,
                count,
                position,
                unit: None,
                missing: Vec::new(),
            }),
            ..super::super::tests::row(path, path, "file")
        }
    }

    #[test]
    fn members_fold_into_the_first_card_in_group_order() {
        let rows = [
            row("b.mp3", Some(("甲", 2, 2))),
            row("x.png", None),
            row("a.mp3", Some(("甲", 1, 2))),
            row("single.mp3", Some(("乙", 1, 1))),
        ];
        let cards = fold(&rows, true);
        let leads = cards.iter().map(|card| card.lead.path.as_str());
        assert_eq!(leads.collect::<Vec<_>>(), ["b.mp3", "x.png", "single.mp3"]);
        let members = cards[0].members.iter().map(|row| row.path.as_str());
        assert_eq!(members.collect::<Vec<_>>(), ["a.mp3", "b.mp3"]);
        assert!(!cards[2].grouped());
        assert_eq!(fold(&rows, false).len(), 4, "列表模式不折");
    }

    #[test]
    fn a_folded_card_is_selected_as_a_whole() {
        use super::super::{DisplayMode, SelectionMode, tests::writable};
        let ctx = writable();
        let mut state = FilesState {
            rows: vec![
                row("a.mp3", Some(("甲", 1, 2))),
                row("x.png", None),
                row("b.mp3", Some(("甲", 2, 2))),
            ]
            .into(),
            ..FilesState::default()
        };
        state.select_visible(&ctx, "a.mp3", SelectionMode::Replace);
        assert_eq!(state.selected, ["a.mp3", "b.mp3"]);
        assert_eq!(state.primary.as_deref(), Some("a.mp3"));
        state.select_visible(&ctx, "x.png", SelectionMode::Toggle);
        assert_eq!(state.selected.len(), 3);
        state.select_visible(&ctx, "a.mp3", SelectionMode::Toggle);
        assert_eq!(state.selected, ["x.png"], "整组一起取消");
        state.display_mode = DisplayMode::List;
        state.select_visible(&ctx, "a.mp3", SelectionMode::Replace);
        assert_eq!(state.selected, ["a.mp3"], "列表模式逐个选");
    }

    #[test]
    fn a_category_view_never_selects_members_it_does_not_show() {
        use super::super::{SelectionMode, tests::writable};
        let ctx = FileContext {
            category_virtual: true,
            ..writable()
        };
        let mut state = FilesState {
            rows: vec![
                row("a.mp3", Some(("甲", 1, 2))),
                row("b.mp3", Some(("甲", 2, 2))),
            ]
            .into(),
            category_rows: vec![row("a.mp3", None)].into(),
            ..FilesState::default()
        };
        state.select_visible(&ctx, "a.mp3", SelectionMode::Replace);
        assert_eq!(state.selected, ["a.mp3"], "没列出来的成员不会被一起删掉");
    }

    #[test]
    fn a_range_takes_whole_cards_between_the_two_ends() {
        use super::super::{SelectionMode, tests::writable};
        let ctx = writable();
        let mut state = FilesState {
            rows: vec![
                row("a.mp3", Some(("甲", 1, 2))),
                row("x.png", None),
                row("b.mp3", Some(("甲", 2, 2))),
                row("y.png", None),
            ]
            .into(),
            ..FilesState::default()
        };
        state.select_visible(&ctx, "x.png", SelectionMode::Replace);
        state.select_visible(&ctx, "y.png", SelectionMode::Range);
        assert_eq!(state.selected, ["x.png", "y.png"], "组卡片在两端以外");
        state.select_visible(&ctx, "a.mp3", SelectionMode::Range);
        assert_eq!(state.selected, ["a.mp3", "b.mp3", "x.png"]);
    }

    #[test]
    fn members_that_arrive_later_join_the_selected_card() {
        use super::super::{SelectionMode, tests::writable};
        let ctx = writable();
        let mut state = FilesState {
            rows: vec![
                row("a.mp3", Some(("甲", 1, 3))),
                row("b.mp3", Some(("甲", 2, 3))),
            ]
            .into(),
            ..FilesState::default()
        };
        state.select_visible(&ctx, "a.mp3", SelectionMode::Replace);
        state.rows.push(row("c.mp3", Some(("甲", 3, 3))));
        state.complete_groups(&ctx);
        assert_eq!(state.selected, ["a.mp3", "b.mp3", "c.mp3"]);
    }

    /// 库类型视图照自己的顺序画，用户选了段落布局也不按收集日期重排，不然连选会选错文件。
    #[test]
    fn library_views_keep_their_own_order_in_the_timeline_layout() {
        use super::super::tests::writable;
        let dated = |path: &str, day: u8| FileRow {
            asset_id: Some(path.into()),
            modified_at: format!("2026-01-0{day}T12:00:00Z"),
            ..row(path, None)
        };
        let mut state = FilesState {
            display_mode: DisplayMode::Timeline,
            ..FilesState::default()
        };
        state.set_library_rows(LibraryRows::Files);
        state.replace_library_rows(vec![dated("a.mp3", 1), dated("b.mp3", 3)], false);
        assert_eq!(state.screen_cards(&writable()), [["a.mp3"], ["b.mp3"]]);
    }

    #[test]
    fn a_directory_read_in_another_order_is_read_again() {
        use super::super::{FilesEffect, tests::writable};
        let ctx = FileContext {
            sortable: true,
            ..writable()
        };
        let mut state = FilesState::default();
        state.restore_order(&ctx);
        assert!(state.effects.is_empty(), "顺序一样不重读");
        state.display_mode = DisplayMode::Timeline;
        state.restore_order(&ctx);
        assert!(
            matches!(
                state.effects.as_slice(),
                [FilesEffect::Browse { offset: 0, .. }]
            ),
            "段落要按收集时间重读"
        );
    }
}
