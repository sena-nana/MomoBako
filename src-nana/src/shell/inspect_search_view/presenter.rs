//! 搜索面板和筛选栏的展示数据：候选项、色块颜色、结果芯片、范围和摘要文案、空结果说明、库类型快捷方式。
//!
//! 这里只读状态，不改状态。

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::Value;

use super::super::ShellViewModel;
use super::super::field_labels::{facet_value_text, field_text, present_value};
use super::super::files::FileContext;
use super::super::inspect::SearchRow;
use super::super::inspect_shortcuts::{SearchShortcut, matches_entry};

use super::super::library_kind;
use super::super::search_collate as collate;
use crate::backend::services::repository::{Facet, FacetValue};

/// 评分芯片「1 星+」到「5 星+」。
pub(crate) const RATING_OPTIONS: [u8; 5] = [1, 2, 3, 4, 5];

/// 一种素材类型的候选：值是类型编号，芯片写插件给的名字。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct KindOption {
    pub id: String,
    pub label: String,
}

/// 筛选栏各组候选。类型按插件列表的先后，其余去空白、去重并按 zh-CN 排序。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FilterOptions {
    pub kinds: Vec<KindOption>,
    pub tags: Vec<String>,
    pub colors: Vec<String>,
    pub shapes: Vec<String>,
}

/// 筛选候选：标签来自当前仓库摘要的素材和搜索结果，
/// 颜色和形状来自搜索结果和当前目录条目的元数据。
///
/// 已选的值也并进候选：只从数据里取候选的话，手动「添加」一个数据里没有的颜色或形状后
/// 条件生效却没有芯片，只能整体清除。DESIGN.md 要求筛选可撤销，这里让每个已选条件都能单独点掉。
pub(crate) fn filter_options(model: &ShellViewModel) -> FilterOptions {
    let inspect = &model.inspect;
    let mut tags = Vec::new();
    let mut colors = Vec::new();
    let mut shapes = Vec::new();
    let active_repo = model.workspace.active_repo_id.as_deref();
    if active_repo.is_some() && inspect.search_ui.facets_repo.as_deref() == active_repo {
        for facet in &inspect.search_ui.facets {
            tags.extend(facet.tags.iter().cloned());
        }
    }
    for row in &inspect.results {
        tags.extend(row.tags.iter().cloned());
        colors.push(metadata_text(&row.metadata, "color"));
        shapes.push(metadata_text(&row.metadata, "shape"));
    }
    for row in &model.files.rows {
        colors.push(metadata_text(&row.metadata, "color"));
        shapes.push(metadata_text(&row.metadata, "shape"));
    }
    let filters = &inspect.filters;
    tags.extend(filters.tags.iter().cloned());
    colors.extend(filters.colors.iter().cloned());
    shapes.extend(filters.shapes.iter().cloned());
    FilterOptions {
        kinds: kind_options(model),
        tags: unique_sorted(tags),
        colors: unique_sorted(colors),
        shapes: unique_sorted(shapes),
    }
}

/// 这个资源库可能有的素材类型：启用插件声明的类型里，已经选中的、当前目录里有的，
/// 或者认领的扩展名在筛选范围的统计里出现过的。选中的类型插件停用后仍列出，好单独点掉。
fn kind_options(model: &ShellViewModel) -> Vec<KindOption> {
    let selected = &model.inspect.filters.asset_kinds;
    let extensions = present_extensions(model);
    let listed: HashSet<&str> = model
        .files
        .rows
        .iter()
        .filter_map(|row| row.asset_kind.as_deref())
        .collect();
    let claims = |kind: &Value| {
        kind.get("match")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|rule| rule.get("extensions")?.as_array())
            .flatten()
            .filter_map(Value::as_str)
            .any(|extension| extensions.contains(&extension.to_lowercase()))
    };
    let mut options: Vec<KindOption> = Vec::new();
    for plugin in model.admin.plugins.iter().filter(|plugin| plugin.enabled) {
        let Some(kind) = plugin.contributes.get("libraryKind") else {
            continue;
        };
        let Some(id) = kind.get("id").and_then(Value::as_str) else {
            continue;
        };
        let wanted =
            listed.contains(id) || selected.iter().any(|value| value == id) || claims(kind);
        if wanted && options.iter().all(|option| option.id != id) {
            let label = kind.get("label").and_then(Value::as_str).unwrap_or(id);
            options.push(KindOption {
                id: id.to_string(),
                label: label.to_string(),
            });
        }
    }
    for id in selected {
        if options.iter().all(|option| option.id != *id) {
            options.push(KindOption {
                id: id.clone(),
                label: id.clone(),
            });
        }
    }
    options
}

