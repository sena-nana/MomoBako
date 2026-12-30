//! 记着的怎么答、怎么腾地方：上限是硬的，满了说没看全，不说没有人用，也不会一直重读。

use super::super::scan::read_page;
use super::*;

const PAGES: u64 = 40;

fn open(store: &mut Store, repo_id: &str, names: &[&str], now: Instant) -> Place {
    let marks: Vec<_> = (0..PAGES).collect();
    let names = names.iter().map(|name| hash_of(*name)).collect();
    store.open(repo_id, names, &marks, now)
}

/// 记下一个写着这几张图的网页。
fn keep(store: &mut Store, place: &Place, mark: u64, page: &str, now: Instant) -> Keeping {
    let read = read_page(page, &place.looked);
    store.keep(place, mark, Outcome::Read(read), now)
}

/// 记下的那个对这一批答不答得出，说得出几条。
fn answer(store: &mut Store, place: &Place, mark: u64) -> Option<usize> {
    let kept = store.shelf(place)?.read.get_mut(&mark)?;
    let known = kept.answers(&place.looked, place.need);
    match &kept.sight {
        Sight::Seen(found) if known => Some(found.references.ids().count()),
        _ => None,
    }
}

fn page() -> String {
    (0..50).map(|at| format!("<img src='{at}.png'>")).collect()
}

/// 名字记全了的，换一批没写到的不用重读；写到了的才重读，先前找的接着留。
#[test]
fn whole_names_answer_for_what_they_do_not_name() {
    let (store, now) = (&mut Store::new(usize::MAX), Instant::now());
    let one = open(store, "甲", &["1.png"], now);
    assert_eq!(keep(store, &one, 7, &page(), now), Keeping::Whole);
    assert_eq!(answer(store, &one, 7), Some(1));
    let other = open(store, "甲", &["没写到.png"], now);
    assert_eq!(answer(store, &other, 7), Some(1));
    let two = open(store, "甲", &["2.png", "没写到.png"], now);
    assert_eq!(answer(store, &two, 7), None, "写到了，要重读");
    keep(store, &two, 7, &page(), now);
    assert_eq!(answer(store, &two, 7), Some(2));
    assert_eq!(answer(store, &one, 7), Some(2), "先前的接着留");
    keep(store, &one, 7, &page(), now);
    assert_eq!(answer(store, &two, 7), Some(2), "晚到的旧批次不顶掉新的");
}

/// 先舍名字，引用还在：几批名字轮着找，各重读一次以后都答得出。
#[test]
fn names_go_before_references() {
    let (store, now) = (&mut Store::new(usize::MAX), Instant::now());
    let one = open(store, "甲", &["1.png"], now);
    let text: String = (0..500).map(|at| format!("<img src='{at}.png'>")).collect();
    for mark in 0..3 {
        keep(store, &one, mark, &text, now);
    }
    store.most = store.shelves["甲"].bytes() - 1;
    assert_eq!(keep(store, &one, 3, &text, now), Keeping::Squeezed);
    let shelf = store.shelf(&one).expect("在");
    assert!(shelf.read.values().any(|kept| kept.names.is_none()));
    assert!((0..4).all(|mark| answer(store, &one, mark) == Some(1)));
    let two = open(store, "甲", &["2.png", "3.png"], now);
    assert_eq!(answer(store, &two, 3), None);
    keep(store, &two, 3, &text, now);
    for place in [&one, &two, &one] {
        assert_eq!(answer(store, place, 3), Some(3));
    }
    let fewer = open(store, "甲", &["3.png"], now);
    assert_eq!(answer(store, &fewer, 3), Some(3), "只是少找几个");
}

/// 每页都写着各不相同、都要找的：到上限为止，任何时候都不超。没记下的算没看全，不再读；要找的变了，歇够了才重来。
#[test]
fn a_full_store_says_so_and_rests() {
    const MOST: usize = 256 << 10;
    let (store, now) = (&mut Store::new(MOST), Instant::now());
    let marks: Vec<_> = (0..PAGES).collect();
    let text = |mark: u64| -> String {
        let links = (0..200).map(|at| format!("<img src='{}/{mark}-{at}/1.png'>", "夹".repeat(20)));
        links.collect()
    };
    let place = open(store, "甲", &["1.png"], now);
    let mut kept = 0;
    loop {
        let keeping = keep(store, &place, kept, &text(kept), now);
        assert!(store.shelves["甲"].bytes() <= MOST);
        if keeping == Keeping::Full {
            break;
        }
        kept += 1;
    }
    assert!((2..PAGES - 1).contains(&kept), "记下 {kept} 个");
    assert_eq!(
        keep(store, &place, 39, "", now),
        Keeping::Full,
        "满了就不再记"
    );
    let settled = |store: &mut Store, place: &Place, now| {
        let shelf = store.shelf(place).expect("在");
        let missing = shelf.missing(place, &marks, now);
        missing.unread.is_empty() && missing.again.is_empty()
    };
    let unseen = |store: &mut Store, place: &Place| {
        let shelf = store.shelf(place).expect("在");
        let (sights, _) = shelf.sights(place, &marks);
        let unseen = sights.iter().filter(|one| matches!(one, Sight::Unseen));
        unseen.count() as u64
    };
    assert!(settled(store, &place, now + 2 * REST), "没有变就不再试");
    assert_eq!(unseen(store, &place), PAGES - kept);

    // 换一批名字：刚满，先照实说都没看全；歇够了清空重来。
    let other = open(store, "甲", &["2.png"], now + REST / 2);
    assert!(settled(store, &other, now + REST / 2));
    assert_eq!(unseen(store, &other), PAGES);
    let again = open(store, "甲", &["1.png"], now + 2 * REST);
    assert!(settled(store, &again, now + 2 * REST), "同一批还是不试");
    let other = open(store, "甲", &["2.png"], now + 2 * REST);
    assert!(!settled(store, &other, now + 2 * REST));
    assert_eq!(
        keep(store, &place, 0, "", now),
        Keeping::Gone,
        "先前的线程停下"
    );
}

