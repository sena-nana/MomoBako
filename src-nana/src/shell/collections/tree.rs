//! 合集的嵌套：后端给的是排好次序的一列，这里按上一级摆成树、找上级和里面的。

use std::collections::BTreeSet;

use crate::backend::services::repository::Collection;

/// 摆成树以后的一行。
#[derive(Clone, Copy, Debug)]
pub(crate) struct Placed<'a> {
    pub item: &'a Collection,
    /// 第几层，最外层是 1。
    pub depth: u16,
    pub has_children: bool,
}

/// 直接在 `parent` 里面的，最外层传 `None`。
pub(crate) fn inside<'a>(
    list: &'a [Collection],
    parent: Option<&'a str>,
) -> impl Iterator<Item = &'a Collection> {
    list.iter()
        .filter(move |item| item.parent_id.as_deref() == parent)
}

/// 按看到的次序排开：上级在前，里面的跟在后面。收起的不列里面的。
pub(crate) fn placed<'a>(list: &'a [Collection], folded: &BTreeSet<String>) -> Vec<Placed<'a>> {
    fn walk<'a>(
        list: &'a [Collection],
        folded: &BTreeSet<String>,
        parent: Option<&'a str>,
        depth: u16,
        rows: &mut Vec<Placed<'a>>,
    ) {
        for item in inside(list, parent) {
            let id = item.collection_id.as_str();
            let has_children = inside(list, Some(id)).next().is_some();
            rows.push(Placed {
                item,
                depth,
                has_children,
            });
            if has_children && !folded.contains(id) {
                walk(list, folded, Some(id), depth + 1, rows);
            }
        }
    }
    let mut rows = Vec::new();
    walk(list, folded, None, 1, &mut rows);
    rows
}

/// 上面的每一级，近的在前。
pub(crate) fn above(list: &[Collection], id: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut at = id;
    while let Some(parent) = list
        .iter()
        .find(|item| item.collection_id == at)
        .and_then(|item| item.parent_id.as_deref())
        .filter(|parent| !found.iter().any(|known| known == parent))
    {
        found.push(parent.to_string());
        at = parent;
    }
    found
}

/// 同一级里还没用过的名字：「新合集」「新合集 2」。
pub(crate) fn free_name(list: &[Collection], parent: Option<&str>) -> String {
    const NAME: &str = "新合集";
    let taken = |name: &str| inside(list, parent).any(|item| item.name == name);
    if !taken(NAME) {
        return NAME.into();
    }
    let mut number = 2;
    while taken(&format!("{NAME} {number}")) {
        number += 1;
    }
    format!("{NAME} {number}")
}
