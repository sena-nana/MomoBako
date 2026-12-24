//! 现在生效的条件，一条一枚：搜索框里的小片、标题里的说法、逐条去掉都从这里取。
//!
//! 条件写在 [`SearchFilters`] 和查询文字里，这里只把它们摊平成有先后的一列，不另存一份。

use super::super::super::field_labels::{facet_label, facet_value_text};
use super::super::super::{ShellViewModel, kind_view};
use super::super::InspectState;
use super::{AdvancedField, FilterList, SearchFilters, SortDirection, facets, toggle_filter};

/// 标题里最多列几条，再多就只写条数。
const TITLE_CONDITIONS: usize = 3;

/// 一条能单独去掉的条件。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Condition {
    /// 只在这个文件夹里找。
    Folder,
    /// 名字和信息里有的字。
    Text,
    Kind(String),
    Tag(String),
    Color(String),
    Shape(String),
    Facet {
        key: String,
        value: String,
    },
    Rating,
    WithoutTag(String),
    WithoutFormat(String),
    /// 高级条件里填的一格。
    Advanced(AdvancedField),
}

/// 一条条件和它在搜索框里写的字。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ConditionLabel {
    pub condition: Condition,
    pub label: String,
}

/// 按「在哪里、什么类型、什么样、提到什么」的先后列出生效的条件。没有别的条件时不列文件夹。
pub(crate) fn list(model: &ShellViewModel) -> Vec<ConditionLabel> {
    let inspect = &model.inspect;
    let filters = &inspect.filters;
    let mut found = Vec::new();
    let mut push = |condition, label: String| found.push(ConditionLabel { condition, label });
    for kind in &filters.asset_kinds {
        let label = kind_view::kind_label(&model.admin.plugins, kind);
        push(Condition::Kind(kind.clone()), label);
    }
    for color in &filters.colors {
        push(Condition::Color(color.clone()), color.clone());
    }
    for shape in &filters.shapes {
        push(Condition::Shape(shape.clone()), shape.clone());
    }
    if let Some(rating) = filters.min_rating {
        push(Condition::Rating, rating_label(rating));
    }
    for tag in &filters.tags {
        push(Condition::Tag(tag.clone()), tag.clone());
    }
    for facet in &filters.facets {
        for value in &facet.values {
            let condition = Condition::Facet {
                key: facet.key.clone(),
                value: value.clone(),
            };
            push(condition, facet_value_text(&facet.key, value));
        }
    }
    for tag in &filters.exclude_tags {
        push(Condition::WithoutTag(tag.clone()), format!("没有 {tag}"));
    }
    for format in &filters.exclude_formats {
        push(
            Condition::WithoutFormat(format.clone()),
            format!("不是 {format}"),
        );
    }
    for (field, label) in advanced(filters) {
        push(Condition::Advanced(field), label);
    }
    let query = inspect.query.trim();
    if !query.is_empty() {
        push(Condition::Text, format!("「{query}」"));
    }
    let folder = inspect.search_ui.filter.scope.folder_name();
    if let Some(folder) = folder.filter(|_| !found.is_empty() && !inspect.search_ui.everywhere) {
        let label = folder.to_string();
        let condition = Condition::Folder;
        found.insert(0, ConditionLabel { condition, label });
    }
    found
}

/// 高级区填了的格子。
fn advanced(filters: &SearchFilters) -> Vec<(AdvancedField, String)> {
    let texts = [
        (AdvancedField::Metadata, "", &filters.metadata_filters),
        (AdvancedField::Number, "", &filters.number_filters),
        (AdvancedField::Date, "", &filters.date_filters),
        (AdvancedField::ExcludeQuery, "没有 ", &filters.exclude_query),
        (
            AdvancedField::ExcludePaths,
            "不在 ",
            &filters.exclude_path_prefixes,
        ),
        (
            AdvancedField::ExcludeMetadata,
            "不要 ",
            &filters.exclude_metadata_filters,
        ),
        (
            AdvancedField::ExcludeNumber,
            "不要 ",
            &filters.exclude_number_filters,
        ),
        (
            AdvancedField::ExcludeDate,
            "不要 ",
            &filters.exclude_date_filters,
        ),
    ];
    let mut found = texts
        .into_iter()
        .filter(|(_, _, text)| !text.trim().is_empty())
        .map(|(field, before, text)| (field, format!("{before}{}", text.trim())))
        .collect::<Vec<_>>();
    let sort = filters.sort_field.trim();
    if !sort.is_empty() {
        let direction = match filters.sort_direction {
            SortDirection::Asc => "升序",
            SortDirection::Desc => "降序",
        };
        found.push((AdvancedField::SortField, format!("按 {sort} {direction}")));
    }
    if let Some(limit) = filters.limit {
        found.push((AdvancedField::Limit, format!("最多 {limit} 项")));
    }
    found
}

