//! 合集的嵌套：后端给的是排好次序的一列，这里按上一级摆成树、找上级和里面的。

use std::collections::{BTreeSet, HashMap};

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

/// 每一级里面有哪些，照给的先后。走一遍清单建好，摆成树时不用一级一级从头找。
struct Levels<'a>(HashMap<Option<&'a str>, Vec<&'a Collection>>);

impl<'a> Levels<'a> {
    fn of(list: &'a [Collection]) -> Self {
        let mut levels = HashMap::<_, Vec<_>>::new();
        for item in list {
            let level = levels.entry(item.parent_id.as_deref()).or_default();
            level.push(item);
        }
        Self(levels)
    }

    fn inside(&self, parent: Option<&'a str>) -> &[&'a Collection] {
        self.0.get(&parent).map_or(&[], Vec::as_slice)
    }
}

/// 按看到的次序排开：上级在前，里面的跟在后面。收起的不列里面的。
pub(crate) fn placed<'a>(list: &'a [Collection], folded: &BTreeSet<String>) -> Vec<Placed<'a>> {
    fn walk<'a>(
        levels: &Levels<'a>,
        folded: &BTreeSet<String>,
        parent: Option<&'a str>,
        depth: u16,
        rows: &mut Vec<Placed<'a>>,
    ) {
        for item in levels.inside(parent) {
            let item: &'a Collection = item;
            let id = item.collection_id.as_str();
            let has_children = !levels.inside(Some(id)).is_empty();
            rows.push(Placed {
                item,
                depth,
                has_children,
            });
            if has_children && !folded.contains(id) {
                walk(levels, folded, Some(id), depth + 1, rows);
            }
        }
    }
    let mut rows = Vec::with_capacity(list.len());
    walk(&Levels::of(list), folded, None, 1, &mut rows);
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 两万个合集，每个里面套一个：摆成树不能一级一级从头找。
    #[test]
    fn a_large_shelf_is_laid_out_in_one_pass() {
        let one = |id: usize, parent: Option<usize>| Collection {
            collection_id: id.to_string(),
            parent_id: parent.map(|id| id.to_string()),
            ..Collection::default()
        };
        let list = (0..10_000).flat_map(|id| [one(id * 2, None), one(id * 2 + 1, Some(id * 2))]);
        let list = list.collect::<Vec<_>>();
        let started = std::time::Instant::now();
        let rows = placed(&list, &BTreeSet::from(["0".to_string()]));
        assert_eq!(rows.len(), list.len() - 1, "收起的不列里面的");
        assert_eq!((rows[1].depth, rows[1].has_children), (1, true));
        assert_eq!(
            (rows[2].item.collection_id.as_str(), rows[2].depth),
            ("3", 2)
        );
        let took = started.elapsed();
        assert!(took < std::time::Duration::from_millis(500), "{took:?}");
    }
}
