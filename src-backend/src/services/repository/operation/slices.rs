//! 一项记录里有很多件、一个事务写不完的（十万件的整批次序）：先登记，再分批写，隔一会儿让出写锁。
//!
//! 开头把改前改后整份登记成「在做」，等磁盘确认写好了才动手。每一件要么还是改前、要么已经是改后，所以断在哪里
//! 都能照着登记的接着写完（`recover.rs` 照平常重做这一项，已经写过的那几件跳过）。取消或者写不下去时先记成
//! 「在退」，再一批批写回去，退完就当没有做过；退到一半断电，下次接着退完。
//!
//! 撤销和重做一整批次序也分批写（[`Runner::order_in_steps`]），登记还是原来那一项，断了照样接着走完。
//!
//! 途中有的被拿出去又放回来，那几件的次序是新得的，不再归这一项管：每批只写还是原来次序的，写完时从登记里去掉
//! 它们（[`records::disown_replaced`]），以后撤销、重做也不碰。
//!
//! 只有登记的那一项全写完了，`close` 里的改动（照不照手动的看）才在最后一个事务里跟上，所以没写完时谁也看不到。

use super::handle::Operation;
use super::records::{is_placement_order, split_target, Touched};
use super::*;

/// 要分批写的一项。
pub(in super::super) struct Slices<'s> {
    pub kind: &'static RecordKind,
    pub id: String,
    /// 改前、改后，只写变了的几件。
    pub before: Row,
    pub after: Row,
    /// 分几批。
    pub count: usize,
    /// 写第几批，往前写成改后的，往回写成改前的。
    pub write: &'s dyn Fn(&Site<'_>, &Transaction<'_>, usize, Direction) -> Result<(), String>,
    /// 全写完以后，和最后一步在同一个事务里做的。
    pub close: &'s dyn Fn(&Transaction<'_>, &mut Touched<'_>) -> Result<(), String>,
}

/// 写这么多要乱着插索引，默认 2 MB 的页缓存放不下。只管这个连接，用完就关了。
const WIDE_CACHE: &str = "PRAGMA cache_size = -65536";

