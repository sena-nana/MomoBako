//! 只看一种类型时选的视图：它怎么排网格、只列哪些，以及按类型记住的选择。
//!
//! 视图来自插件清单（`contributes.ui` 的 `view`），由 `shell/kind_view.rs` 每次归约以后定下现在用哪个；
//! 这里只管它对列表、折叠和选择的影响。

use std::collections::HashSet;

use super::{DisplayMode, FileContext, FileRow, FilesEffect, FilesState, LibraryRows};
use crate::backend::services::repository::{PluginUiGrid, PluginUiGridScope, PluginUiLayout};

/// 正在用的视图。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ActiveView {
    key: String,
    grid: PluginUiGrid,
    /// 只列这些素材。查询回来或换视图时定下，看完一集不会当场从列表里消失。
    only: Option<HashSet<String>>,
    /// 定下 `only` 时的查询结果是第几份。
    rows_seq: u64,
}

impl From<PluginUiLayout> for DisplayMode {
    fn from(layout: PluginUiLayout) -> Self {
        match layout {
            PluginUiLayout::Masonry => Self::Masonry,
            PluginUiLayout::Timeline => Self::Timeline,
            PluginUiLayout::Modular => Self::Modular,
            PluginUiLayout::Adaptive => Self::Adaptive,
            PluginUiLayout::Grid => Self::Grid,
            PluginUiLayout::List => Self::List,
        }
    }
}

impl FilesState {
    /// 现在画出来的展示方式：视图自己定了就用它的，否则是用户选的。
    pub(in crate::shell) fn layout(&self) -> DisplayMode {
        self.view
            .as_ref()
            .and_then(|view| view.grid.layout)
            .map_or(self.display_mode, DisplayMode::from)
    }

    /// 现在的展示方式把成组素材折成一张卡片。库类型视图列的就是一个个文件，不折。
    pub(in crate::shell) fn folds_groups(&self) -> bool {
        self.library_rows == LibraryRows::Off
            && !self.layout().is_list()
            && self.view.as_ref().is_none_or(|view| view.grid.fold)
    }

    /// 正在用哪个视图、照第几份查询结果定的列哪些。
    pub(in crate::shell) fn view_version(&self) -> Option<(String, u64)> {
        let view = self.view.as_ref()?;
        Some((view.key.clone(), view.rows_seq))
    }

    /// 视图只列一部分时，这一行列不列。
    pub(super) fn in_view(&self, row: &FileRow) -> bool {
        let only = self.view.as_ref().and_then(|view| view.only.as_ref());
        only.is_none_or(|only| {
            row.asset_id
                .as_ref()
                .is_some_and(|asset_id| only.contains(asset_id))
        })
    }

    /// 这种类型记住的视图。空字符串是用户选了通用布局，没选过时为 `None`。
    pub(in crate::shell) fn chosen_view(&self, kind: &str) -> Option<&str> {
        self.views.get(kind).map(String::as_str)
    }

    /// 归约以后换上现在该用的视图。视图和查询结果都没变时什么也不做。
    pub(in crate::shell) fn use_view(
        &mut self,
        ctx: &FileContext,
        kind: Option<String>,
        chosen: Option<(String, PluginUiGrid)>,
    ) {
        self.view_kind = kind;
        let current = self
            .view
            .as_ref()
            .map(|view| (&view.key, &view.grid, view.rows_seq));
        let wanted = chosen
            .as_ref()
            .map(|(key, grid)| (key, grid, self.virtual_seq));
        if current == wanted {
            return;
        }
        self.view = chosen.map(|(key, grid)| ActiveView {
            only: grid.only.map(|only| scope(&self.virtual_rows, only)),
            key,
            grid,
            rows_seq: self.virtual_seq,
        });
        // 没列出来的不能留在选择里，不然会删掉看不见的文件。
        if ctx.smart_folder && !self.selected.is_empty() {
            let rows = self.visible_rows(ctx);
            self.prune_against(&rows);
        }
        self.complete_groups(ctx);
    }

    /// 选一个视图，按类型记住。真正换上在 [`Self::use_view`]。
    pub(super) fn choose_view(&mut self, key: String) {
        let Some(kind) = self.view_kind.clone() else {
            eprintln!("Nana 现在不是只看一种类型，忽略视图：{key}");
            return;
        };
        self.views.insert(kind, key);
        self.effects.push(FilesEffect::PersistDisplayMode);
    }

