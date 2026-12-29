//! 读过的引用怎么记在内存里：每个文件只留它写到的文件名的散列，完整的引用只留指着找过的那些名字的。
//!
//! 找过哪些名字按先后排着（[`Looked`]），每个文件记着自己对前几个作数。这次要找的都在前面时马上答得出，
//! 两页列表、成批合并各找各的也不会互相顶掉；名字记全了的，新要找的它没写到也不用重读。
//!
//! 几个库总共最多占 [`MOST_BYTES`]。超了先丢最久没用的别的库，再把文件名的散列舍掉，要找新名字时重读这些文件。
//! 指着找过的名字的引用、没看全的状态一直留着，略超一点也不丢：丢了就会说成没有人用。
//! 换资源库时上一个库的整个丢掉（[`forget`]），正在读的线程看到就停。

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::{Alternative, Read, Reference};

/// 几个库一共最多记这么多。
const MOST_BYTES: usize = 64 << 20;
/// 一时打不开的，隔这么久再试。
const AGAIN: Duration = Duration::from_secs(60);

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

    fn bytes(&self) -> usize {
        size_of_val(&*self.maybe) + self.order.capacity() * size_of::<(u64, usize)>()
    }
}

/// 一个文件里指着找过的名字的引用。
#[derive(Clone)]
pub(in super::super) struct Found {
    pub(in super::super) references: Arc<[Reference]>,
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
    /// 能读的格式，没看全（打不开、太大）：不知道它用没用着谁，多远都可能。
    Unseen,
    /// 还没轮到。
    Waiting,
}

/// 记着的一个。
struct Kept {
    sight: Sight,
    /// 写到的文件名。舍掉了的没有。
    names: Option<Box<[u64]>>,
    /// 对找过的前几个名字作数。
    upto: usize,
    /// 一时打不开的，到这时候再试。
    until: Option<Instant>,
}

impl Kept {
    fn of(read: Read, looked: &Looked) -> Self {
        let until = read.closed.then(|| Instant::now() + AGAIN);
        Self {
            sight: read.sight,
            names: Some(read.names.into()),
            upto: looked.order.len(),
            until,
        }
    }

    /// 答得出找过的前 `need` 个，不用再读。名字记全了的顺便往后对一遍，没写到的下次不用再对。
    fn answers(&mut self, looked: &Looked, need: usize, now: Instant) -> bool {
        if !matches!(self.sight, Sight::Seen(_)) {
            return self.until.is_none_or(|until| now < until);
        }
        if self.upto >= need {
            return true;
        }
        if let Some(names) = &self.names {
            let hits = names.iter().filter_map(|name| looked.place(*name));
            let first = hits.filter(|place| *place >= self.upto).min();
            self.upto = first.unwrap_or(looked.order.len());
        }
        self.upto >= need
    }

    /// 大概占多少内存。
    fn bytes(&self) -> usize {
        let references = match &self.sight {
            Sight::Seen(found) => &found.references[..],
            _ => &[],
        };
        let references = references.iter().map(|reference| {
            let one = |one: &Alternative| {
                let names = one
                    .names
                    .iter()
                    .map(|name| size_of::<String>() + name.len());
                size_of_val(one) + one.written.text().len() + names.sum::<usize>()
            };
            size_of::<Reference>() + reference.iter().map(one).sum::<usize>()
        });
        size_of::<(u64, Self)>()
            + self.names.as_deref().map_or(0, size_of_val)
            + references.sum::<usize>()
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
    /// 名字记全了的有哪些，可能有已经不在了的。
    whole: Vec<u64>,
    /// `read` 占多少。
    bytes: usize,
    /// 测试里单独给它的上限，不跟别的库一起算。
    #[cfg(test)]
    limit: Option<usize>,
}

impl Shelf {
    /// 最后记下的那个只留引用，舍掉名字。没有可舍的返回假。
    fn squeeze(&mut self) -> bool {
        while let Some(mark) = self.whole.pop() {
            let Some(kept) = self.read.get_mut(&mark) else {
                continue;
            };
            let before = kept.bytes();
            if kept.names.take().is_some() {
                self.bytes -= before - kept.bytes();
                return true;
            }
        }
        false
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

    /// 要在这个库里找 `names`。
    fn open<'a>(&mut self, repo_id: &str, names: impl Iterator<Item = &'a String>) -> Place {
        self.opened += 1;
        let opened = self.opened;
        let shelf = self.shelves.entry(repo_id.to_string());
        let shelf = shelf.or_insert_with(|| Shelf {
            serial: opened,
            used: opened,
            looked: Arc::default(),
            read: HashMap::new(),
            whole: Vec::new(),
            bytes: 0,
            #[cfg(test)]
            limit: None,
        });
        shelf.used = opened;
        let names: Vec<_> = names.map(hash_of).collect();
        let known = |name: &u64| shelf.looked.place(*name).is_some();
        if !names.iter().all(known) {
            let looked = Arc::make_mut(&mut shelf.looked);
            names.iter().for_each(|name| looked.add(*name));
        }
        let places = names.iter().filter_map(|name| shelf.looked.place(*name));
        Place {
            repo_id: repo_id.to_string(),
            serial: shelf.serial,
            need: places.max().map_or(0, |last| last + 1),
            looked: shelf.looked.clone(),
        }
    }

