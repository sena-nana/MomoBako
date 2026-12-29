//! 一组：几项要么都做、要么都不做。
//!
//! 把一份素材有的东西接给另一份、自己进回收站，断开来做一半就丢东西。同一组的几项登记时写同一个组号，还记着这一组
//! 靠哪份文件、当时是什么样。第一次做、重做、断过以后接着做，都先核对整组；有一项做不成，这次做了的都退回去。
//! 退回时先看文件回来了几个：都回来了才退跟着改的元数据和记录，一个都没回来的整组不退。

use std::ops::Range;

use super::*;

/// 靠着的那份不见了时的说法。
const KEPT_GONE: &str = "留下的那份已经不在了，没有动这一组";
/// 靠着的那份改过时的说法。
const KEPT_CHANGED: &str = "留下的那份之后又改过，没有动这一组";
/// 文件没有回来，跟着改的不退时的说法。
const STAYS_WITH_KEPT: &str = "多的那份没有回来，接过来的都留着";

/// 一组靠着的那份文件：它没了、改过了，这一组就不能再做。
#[derive(Debug, Clone)]
pub(in super::super) struct Kept {
    pub asset_id: String,
    /// 登记时的大小和修改时间。
    pub stamp: Stamp,
}

/// 登记一组靠着哪份。
pub(super) fn insert_group(
    connection: &Connection,
    operation_id: &str,
    group: i64,
    kept: &Kept,
) -> Result<(), rusqlite::Error> {
    connection
        .prepare_cached(
            "INSERT INTO operation_groups (
               operation_id, group_number, asset_id, size_bytes, modified_at
             ) VALUES (?1, ?2, ?3, ?4, ?5)",
        )?
        .execute(params![
            operation_id,
            group,
            kept.asset_id,
            kept.stamp.0,
            kept.stamp.1
        ])
        .map(|_| ())
}

fn load_group(connection: &Connection, item: &Item) -> Result<Option<Kept>, String> {
    connection
        .prepare_cached(
            "SELECT asset_id, size_bytes, modified_at FROM operation_groups
             WHERE operation_id = ?1 AND group_number = ?2",
        )
        .and_then(|mut statement| {
            statement
                .query_row(params![item.operation_id, item.group], |row| {
                    Ok(Kept {
                        asset_id: row.get(0)?,
                        stamp: (row.get(1)?, row.get(2)?),
                    })
                })
                .optional()
        })
        .map_err(db_error)
}

impl Site<'_> {
    /// 靠着的那份还在资源库里，内容没有变过。改了名、挪了位置不要紧。
    fn check_kept(&self, connection: &Connection, kept: &Kept) -> Result<(), String> {
        let Some((path, false)) = place::asset_record(connection, &kept.asset_id)? else {
            return Err(KEPT_GONE.to_string());
        };
        match file_stamp(&self.root.join(path)) {
            Ok(stamp) if stamp == kept.stamp => Ok(()),
            Ok(_) => Err(KEPT_CHANGED.to_string()),
            Err(_) => Err(KEPT_GONE.to_string()),
        }
    }
}

impl Runner<'_, '_> {
    /// 从第 `start` 项开始的一组到哪为止。不分组的一项自己是一组。
    pub(super) fn group_end(&self, start: usize) -> usize {
        let group = self.items[start].group;
        let rest = self.items[start + 1..].iter();
        let same = rest.take_while(|item| group.is_some() && item.group == group);
        start + 1 + same.count()
    }

    /// 到第 `end` 项（不含）为止的一组从哪开始。
    pub(super) fn group_start(&self, end: usize) -> usize {
        let group = self.items[end - 1].group;
        let rest = self.items[..end - 1].iter().rev();
        let same = rest.take_while(|item| group.is_some() && item.group == group);
        end - 1 - same.count()
    }

    /// 往前做一组里还没做的。先核对整组再动手，有一项做不成就都退回去，原因记在那一项上。
    pub(super) fn forward_group(&mut self, group: Range<usize>) -> Result<(), String> {
        let state = |index: &usize| self.items[*index].state;
        let waiting =
            |index: &usize| matches!(state(index), ItemState::Pending | ItemState::Moving);
        let waiting: Vec<_> = group.clone().filter(waiting).collect();
        if waiting.is_empty() {
            return Ok(());
        }
        let mut problem = self.check_group(&waiting)?;
        if problem.is_none() {
            for index in &waiting {
                if let Err(error) = self.step_forward(*index) {
                    problem = Some((*index, error));
                    break;
                }
            }
        }
        let Some((failed, error)) = problem else {
            return Ok(());
        };
        // 重做时只退这次做的，以前就没退回来的不动；其余时候登记时接过去的也要退。
        let (scope, landed) = match self.failed {
            ItemState::Undone => (waiting, ItemState::Undone),
            _ => (group.clone().collect(), ItemState::Skipped),
        };
        self.back_group(group, &scope)?;
        for index in scope {
            if matches!(
                self.items[index].state,
                ItemState::Undone | ItemState::Skipped
            ) {
                self.mark(index, landed, None)?;
            }
        }
        match self.items[failed].state {
            // 移了却放不回去的，自己写着原因。
            ItemState::Done | ItemState::Undoing => Ok(()),
            _ => self.fail(failed, self.failed, error),
        }
    }

    /// 动手以前核对整组，交回对不上的是哪一项、为什么。
    fn check_group(&self, waiting: &[usize]) -> Result<Option<(usize, String)>, String> {
        let entries = || {
            let entry = |index: &&usize| self.items[**index].is_entry();
            waiting.iter().filter(entry).copied()
        };
        let first = entries().next().unwrap_or(waiting[0]);
        if let Some(kept) = load_group(self.connection, &self.items[first])? {
            if let Err(error) = self.site.check_kept(self.connection, &kept) {
                return Ok(Some((first, error)));
            }
        }
        for index in entries() {
            let item = &self.items[index];
            let (Some(from), Some(to)) = (&item.before, &item.after) else {
                continue;
            };
            let moved = item.state == ItemState::Moving
                && self.site.whereabouts(self.connection, item, from, to)? == Whereabouts::Arrived;
            if moved {
                continue;
            }
            if let Err(error) = self.site.check_unchanged(self.connection, item, from) {
                return Ok(Some((index, error)));
            }
        }
        Ok(None)
    }

    /// 退回一组里的 `scope` 这几项。
    ///
    /// 算法：先放回文件，再看整组还有没有文件留在外面。都回来了，跟着改的照退；有回来的也有没回来的，只退回来的
    /// 那几件自己的（从名单里去掉的那一行）；接到靠着的那份上的留着。一个都没回来的，一样都不退。
    pub(super) fn back_group(
        &mut self,
        group: Range<usize>,
        scope: &[usize],
    ) -> Result<(), String> {
        let (entries, values): (Vec<_>, Vec<_>) = scope
            .iter()
            .rev()
            .partition(|index| self.items[**index].is_entry());
        for index in entries {
            self.step_back(index)?;
        }
        let (away, home): (Vec<_>, Vec<_>) = self.items[group]
            .iter()
            .filter(|item| item.is_entry())
            .cloned()
            .partition(|item| item.state == ItemState::Done || item.is_stuck());
        for index in values {
            let item = &self.items[index];
            let own = home.iter().any(|entry| records::belongs_to(item, entry));
            if away.is_empty() || own {
                self.step_back(index)?;
            } else if item.what == What::Metadata && item.state == ItemState::Done {
                self.mark(index, ItemState::Done, Some(STAYS_WITH_KEPT.to_string()))?;
            }
        }
        Ok(())
    }
}