/// 「四星以上」。五星是满的，不写以上。
pub(crate) fn rating_label(rating: f64) -> String {
    let word = match rating.ceil() as i64 {
        ..=1 => "一星以上",
        2 => "两星以上",
        3 => "三星以上",
        4 => "四星以上",
        _ => "五星",
    };
    word.into()
}

/// 去掉一条条件，对应的输入草稿也清掉。
pub(super) fn remove(inspect: &mut InspectState, condition: &Condition) {
    let filters = &mut inspect.filters;
    match condition {
        Condition::Folder => inspect.search_ui.filter.narrow(String::new()),
        Condition::Text => inspect.query.clear(),
        Condition::Kind(value) => toggle_filter(filters, FilterList::Kinds, value),
        Condition::Tag(value) => toggle_filter(filters, FilterList::Tags, value),
        Condition::Color(value) => toggle_filter(filters, FilterList::Colors, value),
        Condition::Shape(value) => toggle_filter(filters, FilterList::Shapes, value),
        Condition::Facet { key, value } => facets::toggle(filters, key, value),
        Condition::Rating => filters.min_rating = None,
        Condition::WithoutTag(value) => {
            toggle_filter(filters, FilterList::ExcludeTags, value);
            inspect.search_ui.draft.exclude_tags = filters.exclude_tags.join("，");
        }
        Condition::WithoutFormat(value) => {
            toggle_filter(filters, FilterList::ExcludeFormats, value);
            inspect.search_ui.draft.exclude_formats = filters.exclude_formats.join("，");
        }
        Condition::Advanced(field) => {
            match field {
                AdvancedField::ExcludeQuery => filters.exclude_query.clear(),
                AdvancedField::ExcludePaths => filters.exclude_path_prefixes.clear(),
                AdvancedField::ExcludeTags => filters.exclude_tags.clear(),
                AdvancedField::ExcludeFormats => filters.exclude_formats.clear(),
                AdvancedField::Metadata => filters.metadata_filters.clear(),
                AdvancedField::ExcludeMetadata => filters.exclude_metadata_filters.clear(),
                AdvancedField::Number => filters.number_filters.clear(),
                AdvancedField::ExcludeNumber => filters.exclude_number_filters.clear(),
                AdvancedField::Date => filters.date_filters.clear(),
                AdvancedField::ExcludeDate => filters.exclude_date_filters.clear(),
                AdvancedField::SortField => filters.sort_field.clear(),
                AdvancedField::Limit => filters.limit = None,
            }
            inspect.search_ui.draft.advanced_mut(*field).clear();
        }
    }
}

/// 按条件看时的标题：「角色里红色、四星以上的图片」。条件多了写不下，只写条数。
///
/// 同一栏里选了几个值是「或」，不同栏之间是「并且」，标题照这个写。
pub(crate) fn title(model: &ShellViewModel) -> String {
    let conditions = list(model);
    let folder = conditions
        .iter()
        .find(|item| item.condition == Condition::Folder)
        .map(|item| format!("{}里", item.label))
        .unwrap_or_default();
    let kinds = conditions
        .iter()
        .filter(|item| matches!(item.condition, Condition::Kind(_)))
        .map(|item| item.label.as_str())
        .collect::<Vec<_>>();
    let noun = if kinds.is_empty() {
        "素材".to_string()
    } else {
        kinds.join("或")
    };
    let others = conditions
        .iter()
        .filter(|item| !matches!(item.condition, Condition::Folder | Condition::Kind(_)))
        .collect::<Vec<_>>();
    let plain = others.iter().all(|item| {
        !matches!(
            item.condition,
            Condition::Advanced(_) | Condition::WithoutTag(_) | Condition::WithoutFormat(_)
        )
    });
    if !plain || others.len() > TITLE_CONDITIONS {
        return format!("{folder}符合 {} 个条件的{noun}", others.len());
    }
    let filters = &model.inspect.filters;
    let mut words = Vec::new();
    if !filters.colors.is_empty() {
        words.push(filters.colors.join("或"));
    }
    if !filters.shapes.is_empty() {
        words.push(filters.shapes.join("或"));
    }
    words.extend(filters.min_rating.map(rating_label));
    if !filters.tags.is_empty() {
        let tags = filters.tags.iter().map(|tag| format!("「{tag}」"));
        words.push(format!("有{}标签", tags.collect::<String>()));
    }
    for facet in &filters.facets {
        let values = facet
            .values
            .iter()
            .map(|value| facet_value_text(&facet.key, value))
            .collect::<Vec<_>>()
            .join("或");
        words.push(format!("{}是 {values}", facet_label(&facet.key)));
    }
    let query = model.inspect.query.trim();
    if !query.is_empty() {
        words.push(format!("提到「{query}」"));
    }
    match (folder.is_empty(), words.is_empty()) {
        (true, true) => noun,
        (false, true) => format!("{folder}的{noun}"),
        _ => format!("{folder}{}的{noun}", words.join("、")),
    }
}

#[cfg(test)]
mod tests;