/// 当前目录、搜索结果和取值统计里出现过的扩展名，小写。
fn present_extensions(model: &ShellViewModel) -> HashSet<String> {
    let inspect = &model.inspect;
    let counted = inspect
        .search_ui
        .filter
        .board
        .iter()
        .flat_map(|board| &board.facets)
        .filter(|facet| facet.key == "extension")
        .flat_map(|facet| &facet.values)
        .map(|value| value.value.to_lowercase());
    let listed = model
        .files
        .rows
        .iter()
        .filter_map(|row| row.extension.as_deref())
        .map(|extension| extension.trim_start_matches('.').to_lowercase());
    counted
        .chain(listed)
        .chain(inspect.results.iter().map(result_format))
        .collect()
}

/// 去空白、去重，再按 zh-CN 排序。
pub(crate) fn unique_sorted(values: Vec<String>) -> Vec<String> {
    let mut unique: Vec<String> = Vec::new();
    for value in values {
        let value = value.trim();
        if value.is_empty() || unique.iter().any(|item| item == value) {
            continue;
        }
        unique.push(value.to_string());
    }
    unique.sort_by(|left, right| collate::compare_zh(left, right));
    unique
}

/// 色块颜色：`#RRGGBB` 原样用，认得的颜色名映射到固定颜色，其余用主题强调色。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SwatchColor {
    Rgb([u8; 3]),
    Accent,
}

/// 色块颜色。颜色名先按小写查，再按原文查。
pub(crate) fn swatch_color(name: &str) -> SwatchColor {
    let trimmed = name.trim();
    if let Some(rgb) = parse_hex(trimmed) {
        return SwatchColor::Rgb(rgb);
    }
    named_color(&name.to_lowercase())
        .or_else(|| named_color(name))
        .map_or(SwatchColor::Accent, SwatchColor::Rgb)
}

fn parse_hex(value: &str) -> Option<[u8; 3]> {
    let digits = value.strip_prefix('#')?;
    if digits.len() != 6 || !digits.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |index: usize| u8::from_str_radix(&digits[index..index + 2], 16).ok();
    Some([channel(0)?, channel(2)?, channel(4)?])
}

/// 颜色名对应的色值。
fn named_color(name: &str) -> Option<[u8; 3]> {
    let hex = match name {
        "red" | "红色" => "#e05252",
        "green" | "绿色" => "#4f9d69",
        "blue" | "蓝色" => "#4c7bd9",
        "yellow" | "黄色" => "#d6a93f",
        "purple" | "紫色" => "#8b6bd6",
        "pink" | "粉色" => "#d66b9a",
        "orange" | "橙色" => "#d98b3d",
        "black" | "黑色" => "#333333",
        "white" | "白色" => "#e8e8e8",
        "gray" | "grey" | "灰色" => "#8c9299",
        _ => return None,
    };
    parse_hex(hex)
}

/// 结果的格式：文件名最后一个点之后的部分，小写。没有点时是空串。
pub(crate) fn result_format(row: &SearchRow) -> String {
    let filename = if row.filename.is_empty() {
        row.path.as_str()
    } else {
        row.filename.as_str()
    };
    filename
        .rfind('.')
        .map(|index| filename[index + 1..].to_lowercase())
        .unwrap_or_default()
}

