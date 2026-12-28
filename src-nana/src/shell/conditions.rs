//! 条件树在界面上怎么用：位置、改动、写成字、编辑浮层。搜索框的小片和智能文件夹的句子共用。
//!
//! 界面拿着的是最外层 `all` 里的一列条件；一个条件的位置是从这一列开始一层层的次序（[`Path`]）。
//! 改动以后去掉空的分组、拆开只剩一个的分组，所以位置会变，改动函数返回新的位置。

use crate::backend::services::repository::{AllOf, AnyOf, Condition, FieldCondition, NoneOf};

pub(in crate::shell) mod editor;
pub(in crate::shell) mod editor_state;
pub(in crate::shell) mod editor_view;
pub(in crate::shell) mod fields;
pub(in crate::shell) mod sentence;
pub(in crate::shell) mod words;

/// 条件在树里的位置。
pub(crate) type Path = Vec<usize>;

/// 最外层要同时满足的一列。
pub(crate) fn items_of(condition: Condition) -> Vec<Condition> {
    match condition {
        Condition::All(AllOf { all }) => all,
        single => vec![single],
    }
}

/// 分组里的条件；叶子没有。
pub(crate) fn children(condition: &Condition) -> Option<&Vec<Condition>> {
    match condition {
        Condition::All(AllOf { all: items })
        | Condition::Any(AnyOf { any: items })
        | Condition::None(NoneOf { none: items }) => Some(items),
        Condition::Field(_) | Condition::Unread(_) => None,
    }
}

fn children_mut(condition: &mut Condition) -> Option<&mut Vec<Condition>> {
    match condition {
        Condition::All(AllOf { all: items })
        | Condition::Any(AnyOf { any: items })
        | Condition::None(NoneOf { none: items }) => Some(items),
        Condition::Field(_) | Condition::Unread(_) => None,
    }
}

/// 这个位置上的条件。
pub(crate) fn at<'a>(items: &'a [Condition], path: &[usize]) -> Option<&'a Condition> {
    let (first, rest) = path.split_first()?;
    let found = items.get(*first)?;
    if rest.is_empty() {
        Some(found)
    } else {
        at(children(found)?, rest)
    }
}

/// 这个位置所在的那一列。
fn list_mut<'a>(items: &'a mut Vec<Condition>, path: &[usize]) -> Option<&'a mut Vec<Condition>> {
    match path {
        [] => None,
        [_] => Some(items),
        [first, rest @ ..] => list_mut(children_mut(items.get_mut(*first)?)?, rest),
    }
}

/// 上一层的分组；在最外层时没有。
fn parent<'a>(items: &'a [Condition], path: &[usize]) -> Option<&'a Condition> {
    at(items, &path[..path.len().checked_sub(1)?])
}

/// 位置上的叶子。
pub(crate) fn leaf<'a>(items: &'a [Condition], path: &[usize]) -> Option<&'a FieldCondition> {
    match at(items, path)? {
        Condition::Field(leaf) => Some(leaf),
        _ => None,
    }
}

/// 最外层关于这个字段的一条。
pub(crate) fn top_leaf<'a>(items: &'a [Condition], field: &str) -> Option<&'a FieldCondition> {
    items.iter().find_map(|item| match item {
        Condition::Field(leaf) if leaf.field == field => Some(leaf),
        _ => None,
    })
}

/// 最外层给这个字段挑了哪些取值。
pub(crate) fn chosen(items: &[Condition], field: &str) -> Vec<String> {
    items
        .iter()
        .filter_map(|item| match item {
            Condition::Field(leaf) if picks(leaf, field) => Some(fields::values(leaf)),
            _ => None,
        })
        .flatten()
        .collect()
}

/// 这一条是不是从 `field` 的取值里挑出来的。
fn picks(leaf: &FieldCondition, field: &str) -> bool {
    leaf.field == field && leaf.op == fields::choosing_op(field)
}

/// 点最外层的一个取值：没选就加上，选了就去掉，不分大小写。
///
/// 标签要一个个都有，所以各成一条；别的字段有一个对得上就行，几个取值写在同一条里。
pub(crate) fn toggle(items: &mut Vec<Condition>, field: &str, value: &str) {
    let value = value.trim();
    if value.is_empty() && field != fields::FOLDER {
        return;
    }
    let same = |other: &String| other.to_lowercase() == value.to_lowercase();
    if chosen(items, field).iter().any(same) {
        for item in items.iter_mut() {
            if let Condition::Field(leaf) = item {
                if picks(leaf, field) {
                    let mut left = fields::values(leaf);
                    left.retain(|other| !same(other));
                    leaf.value = left.into();
                }
            }
        }
        prune(items);
        return;
    }
    let slot = items.iter_mut().find_map(|item| match item {
        Condition::Field(leaf) if picks(leaf, field) && field != fields::TAGS => Some(leaf),
        _ => None,
    });
    match slot {
        Some(leaf) => {
            let mut values = fields::values(leaf);
            values.push(value.into());
            leaf.value = values.into();
        }
        None => items.push(Condition::field(
            field,
            fields::choosing_op(field),
            vec![value.to_string()],
        )),
    }
}

/// 没填好的条件和空的分组都去掉。
pub(crate) fn prune(items: &mut Vec<Condition>) {
    items.retain_mut(|item| match item {
        Condition::Field(leaf) => fields::complete(leaf),
        other => {
            if let Some(inner) = children_mut(other) {
                prune(inner);
            }
            true
        }
    });
    tidy(items);
}

/// 只收一种类型时是哪种。
pub(crate) fn only_kind(items: &[Condition]) -> Option<String> {
    let mut kinds = chosen(items, fields::KIND);
    (kinds.len() == 1).then(|| kinds.remove(0))
}