    fn shelf(&mut self, place: &Place) -> Option<&mut Shelf> {
        let shelf = self.shelves.get_mut(&place.repo_id);
        shelf.filter(|shelf| shelf.serial == place.serial)
    }

    /// 超出上限了没有。
    fn is_over(&self, place: &Place) -> bool {
        #[cfg(test)]
        if let Some(limit) = self.shelves.get(&place.repo_id).and_then(|one| one.limit) {
            return self.shelves[&place.repo_id].bytes > limit;
        }
        let _ = place;
        let bytes = self.shelves.values();
        bytes
            .map(|one| one.bytes + one.looked.bytes())
            .sum::<usize>()
            > self.most
    }

    /// 最久没用的别的库整个丢掉。没有别的库时返回假。
    fn drop_oldest(&mut self, place: &Place) -> bool {
        #[cfg(test)]
        if self.shelves[&place.repo_id].limit.is_some() {
            return false;
        }
        let others = self.shelves.iter().filter(|(id, _)| **id != place.repo_id);
        let oldest = others.min_by_key(|(_, one)| one.used);
        let oldest = oldest.map(|(id, _)| id.clone());
        oldest.is_some_and(|id| self.shelves.remove(&id).is_some())
    }

    /// 记下一个，超了就腾地方。
    fn keep(&mut self, place: &Place, mark: u64, read: Read) -> Keeping {
        let Some(shelf) = self.shelf(place) else {
            return Keeping::Gone;
        };
        let kept = Kept::of(read, &place.looked);
        shelf.bytes += kept.bytes();
        if let Some(old) = shelf.read.insert(mark, kept) {
            shelf.bytes -= old.bytes();
        }
        shelf.whole.push(mark);
        let mut keeping = Keeping::Whole;
        while self.is_over(place) {
            if self.drop_oldest(place) {
                continue;
            }
            if !self.shelf(place).is_some_and(Shelf::squeeze) {
                break;
            }
            keeping = Keeping::Squeezed;
        }
        keeping
    }
}

/// 记下以后怎么样了。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Keeping {
    Whole,
    /// 名字记不下，舍了一些。
    Squeezed,
    /// 整个库已经丢掉了，不用再读。
    Gone,
}

/// 在一个资源库里找一批名字。
#[derive(Clone)]
pub(super) struct Place {
    repo_id: String,
    serial: u64,
    pub(super) looked: Arc<Looked>,
    /// 这一批都在找过的前几个里。
    need: usize,
}

impl Place {
    pub(super) fn open(repo_id: &str, names: &HashSet<String>) -> Self {
        store().open(repo_id, names.iter())
    }

    /// 还要读的是第几个。整个库已经丢掉了的没有。
    pub(super) fn missing(&self, marks: &[u64]) -> Option<Vec<usize>> {
        let mut store = store();
        let (now, shelf) = (Instant::now(), store.shelf(self)?);
        let mut missing = Vec::new();
        for (at, mark) in marks.iter().enumerate() {
            let kept = shelf.read.get_mut(mark);
            if !kept.is_some_and(|kept| kept.answers(&self.looked, self.need, now)) {
                missing.push(at);
            }
        }
        Some(missing)
    }

    /// 各自看成什么样，次序和 `marks` 一样。文件改过、不在了的这时丢掉。
    pub(super) fn sights(&self, marks: &[u64]) -> Vec<Sight> {
        let mut store = store();
        let Some(shelf) = store.shelf(self) else {
            return vec![Sight::Waiting; marks.len()];
        };
        let known = marks.iter().map(|mark| match shelf.read.get(mark) {
            Some(kept) if kept.upto >= self.need => kept.sight.clone(),
            Some(kept) if !matches!(kept.sight, Sight::Seen(_)) => kept.sight.clone(),
            _ => Sight::Waiting,
        });
        let known = known.collect();
        if shelf.read.len() > marks.len() {
            let used: HashSet<_> = marks.iter().collect();
            shelf.read.retain(|mark, _| used.contains(mark));
            shelf.whole.retain(|mark| used.contains(mark));
            shelf.bytes = shelf.read.values().map(Kept::bytes).sum();
        }
        known
    }

