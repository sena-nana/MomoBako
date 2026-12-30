//! 读过的引用怎么记在内存里：每个文件只留它写到的文件名的散列，完整的引用只留指着找过的那些名字的，写法一样的只存一份
//! （[`Pool`]）。
//!
//! 找过哪些名字按先后排着（[`Looked`]），每个文件记着自己对前几个作数。这次要找的都在前面时马上答得出，
//! 两页列表、成批合并各找各的也不会互相顶掉；名字记全了的，新要找的它没写到也不用重读。
//!
//! 几个库总共最多占 [`MOST_BYTES`]，表格、找过的名字都算在里面。超了依次：丢最久没用的别的库；舍掉文件名的散列，
//! 要找新名字时重读这些文件；还不行，要是先前找的别的名字也占着地方，就清空了只读这一批；再不行就是满了（[`Shelf::full`]）：
//! 停下不读，没记下的一律算没看全，不说成没有人用。满了以后要找的、文件都没变就不再试，变了也隔 [`REST`] 才重来，
//! 不会一直读。
//!
//! 换资源库时上一个库的整个丢掉（[`forget`]），正在读的线程看到就停。

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::pool::{table, List, Pool, References};
use super::scan::Read;

/// 几个库一共最多记这么多：64 MiB。
const MOST_BYTES: usize = 64 << 20;
/// 一时打不开的，隔这么久再试。
const AGAIN: Duration = Duration::from_secs(60);
/// 满了、清空过以后，隔这么久才再清空一次。
const REST: Duration = Duration::from_secs(300);

pub(super) fn hash_of(value: &(impl Hash + ?Sized)) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// 一个资源库里找过的文件名，按先后排，只增不减。
#[derive(Clone)]
pub(super) struct Looked {
    order: HashMap<u64, usize>,
    /// 散列的低位有没有，几百万个里绝大多数看这一眼就知道没找过。
    maybe: Vec<u64>,
}

impl Default for Looked {
    fn default() -> Self {
        Self {
            order: HashMap::new(),
            maybe: vec![0; Self::BITS / 64],
        }
    }
}

impl Looked {
    const BITS: usize = 1 << 20;

    fn bit(name: u64) -> (usize, u64) {
        let bit = (name % Self::BITS as u64) as usize;
        (bit / 64, 1 << (bit % 64))
    }

    /// 排在第几个，没找过的没有。
    fn place(&self, name: u64) -> Option<usize> {
        let (word, bit) = Self::bit(name);
        let known = self.maybe[word] & bit != 0;
        known.then(|| self.order.get(&name).copied()).flatten()
    }

    fn add(&mut self, name: u64) {
        let (word, bit) = Self::bit(name);
        self.maybe[word] |= bit;
        let next = self.order.len();
        self.order.entry(name).or_insert(next);
    }

    pub(super) fn has(&self, name: &str) -> bool {
        self.place(hash_of(name)).is_some()
    }

    #[cfg(test)]
    pub(super) fn of<const N: usize>(names: [&str; N]) -> Self {
        let mut looked = Self::default();
        names.iter().for_each(|name| looked.add(hash_of(*name)));
        looked
    }

    fn bytes(&self) -> usize {
        size_of_val(&*self.maybe) + table::<(u64, usize)>(self.order.capacity())
    }
}

/// 一个文件里指着找过的名字的引用。
#[derive(Clone)]
pub(in super::super) struct Found {
    /// 各条的编号，写法在一起交回的 [`References`] 里。
    pub(in super::super) references: List,
    /// 有认不出的名字，不知道指着谁。
    pub(in super::super) unsure: bool,
}

/// 一个文件看成了什么样。
#[derive(Clone)]
pub(in super::super) enum Sight {
    /// 看全了。
    Seen(Found),
    /// 这种格式读不出引用，或者文件已经不在了：放在一起的才可能。
    Guess,
    /// 能读的格式，没看全（打不开、太大、记不下）：不知道它用没用着谁，多远都可能。
    Unseen,
    /// 还没轮到。
    Waiting,
}