impl Operation<'_> {
    /// `ids` 里有没有哪一行现在正由同一个进程里的另一件事分批写着。
    pub(in super::super) fn is_being_changed(
        &self,
        kind: &'static RecordKind,
        ids: &HashSet<&str>,
    ) -> Result<bool, String> {
        for operation_id in self.lock.lenders() {
            let items = load_items(&self.connection, &operation_id)?;
            let mut items = items.iter().filter(|item| item.what == What::Record);
            if items.any(|item| {
                let (name, id) = split_target(&item.target);
                name == kind.name && ids.contains(id)
            }) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// 分批写一项。返回错误时已经写回原来的样子；写不回去的留着登记，下次动这个资源库时接着退。
    pub(in super::super) fn change_in_slices(
        &mut self,
        slices: Slices<'_>,
        pace: &Pace<'_>,
        cancellation: &dyn CancellationCheck,
        wrote: &mut dyn FnMut(usize, usize),
    ) -> Result<(), String> {
        self.connection
            .execute_batch(WIDE_CACHE)
            .map_err(db_error)?;
        let place = |value: Row| Some(Place::Record { value: Some(value) });
        let target = format!("{}/{}", slices.kind.name, slices.id);
        let (before, after) = (slices.before.clone(), slices.after.clone());
        let mut items = vec![Item::new(What::Record, target, place(before), place(after))];
        // 最后那一步改什么，先试改一遍，和前面的一起登记。
        let tx = self.connection.transaction().map_err(db_error)?;
        let mut touched = Touched::new(&self.site);
        (slices.close)(&tx, &mut touched)?;
        items.extend(touched.into_items(&tx)?);
        tx.rollback().map_err(db_error)?;
        let range = self.announce(items, |_| Ok(()))?;
        #[cfg(test)]
        test_support::operation_crash_point("announced");
        let mut done = 0;
        let Err(error) = self.slices_forward(&slices, &range, &mut done, pace, cancellation, wrote)
        else {
            return Ok(());
        };
        if let Err(stuck) = self.slices_back(&slices, &range, done, pace) {
            // 库里记着「在退」，这里不收尾，留给下次。
            self.closed = true;
            log_operation(
                "error",
                "slicesNotUndone",
                "写到一半停下，还没能写回原来的样子，下次动这个资源库时接着退。",
                self.site.library().repo_id(),
                serde_json::json!({
                    "operationId": self.header.operation_id, "error": error, "undo": stuck,
                }),
            );
        }
        Err(error)
    }

    fn slices_forward(
        &mut self,
        slices: &Slices<'_>,
        range: &std::ops::Range<usize>,
        done: &mut usize,
        pace: &Pace<'_>,
        cancellation: &dyn CancellationCheck,
        wrote: &mut dyn FnMut(usize, usize),
    ) -> Result<(), String> {
        while *done < slices.count {
            cancellation.checkpoint()?;
            self.write_slice(slices, *done, Direction::Forward)?;
            *done += 1;
            wrote(*done, slices.count);
            #[cfg(test)]
            test_support::operation_crash_point("sliced");
            self.rest_if_due(pace)?;
        }
        cancellation.checkpoint()?;
        let tx = self.connection.transaction().map_err(db_error)?;
        (slices.close)(&tx, &mut Touched::new(&self.site))?;
        let order = &mut self.items[range.start];
        records::disown_replaced(&self.site, &tx, order, Direction::Forward)?;
        save_states(&tx, &mut self.items[range.clone()], ItemState::Done)?;
        tx.commit().map_err(db_error)
    }

    fn slices_back(
        &mut self,
        slices: &Slices<'_>,
        range: &std::ops::Range<usize>,
        done: usize,
        pace: &Pace<'_>,
    ) -> Result<(), String> {
        self.header.state = OperationState::Undoing;
        let tx = self.connection.transaction().map_err(db_error)?;
        save_header(&tx, &self.header)?;
        save_states(&tx, &mut self.items[range.clone()], ItemState::Undoing)?;
        tx.commit().map_err(db_error)?;
        for index in (0..done).rev() {
            self.write_slice(slices, index, Direction::Back)?;
            #[cfg(test)]
            test_support::operation_crash_point("sliced back");
            self.rest_if_due(pace)?;
        }
        self.header.state = OperationState::Running;
        self.retract(range.start)
    }

    fn write_slice(
        &mut self,
        slices: &Slices<'_>,
        index: usize,
        direction: Direction,
    ) -> Result<(), String> {
        let tx = self.connection.transaction().map_err(db_error)?;
        (slices.write)(&self.site, &tx, index, direction)?;
        tx.commit().map_err(db_error)
    }
}

impl Runner<'_, '_> {
    /// 撤销、重做一整批次序：要写的多时先记「在做」，再一批批写，隔一会儿让出写锁。做完了交回真；不用分批的
    /// 交回假，照平常走。写到一半出错时停在「在做」，下次动这个资源库时接着走完，不能当成没做成接着做后面的。
    pub(super) fn order_in_steps(
        &mut self,
        index: usize,
        direction: Direction,
    ) -> Result<bool, String> {
        let item = &self.items[index];
        let waiting = match direction {
            Direction::Forward => matches!(item.state, ItemState::Pending | ItemState::Moving),
            Direction::Back => matches!(
                item.state,
                ItemState::Done | ItemState::Moving | ItemState::Undoing
            ),
        };
        if !waiting || !is_placement_order(item) {
            return Ok(false);
        }
        let Some(steps) = records::order_steps(self.site, self.connection, item, direction)? else {
            return Ok(false);
        };
        self.connection
            .execute_batch(WIDE_CACHE)
            .map_err(db_error)?;
        let (started, landed) = match direction {
            Direction::Forward => (ItemState::Moving, ItemState::Done),
            Direction::Back => (ItemState::Undoing, ItemState::Undone),
        };
        self.mark(index, started, None)?;
        let id = split_target(&self.items[index].target).1.to_string();
        for step in &steps {
            let newest = newest_sequence(self.connection)?;
            self.rest_if_due()?;
            if direction == Direction::Forward && newest_sequence(self.connection)? > newest {
                // 让的时候别人做了几件：重做完的算最近的，和头一次写时一样，Ctrl+Z 先撤它。
                put_last(self.connection, &self.items[index].operation_id).map_err(db_error)?;
            }
            let tx = self.connection.transaction().map_err(db_error)?;
            collections::write_order_step(self.site, &tx, &id, step)?;
            tx.commit().map_err(db_error)?;
            #[cfg(test)]
            test_support::operation_crash_point("stepped");
        }
        records::disown_replaced(
            self.site,
            self.connection,
            &mut self.items[index],
            direction,
        )?;
        self.mark(index, landed, None)?;
        Ok(true)
    }
}

fn save_states(tx: &Transaction<'_>, items: &mut [Item], state: ItemState) -> Result<(), String> {
    for item in items {
        item.state = state;
        save_item(tx, item).map_err(db_error)?;
    }
    Ok(())
}
