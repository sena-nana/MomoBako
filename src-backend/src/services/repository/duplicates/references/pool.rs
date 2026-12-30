//! 引用的写法只存一份，每个文件只留一串编号；一串编号一模一样的也只存一份（一个网站的导航每页都一样）。

use std::collections::HashMap;
use std::sync::Arc;

use super::{Alternative, Reference};

/// 一个写法和有几串编号里有它。
struct Slot {
    reference: Arc<Reference>,
    count: usize,
}

/// 一个资源库里各个文件写着的引用。
#[derive(Default)]
pub(super) struct Pool {
    ids: HashMap<Arc<Reference>, u32>,
    slots: Vec<Option<Slot>>,
    /// `slots` 里空出来的。
    free: Vec<u32>,
    /// 各串编号和有几个文件用着它。
    lists: HashMap<List, usize>,
    /// 写法和编号一共多长，不算表格自己的。
    held: usize,
}

/// 一串编号：从小到大，每个只存和前一个差多少，小的只占一个字节。
#[derive(Clone, Default, PartialEq, Eq, Hash)]
pub(in super::super) struct List(Arc<[u8]>);

impl List {
    fn of(mut ids: Vec<u32>) -> Self {
        ids.sort_unstable();
        ids.dedup();
        let mut bytes = Vec::with_capacity(ids.len());
        let mut last = 0;
        for id in ids {
            let mut step = id - last;
            last = id;
            while step >= 0x80 {
                bytes.push(step as u8 | 0x80);
                step >>= 7;
            }
            bytes.push(step as u8);
        }
        Self(bytes.into())
    }

    pub(in super::super) fn ids(&self) -> impl Iterator<Item = u32> + '_ {
        let mut bytes = self.0.iter();
        let mut last = 0;
        std::iter::from_fn(move || {
            let (mut step, mut shift) = (0, 0);
            loop {
                let byte = *bytes.next()?;
                step |= u32::from(byte & 0x7f) << shift;
                shift += 7;
                if byte & 0x80 == 0 {
                    last += step;
                    return Some(last);
                }
            }
        })
    }

    /// 是不是同一串，只存一份的地址一样。
    pub(in super::super) fn address(&self) -> usize {
        self.0.as_ptr() as usize
    }
}

/// 编号到写法，某一刻的。
#[derive(Default)]
pub(in super::super) struct References(Vec<Option<Arc<Reference>>>);

impl References {
    pub(in super::super) fn get(&self, id: u32) -> Option<&Reference> {
        self.0.get(id as usize)?.as_deref()
    }
}

impl Pool {
    /// 存下一个文件的引用，交回那一串编号。
    pub(super) fn add(&mut self, references: impl IntoIterator<Item = Reference>) -> List {
        let ids = references.into_iter().map(|reference| self.id(reference));
        let list = List::of(ids.collect());
        if let Some(count) = self.lists.get_mut(&list) {
            // 用存着的那一份，刚算出来的丢掉。
            *count += 1;
            let known = self.lists.get_key_value(&list);
            return known.map_or(list.clone(), |(known, _)| known.clone());
        }
        for id in list.ids() {
            if let Some(slot) = &mut self.slots[id as usize] {
                slot.count += 1;
            }
        }
        self.held += list.0.len();
        self.lists.insert(list.clone(), 1);
        list
    }

    fn id(&mut self, reference: Reference) -> u32 {
        if let Some(id) = self.ids.get(&reference) {
            return *id;
        }
        self.held += weight(&reference);
        let reference = Arc::new(reference);
        let slot = Some(Slot {
            reference: reference.clone(),
            count: 0,
        });
        let id = match self.free.pop() {
            Some(id) => {
                self.slots[id as usize] = slot;
                id
            }
            None => {
                self.slots.push(slot);
                (self.slots.len() - 1) as u32
            }
        };
        self.ids.insert(reference, id);
        id
    }

