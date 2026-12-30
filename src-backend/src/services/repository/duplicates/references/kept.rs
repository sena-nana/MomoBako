//! 读过的引用怎么记在内存里：每个文件只留它写到的文件名的散列，完整的引用只留指着现在要找的那些名字的。
//!
//! 要找的变了，文件名对得上又没留着完整引用的才重读一遍，别的不用碰磁盘。总共最多占 [`MOST_BYTES`]：
//! 装不下时这个文件只留这一批要找的，下一批再读；再装不下就当成读不出，按猜的算。
//! 换资源库时上一个库的整个丢掉（[`forget`]），正在读的线程看到就停。

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::{Read, Reference};

/// 几个库一共最多记这么多。
const MOST_BYTES: usize = 64 << 20;
/// 一时打不开的，隔这么久再试。
const AGAIN: Duration = Duration::from_secs(60);

pub(super) fn hash_of(value: &(impl Hash + ?Sized)) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// 现在要找的文件名。
pub(super) struct Wanted {
    names: HashSet<u64>,
    /// 散列的低位有没有，几百万个里绝大多数看这一眼就知道不是。
    maybe: Vec<u64>,
    /// 是哪一批。
    batch: u64,
}

impl Wanted {
    const BITS: u64 = 1 << 20;

    pub(super) fn of<'a>(names: impl IntoIterator<Item = &'a String>) -> Self {
        let mut sorted: Vec<_> = names.into_iter().map(hash_of).collect();
        sorted.sort_unstable();
        let mut maybe = vec![0_u64; (Self::BITS / 64) as usize];
        for name in &sorted {
            let bit = name % Self::BITS;
            maybe[(bit / 64) as usize] |= 1 << (bit % 64);
        }
        Self {
            batch: hash_of(&sorted),
            names: sorted.into_iter().collect(),
            maybe,
        }
    }

    fn has(&self, name: u64) -> bool {
        let bit = name % Self::BITS;
        self.maybe[(bit / 64) as usize] >> (bit % 64) & 1 == 1 && self.names.contains(&name)
    }
}

/// 一个文件读到的。
#[derive(Clone)]
pub(in super::super) struct Found {
    pub(in super::super) references: Arc<[Reference]>,
    /// 有认不出的名字，不知道指着谁。
    pub(in super::super) unsure: bool,
}

/// 记着的一个。
struct Kept {
    /// 读不出的没有。
    found: Option<Found>,
    /// 写到的文件名，从小到大。
    names: Box<[u64]>,
    /// 其中留着完整引用的。
    covered: Box<[u64]>,
    /// 名字没记全，只对这一批要找的作数。
    only: Option<u64>,
    /// 一时打不开的，到这时候再试。
    until: Option<Instant>,
}

impl Kept {
    fn unreadable(until: Option<Instant>) -> Self {
        Self {
            found: None,
            names: Box::default(),
            covered: Box::default(),
            only: None,
            until,
        }
    }

    /// `whole` 是记全名字；`before` 是先前要找过的，接着留。
    fn of(read: &Read, wanted: &Wanted, before: &[u64], whole: bool) -> Self {
        let all = read.references.iter().flatten();
        let mut names: Vec<_> = all.flat_map(|one| &one.names).map(hash_of).collect();
        names.sort_unstable();
        names.dedup();
        let looked = |name: &u64| wanted.has(*name) || before.binary_search(name).is_ok();
        let covered: Vec<_> = names.iter().copied().filter(looked).collect();
        let hit = |name: &String| covered.binary_search(&hash_of(name)).is_ok();
        let references = read.references.iter().filter_map(|reference| {
            let hits = reference.iter().filter(|one| one.names.iter().any(hit));
            let hits: Reference = hits.cloned().collect();
            (!hits.is_empty()).then_some(hits)
        });
        Self {
            found: Some(Found {
                references: references.collect(),
                unsure: read.unsure,
            }),
            names: if whole {
                names.into()
            } else {
                covered.clone().into()
            },
            covered: covered.into(),
            only: (!whole).then_some(wanted.batch),
            until: None,
        }
    }

