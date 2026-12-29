//! 现在生效的条件写在哪：搜索框里的小片，和按条件看时的标题。

use super::super::super::ShellViewModel;
use super::super::super::conditions::editor::{self, Place};
use super::super::super::conditions::words::Words;
use super::super::super::conditions::{self, fields, sentence};
use crate::backend::services::repository::Condition;

/// 标题里最多写几条，再多就只写条数。
const TITLE_CONDITIONS: usize = 3;

/// 一枚小片说的是什么。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PillKind {
    /// 只在这个文件夹或合集里找。
    Folder,
    /// 最外层的第几条，次序和条件编辑里的一样。
    Item(usize),
}

/// 搜索框里的一枚小片。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Pill {
    pub kind: PillKind,
    pub label: String,
    /// 只选了一种颜色时画色点。
    pub color: Option<String>,
}

/// 先是在哪个文件夹里找，再是一条条条件。没有条件时不列文件夹。
pub(crate) fn list(model: &ShellViewModel) -> Vec<Pill> {
    let inspect = &model.inspect;
    let words = Words::of(model);
    let plain = |kind, label| Pill {
        kind,
        label,
        color: None,
    };
    let mut found = Vec::new();
    let folder = place_name(model);
    let items = editor::items(model, &Place::Search);
    let here = !items.is_empty() && !inspect.search_ui.everywhere;
    if let Some(folder) = folder.filter(|_| here) {
        found.push(plain(PillKind::Folder, folder.to_string()));
    }
    for (index, item) in items.iter().enumerate() {
        let color = match item {
            Condition::Field(leaf) if leaf.field == fields::COLOR && leaf.op == "near" => {
                let mut colors = fields::values(leaf);
                (colors.len() == 1).then(|| colors.remove(0))
            }
            _ => None,
        };
        found.push(Pill {
            color,
            ..plain(PillKind::Item(index), words.short(item))
        });
    }
    found
}

/// 条件算在哪里：合集或文件夹的名字，整个资源库时没有。
pub(super) fn place_name(model: &ShellViewModel) -> Option<&str> {
    let scope = &model.inspect.search_ui.filter.scope;
    match &scope.collection {
        Some(id) => model.collections.get(id).map(|item| item.name.as_str()),
        None => scope.folder_name(),
    }
}

/// 按条件看时的标题：「角色里红色、4 星以上的图片」。条件多了写不下，只写条数。
pub(crate) fn title(model: &ShellViewModel) -> String {
    let inspect = &model.inspect;
    let words = Words::of(model);
    let place = place_name(model).filter(|_| !inspect.search_ui.everywhere);
    let items = &inspect.criteria.items;
    if let (Some(name), true) = (place, items.is_empty()) {
        return name.to_string();
    }
    let folder = place.map(|name| format!("{name}里")).unwrap_or_default();
    let noun = sentence::noun(items);
    let named = noun.map_or_else(|| "素材".into(), |index| words.short(&items[index]));
    let named = named.replace(" 或 ", "或");
    let others = items
        .iter()
        .enumerate()
        .filter(|(index, _)| Some(*index) != noun)
        .map(|(_, item)| item)
        .collect::<Vec<_>>();
    let negated = |item: &Condition| matches!(item, Condition::None(_));
    let plain = |item: &Condition| match item {
        Condition::None(_) => conditions::children(item).is_some_and(|inner| inner.len() == 1),
        Condition::Unread(_) => false,
        item => conditions::children(item).is_none(),
    };
    if others.len() > TITLE_CONDITIONS || !others.iter().all(|item| plain(item)) {
        return format!("{folder}符合 {} 个条件的{named}", others.len());
    }
    // 「不要」的小片上看得见，标题只说要什么；只有「不要」时才写它。
    let wanted = others.iter().any(|item| !negated(item));
    let said = others
        .iter()
        .filter(|item| !(wanted && negated(item)))
        .map(|item| match item {
            Condition::Field(leaf) if leaf.field == fields::TAGS && leaf.op == "is" => {
                format!("有「{}」标签", words.short(item))
            }
            item if negated(item) => words.short(item),
            item => words.full(item),
        })
        .collect::<Vec<_>>()
        .join("、");
    match (folder.is_empty(), said.is_empty()) {
        (true, true) => named,
        (false, true) => format!("{folder}的{named}"),
        _ => format!("{folder}{said}的{named}"),
    }
}

#[cfg(test)]
mod tests;
