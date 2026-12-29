//! 改库里的值：素材的元数据和别的行，跟着登记写在同一个事务里，要么都有要么都没有。

use super::handle::Operation;
use super::*;

impl Operation<'_> {
    /// 在一个事务里改一个素材的元数据、写回来源，并记下写了哪几条修订。没有写修订就不算一项。
    pub(in super::super) fn change_metadata<T>(
        &mut self,
        asset_id: &str,
        source: &str,
        change: impl FnOnce(&Transaction<'_>) -> Result<T, String>,
    ) -> Result<T, String> {
        if !self.recorded {
            self.header.summary = (self.describe)(1);
        }
        let ledger = Ledger {
            header: &self.header,
            items: &self.items,
            earlier: self.earlier,
            edited: &self.edited,
            recorded: self.recorded,
            group: None,
        };
        let (result, item) = revision::change_metadata(
            self.site.service_root,
            &self.site.repo,
            &mut self.connection,
            asset_id,
            source,
            |tx| {
                let mark = metadata::latest_revision_mark(tx)?;
                let result = change(tx)?;
                let item = ledger.record(tx, &[asset_id], mark)?;
                Ok((result, item))
            },
        )?;
        self.keep(item);
        Ok(result)
    }

    /// 挂载的资源库里改一个素材的标签：先把原来的和要改成的标签记成「在做」，再写来源、提交。
    ///
    /// 断在来源写好、这边还没提交时，下次照着登记的做完，撤销也找得回原来的标签。`note` 和登记写在同一个事务里。
    pub(in super::super) fn change_tags_in_source<T>(
        &mut self,
        asset_id: &str,
        source: &str,
        (before, after): (&[String], &[String]),
        note: impl FnOnce(&Transaction<'_>) -> Result<(), String>,
        change: impl FnOnce(&Transaction<'_>) -> Result<T, String>,
    ) -> Result<T, String> {
        let place = |tags: &[String]| Some(metadata::tags_place(tags));
        let item = Item::new(What::Metadata, asset_id, place(before), place(after));
        let start = self.announce(vec![item], note)?.start;
        let earlier = self.edited.insert(asset_id.to_string(), start);
        let result = self.change_metadata(asset_id, source, change);
        if self.items[start].state == ItemState::Moving {
            self.retract(start)?;
            self.edited
                .extend(earlier.map(|index| (asset_id.to_string(), index)));
        }
        result
    }

    /// 在一个事务里改好几个素材的元数据，不写回来源，每个素材记一项。
    pub(in super::super) fn change_many<T>(
        &mut self,
        asset_ids: &[String],
        change: impl FnOnce(&Transaction<'_>) -> Result<T, String>,
    ) -> Result<T, String> {
        if !self.recorded {
            self.header.summary = (self.describe)(asset_ids.len());
        }
        let ledger = Ledger {
            header: &self.header,
            items: &self.items,
            earlier: self.earlier,
            edited: &self.edited,
            recorded: self.recorded,
            group: None,
        };
        let tx = self.connection.transaction().map_err(db_error)?;
        let mark = metadata::latest_revision_mark(&tx)?;
        let result = change(&tx)?;
        let ids = asset_ids.iter().map(String::as_str).collect::<Vec<_>>();
        let items = ledger.record(&tx, &ids, mark)?;
        tx.commit().map_err(db_error)?;
        self.keep(items);
        Ok(result)
    }

    /// 在一个事务里做 `change`，登记它改了什么，再登记接下来要做的 `next`：要么都有要么都没有。
    ///
    /// `kept` 有的话，这些是靠着它的一组，见 `group`。它改元数据的只能是 `kept` 这个素材，不写回来源；改别的行以前
    /// 先报给 [`Touched`]。
    pub(super) fn change_and_register<T>(
        &mut self,
        kept: Option<Kept>,
        next: Vec<Item>,
        change: impl FnOnce(&Transaction<'_>, &mut Touched<'_>) -> Result<T, String>,
    ) -> Result<T, String> {
        if !self.recorded {
            self.header.summary = (self.describe)(1);
        }
        let position = self.next_position();
        let mut ledger = Ledger {
            header: &self.header,
            items: &self.items,
            earlier: self.earlier,
            edited: &self.edited,
            recorded: self.recorded,
            group: None,
        };
        if let Some(kept) = &kept {
            if self.edited.contains_key(&kept.asset_id) {
                return Err("这件事里已经往这一份上接过一次".to_string());
            }
            // 组号就是头一项排在第几。
            ledger.group = Some(position as i64);
        }
        let group = ledger.group;
        let tx = self
            .connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let mark = metadata::latest_revision_mark(&tx)?;
        let mut touched = Touched::new(&self.site);
        let result = change(&tx, &mut touched)?;
        let edits = match &kept {
            Some(kept) => ledger.record(&tx, &[&kept.asset_id], mark)?,
            None => Vec::new(),
        };
        let mut items = touched.into_items(&tx)?;
        items.extend(next);
        let start = position + edits.len();
        for (offset, item) in items.iter_mut().enumerate() {
            item.operation_id = self.header.operation_id.clone();
            item.position = (start + offset) as i64;
            item.group = group;
        }
        if !items.is_empty() && !self.recorded && edits.is_empty() {
            self.header.summary = (self.describe)(counted(items.iter()));
            insert_header(&tx, &self.header).map_err(db_error)?;
        }
        for item in &items {
            insert_item(&tx, item).map_err(db_error)?;
        }
        if let (Some(kept), Some(group)) = (&kept, group) {
            insert_group(&tx, &self.header.operation_id, group, kept).map_err(db_error)?;
        }
        tx.commit().map_err(db_error)?;
        self.recorded |= !items.is_empty();
        self.keep(edits);
        self.items.append(&mut items);
        Ok(result)
    }

    /// 事务提交以后，把记好的几项放进手里这份。
    fn keep(&mut self, items: Vec<Item>) {
        for item in items {
            self.recorded = true;
            let index = item.position as usize - self.earlier;
            self.edited.insert(item.target.clone(), index);
            match self.items.get_mut(index) {
                Some(known) => *known = item,
                None => self.items.push(item),
            }
        }
    }

    /// 按现在的元数据算出补丁写进一个素材，见 [`revision::patch_in_transaction`]。
    pub(in super::super) fn patch_asset(
        &mut self,
        asset_id: &str,
        source: &str,
        patch: impl FnOnce(
            &BTreeMap<String, serde_json::Value>,
            &AssetSummary,
        ) -> BTreeMap<String, serde_json::Value>,
    ) -> Result<Option<String>, String> {
        let library = self.site.library().clone();
        self.change_metadata(asset_id, source, |tx| {
            revision::patch_in_transaction(tx, &library, asset_id, source, None, patch)
        })
    }

    /// 和 [`Self::patch_asset`] 一样，补丁里的字段是谁填的看 `origins`，没写的是用户的。
    pub(in super::super) fn fill_asset(
        &mut self,
        asset_id: &str,
        source: &str,
        origins: &Origins,
        patch: impl FnOnce(&BTreeMap<String, serde_json::Value>) -> BTreeMap<String, serde_json::Value>,
    ) -> Result<Option<String>, String> {
        let library = self.site.library().clone();
        self.change_metadata(asset_id, source, |tx| {
            let patch = |current: &_, _: &AssetSummary| patch(current);
            revision::patch_in_transaction(tx, &library, asset_id, source, Some(origins), patch)
        })
    }
}

/// 元数据和登记写在同一个事务里：要么都有，要么都没有。
struct Ledger<'l> {
    header: &'l Header,
    items: &'l [Item],
    earlier: usize,
    edited: &'l HashMap<String, usize>,
    recorded: bool,
    /// 新登记的归哪一组。
    group: Option<i64>,
}

impl Ledger<'_> {
    /// 把 `mark` 以后这些素材写下的修订登记上。同一个素材改了几次算一项，后面的接在它上面。
    fn record(
        &self,
        tx: &Transaction<'_>,
        asset_ids: &[&str],
        mark: i64,
    ) -> Result<Vec<Item>, String> {
        let mut recorded = self.recorded;
        let mut next = self.earlier + self.items.len();
        let mut items = Vec::new();
        for asset_id in asset_ids {
            let Some((first, last)) = metadata::revisions_since(tx, asset_id, mark)? else {
                continue;
            };
            let last = Some(Place::Revision { id: last });
            if let Some(known) = self.edited.get(*asset_id) {
                let mut item = self.items[*known].clone();
                if item.state == ItemState::Moving {
                    // 登记时只记了标签，换成修订号。
                    item.before = Some(Place::Revision { id: first });
                    item.state = ItemState::Done;
                }
                item.after = last;
                save_item(tx, &item).map_err(db_error)?;
                items.push(item);
                continue;
            }
            let first = Some(Place::Revision { id: first });
            let mut item = Item::new(What::Metadata, *asset_id, first, last);
            item.operation_id = self.header.operation_id.clone();
            item.position = next as i64;
            item.state = ItemState::Done;
            item.group = self.group;
            if !recorded {
                insert_header(tx, self.header).map_err(db_error)?;
                recorded = true;
            }
            insert_item(tx, &item).map_err(db_error)?;
            next += 1;
            items.push(item);
        }
        Ok(items)
    }
}
