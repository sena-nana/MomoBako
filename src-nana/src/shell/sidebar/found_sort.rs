//! 按条件看的结果怎么排：智能文件夹的顺序存在它自己的条件里，没存下来的跟着搜索框。
//!
//! 库类型视图和普通目录各有自己的顺序，[`ShellViewModel::view_sorting`] 把前两种合在一处，页头和列头照它写。

use super::super::files::{FileContext, FileSort, SortField};
use super::super::inspect::InspectMessage;
use super::super::library_fields::library_fields;
use super::super::workspace::WorkspacePanel;
use super::super::{ShellMessage, ShellViewModel};

impl ShellViewModel {
    /// 正在看的是条件的结果时，它现在的顺序。
    fn found_sort(&self) -> Option<FileSort> {
        if self.workspace.panel != WorkspacePanel::SmartFolder {
            return None;
        }
        if self.sidebar.filter_view().is_some() {
            return Some(FileSort::of_query(&self.inspect.criteria.sort));
        }
        let folder = self
            .sidebar
            .smart_folder(self.sidebar.active_smart_folder_id.as_deref()?)?;
        Some(FileSort::of_query(&folder.query.sort))
    }

    /// 自己有顺序的视图：现在怎么排，能换成哪些字段。普通目录时为 `None`。
    pub(crate) fn view_sorting(&self) -> Option<(FileSort, Vec<SortField>)> {
        let Some(sort) = self.found_sort() else {
            return self.library_views.sorting();
        };
        let rows = self.files.listed_rows(&FileContext::from_model(self));
        let library = library_fields(&self.admin.plugins, rows);
        let mut fields = SortField::FOUND.to_vec();
        fields.extend(library.sorts.into_iter().map(SortField::Metadata));
        if !fields.contains(&sort.field) {
            fields.push(sort.field.clone());
        }
        Some((sort, fields))
    }

    /// 换条件结果的顺序。看的不是条件的结果时返回假，由别处接着做。
    pub(in crate::shell) fn set_found_sort(&mut self, sort: &FileSort) -> bool {
        if self.found_sort().is_none() {
            return false;
        }
        if self.sidebar.filter_view().is_some() {
            self.reduce(ShellMessage::Inspect(InspectMessage::SetSort(vec![
                sort.query(),
            ])));
        } else if let Some(id) = self.sidebar.active_smart_folder_id.clone() {
            self.sidebar.set_smart_sort(&id, sort.query());
        }
        true
    }
}
