//! 撤销和重做标签改动时，一处标签怎么走一步：只收回当时增减的那几个，后来另外加的、去掉的都留着。
//!
//! 名字后来又改过的两条规矩：
//! - 去掉时先认记着的原名，不在了再认它后来换成的名字；加回来时用现在的名字，旧名字不跟着回来。
//! - 换成现在的名字以后，当时的增减看不出来了（改名本身后来又被改名），就不能算撤完：回一句先撤那一次，
//!   等那一次撤了再来。
//!
//! 改名和合并还要成对地看：新名字已经被用户去掉的，撤的时候不加旧名字；重做反过来也一样。标签组也成对地看，
//! 见 `follow`。

use super::follow;
use super::records::tags_row;
use super::rewrite::has_tag;
use super::*;
use crate::services::repository::operation::{Row, Site, CHANGED_SINCE};
use serde_json::Value;

/// 后来又改过名、退不了时的说法。
const RENAMED_SINCE: &str = "后来又改了名，先撤那一次";

/// 走一步要用的：这件事以后又改过的名字，和这件事自己换的是哪几个名字。
pub(in super::super) struct TagStep {
    /// 这件事以后才有的指向。以前就有的不算：那以后打的旧名字是用户自己要的。
    since: Renames,
    /// 这件事是改名、合并或删除时，它换的名字。
    pub(super) own: Option<Own>,
}

/// 改名、合并或删除自己换的名字，都是小写。
pub(super) struct Own {
    pub olds: HashSet<String>,
    /// 删除没有新名字。
    pub new: Option<String>,
    /// 新名字本来就有。
    pub merged: bool,
    /// 小写的名字当时怎么写。
    names: HashMap<String, String>,
}

impl Own {
    /// 小写的名字和它的写法。
    pub(super) fn named<'n>(&'n self, key: &'n str) -> (&'n str, &'n str) {
        (key, self.names.get(key).map_or(key, String::as_str))
    }
}

/// 改名、合并和删除在操作里留的一句，见 [`super::super::operation::Operation::with_detail`]。
#[derive(Serialize, Deserialize)]
pub(super) struct Renamed {
    pub from: Vec<String>,
    pub into: Option<String>,
    /// 新名字本来就有。
    #[serde(default)]
    pub merged: bool,
}