    /// 记下一个。
    pub(super) fn keep(&self, mark: u64, read: Read) -> Keeping {
        store().keep(self, mark, read)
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
    store.open(repo_id, [].iter());
    let shelf = store.shelves.get_mut(repo_id).expect("刚打开的");
    shelf.limit = Some(bytes);
}

/// 这个资源库占多少内存。
#[cfg(test)]
pub(in super::super) fn bytes_of(repo_id: &str) -> usize {
    let store = store();
    store.shelves.get(repo_id).map_or(0, |shelf| shelf.bytes)
}

#[cfg(test)]
mod tests {
    use super::super::{sift, Reading, Sifted};
    use super::*;

    fn read(text: &str, place: &Place) -> Read {
        let mut sifted = Sifted::default();
        sift(text, &Reading::Page, true, &place.looked, &mut sifted);
        sifted.into()
    }

    fn open(store: &mut Store, repo_id: &str, names: &[&str]) -> Place {
        let names: Vec<_> = names.iter().map(|name| name.to_string()).collect();
        store.open(repo_id, names.iter())
    }

    /// 记下的那个对这一批答不答得出，说得出几条。
    fn answer(store: &mut Store, place: &Place, mark: u64) -> Option<usize> {
        let kept = store.shelf(place)?.read.get_mut(&mark)?;
        let known = kept.answers(&place.looked, place.need, Instant::now());
        match &kept.sight {
            Sight::Seen(found) if known => Some(found.references.len()),
            _ => None,
        }
    }

    fn page() -> String {
        (0..50).map(|at| format!("<img src='{at}.png'>")).collect()
    }

    /// 名字记全了的，换一批没写到的不用重读；写到了的才重读，先前找的接着留。
    #[test]
    fn whole_names_answer_for_what_they_do_not_name() {
        let store = &mut Store::new(usize::MAX);
        let one = open(store, "甲", &["1.png"]);
        assert_eq!(store.keep(&one, 7, read(&page(), &one)), Keeping::Whole);
        assert_eq!(answer(store, &one, 7), Some(1));
        let other = open(store, "甲", &["没写到.png"]);
        assert_eq!(answer(store, &other, 7), Some(1));
        let two = open(store, "甲", &["2.png", "没写到.png"]);
        assert_eq!(answer(store, &two, 7), None, "写到了，要重读");
        store.keep(&two, 7, read(&page(), &two));
        assert_eq!(answer(store, &two, 7), Some(2));
        assert_eq!(answer(store, &one, 7), Some(2), "先前的接着留");
    }

    /// 满了先舍名字，引用一条不丢；几批名字轮着找，各重读一次以后都答得出。
    #[test]
    fn a_full_store_drops_names_but_never_references() {
        let store = &mut Store::new(0);
        let one = open(store, "甲", &["1.png"]);
        for mark in 0..3 {
            assert_eq!(
                store.keep(&one, mark, read(&page(), &one)),
                Keeping::Squeezed
            );
        }
        let shelf = store.shelf(&one).expect("在");
        assert!(shelf.read.values().all(|kept| kept.names.is_none()));
        assert!((0..3).all(|mark| answer(store, &one, mark) == Some(1)));
        let two = open(store, "甲", &["2.png", "3.png"]);
        assert_eq!(answer(store, &two, 0), None);
        store.keep(&two, 0, read(&page(), &two));
        for place in [&one, &two, &one] {
            assert_eq!(answer(store, place, 0), Some(3));
        }
        let fewer = open(store, "甲", &["3.png"]);
        assert_eq!(answer(store, &fewer, 0), Some(3), "只是少找几个");
    }

    /// 满了先丢最久没用的别的库，正在看的这个名字还记得全。
    #[test]
    fn the_library_used_longest_ago_goes_first() {
        let store = &mut Store::new(usize::MAX);
        let places = ["甲", "乙", "丙"].map(|repo| open(store, repo, &["1.png"]));
        for place in &places {
            store.keep(place, 1, read(&page(), place));
        }
        open(store, "甲", &[]);
        let bytes = store
            .shelves
            .values()
            .map(|one| one.bytes + one.looked.bytes());
        store.most = bytes.sum();
        let third = &places[2];
        assert_eq!(store.keep(third, 2, read(&page(), third)), Keeping::Whole);
        assert!(store.shelves.contains_key("甲") && !store.shelves.contains_key("乙"));
        let late = store.keep(&places[1], 2, read(&page(), &places[1]));
        assert_eq!(late, Keeping::Gone, "丢掉了的不再读");
    }

    /// 没看全的不算看全了，过一会儿再试。
    #[test]
    fn an_unseen_file_stays_unseen() {
        let store = &mut Store::new(0);
        let place = open(store, "甲", &["1.png"]);
        store.keep(&place, 1, Read::without(Sight::Unseen, true));
        let kept = store.shelf(&place).and_then(|shelf| shelf.read.get_mut(&1));
        let kept = kept.expect("记着");
        assert!(matches!(kept.sight, Sight::Unseen));
        let now = Instant::now();
        assert!(kept.answers(&place.looked, place.need, now), "不一直读");
        assert!(!kept.answers(&place.looked, place.need, now + AGAIN));
    }
}