    /// 改用通用布局，这种类型以后也用它。
    pub(super) fn leave_view(&mut self) {
        if let Some(kind) = self.view_kind.clone() {
            self.views.insert(kind, String::new());
            self.view = None;
        }
    }
}

/// 视图列哪些素材，按编号给出。没有编号的条目不列。
fn scope(rows: &[FileRow], only: PluginUiGridScope) -> HashSet<String> {
    rows.iter()
        .filter(|row| match only {
            PluginUiGridScope::InProgress => progress(row).is_some_and(|at| at > 0.0 && at < 100.0),
            PluginUiGridScope::Incomplete => row
                .asset_group
                .as_ref()
                .is_some_and(|group| !group.missing.is_empty()),
        })
        .filter_map(|row| row.asset_id.clone())
        .collect()
}

/// 播放到百分之几；没播过时为 `None`。
pub(in crate::shell) fn progress(row: &FileRow) -> Option<f64> {
    row.metadata.get("progressPercent")?.as_f64()
}

#[cfg(test)]
mod tests {
    use super::super::{SelectionMode, tests::writable};
    use super::*;
    use crate::backend::services::repository::AssetGroup;

    fn episode(path: &str, progress: Option<i64>, position: usize) -> FileRow {
        let mut row = super::super::tests::row(path, path, "file");
        row.asset_id = Some(path.into());
        row.asset_group = Some(AssetGroup {
            noun: None,
            key: "甲".into(),
            label: "系列".into(),
            title: "甲".into(),
            subtitle: None,
            count: 2,
            position,
            unit: Some("集".into()),
            missing: vec![2],
        });
        if let Some(progress) = progress {
            let value = serde_json::json!(progress);
            row.metadata.insert("progressPercent".into(), value);
        }
        row
    }

    fn state() -> (FileContext, FilesState) {
        let ctx = FileContext {
            smart_folder: true,
            ..writable()
        };
        let mut state = FilesState::default();
        state.set_virtual_rows(vec![
            episode("1.mkv", Some(100), 1),
            episode("3.mkv", Some(40), 2),
        ]);
        (ctx, state)
    }

    fn grid(value: serde_json::Value) -> PluginUiGrid {
        serde_json::from_value(value).expect("网格")
    }

    #[test]
    fn a_view_decides_what_is_listed_and_how() {
        let (ctx, mut state) = state();
        let kind = Some("anime".to_string());
        state.select_visible(&ctx, "1.mkv", SelectionMode::Replace);
        assert_eq!(state.selected.len(), 2, "折起来时整组选中");
        let watching = grid(serde_json::json!({ "layout": "list", "only": "inProgress" }));
        state.use_view(&ctx, kind.clone(), Some(("a/watching".into(), watching)));
        let listed = |state: &FilesState| {
            let rows = state.listed_rows(&ctx);
            rows.iter().map(|row| row.path.clone()).collect::<Vec<_>>()
        };
        assert_eq!(listed(&state), ["3.mkv"]);
        assert_eq!(state.selected, ["3.mkv"], "没列出来的不留在选择里");
        assert_eq!(state.layout(), DisplayMode::List);
        assert!(!state.folds_groups());

        // 看完了也留着，重新查询以后才离开。
        let done = serde_json::json!(100);
        state.virtual_rows[1]
            .metadata
            .insert("progressPercent".into(), done);
        let watching = grid(serde_json::json!({ "layout": "list", "only": "inProgress" }));
        state.use_view(&ctx, kind.clone(), Some(("a/watching".into(), watching)));
        assert_eq!(listed(&state), ["3.mkv"]);

        let gaps = grid(serde_json::json!({ "only": "incomplete", "fold": false }));
        state.use_view(&ctx, kind, Some(("a/gaps".into(), gaps)));
        assert_eq!(listed(&state).len(), 2);
        assert!(!state.folds_groups(), "视图不折组");
        assert_eq!(state.layout(), state.display_mode, "没定布局时用用户选的");
    }

    #[test]
    fn a_general_layout_replaces_the_view_for_that_kind() {
        let (ctx, mut state) = state();
        let series = || Some(("a/series".to_string(), PluginUiGrid::default()));
        state.use_view(&ctx, Some("anime".into()), series());
        state.choose_view("a/series".into());
        assert_eq!(state.chosen_view("anime"), Some("a/series"));
        state.set_display_mode(&ctx, DisplayMode::Masonry);
        assert_eq!(state.chosen_view("anime"), Some(""));
        assert_eq!(state.layout(), DisplayMode::Masonry);
        assert!(state.view.is_none());
    }
}