/// 结果芯片：格式（没有时写「文件」）、前三个标签、颜色、形状和评分。
pub(crate) fn result_context(row: &SearchRow) -> Vec<String> {
    let format = result_format(row);
    let mut items = vec![if format.is_empty() {
        "文件".to_string()
    } else {
        format
    }];
    items.extend(row.tags.iter().take(3).cloned());
    items.push(metadata_text(&row.metadata, "color"));
    items.push(metadata_text(&row.metadata, "shape"));
    if let Some(rating) = row
        .metadata
        .get("rating")
        .and_then(Value::as_f64)
        .filter(|value| *value > 0.0)
    {
        items.push(format!("{} 星", js_number_text(rating)));
    }
    items.into_iter().filter(|item| !item.is_empty()).collect()
}

/// 元数据的文字：字符串原样，数字和布尔转成文字，其余为空串。
pub(crate) fn metadata_text(metadata: &BTreeMap<String, Value>, key: &str) -> String {
    match metadata.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.as_f64().map(js_number_text).unwrap_or_default(),
        Some(Value::Bool(flag)) => flag.to_string(),
        _ => String::new(),
    }
}

/// JavaScript `String(number)` 的常见情形：整数不带小数点。
fn js_number_text(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e21 {
        format!("{value:.0}")
    } else {
        value.to_string()
    }
}

/// 当前资源库名。没有活动仓库时用「当前资源库」。
fn repository_name(model: &ShellViewModel) -> String {
    model
        .workspace
        .active_repository()
        .map(|item| item.name.clone())
        .unwrap_or_else(|| "当前资源库".into())
}

/// 筛选的范围叫什么：文件夹名，根目录是资源库名。
pub(crate) fn scope_name(model: &ShellViewModel) -> String {
    let scope = &model.inspect.search_ui.filter.scope;
    scope
        .folder_name()
        .map_or_else(|| repository_name(model), str::to_string)
}

/// 标题右边的一句话：在哪里搜、搜什么。筛选栏开着时范围写在筛选栏上，这里不重复。
pub(crate) fn summary(model: &ShellViewModel) -> String {
    let inspect = &model.inspect;
    let query = inspect.query.trim();
    let filtered = inspect.filters.has_active_filters();
    let scope = if !filtered {
        "全部资源库".into()
    } else if inspect.filter_bar_open {
        String::new()
    } else {
        format!("在「{}」里筛选", scope_name(model))
    };
    match (query.is_empty(), scope.is_empty()) {
        (true, _) if !filtered => String::new(),
        (true, _) => scope,
        (false, true) => format!("查询「{query}」"),
        (false, false) => format!("{scope} · 查询「{query}」"),
    }
}

/// 结果区的标题：跑完以后写数量，全是音乐时按「首」数。
pub(crate) fn result_title(model: &ShellViewModel) -> String {
    let inspect = &model.inspect;
    let count = inspect.results.len();
    if count == 0 && !inspect.searched {
        return "搜索结果".into();
    }
    let audio = |row: &SearchRow| {
        inspect
            .search_ui
            .filter
            .kinds
            .iter()
            .any(|kind| kind.id == "audio" && kind.extensions.contains(&result_format(row)))
    };
    if count > 0 && inspect.results.iter().all(audio) {
        format!("{count} 首")
    } else {
        format!("{count} 个文件")
    }
}

/// 结果行最多带几个字段。
const MAX_COLUMNS: usize = 3;

