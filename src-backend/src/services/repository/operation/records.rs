//! 素材以外的一行也能记进操作里：合集、名单和次序、文件夹说明、标签，之后都从这里登记、撤销和重做。
//!
//! 每一类是一个 [`RecordKind`]，只说怎么把一行读成 [`Row`]、怎么把一行写回去，登记和核对都在这里。
//! 登记和改动写在同一个事务里，断电时要么都有要么都没有，所以恢复时不用看值猜做没做成。归来源管的先登记
//! 「在做」（[`Operation::change_records_in_source`]），断了照着做完。
//! 只记改过的几列，也只比、只还原那几列：别的列后来怎么改都不挡着撤销。
//!
//! 要加一类：写一个 `RecordKind`，放进 [`KINDS`]；改它的地方用 [`Operation::change_records`]。

use super::handle::Operation;
use super::summary::Named;
use super::*;

/// 一行的内容，列名 → 值。空着的列不放进去，更新时间不放进去。
pub(in super::super) type Row = BTreeMap<String, serde_json::Value>;

/// 一类记录怎么读写。`id` 是 `target` 里种类后面的那一段。
pub(in super::super) struct RecordKind {
    /// `target` 开头的那个词。
    pub name: &'static str,
    /// 现在的一行，没有时是空的。
    pub read: fn(&Site<'_>, &Connection, &str) -> Result<Option<Row>, String>,
    /// 把一行从前一个样子写成后一个样子，空的是没有这一行。写不得的（里面还有东西、上级不在了）返回一句原因。
    pub write:
        fn(&Site<'_>, &Transaction<'_>, &str, Option<&Row>, Option<&Row>) -> Result<(), String>,
    /// 内容是一批各不相干的项（整批次序）：后来没了的跳过，不算改过。
    pub sparse: bool,
    /// 给人看是哪一个。第三个参数是记着的几列，这一行已经没了时从里面认。
    pub named: fn(&Site<'_>, &Connection, &str, Option<&Row>) -> Result<Named, String>,
}

/// 认得的全部种类。
const KINDS: &[&RecordKind] = &[
    &collections::COLLECTION,
    &collections::COLLECTION_MEMBERS,
    &collections::PLACEMENT,
    &collections::PLACEMENT_ORDER,
    &folder_info::FOLDER_INFO,
    &tags::TAG_INFO,
    &tags::TAG_GROUP,
    &tags::TAG_GROUP_MEMBER,
    &tags::SMART_FOLDER,
    &tags::FOLDER_TAGS,
    &tags::ACTION,
    &tags::WATCH_TAGS,
    &duplicates::DISMISSED,
    &duplicates::PLAYLIST_ITEM,
    &duplicates::SHORTCUT,
    &duplicates::PROGRESS,
    &duplicates::COVER,
];

/// 不在资源库的数据库里、和它提交不到一起的：像磁盘上的文件那样，先记「在做」，改了，再记「完成」。
pub(super) fn is_elsewhere(item: &Item) -> bool {
    item.what == What::Record && split_target(&item.target).0 == tags::WATCH_TAGS.name
}

/// 一件素材放进、拿出合集，或者在里面挪了位置的那几项。
pub(super) const PLACEMENTS: &str = "(what = 'record' AND instr(target, 'placement/') = 1)";

pub(super) fn is_placement(item: &Item) -> bool {
    split_target(&item.target).0 == collections::PLACEMENT.name
}

/// 一个地方的整批次序。
pub(super) fn is_placement_order(item: &Item) -> bool {
    item.what == What::Record && split_target(&item.target).0 == collections::PLACEMENT_ORDER.name
}

/// 后来又被改过时的说法，和元数据的一样。
pub(in super::super) const CHANGED_SINCE: &str = "后来又改过，没有动它";

/// 种类和编号。编号可以是空的，也可以带斜杠。
pub(super) fn split_target(target: &str) -> (&str, &str) {
    target.split_once('/').unwrap_or((target, ""))
}

/// 从名单里去掉的这一行，说的是不是 `entry` 这个文件：编号里带着它，或者哪一列写着它。
pub(super) fn belongs_to(item: &Item, entry: &Item) -> bool {
    let (Some(Place::Record { value: Some(row) }), Some(Place::Record { value: None })) =
        (&item.before, &item.after)
    else {
        return false;
    };
    let is_it =
        |text: &str| !text.is_empty() && (text == entry.target || Some(text) == entry.home());
    let mut values = row.values().filter_map(serde_json::Value::as_str);
    split_target(&item.target).1.split('/').any(is_it) || values.any(is_it)
}

fn kind_named(name: &str) -> Result<&'static RecordKind, String> {
    KINDS
        .iter()
        .find(|kind| kind.name == name)
        .copied()
        .ok_or_else(|| format!("操作记录里的种类认不出：{name}"))
}

/// 一次改动里碰到的几行，动手以前先报上来。
pub(in super::super) struct Touched<'t> {
    site: &'t Site<'t>,
    /// 按报上来的先后，撤销时倒着来：新建的先报要靠着的那个，删掉的最后才报它。
    rows: Vec<(&'static RecordKind, String, Option<Row>)>,
    known: HashSet<(&'static str, String)>,
}

impl<'t> Touched<'t> {
    /// 接下来要改这一行，记下它现在的样子。报过的不用再报。
    ///
    /// 一次改动里报的几行不能重叠（整批次序里已经有的，就不再单报其中一件），否则撤了一项另一项就对不上了。
    pub(in super::super) fn touch(
        &mut self,
        tx: &Transaction<'_>,
        kind: &'static RecordKind,
        id: &str,
    ) -> Result<(), String> {
        if self.known.insert((kind.name, id.to_string())) {
            let before = (kind.read)(self.site, tx, id)?;
            self.rows.push((kind, id.to_string(), before));
        }
        Ok(())
    }

    /// 和 [`Self::touch`] 一样，改以前的样子由调用方说：现在库里的是别的事写到一半的。
    pub(in super::super) fn touch_as(&mut self, kind: &'static RecordKind, id: &str, before: Row) {
        if self.known.insert((kind.name, id.to_string())) {
            self.rows.push((kind, id.to_string(), Some(before)));
        }
    }

    /// 在哪个资源库里。
    pub(in super::super) fn site(&self) -> &'t Site<'t> {
        self.site
    }
}

/// 两个样子之间差的几列；有一头没有这一行时，另一头是整行。没有差别时为空。
fn difference(before: Option<Row>, after: Option<Row>) -> Option<(Option<Row>, Option<Row>)> {
    if before == after {
        return None;
    }
    let (Some(mut before), Some(mut after)) = (before.clone(), after.clone()) else {
        return Some((before, after));
    };
    before.retain(|key, value| match after.get(key) == Some(value) {
        true => {
            after.remove(key);
            false
        }
        false => true,
    });
    Some((Some(before), Some(after)))
}

/// 照记着的从 `from` 到 `to` 改现在的一行，交回改完的样子。
///
/// 算法：两头都有这一行的，只看记着的几列，每一列要么还是 `from`（改成 `to`），要么已经是 `to`（不用动），
/// 都不是就是后来有人改过。有一头没有这一行的是新建或删掉，要整行对得上才动。`sparse` 见 [`RecordKind`]。
fn stepped(
    current: Option<&Row>,
    from: &Option<Row>,
    to: &Option<Row>,
    sparse: bool,
) -> Result<Option<Row>, String> {
    let (Some(from), Some(to)) = (from, to) else {
        return if current == from.as_ref() || current == to.as_ref() {
            Ok(to.clone())
        } else {
            Err(CHANGED_SINCE.to_string())
        };
    };
    let mut row = current.ok_or("已经不在了")?.clone();
    for key in from.keys().chain(to.keys()) {
        let (now, wanted) = (row.get(key), to.get(key));
        if now == wanted || (sparse && now.is_none() && from.contains_key(key)) {
            continue;
        }
        if now != from.get(key) {
            return Err(CHANGED_SINCE.to_string());
        }
        match wanted.cloned() {
            Some(value) => row.insert(key.clone(), value),
            None => row.remove(key),
        };
    }
    Ok(Some(row))
}

/// 整批次序照记着的怎么走这个方向。
#[derive(Default)]
pub(super) struct OrderSteps {
    /// 这次排次序的途中拿出去、又放回来的几件有自己的次序，不碰。查一次要扫整张操作记录，不分批时也交给
    /// [`restore`] 用这一份。
    pub replaced: HashSet<String>,
    /// 要改的多时分成的几批，见 [`collections::order_steps`]。一次写得完的、后来又改过的是空的，照平常走，由它
    /// 写或者说没做成。
    pub steps: Option<Vec<Vec<collections::Rerank>>>,
}

/// 算一整批次序朝这个方向怎么走，只读不写。
pub(super) fn order_steps(
    site: &Site<'_>,
    connection: &Connection,
    item: &Item,
    direction: Direction,
) -> Result<OrderSteps, String> {
    // 少了内容的照平常走，由它说没做成。
    let Ok((from, to)) = ends(item, direction) else {
        return Ok(OrderSteps::default());
    };
    let (_, id) = split_target(&item.target);
    let order = &collections::PLACEMENT_ORDER;
    let current = (order.read)(site, connection, id)?;
    let replaced = replaced(connection, item, current.as_ref(), from, to)?;
    let kept = without(&replaced, from, to);
    let (from, to) = kept.as_ref().map_or((from, to), |(from, to)| (from, to));
    let steps = match stepped(current.as_ref(), from, to, order.sparse) {
        Ok(Some(wanted)) => {
            let current = current.unwrap_or_default();
            collections::order_steps(site, connection, id, &current, &wanted)?
        }
        _ => None,
    };
    Ok(OrderSteps { replaced, steps })
}

/// 登记着的两头，朝这个方向是从哪头到哪头。
fn ends(item: &Item, direction: Direction) -> Result<(&Option<Row>, &Option<Row>), String> {
    let (Some(Place::Record { value: before }), Some(Place::Record { value: after })) =
        (&item.before, &item.after)
    else {
        return Err("操作记录里少了内容，没有动它".to_string());
    };
    Ok(match direction {
        Direction::Forward => (before, after),
        Direction::Back => (after, before),
    })
}

/// 两头都对不上、又是这次排次序的途中拿出去过的那几件。别的对不上的不算，是后来有人改过。
fn replaced(
    connection: &Connection,
    item: &Item,
    current: Option<&Row>,
    from: &Option<Row>,
    to: &Option<Row>,
) -> Result<HashSet<String>, String> {
    let (Some(current), Some(from), Some(to)) = (current, from, to) else {
        return Ok(HashSet::new());
    };
    let elsewhere = |(id, now): &(&String, &serde_json::Value)| {
        let known = [from.get(*id), to.get(*id)];
        known.iter().any(Option::is_some) && !known.contains(&Some(*now))
    };
    let mut changed = current.iter().filter(elsewhere).peekable();
    if changed.peek().is_none() {
        return Ok(HashSet::new());
    }
    let container = split_target(&item.target).1;
    let taken = collections::taken_out_during(connection, &item.operation_id, container)?;
    let changed = changed.map(|(id, _)| id);
    Ok(changed.filter(|id| taken.contains(*id)).cloned().collect())
}

/// 从两头里去掉 `replaced` 那几件；没有要去掉的交回空的。
fn without(
    replaced: &HashSet<String>,
    from: &Option<Row>,
    to: &Option<Row>,
) -> Option<(Option<Row>, Option<Row>)> {
    let kept = |row: &Option<Row>| {
        let mut row = row.clone();
        if let Some(row) = &mut row {
            row.retain(|id, _| !replaced.contains(id));
        }
        row
    };
    (!replaced.is_empty()).then(|| (kept(from), kept(to)))
}

/// 把一行恢复成做之前（退回）或做之后（重做）的样子，同一个事务里记下这一项的新状态。
/// 返回归来源管的有没有动，动了要写回去。
fn restore_in(
    site: &Site<'_>,
    tx: &Transaction<'_>,
    item: &Item,
    direction: Direction,
    replaced: &HashSet<String>,
) -> Result<bool, String> {
    let (from, to) = ends(item, direction)?;
    let (kind, id) = split_target(&item.target);
    let kind = kind_named(kind)?;
    let ends = match is_placement(item) {
        true => {
            let settled = |row| collections::settled_placement(tx, row);
            Some((settled(from)?, settled(to)?))
        }
        false => without(replaced, from, to),
    };
    let (from, to) = ends.as_ref().map_or((from, to), |(from, to)| (from, to));
    let current = (kind.read)(site, tx, id)?;
    let what = (item.operation_id.as_str(), kind.name, id);
    let stepped_tag = tags::step_record(site, tx, what, current.as_ref(), (from, to))?;
    let wanted = match stepped_tag.row {
        Some(wanted) => wanted,
        None => stepped(current.as_ref(), from, to, kind.sparse)?,
    };
    let changed = current != wanted;
    if changed {
        (kind.write)(site, tx, id, current.as_ref(), wanted.as_ref())?;
        #[cfg(test)]
        test_support::operation_crash_point("written");
    }
    save_item(tx, item).map_err(db_error)?;
    Ok(stepped_tag.beside || (changed && tags::kept_in_source(kind.name)))
}

/// 把连着的几行一起恢复，各自成不成分开说。
///
/// 归来源管的整份只写回一次，写完才提交；写不回去时这几行都算没动。`replaced` 是整批次序里不碰的那几件
/// （[`OrderSteps::replaced`]），别的种类是空的。
pub(super) fn restore(
    site: &Site<'_>,
    connection: &mut Connection,
    items: &[Item],
    direction: Direction,
    replaced: &HashSet<String>,
) -> Result<Vec<Result<(), String>>, String> {
    // 先占住写锁再读：核对过的和写回去的是同一份。
    let tx = connection
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(db_error)?;
    let mut in_source = false;
    let mut results = Vec::new();
    for item in items {
        // 有一行退不了时，只有它自己不动。
        tx.execute_batch("SAVEPOINT restore_row")
            .map_err(db_error)?;
        let result = restore_in(site, &tx, item, direction, replaced);
        match &result {
            Ok(changed) => in_source |= changed,
            Err(_) => tx
                .execute_batch("ROLLBACK TO restore_row")
                .map_err(db_error)?,
        }
        tx.execute_batch("RELEASE restore_row").map_err(db_error)?;
        results.push(result.map(drop));
    }
    if in_source {
        if let Err(error) = tags::write_back(site, &tx) {
            let failed = |result: Result<(), String>| result.and(Err(error.clone()));
            return Ok(results.into_iter().map(failed).collect());
        }
    }
    tx.commit().map_err(db_error)?;
    Ok(results)
}

/// 这一项说的那一行现在还在不在。
pub(super) fn exists(
    site: &Site<'_>,
    connection: &Connection,
    item: &Item,
) -> Result<bool, String> {
    let (kind, id) = split_target(&item.target);
    let row = (kind_named(kind)?.read)(site, connection, id)?;
    Ok(row.is_some())
}

/// 这一项说的是哪一个。
pub(super) fn named(
    site: &Site<'_>,
    connection: &Connection,
    item: &Item,
) -> Result<Named, String> {
    let (kind, id) = split_target(&item.target);
    let value = [&item.before, &item.after]
        .into_iter()
        .find_map(|place| match place {
            Some(Place::Record { value }) => value.as_ref(),
            _ => None,
        });
    (kind_named(kind)?.named)(site, connection, id, value)
}

/// 改几行，交回每一行从什么样改成了什么样；没有变的不算。
fn changes<T>(
    site: &Site<'_>,
    tx: &Transaction<'_>,
    change: impl FnOnce(&Transaction<'_>, &mut Touched<'_>) -> Result<T, String>,
) -> Result<(T, Vec<Item>), String> {
    let mut touched = Touched::new(site);
    let result = change(tx, &mut touched)?;
    Ok((result, touched.into_items(tx)?))
}

impl<'t> Touched<'t> {
    pub(super) fn new(site: &'t Site<'t>) -> Self {
        Self {
            site,
            rows: Vec::new(),
            known: HashSet::new(),
        }
    }

    /// 改完以后，变了的每一行算一项，都是做完的。
    pub(super) fn into_items(self, tx: &Transaction<'_>) -> Result<Vec<Item>, String> {
        let mut items = Vec::new();
        for (kind, id, before) in self.rows {
            let after = (kind.read)(self.site, tx, &id)?;
            let Some((before, after)) = difference(before, after) else {
                continue;
            };
            let place = |value| Some(Place::Record { value });
            let target = format!("{}/{id}", kind.name);
            let mut item = Item::new(What::Record, target, place(before), place(after));
            item.state = ItemState::Done;
            items.push(item);
        }
        Ok(items)
    }
}

impl Operation<'_> {
    /// 在一个事务里改库里的几行，并记下每一行从什么样改成了什么样。
    ///
    /// `change` 改每一行以前先 [`Touched::touch`] 它；改完没有变的不算一项，都没变就不留记录。
    pub(in super::super) fn change_records<T>(
        &mut self,
        change: impl FnOnce(&Transaction<'_>, &mut Touched<'_>) -> Result<T, String>,
    ) -> Result<T, String> {
        self.change_and_register(None, Vec::new(), change)
    }

    /// 和 [`Self::change_records`] 一样，改的里面有归来源管的，提交以前整份写回去；写不回去的都不算改成。
    ///
    /// 来源写好、这边还没提交时断电，光看两边的内容认不出是谁改的，所以先试改一遍，把要改成什么样记成「在做」
    /// 落了盘，再真的改。下次收拾时照着它做完。`note` 和这份登记写在同一个事务里。
    pub(in super::super) fn change_records_in_source<T>(
        &mut self,
        note: impl FnOnce(&Transaction<'_>) -> Result<(), String>,
        change: impl Fn(&Transaction<'_>, &mut Touched<'_>) -> Result<T, String>,
    ) -> Result<T, String> {
        let planned = match self.site.is_local() {
            true => Vec::new(),
            false => {
                let tx = self.connection.transaction().map_err(db_error)?;
                changes(&self.site, &tx, &change)?.1
            }
        };
        let in_source = |item: &Item| tags::kept_in_source(split_target(&item.target).0);
        if !planned.iter().any(in_source) {
            return self.change_records(change);
        }
        let range = self.announce(planned, note)?;
        let written = (|| {
            let tx = self
                .connection
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(db_error)?;
            let (result, _) = changes(&self.site, &tx, &change)?;
            for item in &mut self.items[range.clone()] {
                item.state = ItemState::Done;
                save_item(&tx, item).map_err(db_error)?;
            }
            tags::write_back(&self.site, &tx)?;
            tx.commit().map_err(db_error)?;
            Ok(result)
        })();
        if written.is_err() {
            self.retract(range.start)?;
        }
        written
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(value: serde_json::Value) -> Option<Row> {
        serde_json::from_value(value).expect("一行")
    }

    /// 只记改过的几列，别的列后来怎么变都不挡着。
    #[test]
    fn only_the_changed_fields_are_recorded_and_compared() {
        let before = row(json!({"name": "甲", "note": "旧", "sortOrder": 1}));
        let after = row(json!({"name": "甲", "note": "新", "icon": "star", "sortOrder": 1}));
        let (from, to) = difference(after.clone(), before.clone()).expect("有差别");
        assert_eq!(to, row(json!({"note": "旧"})));
        assert_eq!(from, row(json!({"note": "新", "icon": "star"})));
        assert_eq!(difference(before.clone(), before), None);

        let now = row(json!({"name": "乙", "note": "新", "icon": "star", "sortOrder": 9}));
        let back = stepped(now.as_ref(), &from, &to, false).expect("能退");
        assert_eq!(
            back,
            row(json!({"name": "乙", "note": "旧", "sortOrder": 9}))
        );
        // 已经是要去的样子就不用动。
        assert_eq!(
            stepped(back.as_ref(), &from, &to, false).expect("不动"),
            back
        );
        let edited = row(json!({"name": "甲", "note": "又改了"}));
        assert_eq!(
            stepped(edited.as_ref(), &from, &to, false),
            Err(CHANGED_SINCE.into())
        );
        assert!(stepped(None, &from, &to, false).is_err());

        // 整批次序里后来没了的一件跳过，别的照退。
        let from = row(json!({"甲": "b", "乙": "c"}));
        let to = row(json!({"甲": "a"}));
        let left = row(json!({"乙": "c"}));
        assert_eq!(stepped(left.as_ref(), &from, &to, true), Ok(row(json!({}))));
    }

    /// 新建和删掉的要整行对得上。
    #[test]
    fn a_new_row_is_only_removed_while_it_is_unchanged() {
        let made = row(json!({"name": "甲"}));
        assert_eq!(stepped(made.as_ref(), &made, &None, false), Ok(None));
        assert_eq!(stepped(None, &made, &None, false), Ok(None));
        assert_eq!(stepped(None, &None, &made, false), Ok(made.clone()));
        let edited = row(json!({"name": "甲", "note": "有了说明"}));
        assert!(stepped(edited.as_ref(), &made, &None, false).is_err());
        assert!(stepped(edited.as_ref(), &None, &made, false).is_err());
    }
}