/// 读一个文件的结果。`again` 是一时打不开，过一会儿再试。
pub(super) enum Outcome {
    Read(Read),
    Gone { again: bool },
    Unseen { again: bool },
}

/// 记着的一个。
struct Kept {
    sight: Sight,
    /// 写到的文件名。太多的、舍掉了的没有。
    names: Option<Box<[u64]>>,
    /// 对找过的前几个名字作数。
    upto: usize,
    /// 一时打不开的，到这时候再试。
    until: Option<Instant>,
}

impl Kept {
    /// 答得出找过的前 `need` 个，不用再读。名字记全了的顺便往后对一遍，没写到的下次不用再对。
    fn answers(&mut self, looked: &Looked, need: usize) -> bool {
        if !matches!(self.sight, Sight::Seen(_)) || self.upto >= need {
            return true;
        }
        if let Some(names) = &self.names {
            let hits = names.iter().filter_map(|name| looked.place(*name));
            let first = hits.filter(|place| *place >= self.upto).min();
            self.upto = first.unwrap_or(looked.order.len()).max(self.upto);
        }
        self.upto >= need
    }

    fn names_bytes(&self) -> usize {
        self.names.as_deref().map_or(0, size_of_val)
    }
}

/// 一个资源库的。
struct Shelf {
    /// 丢掉以后再建的不是同一个，先前的线程认得出。
    serial: u64,
    /// 上一次用是第几次。
    used: u64,
    looked: Arc<Looked>,
    read: HashMap<u64, Kept>,
    pool: Pool,
    /// 名字记全了的有哪些，可能有已经不在了的。
    whole: Vec<u64>,
    /// 各个文件记着的名字一共占多少。
    names: usize,
    /// 满了：为了哪一批（[`Place::batch`]）。这以后不再读，也不再记找过的名字。
    full: Option<u64>,
    /// 上一次满了或者清空是什么时候。
    rested: Option<Instant>,
    /// 测试里单独给它的上限，不跟别的库一起算。
    #[cfg(test)]
    limit: Option<usize>,
}

impl Shelf {
    fn new(serial: u64) -> Self {
        Self {
            serial,
            used: serial,
            looked: Arc::default(),
            read: HashMap::new(),
            pool: Pool::default(),
            whole: Vec::new(),
            names: 0,
            full: None,
            rested: None,
            #[cfg(test)]
            limit: None,
        }
    }

    /// 清空了从头读，先前的线程停下。
    fn restart(&mut self, serial: u64, now: Instant) {
        *self = Self {
            rested: Some(now),
            #[cfg(test)]
            limit: self.limit,
            ..Self::new(serial)
        };
    }

    /// 刚满过、清空过。
    fn rests(&self, now: Instant) -> bool {
        self.rested.is_some_and(|at| now < at + REST)
    }

    fn insert(&mut self, mark: u64, kept: Kept) {
        self.names += kept.names_bytes();
        let whole = kept.names.is_some();
        let old = self.read.insert(mark, kept);
        if whole && old.as_ref().is_none_or(|old| old.names.is_none()) {
            self.whole.push(mark);
        }
        old.into_iter().for_each(|old| self.release(old));
    }

    /// 一个不要了，它的那一份占的让出来。
    fn release(&mut self, old: Kept) {
        self.names -= old.names_bytes();
        if let Sight::Seen(found) = &old.sight {
            self.pool.remove(&found.references);
        }
    }

    /// 只留这几个，别的是改过、不在了的。
    fn retain(&mut self, marks: &HashSet<u64>) {
        let gone = self.read.keys().filter(|mark| !marks.contains(mark));
        for mark in gone.copied().collect::<Vec<_>>() {
            let old = self.read.remove(&mark);
            old.into_iter().for_each(|old| self.release(old));
        }
        self.whole.retain(|mark| marks.contains(mark));
    }

