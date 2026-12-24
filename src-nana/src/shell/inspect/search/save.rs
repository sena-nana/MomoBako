//! 「存为智能文件夹」：把搜索正在用的全部条件填进智能文件夹对话框，用户起个名字再保存。

use super::super::super::ShellViewModel;
use super::super::super::sidebar::SmartFolderDraft;
use super::{SearchFilters, facets::FilterScope};

/// 打开预填好的对话框。没有条件、没有资源库或仓库不可用时不打开。
pub(in crate::shell) fn open(model: &mut ShellViewModel) {
    if model.navigation_locked()
        || model.workspace.active_repo_id.is_none()
        || !model.inspect.can_save_search()
    {
        eprintln!("Nana 当前搜索不能存为智能文件夹");
        return;
    }
    let inspect = &model.inspect;
    let draft = draft(
        &inspect.query,
        &inspect.filters,
        &if inspect.search_ui.everywhere {
            FilterScope::default()
        } else {
            inspect.search_ui.filter.scope.clone()
        },
    );
    model.sidebar.open_smart_draft(draft);
}

/// 条件换成对话框的草稿。文件夹和搜索的范围一致。
fn draft(query: &str, filters: &SearchFilters, scope: &FilterScope) -> SmartFolderDraft {
    let list = |values: &[String]| values.join("，");
    SmartFolderDraft {
        open: true,
        query: query.trim().into(),
        path_prefix: scope.folder().unwrap_or_default(),
        tags: list(&filters.tags),
        asset_kinds: (!filters.asset_kinds.is_empty()).then(|| filters.asset_kinds.clone()),
        colors: list(&filters.colors),
        shapes: list(&filters.shapes),
        min_rating: filters
            .min_rating
            .map(|rating| rating.to_string())
            .unwrap_or_default(),
        metadata: filters.metadata_filters.clone(),
        exclude_query: filters.exclude_query.clone(),
        exclude_paths: filters.exclude_path_prefixes.clone(),
        exclude_tags: list(&filters.exclude_tags),
        exclude_formats: list(&filters.exclude_formats),
        exclude_metadata: filters.exclude_metadata_filters.clone(),
        exclude_numbers: filters.exclude_number_filters.clone(),
        exclude_dates: filters.exclude_date_filters.clone(),
        numbers: filters.number_filters.clone(),
        dates: filters.date_filters.clone(),
        sort_field: filters.sort_field.clone(),
        sort_direction: filters.sort_direction.value().into(),
        limit: filters
            .limit
            .map(|limit| limit.to_string())
            .unwrap_or_default(),
        facets: filters.facets.clone(),
        ..SmartFolderDraft::default()
    }
}