    /// 装得进 `room` 的写法，一种都装不进时当成读不出。
    fn fitting(read: &Read, wanted: &Wanted, before: &[u64], room: usize) -> Self {
        let fits = |kept: &Self| kept.bytes() <= room;
        Some(Self::of(read, wanted, before, true))
            .filter(fits)
            .or_else(|| Some(Self::of(read, wanted, &[], false)).filter(fits))
            .unwrap_or_else(|| Self::unreadable(None))
    }

    /// 答得出要找的这些，不用再读。
    fn answers(&self, wanted: &Wanted, now: Instant) -> bool {
        if self.found.is_none() {
            return self.until.is_none_or(|until| now < until);
        }
        if let Some(only) = self.only {
            return only == wanted.batch;
        }
        let mut hits = self.names.iter().filter(|name| wanted.has(**name));
        hits.all(|name| self.covered.binary_search(name).is_ok())
    }

    /// 大概占多少内存。
    fn bytes(&self) -> usize {
        let references = self.found.iter().flat_map(|found| found.references.iter());
        let references = references.map(|reference| {
            let one = |one: &super::Alternative| {
                let names = one
                    .names
                    .iter()
                    .map(|name| size_of::<String>() + name.len());
                size_of_val(one) + one.written.text().len() + names.sum::<usize>()
            };
            size_of::<Reference>() + reference.iter().map(one).sum::<usize>()
        });
        size_of::<(u64, Self)>()
            + size_of_val(&*self.names)
            + size_of_val(&*self.covered)
            + references.sum::<usize>()
    }
}

/// 一个资源库的。
struct Shelf {
    /// 丢掉以后再建的不是同一个，先前的线程认得出。
    serial: u64,
    read: HashMap<u64, Kept>,
}

#[derive(Default)]
struct Store {
    shelves: HashMap<String, Shelf>,
    bytes: usize,
    opened: u64,
}

static STORE: LazyLock<Mutex<Store>> = LazyLock::new(Mutex::default);

fn store() -> MutexGuard<'static, Store> {
    STORE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 一个资源库这一次用的那一份。
#[derive(Clone)]
pub(super) struct Place {
    repo_id: String,
    serial: u64,
}

impl Place {
    pub(super) fn open(repo_id: &str) -> Self {
        let mut store = store();
        store.opened += 1;
        let serial = store.opened;
        let shelf = store.shelves.entry(repo_id.to_string());
        let shelf = shelf.or_insert_with(|| Shelf {
            serial,
            read: HashMap::new(),
        });
        Self {
            repo_id: repo_id.to_string(),
            serial: shelf.serial,
        }
    }

    /// 还要读的是第几个。已经丢掉了的没有。
    pub(super) fn missing(&self, marks: &[u64], wanted: &Wanted) -> Option<Vec<usize>> {
        let mut store = store();
        let (now, shelf) = (Instant::now(), self.shelf(&mut store)?);
        let known = |mark: &u64| {
            let kept = shelf.read.get(mark);
            kept.is_some_and(|kept| kept.answers(wanted, now))
        };
        let missing = marks.iter().enumerate().filter(|(_, mark)| !known(mark));
        Some(missing.map(|(at, _)| at).collect())
    }

    /// 各自读到的，次序和 `marks` 一样，没读过的、读不出的没有。文件改过、不在了的这时丢掉。
    pub(super) fn found(&self, marks: &[u64], wanted: &Wanted) -> Vec<Option<Found>> {
        let mut store = store();
        let now = Instant::now();
        let Some(shelf) = self.shelf(&mut store) else {
            return vec![None; marks.len()];
        };
        let known = marks.iter().map(|mark| {
            let kept = shelf.read.get(mark);
            kept.filter(|kept| kept.answers(wanted, now))?.found.clone()
        });
        let found = known.collect();
        if shelf.read.len() > marks.len() {
            let used: HashSet<_> = marks.iter().collect();
            let mut freed = 0;
            shelf.read.retain(|mark, kept| {
                let stays = used.contains(mark);
                freed += if stays { 0 } else { kept.bytes() };
                stays
            });
            store.bytes -= freed;
        }
        found
    }