    /// 一个文件不再用这一串。没有文件用的写法跟着丢掉。
    pub(super) fn remove(&mut self, list: &List) {
        let Some(count) = self.lists.get_mut(list) else {
            return;
        };
        *count -= 1;
        if *count > 0 {
            return;
        }
        self.lists.remove(list);
        self.held -= list.0.len();
        for id in list.ids() {
            let slot = &mut self.slots[id as usize];
            let unused = slot.as_mut().is_some_and(|slot| {
                slot.count -= 1;
                slot.count == 0
            });
            if let Some(slot) = slot.take_if(|_| unused) {
                self.held -= weight(&slot.reference);
                self.ids.remove(&slot.reference);
                self.free.push(id);
            }
        }
        if self.ids.is_empty() {
            (self.slots, self.free) = (Vec::new(), Vec::new());
        }
    }

    pub(super) fn references(&self) -> References {
        let slots = self.slots.iter();
        References(
            slots
                .map(|slot| slot.as_ref().map(|slot| slot.reference.clone()))
                .collect(),
        )
    }

    /// 表格留着的空位不要了。
    pub(super) fn shrink(&mut self) {
        self.ids.shrink_to_fit();
        self.lists.shrink_to_fit();
        self.slots.shrink_to_fit();
        self.free.shrink_to_fit();
    }

    /// 占多少内存，连表格留着的空位。
    pub(super) fn bytes(&self) -> usize {
        self.held
            + table::<(Arc<Reference>, u32)>(self.ids.capacity())
            + table::<(List, usize)>(self.lists.capacity())
            + self.lists.len() * COUNTS
            + self.slots.capacity() * size_of::<Option<Slot>>()
            + self.free.capacity() * size_of::<u32>()
    }
}

/// `Arc` 自己记的两个数。
const COUNTS: usize = 2 * size_of::<usize>();

/// 装得下这么多个的散列表占多少：最多装满八分之七，每个另占一个字节。
pub(super) fn table<T>(capacity: usize) -> usize {
    capacity * 8 / 7 * (size_of::<T>() + 1)
}

/// 一个写法占多少内存。
pub(super) fn weight(reference: &Reference) -> usize {
    let one = |one: &Alternative| {
        let names = one.names.iter();
        let names = names.map(|name| size_of::<String>() + name.capacity());
        size_of::<Alternative>() + one.written.text().len() + names.sum::<usize>()
    };
    COUNTS + size_of::<Reference>() + reference.iter().map(one).sum::<usize>()
}

#[cfg(test)]
mod tests {
    use super::super::extract;
    use super::*;

    fn references(names: &[u32]) -> Vec<Reference> {
        let mut found = Vec::new();
        for name in names {
            let text = format!("<img src='{name}.png'>");
            extract::page(&text, &mut |reference| found.push(reference));
        }
        found
    }

    /// 编号存取一致，隔得远的也一样。
    #[test]
    fn ids_come_back_as_they_went_in() {
        let ids = [0, 1, 127, 128, 300, 70_000, u32::MAX];
        let list = List::of(ids.iter().rev().copied().collect());
        assert_eq!(list.ids().collect::<Vec<_>>(), ids);
        assert_eq!(List::of(Vec::new()).ids().count(), 0);
    }

    /// 一样的只存一份；都不用了就清空，空出来的编号接着用。
    #[test]
    fn the_same_references_are_kept_once() {
        let mut pool = Pool::default();
        let one = pool.add(references(&[1, 2, 3]));
        let held = pool.held;
        let again = pool.add(references(&[3, 2, 1]));
        assert_eq!((pool.held, one.address()), (held, again.address()));
        let part = pool.add(references(&[2, 3]));
        assert!(pool.held < held + 8, "只多一串编号");
        pool.remove(&one);
        pool.remove(&again);
        let names = |pool: &Pool, list: &List| {
            let all = pool.references();
            let ids = list
                .ids()
                .filter_map(|id| Some(all.get(id)?[0].names[0].clone()));
            let mut names: Vec<_> = ids.collect();
            names.sort();
            names
        };
        assert_eq!(names(&pool, &part), ["2.png", "3.png"]);
        let other = pool.add(references(&[9]));
        assert_eq!(names(&pool, &other), ["9.png"]);
        assert_eq!(pool.slots.len(), 3, "用空出来的");
        pool.remove(&part);
        pool.remove(&other);
        assert_eq!((pool.held, pool.ids.len(), pool.lists.len()), (0, 0, 0));
    }
}
