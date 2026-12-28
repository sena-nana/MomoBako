//! 搜索框下面的建议：打几个字，列出对得上的颜色、标签、文件夹和类型，最后一条是照原文去找。
//!
//! 标签数量从仓库摘要里数，文件夹数量用侧栏的计数，都不问后端；照原文找的数量由后端回答（`finder.rs`）。
//! 已经有别的条件时数出来的不是选了以后的数量，就不写。

use std::collections::BTreeMap;

use super::super::super::conditions::fields;
use super::super::super::inspect_search_view::kind_options;
use super::super::super::sidebar::SidebarFolder;
use super::super::super::{ShellViewModel, kind_view};
use super::pills;

/// 打了字时最多列几个标签、文件夹和类型。
const TAGS: usize = 4;
const FOLDERS: usize = 2;
const KINDS: usize = 2;
/// 还没打字时列几个最常用的标签。
const COMMON_TAGS: usize = 5;
/// 面板底下一排能直接点的颜色。
pub(crate) const COLORS: [&str; 8] = [
    "红色", "橙色", "黄色", "绿色", "青色", "蓝色", "紫色", "黑色",
];
/// 只能打字选到的颜色。
const MORE_COLORS: [&str; 3] = ["粉色", "白色", "灰色"];

/// 选一条建议以后做什么。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Pick {
    Color(String),
    Tag(String),
    /// 文件夹的路径。
    Folder(String),
    Kind(String),
    /// 名字和信息里有这几个字。
    Text,
    /// 同上，在全部资源库里找。
    Everywhere,
}

/// 一条建议。`before`、`hit`、`after` 连起来是名字，`hit` 是和输入对上的一段。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Suggestion {
    pub pick: Pick,
    pub before: String,
    pub hit: String,
    pub after: String,
    /// 有多少项，不知道时没有。
    pub count: Option<usize>,
}

impl Suggestion {
    /// 找到 `typed` 在名字里的位置，不分大小写。
    fn new(pick: Pick, name: &str, typed: &str, count: Option<usize>) -> Self {
        let (before, hit, after) = match locate(name, typed) {
            Some((start, end)) => (&name[..start], &name[start..end], &name[end..]),
            None => (name, "", ""),
        };
        Self {
            pick,
            before: before.into(),
            hit: hit.into(),
            after: after.into(),
            count,
        }
    }
}

/// `typed` 在 `name` 里的字节范围。逐字转小写比对，小写后变长的字也不会切在字中间。
fn locate(name: &str, typed: &str) -> Option<(usize, usize)> {
    let wanted = typed.trim().to_lowercase();
    if wanted.is_empty() {
        return None;
    }
    name.char_indices().find_map(|(start, _)| {
        let mut lowered = String::new();
        for (offset, letter) in name[start..].char_indices() {
            lowered.extend(letter.to_lowercase());
            if lowered == wanted {
                return Some((start, start + offset + letter.len_utf8()));
            }
            if !wanted.starts_with(&lowered) {
                return None;
            }
        }
        None
    })
}