impl TagStep {
    pub(in super::super) fn load(
        connection: &Connection,
        repo_id: &LibraryKey,
        operation_id: &str,
    ) -> Result<Self, String> {
        let (kind, detail, created_at) = connection
            .prepare_cached(
                "SELECT kind, detail, created_at FROM operations WHERE operation_id = ?1",
            )
            .and_then(|mut statement| {
                statement.query_row([operation_id], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })
            })
            .map_err(db_error)?;
        let detail = detail.filter(|_| kind == OperationKind::Tag.as_str());
        let own = detail
            .map(|detail| serde_json::from_str::<Renamed>(&detail).map_err(json_error))
            .transpose()?
            .map(|own| Own {
                olds: own.from.iter().map(|tag| tag_key(tag)).collect(),
                new: own.into.as_deref().map(tag_key),
                merged: own.merged,
                names: own
                    .from
                    .into_iter()
                    .chain(own.into)
                    .map(|tag| (tag_key(&tag), tag))
                    .collect(),
            });
        let mut since = names::pointing_since(connection, repo_id, &created_at)?;
        if let Some(Own { olds, new, .. }) = &own {
            // 自己留下的指向不算后来改的：监视规则比它先退。
            since.retain(|(old, now)| !(olds.contains(old) && new.as_ref() == Some(&tag_key(now))));
        }
        Ok(Self {
            since: Renames::pointers(since),
            own,
        })
    }

    /// 这个名字在这件事以后换成了别的。
    pub(super) fn renamed_since(&self, tag: &str) -> bool {
        self.since.points_at(tag).is_some()
    }

    /// 现在的标签照当时从 `from` 到 `to` 的增减走一步。
    ///
    /// 加上的站在 `to` 里排在它前面、现在也有的那个后面；只换了大小写的换写法。
    pub(in super::super) fn tags(
        &self,
        current: &[String],
        from: &[String],
        to: &[String],
    ) -> Result<Vec<String>, String> {
        let find = |tags: &[String], tag: &str| {
            let key = tag_key(tag);
            tags.iter().position(|known| tag_key(known) == key)
        };
        let now = |tag: &str| self.since.points_at(tag);
        // 名字现在叫什么，算上换过的。
        let named = |tags: &[String], tag: &str| {
            let mut tags = tags.iter();
            tags.any(|known| tag_key(&now(known).unwrap_or_else(|| known.clone())) == tag_key(tag))
        };
        let removed = from.iter().filter(|tag| find(to, tag).is_none());
        let added = to.iter().filter(|tag| find(from, tag).is_none());
        // 同一件事里两次改动之间用户自己增减的，不归它管。
        let own = |tag: &str| {
            self.own.as_ref().is_none_or(|Own { olds, new, .. }| {
                let key = tag_key(tag);
                olds.contains(&key) || new.as_ref() == Some(&key)
            })
        };
        let whole = removed.clone().chain(added).all(|tag| own(tag));
        if whole && current == from && !to.iter().any(|tag| now(tag).is_some()) {
            return Ok(to.to_vec());
        }
        let mut tags = current.to_vec();
        for tag in removed.filter(|tag| own(tag)) {
            if let Some(at) = find(&tags, tag) {
                tags.remove(at);
            } else if let Some(new) = now(tag) {
                if named(to, &new) {
                    return Err(RENAMED_SINCE.to_string());
                }
                tags.retain(|known| tag_key(known) != tag_key(&new));
            }
        }
        for (index, tag) in to.iter().enumerate() {
            if let Some(old) = find(from, tag) {
                if let Some(at) = find(&tags, tag).filter(|at| tags[*at] == from[old]) {
                    tags[at] = tag.clone();
                }
                continue;
            }
            if !own(tag) || find(&tags, tag).is_some() {
                continue;
            }
            let new = now(tag);
            if new.as_ref().is_some_and(|new| named(from, new)) {
                return Err(RENAMED_SINCE.to_string());
            }
            if !self.partner_stays(current, from, tag) {
                continue;
            }
            let tag = new.unwrap_or_else(|| tag.clone());
            if find(&tags, &tag).is_none() {
                let mut before = to[..index].iter().rev();
                let after = before.find_map(|known| find(&tags, known));
                tags.insert(after.map_or(0, |at| at + 1), tag);
            }
        }
        Ok(tags)
    }

    /// 改名时要加上 `tag`，和它成对的那一头在不在：不在了是用户已经把这个标签去掉了。
    fn partner_stays(&self, current: &[String], from: &[String], tag: &str) -> bool {
        let Some(Own { olds, new, .. }) = &self.own else {
            return true;
        };
        let partner = |key: &String| match new {
            Some(new) if olds.contains(&tag_key(tag)) => key == new,
            _ => olds.contains(key),
        };
        let mut pairs = from
            .iter()
            .filter(|known| partner(&tag_key(known)))
            .peekable();
        // 删掉的标签没有另一头。
        pairs.peek().is_none()
            || pairs.any(|known| {
                let now = self.since.points_at(known).unwrap_or_else(|| known.clone());
                has_tag(current, &tag_key(known)) || has_tag(current, &tag_key(&now))
            })
    }
}

/// 标签管的几类记录走一步的结果。
#[derive(Default)]
pub(in super::super) struct Stepped {
    /// 这一行要变成什么样；空的是不归这里管，由操作记录按列比。
    pub row: Option<Option<Row>>,
    /// 旁边的标签组跟着动了，已经写好。
    pub beside: bool,
}

/// 标签管的几类记录现在的一行照当时从 `from` 到 `to` 走一步。
pub(in super::super) fn step_record(
    site: &Site<'_>,
    tx: &Transaction<'_>,
    (operation_id, kind, id): (&str, &str, &str),
    current: Option<&Row>,
    (from, to): (&Option<Row>, &Option<Row>),
) -> Result<Stepped, String> {
    let step = || TagStep::load(tx, site.library(), operation_id);
    if kind == TAG_GROUP_MEMBER.name {
        return step_member(tx, site, (operation_id, id), &step()?, current, (from, to));
    }
    if kind == TAG_INFO.name {
        // 指向一退一进，标签组跟着；它自己这一行按列比。
        let pointed = |row: &Option<Row>| {
            let row = row.as_ref();
            row.is_some_and(|row| row.contains_key("mergedInto"))
        };
        let beside = pointed(from) != pointed(to) && {
            let way = (id, pointed(from));
            follow::places(tx, site.library(), operation_id, &step()?, way)?
        };
        return Ok(Stepped { row: None, beside });
    }
    let row = if [FOLDER_TAGS.name, WATCH_TAGS.name].contains(&kind) {
        Some(step_list(kind, &step()?, current, (from, to))?)
    } else if [SMART_FOLDER.name, ACTION.name].contains(&kind) {
        step_columns(current, (from, to))?
    } else {
        None
    };
    Ok(Stepped { row, beside: false })
}