    /// 最后记下的那个只留引用，舍掉名字。没有可舍的返回假。
    fn squeeze(&mut self) -> bool {
        while let Some(mark) = self.whole.pop() {
            let kept = self.read.get_mut(&mark);
            if let Some(names) = kept.and_then(|kept| kept.names.take()) {
                self.names -= size_of_val(&*names);
                return true;
            }
        }
        false
    }

    /// 满了：刚放进来的 `mark` 不留，表格收紧，回到放它以前那么大。
    fn fill(&mut self, mark: Option<u64>, batch: u64, now: Instant) {
        let last = mark.and_then(|mark| self.read.remove(&mark));
        last.into_iter().for_each(|last| self.release(last));
        self.read.shrink_to_fit();
        self.whole.shrink_to_fit();
        self.pool.shrink();
        (self.full, self.rested) = (Some(batch), Some(now));
    }

    fn bytes(&self) -> usize {
        self.pool.bytes()
            + self.names
            + self.looked.bytes()
            + self.whole.capacity() * size_of::<u64>()
            + table::<(u64, Kept)>(self.read.capacity())
    }
}

struct Store {
    shelves: HashMap<String, Shelf>,
    most: usize,
    opened: u64,
}

static STORE: LazyLock<Mutex<Store>> = LazyLock::new(|| Mutex::new(Store::new(MOST_BYTES)));

