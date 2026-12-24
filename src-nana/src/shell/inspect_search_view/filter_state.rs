//! 搜索框浮层里「更多条件」的投影和常驻信号。
//!
//! [`FilterBarSignals`] 是搜索框信号（`shell/finder_view.rs`）的一部分。收着时不算候选和库类型快捷方式，
//! 展开时再算；输入框的草稿走 [`ModelField`]，ViewModel 的草稿变了才写回，组合输入和刚打的字不被冲掉。

use nana_ui::runtime::view::{Signal, Store, signal, store};

use super::super::ShellViewModel;
use super::super::hot::ModelField;
use super::super::inspect::search::conditions;
use super::super::inspect::search::finder::FinderState;
use super::super::inspect::{AdvancedField, MetadataInput, SortDirection};
use super::super::inspect_shortcuts::SearchShortcut;
use super::super::row_sync::sync_rows;
use super::facet_state::{FacetPanel, FacetRow};
use super::presenter::{self, FilterOptions, KindOption};

/// 高级区输入框，按 [`AdvancedField`] 的声明顺序排，草稿信号按这个下标取。
pub(crate) const ADVANCED_FIELDS: [AdvancedField; 12] = [
    AdvancedField::ExcludeQuery,
    AdvancedField::ExcludePaths,
    AdvancedField::ExcludeTags,
    AdvancedField::ExcludeFormats,
    AdvancedField::Metadata,
    AdvancedField::ExcludeMetadata,
    AdvancedField::Number,
    AdvancedField::ExcludeNumber,
    AdvancedField::Date,
    AdvancedField::ExcludeDate,
    AdvancedField::SortField,
    AdvancedField::Limit,
];

/// 更多条件要显示的东西。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FilterBarView {
    /// 有仓库且更多条件打开。
    pub open: bool,
    pub head: FilterHead,
    /// 按取值筛选的几行；关着时为空。
    pub facets: FacetPanel,
    /// 「标签、颜色、形状和高级条件」展开着。
    pub more_open: bool,
    /// 三组候选；关着或没展开时为空。
    pub options: FilterOptions,
    pub selected: FilterSelection,
    /// 当前视图里有条目的库类型快捷方式；关着时为空。
    pub shortcuts: Vec<SearchShortcut>,
    /// 输入框的草稿和排序方向。
    pub draft: FilterDrafts,
}

/// 更多条件各输入框的草稿，对应 ViewModel 的 `search_ui.draft`。
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct FilterDrafts {
    pub color: String,
    pub shape: String,
    /// 高级区，下标同 [`ADVANCED_FIELDS`]。
    pub advanced: [String; 12],
    pub sort_direction: SortDirection,
}

/// 收起来的条件有几个，以及「清除全部条件」能不能点。
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct FilterHead {
    /// 收起来的那些条件选了几个。
    pub hidden: usize,
    pub clear_disabled: bool,
}

/// 已选的类型、标签、颜色和形状，芯片按它显示选中态。
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct FilterSelection {
    pub kinds: Vec<String>,
    pub tags: Vec<String>,
    pub colors: Vec<String>,
    pub shapes: Vec<String>,
}

impl FilterBarView {
    /// 从 ViewModel 取更多条件的投影。有仓库、搜索框的面板开着而且展开了更多条件时显示。
    pub(crate) fn project(model: &ShellViewModel) -> Self {
        let inspect = &model.inspect;
        let filters = &inspect.filters;
        let open = FinderState::shown(model) && inspect.filter_bar_open;
        let more_open = inspect.search_ui.filter.more_open;
        let (options, shortcuts) = if open && more_open {
            (
                presenter::filter_options(model),
                presenter::active_shortcuts(model),
            )
        } else {
            (FilterOptions::default(), Vec::new())
        };
        Self {
            open,
            facets: if open {
                FacetPanel::project(model)
            } else {
                FacetPanel::default()
            },
            more_open,
            head: FilterHead {
                hidden: filters.active_count()
                    - filters
                        .facets
                        .iter()
                        .map(|facet| facet.values.len())
                        .sum::<usize>(),
                clear_disabled: conditions::list(model).is_empty(),
            },
            options,
            selected: FilterSelection {
                kinds: filters.asset_kinds.clone(),
                tags: filters.tags.clone(),
                colors: filters.colors.clone(),
                shapes: filters.shapes.clone(),
            },
            shortcuts,
            draft: FilterDrafts::project(model),
        }
    }
}

impl FilterDrafts {
    fn project(model: &ShellViewModel) -> Self {
        let draft = &model.inspect.search_ui.draft;
        Self {
            color: draft.metadata_input(MetadataInput::Colors).to_string(),
            shape: draft.metadata_input(MetadataInput::Shapes).to_string(),
            advanced: ADVANCED_FIELDS.map(|field| draft.advanced(field).to_string()),
            sort_direction: draft.sort_direction,
        }
    }
}