/// 结果行带哪些字段：按结果认出资源库类型，取它声明的筛选字段里有值的前几个，有时长的最后一个写时长。
pub(crate) fn result_fields(model: &ShellViewModel) -> Vec<String> {
    let results = &model.inspect.results;
    let count = |values: Vec<String>| {
        let mut counts = BTreeMap::<String, usize>::new();
        for value in values.into_iter().filter(|value| !value.is_empty()) {
            *counts.entry(value).or_default() += 1;
        }
        let mut values = counts
            .into_iter()
            .map(|(value, count)| FacetValue { value, count })
            .collect::<Vec<_>>();
        values.sort_by_key(|value| std::cmp::Reverse(value.count));
        Facet {
            key: String::new(),
            distinct: values.len(),
            values,
            missing: 0,
        }
    };
    let stated = count(
        results
            .iter()
            .map(|row| metadata_text(&row.metadata, "libraryKind"))
            .collect(),
    );
    let extensions = count(results.iter().map(result_format).collect());
    let kinds = &model.inspect.search_ui.filter.kinds;
    let Some(kind) = library_kind::recognize(kinds, Some(&stated), Some(&extensions)) else {
        return Vec::new();
    };
    let filled = |key: &str| {
        results
            .iter()
            .any(|row| row.metadata.get(key).is_some_and(present_value))
    };
    let timed = filled("durationMs");
    let mut fields = kind
        .facets
        .iter()
        .filter_map(|field| field.split(':').next())
        .filter(|field| filled(field))
        .take(MAX_COLUMNS - usize::from(timed))
        .map(str::to_string)
        .collect::<Vec<_>>();
    if timed {
        fields.push("durationMs".into());
    }
    fields
}

/// 结果行的芯片。带字段列时格式不用再写，已经在字段列里的值也不重复。
pub(crate) fn result_chips(row: &SearchRow, fields: &[String]) -> Vec<String> {
    let mut chips = result_context(row);
    if !fields.is_empty() {
        chips.remove(0);
        let shown = fields
            .iter()
            .map(|field| result_field(row, field))
            .collect::<Vec<_>>();
        chips.retain(|chip| !shown.contains(chip));
    }
    chips
}

/// 结果行里一个字段的文字。
pub(crate) fn result_field(row: &SearchRow, key: &str) -> String {
    let Some(value) = row.metadata.get(key) else {
        return String::new();
    };
    facet_value_text(key, &field_text(key, value))
}

/// 结果区没有结果时的标题和说明。还没有条件时等条件；带条件的搜索跑完没有命中时，按页头同样的范围
/// 写明哪里没有匹配的文件。搜索失败时返回 `None`：错误行已经写明，不再说成没有命中或等待条件。
pub(crate) fn empty_result(model: &ShellViewModel) -> Option<(&'static str, String)> {
    let inspect = &model.inspect;
    if !inspect.search_error.is_empty() {
        return None;
    }
    if !inspect.searched {
        return Some((
            "等待搜索条件",
            "输入关键词、标签或评分条件后，这里会展示结果。".into(),
        ));
    }
    let scope = if inspect.filters.has_active_filters() {
        format!("「{}」", scope_name(model))
    } else {
        "全部资源库".into()
    };
    Some((
        "没有匹配的文件",
        format!("{scope}里没有符合当前条件的文件。调整关键词、标签或评分条件后再试。"),
    ))
}

/// 当前视图的文件或搜索结果里有该库类型的条目时，
/// 才显示这个库类型贡献的快捷方式。
pub(crate) fn active_shortcuts(model: &ShellViewModel) -> Vec<SearchShortcut> {
    let shortcuts = &model.inspect.shortcuts;
    if shortcuts.is_empty() {
        return Vec::new();
    }
    let context = FileContext::from_model(model);
    let entries = model.files.listed_rows(&context);
    let mut matched: HashMap<&str, bool> = HashMap::new();
    shortcuts
        .iter()
        .filter(|shortcut| {
            *matched
                .entry(shortcut.library_kind.as_str())
                .or_insert_with(|| {
                    let kind = shortcut.library_kind.as_str();
                    entries
                        .iter()
                        .filter(|row| row.kind != "directory")
                        .any(|row| matches_entry(kind, &row.metadata))
                        || model
                            .inspect
                            .results
                            .iter()
                            .any(|row| matches_entry(kind, &row.metadata))
                })
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests;