fn store() -> MutexGuard<'static, Store> {
    STORE.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Store {
    fn new(most: usize) -> Self {
        Self {
            shelves: HashMap::new(),
            most,
            opened: 0,
        }
    }

    /// 要在这个库的 `marks` 这些文件里找 `names`。
    fn open(&mut self, repo_id: &str, mut names: Vec<u64>, marks: &[u64], now: Instant) -> Place {
        names.sort_unstable();
        names.dedup();
        let mut marks = marks.to_vec();
        marks.sort_unstable();
        self.opened += 1;
        let opened = self.opened;
        let mut place = Place {
            repo_id: repo_id.to_string(),
            serial: opened,
            looked: Arc::default(),
            need: usize::MAX,
            batch: hash_of(&(&names, marks)),
            names: names.len(),
        };
        let shelf = self.shelves.entry(place.repo_id.clone());
        let shelf = shelf.or_insert_with(|| Shelf::new(opened));
        shelf.used = opened;
        let changed = shelf.full.is_some_and(|batch| batch != place.batch);
        if changed && !shelf.rests(now) {
            shelf.restart(opened, now);
        }
        loop {
            let Some(shelf) = self.shelves.get_mut(repo_id) else {
                return place;
            };
            let known = |name: &u64| shelf.looked.place(*name).is_some();
            if shelf.full.is_none() && !names.iter().all(known) {
                let looked = Arc::make_mut(&mut shelf.looked);
                names.iter().for_each(|name| looked.add(*name));
            }
            (place.serial, place.looked) = (shelf.serial, shelf.looked.clone());
            let places = names.iter().map(|name| shelf.looked.place(*name));
            // 满了以后才要找的没有记着，哪个文件都答不出。
            place.need = places.fold(0, |need, at| {
                need.max(at.map_or(usize::MAX, |last| last + 1))
            });
            match shelf.full {
                Some(_) => return place,
                None => match self.make_room(&place, None, now) {
                    Keeping::Whole | Keeping::Squeezed => return place,
                    // 清空过了，或者满了，照新的再来。
                    Keeping::Gone | Keeping::Full => {}
                },
            }
        }
    }

    fn shelf(&mut self, place: &Place) -> Option<&mut Shelf> {
        let shelf = self.shelves.get_mut(&place.repo_id);
        shelf.filter(|shelf| shelf.serial == place.serial)
    }

    /// 超出上限了没有。
    fn is_over(&self, place: &Place) -> bool {
        #[cfg(test)]
        if let Some(shelf) = self.shelves.get(&place.repo_id) {
            if let Some(limit) = shelf.limit {
                return shelf.bytes() > limit;
            }
        }
        let _ = place;
        self.shelves.values().map(Shelf::bytes).sum::<usize>() > self.most
    }

    /// 最久没用的别的库整个丢掉。没有别的库时返回假。
    fn drop_oldest(&mut self, place: &Place) -> bool {
        #[cfg(test)]
        if self.shelves[&place.repo_id].limit.is_some() {
            return false;
        }
        let others = self.shelves.iter().filter(|(id, _)| **id != place.repo_id);
        #[cfg(test)]
        let others = others.filter(|(_, one)| one.limit.is_none());
        let oldest = others.min_by_key(|(_, one)| one.used);
        let oldest = oldest.map(|(id, _)| id.clone());
        oldest.is_some_and(|id| self.shelves.remove(&id).is_some())
    }

    /// 超了就腾地方，次序见文件开头。`mark` 是刚放进来的那个。
    fn make_room(&mut self, place: &Place, mark: Option<u64>, now: Instant) -> Keeping {
        let mut keeping = Keeping::Whole;
        while self.is_over(place) {
            if self.drop_oldest(place) {
                continue;
            }
            self.opened += 1;
            let serial = self.opened;
            let Some(shelf) = self.shelf(place) else {
                return Keeping::Gone;
            };
            if shelf.squeeze() {
                keeping = Keeping::Squeezed;
                continue;
            }
            if shelf.looked.order.len() > place.names && !shelf.rests(now) {
                shelf.restart(serial, now);
                return Keeping::Gone;
            }
            shelf.fill(mark, place.batch, now);
            if self.is_over(place) {
                // 光是找过的名字就装不下。
                if let Some(shelf) = self.shelf(place) {
                    let serial = shelf.serial;
                    shelf.restart(serial, now);
                    shelf.full = Some(place.batch);
                }
            }
            return Keeping::Full;
        }
        keeping
    }

    /// 记下一个。
    fn keep(&mut self, place: &Place, mark: u64, outcome: Outcome, now: Instant) -> Keeping {
        let Some(shelf) = self.shelf(place) else {
            return Keeping::Gone;
        };
        if shelf.full.is_some() {
            return Keeping::Full;
        }
        let upto = place.looked.order.len();
        // 别的批次已经照更多的名字读过它了。
        let known = shelf.read.get(&mark);
        if known.is_some_and(|known| matches!(known.sight, Sight::Seen(_)) && known.upto > upto) {
            return Keeping::Whole;
        }
        let until = |again: bool| again.then(|| now + AGAIN);
        let (sight, names, until) = match outcome {
            Outcome::Read(read) => {
                let references = shelf.pool.add(read.references);
                let unsure = read.unsure;
                (Sight::Seen(Found { references, unsure }), read.names, None)
            }
            Outcome::Gone { again } => (Sight::Guess, None, until(again)),
            Outcome::Unseen { again } => (Sight::Unseen, None, until(again)),
        };
        shelf.insert(
            mark,
            Kept {
                sight,
                names,
                upto,
                until,
            },
        );
        self.make_room(place, Some(mark), now)
    }
}

/// 记下以后怎么样了。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Keeping {
    Whole,
    /// 名字记不下，舍了一些。
    Squeezed,
    /// 满了，这个没记下，后面的也不用读了。
    Full,
    /// 整个库已经丢掉、清空了，不用再读。
    Gone,
}

/// 还要读的是第几个。
#[derive(Default)]
pub(super) struct Missing {
    /// 还不知道的。
    pub(super) unread: Vec<usize>,
    /// 先前打不开的，又该试了。
    pub(super) again: Vec<usize>,
}