/// 更多条件的信号。句柄都是 `Copy` 的 id，值在建它的作用域里。
#[derive(Clone, Copy)]
pub(crate) struct FilterBarSignals {
    pub(crate) open: Signal<bool>,
    pub(crate) head: Signal<FilterHead>,
    pub(crate) kinds: Signal<Vec<KindOption>>,
    pub(crate) facets: Store<Vec<FacetRow>>,
    pub(crate) facet_note: Signal<String>,
    pub(crate) facet_error: Signal<String>,
    pub(crate) more_open: Signal<bool>,
    pub(crate) tags: Signal<Vec<String>>,
    pub(crate) colors: Signal<Vec<String>>,
    pub(crate) shapes: Signal<Vec<String>>,
    pub(crate) selected: Signal<FilterSelection>,
    pub(crate) shortcuts: Signal<Vec<SearchShortcut>>,
    pub(crate) sort_direction: Signal<SortDirection>,
    pub(crate) color: ModelField,
    pub(crate) shape: ModelField,
    /// 高级区草稿，下标同 [`ADVANCED_FIELDS`]。
    pub(crate) advanced: [ModelField; 12],
}

impl FilterBarSignals {
    /// 按投影建一份信号。
    pub(crate) fn of(view: FilterBarView) -> Self {
        let draft = &view.draft;
        Self {
            open: signal(view.open),
            head: signal(view.head),
            kinds: signal(view.options.kinds),
            facets: store(view.facets.rows),
            facet_note: signal(view.facets.note),
            facet_error: signal(view.facets.error),
            more_open: signal(view.more_open),
            tags: signal(view.options.tags),
            colors: signal(view.options.colors),
            shapes: signal(view.options.shapes),
            selected: signal(view.selected),
            shortcuts: signal(view.shortcuts),
            sort_direction: signal(draft.sort_direction),
            color: ModelField::new(&draft.color),
            shape: ModelField::new(&draft.shape),
            advanced: draft
                .advanced
                .each_ref()
                .map(|value| ModelField::new(value)),
        }
    }

    /// 高级区某个输入框的草稿。
    pub(crate) fn advanced(&self, field: AdvancedField) -> ModelField {
        let index = ADVANCED_FIELDS
            .iter()
            .position(|item| *item == field)
            .unwrap_or_else(|| {
                eprintln!("Nana 更多条件没有高级字段 {field:?}，改用第一个输入框");
                0
            });
        self.advanced[index]
    }

    /// 写入投影：只写变了的信号，草稿只在 ViewModel 的值相对上次投影变了时写。
    pub(crate) fn write(&self, view: FilterBarView) {
        self.open.try_set_if_changed(view.open);
        self.head.try_set_if_changed(view.head);
        self.kinds.try_set_if_changed(view.options.kinds);
        sync_rows(self.facets, |row| row.key.clone(), view.facets.rows);
        self.facet_note.try_set_if_changed(view.facets.note);
        self.facet_error.try_set_if_changed(view.facets.error);
        self.more_open.try_set_if_changed(view.more_open);
        self.tags.try_set_if_changed(view.options.tags);
        self.colors.try_set_if_changed(view.options.colors);
        self.shapes.try_set_if_changed(view.options.shapes);
        self.selected.try_set_if_changed(view.selected);
        self.shortcuts.try_set_if_changed(view.shortcuts);
        self.sort_direction
            .try_set_if_changed(view.draft.sort_direction);
        self.color.sync(&view.draft.color);
        self.shape.sync(&view.draft.shape);
        for (draft, value) in self.advanced.iter().zip(&view.draft.advanced) {
            draft.sync(value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ADVANCED_FIELDS, FilterBarView};
    use crate::shell::acceptance_gap_models;
    use crate::shell::inspect::AdvancedField;

    fn scene(name: &str) -> crate::shell::ShellViewModel {
        acceptance_gap_models()
            .into_iter()
            .find(|(scene, _)| *scene == name)
            .map(|(_, model)| model)
            .expect("场景")
    }

    #[test]
    fn projection_lists_candidates_only_while_open() {
        let mut model = scene("filter-bar-active");
        let view = FilterBarView::project(&model);
        assert!(view.open);
        assert!(!view.head.clear_disabled);
        assert_eq!(view.head.hidden, 2);
        assert_eq!(view.options.shapes, ["横版", "竖版"]);
        assert_eq!(view.facets.rows[0].selected, ["png"]);
        assert_eq!(FilterBarView::project(&model), view, "同一状态的投影相等");

        model.inspect.filter_bar_open = false;
        let closed = FilterBarView::project(&model);
        assert!(!closed.open);
        assert!(
            closed.options.shapes.is_empty()
                && closed.facets.rows.is_empty()
                && closed.shortcuts.is_empty(),
            "关着时不算候选"
        );
        assert_eq!(closed.selected, view.selected, "已选条件照常投影");
    }

    #[test]
    fn advanced_fields_follow_the_enum_order() {
        assert_eq!(ADVANCED_FIELDS.len(), 12);
        assert_eq!(ADVANCED_FIELDS[0], AdvancedField::ExcludeQuery);
        assert_eq!(ADVANCED_FIELDS[11], AdvancedField::Limit);
    }
}
