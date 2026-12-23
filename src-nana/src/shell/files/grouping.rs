//! 成组素材在列表里折成一张卡片：专辑、番剧系列这些（后端给的 `assetGroup`）。
//!
//! 成员仍是独立文件。折起来的卡片用最先出现的成员当「领头」，点它等于选中全组已经读到的成员；
//! 列表模式要逐个比较字段，不折。

use std::collections::{HashMap, HashSet};

use super::{FileRow, FilesState};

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
    /// 这种展示方式把成组素材折成一张卡片。
    pub(in crate::shell) fn folds_groups(&self) -> bool {
        !self.display_mode.is_list()
    }

    /// 折起来的组只能整组选中：选中了其中一个就补上其余成员。补上的排在原有选择后面。
    pub(super) fn complete_groups(&mut self) {
        if !self.folds_groups() || self.selected.is_empty() {
            return;
        }
        let mut chosen: HashSet<String> = self.selected.iter().cloned().collect();
        for rows in [&self.rows, &self.virtual_rows, &self.category_rows] {
            for card in fold(rows, true).iter().filter(|card| card.grouped()) {
                if card.members.iter().any(|row| chosen.contains(&row.path)) {
                    for row in &card.members {
                        if chosen.insert(row.path.clone()) {
                            self.selected.push(row.path.clone());
                        }
                    }
                }
            }
        }
    }

    /// 和 `path` 折在同一张卡片里的全部成员的路径；没有折时只有它自己。
    pub(super) fn group_paths(&self, rows: &[FileRow], path: &str) -> Vec<String> {
        fold(rows, self.folds_groups())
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
                key: key.into(),
                label: "专辑".into(),
                title: key.into(),
                subtitle: None,
                count,
                position,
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
            ],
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
}