    /// 记下一个。`read` 是空的读不出，出错的是一时打不开。整个库已经丢掉了时返回假，不用再读。
    pub(super) fn keep(
        &self,
        mark: u64,
        read: &Result<Option<Read>, String>,
        wanted: &Wanted,
    ) -> bool {
        let mut store = store();
        let used = store.bytes;
        let Some(shelf) = self.shelf(&mut store) else {
            return false;
        };
        let old = shelf.read.remove(&mark);
        let freed = old.as_ref().map_or(0, Kept::bytes);
        let before = old.as_ref().map_or(&[][..], |old| &old.covered);
        let room = (MOST_BYTES + freed).saturating_sub(used);
        let kept = match read {
            Ok(Some(read)) => Kept::fitting(read, wanted, before, room),
            Ok(None) => Kept::unreadable(None),
            Err(_) => Kept::unreadable(Some(Instant::now() + AGAIN)),
        };
        let bytes = kept.bytes();
        shelf.read.insert(mark, kept);
        store.bytes = used - freed + bytes;
        true
    }

    fn shelf<'a>(&self, store: &'a mut Store) -> Option<&'a mut Shelf> {
        let shelf = store.shelves.get_mut(&self.repo_id);
        shelf.filter(|shelf| shelf.serial == self.serial)
    }
}

/// 不再看这个资源库：记着的丢掉，正在读的停下。
pub(in super::super) fn forget(repo_id: &str) {
    let gone = {
        let mut store = store();
        let gone = store.shelves.remove(repo_id);
        let freed = gone.iter().flat_map(|shelf| shelf.read.values());
        store.bytes -= freed.map(Kept::bytes).sum::<usize>();
        gone
    };
    // 放开锁以后再慢慢释放。
    drop(gone);
}

/// 这个资源库占多少内存。
#[cfg(test)]
pub(in super::super) fn bytes_of(repo_id: &str) -> usize {
    let store = store();
    let shelf = store.shelves.get(repo_id).into_iter();
    shelf
        .flat_map(|shelf| shelf.read.values())
        .map(Kept::bytes)
        .sum()
}

#[cfg(test)]
mod tests {
    use super::super::extract;
    use super::*;

    fn read(text: &str) -> Read {
        Read {
            references: extract::page(text),
            unsure: false,
        }
    }

    /// 装得下时名字记全，换一批要找的只有对得上名字的才重读；装不下时只管这一批，再装不下就算读不出。
    #[test]
    fn what_does_not_fit_is_read_again_or_guessed() {
        let now = Instant::now();
        let wanted = |name: &str| Wanted::of([&name.to_string()]);
        let page: String = (0..50).map(|at| format!("<img src='{at}.png'>")).collect();
        let page = read(&page);
        let (one, two, other) = (wanted("1.png"), wanted("2.png"), wanted("没写到.png"));
        let whole = Kept::fitting(&page, &one, &[], usize::MAX);
        assert_eq!(
            whole.found.as_ref().map(|found| found.references.len()),
            Some(1)
        );
        assert!(whole.answers(&one, now) && whole.answers(&other, now));
        assert!(!whole.answers(&two, now), "对得上名字，要重读");
        let both = Kept::fitting(&page, &two, &whole.covered, usize::MAX);
        assert!(
            both.answers(&one, now) && both.answers(&two, now),
            "先前的接着留"
        );

        let part = Kept::fitting(&page, &one, &whole.covered, whole.bytes() - 1);
        assert!(part.bytes() < whole.bytes() && part.answers(&one, now));
        assert!(!part.answers(&other, now), "名字没记全，换一批要重读");
        let none = Kept::fitting(&page, &one, &[], part.bytes() - 1);
        assert!(none.found.is_none() && none.answers(&other, now));
    }
}