/// 标签组里的一个标签。新名字已经不在当时那一组的，旧名字不放回来，它跟到哪去由 [`follow::places`] 管。
fn step_member(
    tx: &Transaction<'_>,
    site: &Site<'_>,
    (operation_id, id): (&str, &str),
    step: &TagStep,
    current: Option<&Row>,
    (from, to): (&Option<Row>, &Option<Row>),
) -> Result<Stepped, String> {
    let (group_id, key) = id.split_once('/').unwrap_or_default();
    if step.renamed_since(key) {
        return Err(RENAMED_SINCE.to_string());
    }
    let stay = |beside| Stepped {
        row: Some(current.cloned()),
        beside,
    };
    if let (Some(_), Some(to)) = (from, to) {
        let tag = to.get("tag").and_then(Value::as_str);
        return match tag.filter(|_| current.is_none() && step.own.is_some()) {
            Some(tag) => follow::respell(tx, site.library(), key, tag).map(stay),
            None => Ok(Stepped::default()),
        };
    }
    // 来源同步过的次序会重排，新放进去和拿出来的只看是不是它。
    let same = |row: &Option<Row>| match (current, row) {
        (Some(current), Some(row)) => current.get("tag") == row.get("tag"),
        (current, row) => current.is_none() && row.is_none(),
    };
    if same(to) {
        return Ok(stay(false));
    }
    if !same(from) {
        return Ok(Stepped::default());
    }
    let place = (group_id, key);
    if to.is_some() && follow::partner_left(tx, site.library(), operation_id, step, place)? {
        return Ok(stay(false));
    }
    Ok(Stepped {
        row: Some(to.clone()),
        beside: false,
    })
}

/// 文件夹标签和监视规则的一串标签。
fn step_list(
    kind: &str,
    step: &TagStep,
    current: Option<&Row>,
    (from, to): (&Option<Row>, &Option<Row>),
) -> Result<Option<Row>, String> {
    let list =
        |row: Option<&Row>| metadata_tags_from_tag_groups(row.and_then(|row| row.get("tags")));
    let known = list(current);
    let next = step.tags(&known, &list(from.as_ref()), &list(to.as_ref()))?;
    if next == known {
        return Ok(current.cloned());
    }
    let keep = kind == WATCH_TAGS.name || !next.is_empty();
    Ok(keep.then(|| tags_row(&next)))
}

/// 条件和动作：记着的每一列各自走一步。
fn step_columns(
    current: Option<&Row>,
    (from, to): (&Option<Row>, &Option<Row>),
) -> Result<Option<Option<Row>>, String> {
    let (Some(from), Some(to)) = (from, to) else {
        return Ok(None);
    };
    let mut row = current.ok_or("已经不在了")?.clone();
    for key in from.keys().chain(to.keys()) {
        match step_value(row.get(key), from.get(key), to.get(key))? {
            Some(next) => row.insert(key.clone(), next),
            None => row.remove(key),
        };
    }
    Ok(Some(Some(row)))
}

