//! 搜索框浮层里「更多条件」的投影和常驻信号。
//!
//! [`FilterBarSignals`] 是搜索框信号（`shell/finder_view.rs`）的一部分。收着时不算候选和库类型快捷方式，
//! 展开时再算。

use nana_ui::runtime::view::{Signal, Store, signal, store};

use super::super::ShellViewModel;
use super::super::conditions::fields::{self, FieldOption};
use super::super::inspect::search::finder::FinderState;
use super::super::inspect_shortcuts::SearchShortcut;
use super::super::row_sync::sync_rows;
use super::facet_state::{FacetPanel, FacetRow};
use super::presenter::{self, KindOption};

/// 更多条件要显示的东西。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FilterBarView {
    /// 有仓库且更多条件打开。
    pub open: bool,
    /// 有条件，「清除全部条件」能点。
    pub clearable: bool,
    /// 按取值筛选的几行；关着时为空。
    pub facets: FacetPanel,
    /// 能选的素材类型和能加的条件；关着时为空。
    pub kinds: Vec<KindOption>,
    pub fields: Vec<FieldOption>,
    pub selected: FilterSelection,
    /// 当前视图里有条目的库类型快捷方式；关着时为空。
    pub shortcuts: Vec<SearchShortcut>,
}

/// 已选的类型和形状，芯片按它显示选中态。
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct FilterSelection {
    pub kinds: Vec<String>,
    pub shapes: Vec<String>,
}

impl FilterBarView {
    /// 从 ViewModel 取更多条件的投影。有仓库、搜索框的面板开着而且展开了更多条件时显示。
    pub(crate) fn project(model: &ShellViewModel) -> Self {
        let inspect = &model.inspect;
        let open = FinderState::shown(model) && inspect.filter_bar_open;
        let mut view = Self {
            open,
            clearable: !inspect.criteria.is_empty(),
            facets: FacetPanel::default(),
            kinds: Vec::new(),
            fields: Vec::new(),
            selected: FilterSelection {
                kinds: inspect.criteria.chosen(fields::KIND),
                shapes: inspect.criteria.chosen(fields::SHAPE),
            },
            shortcuts: Vec::new(),
        };
        if open {
            view.facets = FacetPanel::project(model);
            view.kinds = presenter::kind_options(model);
            // 上面几行和底下一排已经能选的不再列。
            let shown = [fields::KIND, fields::SHAPE, fields::COLOR, fields::RATING];
            view.fields = fields::options(model);
            view.fields.retain(|option| {
                let facets = &view.facets.rows;
                !shown.contains(&option.field.as_str())
                    && !facets.iter().any(|row| row.key == option.field)
            });
            view.shortcuts = presenter::active_shortcuts(model);
        }
        view
    }
}

/// 更多条件的信号。句柄都是 `Copy` 的 id，值在建它的作用域里。
#[derive(Clone, Copy)]
pub(crate) struct FilterBarSignals {
    pub(crate) open: Signal<bool>,
    pub(crate) clearable: Signal<bool>,
    pub(crate) kinds: Signal<Vec<KindOption>>,
    pub(crate) fields: Signal<Vec<FieldOption>>,
    pub(crate) facets: Store<Vec<FacetRow>>,
    pub(crate) facet_note: Signal<String>,
    pub(crate) facet_error: Signal<String>,
    pub(crate) selected: Signal<FilterSelection>,
    pub(crate) shortcuts: Signal<Vec<SearchShortcut>>,
}

impl FilterBarSignals {
    /// 按投影建一份信号。
    pub(crate) fn of(view: FilterBarView) -> Self {
        Self {
            open: signal(view.open),
            clearable: signal(view.clearable),
            kinds: signal(view.kinds),
            fields: signal(view.fields),
            facets: store(view.facets.rows),
            facet_note: signal(view.facets.note),
            facet_error: signal(view.facets.error),
            selected: signal(view.selected),
            shortcuts: signal(view.shortcuts),
        }
    }

    /// 写入投影，只写变了的。
    pub(crate) fn write(&self, view: FilterBarView) {
        self.open.try_set_if_changed(view.open);
        self.clearable.try_set_if_changed(view.clearable);
        self.kinds.try_set_if_changed(view.kinds);
        self.fields.try_set_if_changed(view.fields);
        sync_rows(self.facets, |row| row.key.clone(), view.facets.rows);
        self.facet_note.try_set_if_changed(view.facets.note);
        self.facet_error.try_set_if_changed(view.facets.error);
        self.selected.try_set_if_changed(view.selected);
        self.shortcuts.try_set_if_changed(view.shortcuts);
    }
}

#[cfg(test)]
mod tests {
    use super::FilterBarView;
    use crate::shell::acceptance_scene;

    #[test]
    fn projection_lists_candidates_only_while_open() {
        let mut model = acceptance_scene("filter-bar-active");
        let view = FilterBarView::project(&model);
        assert!(view.open && view.clearable);
        assert_eq!(view.facets.rows[0].selected, ["png"]);
        assert!(!view.fields.is_empty());
        assert_eq!(FilterBarView::project(&model), view, "同一状态的投影相等");

        model.inspect.filter_bar_open = false;
        let closed = FilterBarView::project(&model);
        assert!(!closed.open);
        assert!(
            closed.fields.is_empty()
                && closed.facets.rows.is_empty()
                && closed.shortcuts.is_empty(),
            "关着时不算候选"
        );
        assert_eq!(closed.selected, view.selected, "已选条件照常投影");
    }
}