/// 现在该列的建议。
pub(crate) fn list(model: &ShellViewModel) -> Vec<Suggestion> {
    let inspect = &model.inspect;
    let finder = &inspect.search_ui.finder;
    let typed = finder.text.trim();
    // 有了别的条件，本地数的就不是选了以后剩下的数量。
    let counted = pills::list(model).is_empty();
    let count = |value: usize| counted.then_some(value);
    let chosen = |field: &str| inspect.criteria.chosen(field);
    let chosen_tags = chosen(fields::TAGS);
    let mut tags = tag_counts(model)
        .into_iter()
        .filter(|(tag, _)| !chosen_tags.contains(tag))
        .collect::<Vec<_>>();
    if typed.is_empty() {
        tags.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        return tags
            .into_iter()
            .take(COMMON_TAGS)
            .map(|(tag, uses)| Suggestion::new(Pick::Tag(tag.clone()), &tag, "", count(uses)))
            .collect();
    }
    let mut found = Vec::new();
    // 颜色只在打的就是它的名字时给，免得「红叶」也冒出红色。
    let color = COLORS
        .into_iter()
        .chain(MORE_COLORS)
        .find(|name| *name == typed || name.trim_end_matches('色') == typed)
        .filter(|name| !chosen(fields::COLOR).iter().any(|color| color == name));
    if let Some(name) = color {
        found.push(Suggestion::new(Pick::Color(name.into()), name, typed, None));
    }
    tags.retain(|(tag, _)| locate(tag, typed).is_some());
    tags.sort_by_key(|(tag, uses)| {
        let at = locate(tag, typed).map_or(usize::MAX, |(start, _)| start);
        (at > 0, std::cmp::Reverse(*uses))
    });
    found.extend(
        tags.into_iter()
            .take(TAGS)
            .map(|(tag, uses)| Suggestion::new(Pick::Tag(tag.clone()), &tag, typed, count(uses))),
    );
    let mut folders = Vec::new();
    matching_folders(&model.sidebar.folders, typed, &mut folders);
    found.extend(folders.into_iter().take(FOLDERS).map(|folder| {
        let uses = model.sidebar.folder_counts.get(&folder.path).copied();
        let pick = Pick::Folder(folder.path.clone());
        Suggestion::new(pick, &folder.label, typed, uses.filter(|_| counted))
    }));
    let offered = kind_options(model);
    let chosen_kinds = chosen(fields::KIND);
    found.extend(
        inspect
            .search_ui
            .filter
            .kinds
            .iter()
            .filter(|kind| !chosen_kinds.contains(&kind.id))
            .map(|kind| {
                let label = kind_view::kind_label(&model.admin.plugins, &kind.id);
                (kind.id.clone(), label)
            })
            .filter(|(_, label)| locate(label, typed).is_some())
            .filter(|(id, _)| offered.iter().any(|kind| kind.id == *id))
            .take(KINDS)
            .map(|(kind, label)| Suggestion::new(Pick::Kind(kind), &label, typed, None)),
    );
    let quoted = |pick, before: String, count| Suggestion {
        pick,
        before,
        hit: typed.into(),
        after: "」".into(),
        count,
    };
    let place = inspect.search_ui.filter.scope.folder_name();
    let place = place.map_or_else(
        || "名字和信息里有「".into(),
        |name| format!("{name}里，名字和信息里有「"),
    );
    found.push(quoted(Pick::Text, place, finder.count));
    if (counted || inspect.search_ui.everywhere) && model.workspace.repositories.len() > 1 {
        found.push(quoted(Pick::Everywhere, "在全部资源库里找「".into(), None));
    }
    found
}

/// 筛选范围里每个标签用了几次，按标签名排。
fn tag_counts(model: &ShellViewModel) -> Vec<(String, usize)> {
    let search = &model.inspect.search_ui;
    let active = model.workspace.active_repo_id.as_deref();
    if active.is_none() || search.facets_repo.as_deref() != active {
        return Vec::new();
    }
    let folder = search.filter.scope.folder().map(|path| format!("{path}/"));
    let mut counts = BTreeMap::<&str, usize>::new();
    let inside = |path: &str| {
        folder
            .as_deref()
            .is_none_or(|folder| path.starts_with(folder))
    };
    for asset in search.facets.iter().filter(|asset| inside(&asset.path)) {
        for tag in &asset.tags {
            *counts.entry(tag.trim()).or_default() += 1;
        }
    }
    counts
        .into_iter()
        .filter(|(tag, _)| !tag.is_empty())
        .map(|(tag, count)| (tag.to_string(), count))
        .collect()
}

/// 整棵树里名字对得上的文件夹，浅的在前。
fn matching_folders<'a>(
    folders: &'a [SidebarFolder],
    typed: &str,
    found: &mut Vec<&'a SidebarFolder>,
) {
    let mut level = folders.iter().collect::<Vec<_>>();
    while !level.is_empty() {
        found.extend(
            level
                .iter()
                .filter(|folder| locate(&folder.label, typed).is_some()),
        );
        level = level
            .into_iter()
            .flat_map(|folder| &folder.children)
            .collect();
    }
}

#[cfg(test)]
mod tests;