/// 在一个资源库里找一批名字。
#[derive(Clone)]
pub(super) struct Place {
    repo_id: String,
    serial: u64,
    pub(super) looked: Arc<Looked>,
    /// 这一批都在找过的前几个里。
    need: usize,
    /// 这一批找哪些名字、在哪些文件里找。
    batch: u64,
    /// 这一批有几个名字。
    names: usize,
}

impl Place {
    pub(super) fn open(repo_id: &str, names: &HashSet<String>, marks: &[u64]) -> Self {
        let names = names.iter().map(hash_of).collect();
        store().open(repo_id, names, marks, Instant::now())
    }

    /// 这个库还在看，没有被丢掉。
    pub(super) fn is_open(&self) -> bool {
        store().shelf(self).is_some()
    }

    /// 还要读哪些。整个库已经丢掉了的没有；满了的不用再读。
    pub(super) fn missing(&self, marks: &[u64]) -> Option<Missing> {
        let mut store = store();
        let shelf = store.shelf(self)?;
        Some(shelf.missing(self, marks, Instant::now()))
    }

    /// 各自看成什么样，次序和 `marks` 一样，和里面的编号各是哪一条。文件改过、不在了的这时丢掉。
    pub(super) fn sights(&self, marks: &[u64]) -> (Vec<Sight>, References) {
        match store().shelf(self) {
            Some(shelf) => shelf.sights(self, marks),
            None => (vec![Sight::Waiting; marks.len()], References::default()),
        }
    }

    /// 记下一个。
    pub(super) fn keep(&self, mark: u64, outcome: Outcome) -> Keeping {
        store().keep(self, mark, outcome, Instant::now())
    }
}

impl Shelf {
    fn missing(&mut self, place: &Place, marks: &[u64], now: Instant) -> Missing {
        let mut missing = Missing::default();
        if self.full.is_some() {
            return missing;
        }
        for (at, mark) in marks.iter().enumerate() {
            let Some(kept) = self.read.get_mut(mark) else {
                missing.unread.push(at);
                continue;
            };
            if kept.until.is_some_and(|until| now >= until) {
                missing.again.push(at);
            } else if !kept.answers(&place.looked, place.need) {
                missing.unread.push(at);
            }
        }
        missing
    }

    fn sights(&mut self, place: &Place, marks: &[u64]) -> (Vec<Sight>, References) {
        let unknown = match self.full {
            Some(_) => Sight::Unseen,
            None => Sight::Waiting,
        };
        let mut known = 0;
        let sight = |mark: &u64| {
            let kept = self.read.get(mark);
            known += usize::from(kept.is_some());
            let answers =
                |kept: &&Kept| !matches!(kept.sight, Sight::Seen(_)) || kept.upto >= place.need;
            let kept = kept.filter(answers);
            kept.map_or_else(|| unknown.clone(), |kept| kept.sight.clone())
        };
        let sights = marks.iter().map(sight).collect();
        if self.read.len() > known {
            self.retain(&marks.iter().copied().collect());
        }
        (sights, self.pool.references())
    }
}

/// 不再看这个资源库：记着的丢掉，正在读的停下。
pub(in super::super) fn forget(repo_id: &str) {
    let gone = store().shelves.remove(repo_id);
    // 放开锁以后再慢慢释放。
    drop(gone);
}

/// 单独给这个资源库一个上限。
#[cfg(test)]
pub(in super::super) fn limit(repo_id: &str, bytes: usize) {
    let mut store = store();
    store.open(repo_id, Vec::new(), &[], Instant::now());
    let shelf = store.shelves.get_mut(repo_id).expect("刚打开的");
    shelf.limit = Some(bytes);
}

/// 这个资源库占多少内存。
#[cfg(test)]
pub(in super::super) fn bytes_of(repo_id: &str) -> usize {
    store().shelves.get(repo_id).map_or(0, Shelf::bytes)
}

#[cfg(test)]
mod tests;