/// 一段内容只改当时变了的那几格，别的格子后来怎么改都不管。变了的那一格要么还是 `from`，要么已经是 `to`。
///
/// 当时只是换了里面的内容、没有增减的列表逐项比；标签增减过的那一格，和整步去掉的步骤，整个比。
fn step_value(
    current: Option<&Value>,
    from: Option<&Value>,
    to: Option<&Value>,
) -> Result<Option<Value>, String> {
    if from == to || current == to {
        return Ok(current.cloned());
    }
    if current == from {
        return Ok(to.cloned());
    }
    match (current, from, to) {
        (Some(Value::Object(current)), Some(Value::Object(from)), Some(Value::Object(to))) => {
            let mut next = current.clone();
            for key in from.keys().chain(to.keys()) {
                match step_value(current.get(key), from.get(key), to.get(key))? {
                    Some(value) => next.insert(key.clone(), value),
                    None => next.remove(key),
                };
            }
            Ok(Some(Value::Object(next)))
        }
        (Some(Value::Array(current)), Some(Value::Array(from)), Some(Value::Array(to)))
            if from.len() == to.len() && from.iter().any(|item| !item.is_string()) =>
        {
            let mut next = current.clone();
            for (index, (from, to)) in from.iter().zip(to).enumerate() {
                let value = step_value(current.get(index), Some(from), Some(to))?;
                if let (Some(slot), Some(value)) = (next.get_mut(index), value) {
                    *slot = value;
                }
            }
            Ok(Some(Value::Array(next)))
        }
        _ => Err(CHANGED_SINCE.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn list(tags: &str) -> Vec<String> {
        tags.split_whitespace().map(str::to_string).collect()
    }

    fn step(since: &[(&str, &str)], own: Option<(&str, Option<&str>)>) -> TagStep {
        let pair = |(old, new): &(&str, &str)| (old.to_string(), new.to_string());
        TagStep {
            since: Renames::pointers(since.iter().map(pair)),
            own: own.map(|(from, into)| Own {
                olds: list(from).into_iter().collect(),
                new: into.map(str::to_string),
                merged: false,
                names: HashMap::new(),
            }),
        }
    }

    #[test]
    fn only_the_tags_of_the_change_are_taken_back() {
        let merge = Some(("角色", Some("人物")));
        for (own, current, from, to, expected) in [
            // 合并以后又加了一个：旧名字回到原来的位置，后加的留着。
            (
                merge,
                "甲 人物 乙 新",
                "甲 人物 乙",
                "甲 角色 乙",
                "甲 角色 乙 新",
            ),
            // 两个都有的合成一个，退回时两个都在。
            (merge, "人物 新", "人物", "角色 人物", "角色 人物 新"),
            // 新名字用户已经去掉了，旧名字不回来；重做反过来也一样。
            (merge, "新", "人物", "角色", "新"),
            (merge, "新", "角色", "人物", "新"),
            (merge, "角色 新", "角色", "人物", "人物 新"),
            // 同一件事里用户自己加的不归它管。
            (merge, "人物 途中", "人物 途中", "角色", "角色 途中"),
            // 后来去掉的别的标签不回来。
            (merge, "人物", "甲 人物", "甲 角色", "角色"),
            // 删掉的没有另一头，照样回来。
            (Some(("角色", None)), "新", "甲", "甲 角色", "角色 新"),
            // 加标签退回：拿掉当时加的，留着后来加的。
            (None, "甲 新", "甲", "", "新"),
            // 当时加的已经自己去掉了。
            (None, "新", "甲", "", "新"),
            (None, "Hero 新", "Hero", "hero", "hero 新"),
            // 写法后来又改过的不动。
            (None, "HERO", "Hero", "hero", "HERO"),
        ] {
            let got = step(&[], own).tags(&list(current), &list(from), &list(to));
            assert_eq!(got, Ok(list(expected)), "{current}: {from} -> {to}");
        }
    }

    /// 名字后来又改过：先认原名，再认新名；增减看不出来了就不算撤完。
    #[test]
    fn names_that_changed_since_are_followed_or_refused() {
        let since = [("甲", "乙"), ("角色", "乙")];
        let rename = Some(("角色", Some("甲")));
        let refused = Err(RENAMED_SINCE.to_string());
        for (own, current, from, to, expected) in [
            (rename, "乙", "甲", "角色", refused.clone()),
            (rename, "", "甲", "角色", refused.clone()),
            (rename, "乙 新", "甲", "角色 甲", refused),
            // 别的事加的、去掉的跟着现在的名字。
            (None, "乙 新", "甲", "", Ok(list("新"))),
            (None, "蓝", "蓝", "甲 蓝", Ok(list("乙 蓝"))),
            (None, "乙 蓝", "蓝", "甲 蓝", Ok(list("乙 蓝"))),
            // 原名还在的认原名。
            (None, "乙 甲", "乙 甲", "乙", Ok(list("乙"))),
        ] {
            let got = step(&since, own).tags(&list(current), &list(from), &list(to));
            assert_eq!(got, expected, "{current}: {from} -> {to}");
        }
    }

    /// 只比当时变了的那几格。
    #[test]
    fn only_the_cells_that_changed_are_compared() {
        let from = json!({ "all": [{ "value": ["人物"] }, { "value": 3 }] });
        let to = json!({ "all": [{ "value": ["角色"] }, { "value": 3 }] });
        let go = |current: Value| step_value(Some(&current), Some(&from), Some(&to));
        let edited = json!({ "all": [{ "value": ["人物"], "x": 1 }, { "value": 4 }, "新"] });
        let expected = json!({ "all": [{ "value": ["角色"], "x": 1 }, { "value": 4 }, "新"] });
        assert_eq!(go(edited), Ok(Some(expected)));
        assert!(go(json!({ "all": [{ "value": ["别的"] }, { "value": 3 }] })).is_err());
        assert!(go(json!({ "all": [] })).is_err());
        // 整步去掉过的，步骤都没动过才放得回去。
        let (from, to) = (json!([]), json!([{ "tags": ["角色"] }]));
        assert_eq!(
            step_value(Some(&json!([])), Some(&from), Some(&to)),
            Ok(Some(to.clone()))
        );
        assert!(step_value(Some(&json!([1])), Some(&from), Some(&to)).is_err());
    }
}