/// 分组往里数的第一个叶子，点一枚小片时从它开始改。
pub(crate) fn first_leaf(items: &[Condition], path: &[usize]) -> Path {
    let mut path = path.to_vec();
    while at(items, &path)
        .and_then(children)
        .is_some_and(|inner| !inner.is_empty())
    {
        path.push(0);
    }
    path
}

/// 分组里全部条件的位置，从左到右。
pub(crate) fn leaves(items: &[Condition], path: &[usize]) -> Vec<Path> {
    match at(items, path) {
        None => Vec::new(),
        Some(found) => match children(found) {
            None => vec![path.to_vec()],
            Some(inner) => (0..inner.len())
                .flat_map(|index| leaves(items, &[path, &[index]].concat()))
                .collect(),
        },
    }
}

/// 换掉这个位置上的条件。
pub(crate) fn replace(items: &mut Vec<Condition>, path: &[usize], condition: Condition) {
    let slot = list_mut(items, path)
        .zip(path.last())
        .and_then(|(list, index)| list.get_mut(*index));
    match slot {
        Some(slot) => *slot = condition,
        None => eprintln!("Nana 要改的条件已经不在：{path:?}"),
    }
}

/// 拿掉这个位置上的条件，空了的分组也不留。
pub(crate) fn remove(items: &mut Vec<Condition>, path: &[usize]) -> Option<Condition> {
    let removed = take(items, path);
    tidy(items);
    removed
}

fn take(items: &mut Vec<Condition>, path: &[usize]) -> Option<Condition> {
    let index = *path.last()?;
    let list = list_mut(items, path)?;
    (index < list.len()).then(|| list.remove(index))
}

/// 空的分组去掉；`all` 和 `any` 只剩一个时就是那一个，`all` 里的 `all` 摊平。`none` 只剩一个时还是「不要」。
fn tidy(items: &mut Vec<Condition>) {
    let mut kept = Vec::with_capacity(items.len());
    for mut item in items.drain(..) {
        if let Some(inner) = children_mut(&mut item) {
            tidy(inner);
            if inner.is_empty() {
                continue;
            }
            if inner.len() == 1 && !matches!(item, Condition::None(_)) {
                kept.extend(children_mut(&mut item).and_then(Vec::pop));
                continue;
            }
        }
        kept.push(item);
    }
    *items = kept;
}

/// 这一条前面是不是写着「不要」。
pub(crate) fn negated(items: &[Condition], path: &[usize]) -> bool {
    matches!(parent(items, path), Some(Condition::None(_)))
}

/// 这一条是不是「或」里的一个。
pub(crate) fn alternative(items: &[Condition], path: &[usize]) -> bool {
    matches!(parent(items, path), Some(Condition::Any(_)))
}

/// 加上或去掉「不要」。
///
/// 同一个「不要」里还有别的时，把这一条拿出来放在它后面，不动别的。
pub(crate) fn negate(items: &mut Vec<Condition>, path: &[usize], on: bool) -> Path {
    if negated(items, path) == on {
        return path.to_vec();
    }
    if on {
        if let Some(found) = at(items, path).cloned() {
            replace(items, path, Condition::none([found]));
        }
        return [path, &[0]].concat();
    }
    lift(items, path)
}

/// 从「或」里拿出来，改成也要满足。
pub(crate) fn also(items: &mut Vec<Condition>, path: &[usize]) -> Path {
    if alternative(items, path) {
        lift(items, path)
    } else {
        path.to_vec()
    }
}

/// 把一条从它的分组里拿出来，放在分组后面。
fn lift(items: &mut Vec<Condition>, path: &[usize]) -> Path {
    let Some(moved) = take(items, path) else {
        return path.to_vec();
    };
    let group = &path[..path.len() - 1];
    if let Some((list, index)) = list_mut(items, group).zip(group.last()) {
        list.insert(index + 1, moved.clone());
    }
    tidy(items);
    find(items, &moved).unwrap_or_default()
}

/// 和前面一条改成有一个就行；它就是第一条时和后面一条合。「不要」的不和「要」的合在一起。
///
/// 返回 `None` 时旁边没有能合的。
pub(crate) fn either(items: &mut Vec<Condition>, path: &[usize]) -> Option<Path> {
    let index = *path.last()?;
    if parent(items, path).is_some_and(|parent| !matches!(parent, Condition::All(_))) {
        return None;
    }
    let list = list_mut(items, path)?;
    let partner = (0..index)
        .rev()
        .chain(index + 1..list.len())
        .find(|at| !matches!(list[*at], Condition::None(_)))?;
    if matches!(list.get(index)?, Condition::None(_)) {
        return None;
    }
    let moved = list.remove(index);
    let partner = if partner > index {
        partner - 1
    } else {
        partner
    };
    let other = std::mem::take(&mut list[partner]);
    list[partner] = match other {
        Condition::Any(AnyOf { mut any }) => {
            any.push(moved.clone());
            Condition::any(any)
        }
        other if partner >= index => Condition::any([moved.clone(), other]),
        other => Condition::any([other, moved.clone()]),
    };
    find(items, &moved)
}

/// 旁边有没有能合成「或」的。
pub(crate) fn can_join(items: &[Condition], path: &[usize]) -> bool {
    either(&mut items.to_vec(), path).is_some()
}

/// 这个条件现在在哪里，有几个一样的时取最后一个。
fn find(items: &[Condition], wanted: &Condition) -> Option<Path> {
    items.iter().enumerate().rev().find_map(|(index, item)| {
        if item == wanted {
            return Some(vec![index]);
        }
        let inner = find(children(item)?, wanted)?;
        Some([vec![index], inner].concat())
    })
}

#[cfg(test)]
mod tests;