/// 先前找的别的名字占着地方时，清空了只读这一批，装得下就看得全。
#[test]
fn what_was_looked_for_before_makes_way() {
    let (store, now) = (&mut Store::new(380 << 10), Instant::now());
    let text = |name: &str| -> String {
        let links = (0..200).map(|at| format!("<img src='{}/{at}/{name}'>", "夹".repeat(200)));
        links.collect()
    };
    let both = [text("1.png"), text("2.png")].concat();
    let first = open(store, "甲", &["1.png"], now);
    assert_ne!(keep(store, &first, 0, &both, now), Keeping::Full);
    let second = open(store, "甲", &["2.png"], now);
    assert_eq!(keep(store, &second, 0, &both, now), Keeping::Gone);
    let second = open(store, "甲", &["2.png"], now);
    assert_ne!(keep(store, &second, 0, &both, now), Keeping::Full);
    assert_eq!(answer(store, &second, 0), Some(200));
    // 马上又要找先前的：不来回清空。
    let first = open(store, "甲", &["1.png"], now);
    assert_eq!(keep(store, &first, 0, &both, now), Keeping::Full);
}

/// 光是要找的名字就装不下时也不超。
#[test]
fn too_many_names_to_look_for_are_not_kept() {
    let most = Looked::default().bytes() + 4_096;
    let (store, now) = (&mut Store::new(most), Instant::now());
    let place = store.open("甲", (0..100_000).collect(), &[1], now);
    assert!(store.shelves["甲"].bytes() <= most);
    let shelf = store.shelf(&place).expect("在");
    assert!(shelf.missing(&place, &[1], now).unread.is_empty());
    let (sights, _) = shelf.sights(&place, &[1]);
    assert!(matches!(sights[..], [Sight::Unseen]));
}

/// 满了先丢最久没用的别的库，正在看的这个名字还记得全。
#[test]
fn the_library_used_longest_ago_goes_first() {
    let (store, now) = (&mut Store::new(usize::MAX), Instant::now());
    let places = ["甲", "乙", "丙"].map(|repo| open(store, repo, &["1.png"], now));
    for place in &places {
        keep(store, place, 1, &page(), now);
    }
    open(store, "甲", &[], now);
    store.most = store.shelves.values().map(Shelf::bytes).sum();
    let third = &places[2];
    let text: String = (0..500).map(|at| format!("<img src='{at}.png'>")).collect();
    assert_eq!(keep(store, third, 2, &text, now), Keeping::Whole);
    assert!(store.shelves.contains_key("甲") && !store.shelves.contains_key("乙"));
    let late = keep(store, &places[1], 2, &page(), now);
    assert_eq!(late, Keeping::Gone, "丢掉了的不再读");
}

/// 改过的、不在了的让出地方。
#[test]
fn files_that_are_gone_make_room() {
    let (store, now) = (&mut Store::new(usize::MAX), Instant::now());
    let place = open(store, "甲", &["1.png"], now);
    let before = store.shelves["甲"].names;
    keep(store, &place, 1, &page(), now);
    keep(store, &place, 2, "<img src='一/1.png'>", now);
    let shelf = store.shelf(&place).expect("在");
    shelf.sights(&place, &[2, 3]);
    assert_eq!((shelf.read.len(), shelf.whole.len()), (1, 1));
    shelf.sights(&place, &[3]);
    assert_eq!((shelf.read.len(), shelf.names), (0, before));
    shelf.pool.shrink();
    assert_eq!(shelf.pool.bytes(), 0);
}

/// 打不开的过一会儿再试，这期间照样算没看全，不说还没读完。
#[test]
fn an_unseen_file_is_tried_again_quietly() {
    let (store, now) = (&mut Store::new(usize::MAX), Instant::now());
    let place = open(store, "甲", &["1.png"], now);
    store.keep(&place, 1, Outcome::Unseen { again: true }, now);
    store.keep(&place, 2, Outcome::Unseen { again: false }, now);
    let shelf = store.shelf(&place).expect("在");
    for (later, again) in [(now, vec![]), (now + AGAIN, vec![0])] {
        let missing = shelf.missing(&place, &[1, 2], later);
        assert_eq!((missing.unread, missing.again), (vec![], again));
        let (sights, _) = shelf.sights(&place, &[1, 2]);
        assert!(sights.iter().all(|one| matches!(one, Sight::Unseen)));
    }
}
