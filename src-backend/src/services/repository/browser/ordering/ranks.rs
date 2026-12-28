//! 按一项元数据排很多行时，各行的值先换成名次再比。
//!
//! 值照搜索索引的取值表推（[`field_order`](search_index::field_order)），推不出来的那些按编号读元数据。
//! 表里各个值只解析一次、排一次，十万行都是文字也只比整数。

use super::*;

/// 要按编号读的超过这么多分之一，不如把那一项整个读出来。
const ODD_SHARE: usize = 10;

/// 各行的名次。没有值的行不在里面。
#[derive(Debug, Default)]
pub(super) struct Ranks {
    by_doc: HashMap<i64, u64>,
    by_asset: HashMap<String, u64>,
}

impl Ranks {
    /// 表里推不出来的行太多时返回 `None`。
    pub(super) fn load<T: SortableEntry>(
        connection: &Connection,
        repo_id: &LibraryKey,
        key: &str,
        items: &[T],
    ) -> Result<Option<Self>, rusqlite::Error> {
        let order = search_index::field_order(connection, key)?;
        let odd = items
            .iter()
            .filter(|item| item.doc().is_none_or(|doc| order.odd.contains(&doc)))
            .filter_map(|item| item.asset_id().map(str::to_string))
            .collect::<Vec<_>>();
        if odd.len() > FEW.max(items.len() / ODD_SHARE) {
            return Ok(None);
        }
        let read = match odd.is_empty() {
            true => MetadataValues::default(),
            false => MetadataValues::load(connection, repo_id, key, Some(&odd))?,
        };
        let mut values = order.values;
        let mut by_asset = Vec::with_capacity(read.by_asset.len());
        for (asset_id, value) in read.by_asset {
            by_asset.push((asset_id, values.len()));
            values.push(value);
        }
        let ranks = ranked(&values);
        Ok(Some(Self {
            by_doc: items
                .iter()
                .filter_map(|item| item.doc().filter(|doc| !order.odd.contains(doc)))
                .filter_map(|doc| Some((doc, ranks[*order.docs.get(&doc)?])))
                .collect(),
            by_asset: by_asset
                .into_iter()
                .map(|(asset_id, at)| (asset_id, ranks[at]))
                .collect(),
        }))
    }

    pub(super) fn of<T: SortableEntry>(&self, item: &T) -> Option<u64> {
        let indexed = item.doc().and_then(|doc| self.by_doc.get(&doc));
        let read = || self.by_asset.get(item.asset_id()?);
        indexed.or_else(read).copied()
    }
}

/// 每个值排第几，一样的同名次。
fn ranked(values: &[MetadataValue]) -> Vec<u64> {
    let mut order = (0..values.len()).collect::<Vec<_>>();
    order.sort_by(|left, right| values[*left].cmp(&values[*right]));
    let mut ranks = vec![0; values.len()];
    for pair in order.windows(2) {
        let same = values[pair[0]] == values[pair[1]];
        ranks[pair[1]] = ranks[pair[0]] + u64::from(!same);
    }
    ranks
}
