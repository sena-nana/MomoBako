//! 大文件、大网站：断在哪里都不漏，占的内存有硬上限，看不全的照实说，不会一直在看。

use super::library_tests::Shelf;

use super::merge_tests::group;
use super::*;
use crate::services::repository::background;
use std::time::Instant;

fn listed(shelf: &Shelf) -> SameFiles {
    for _ in 0..200 {
        let same = shelf.state.list_same(&shelf.repo_id).expect("一样的");
        if !same.reading {
            return same;
        }
    }
    panic!("一直说还在看");
}

/// 每份用着它的是谁，按路径排。没有的不列。
fn users(same: &SameFiles) -> Vec<(&str, &str)> {
    let copies = same.groups.iter().flat_map(|group| &group.copies);
    let mut found: Vec<_> = copies
        .filter_map(|copy| {
            let part_of = copy.picture.part_of.as_ref()?;
            Some((copy.picture.path.as_str(), part_of.name.as_str()))
        })
        .collect();
    found.sort_unstable();
    found
}

/// 样式里塞着九兆的字体，后面没引号的 `url(…)` 和没引号的 `src` 照样算用着。
#[test]
fn a_page_with_a_large_font_inside_is_read_to_the_end() {
    let page = format!(
        "<style>@font-face{{src:url(data:font/woff2;base64,{})}} \
         .a{{background:url(../很/深/的/地方/a.png)}}</style><img src=../很/深/的/地方/b.png>",
        "A".repeat(9 << 20)
    );
    let shelf = Shelf::new(
        "bounds-font",
        &[
            ("站/大.html", &page),
            ("很/深/的/地方/a.png", "一"),
            ("别处/也/很/远/a.png", "一"),
            ("很/深/的/地方/b.png", "二"),
            ("别处/也/很/远/b.png", "二"),
        ],
    );
    assert_eq!(
        users(&listed(&shelf)),
        [
            ("很/深/的/地方/a.png", "大.html"),
            ("很/深/的/地方/b.png", "大.html"),
        ]
    );
}

/// 一个网站存了两份，页页互相链接。
fn two_sites(label: &str, pages: usize) -> Shelf {
    let page = |own: usize| {
        let others = (0..pages).filter(|at| *at != own);
        let links = others.map(|at| format!("<a href='page-{at:04}.html'>{at}</a>"));
        links.chain([format!("第 {own} 页")]).collect::<String>()
    };
    let texts: Vec<_> = (0..pages).map(page).collect();
    let files: Vec<_> = ["甲站", "乙站"]
        .iter()
        .flat_map(|site| {
            let texts = texts.iter().enumerate();
            texts.map(move |(at, text)| (format!("{site}/page-{at:04}.html"), text.as_str()))
        })
        .collect();
    let files: Vec<_> = files
        .iter()
        .map(|(path, text)| (path.as_str(), *text))
        .collect();
    Shelf::new(label, &files)
}

/// 每一页都是要找的，也压在上限里，还说得出谁用着。
#[test]
fn a_site_kept_twice_stays_within_the_limit() {
    let shelf = two_sites("bounds-sites", 300);
    references::limit(&shelf.repo_id, 1 << 20);
    let same = listed(&shelf);
    let bytes = references::kept_bytes(&shelf.repo_id);
    assert!(bytes <= 1 << 20, "占 {bytes} 字节");
    assert_eq!((same.groups.len(), users(&same).len()), (300, 600));
}

/// 正在读一个大文件时换了资源库，读完手上这一段就停，不等整个读完。
#[test]
fn turning_to_another_library_stops_within_a_file() {
    let page = " ".repeat(200 << 20);
    let files = [
        ("站/大.html", page.as_str()),
        ("一.png", "一"),
        ("二.png", "一"),
    ];
    let shelf = Shelf::new("bounds-stop", &files);
    let repo = shelf.state.load_repository_record(&shelf.repo_id);
    let (repo, connection) = (repo.expect("资源库"), shelf.open());
    let readers = [references::Reader {
        asset_id: shelf.id("站/大.html"),
        path: "站/大.html".into(),
        reading: references::Reading::Page,
    }];
    let names = ["一.png".to_string()].into();
    let wait = Duration::from_millis(1);
    let read = references::read_all(&repo, &connection, &readers, &names, wait).expect("读");
    assert!(!read.complete);
    let database = PathBuf::from(connection.path().expect("库文件"));
    let is_reading = || background::is_running(&database, references::JOB);
    let began = Instant::now();
    while is_reading() && began.elapsed() < Duration::from_secs(1) {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(is_reading(), "这么大的一秒读不完");
    references::forget(&shelf.repo_id);
    let began = Instant::now();
    while is_reading() {
        std::thread::sleep(Duration::from_millis(5));
    }
    println!("过了 {:?} 停下", began.elapsed());
    assert!(began.elapsed() < Duration::from_secs(3));
}

/// 真的装不下时：没记下的那些页算没看全，不全部并，也不说没有人用；不一直读，看着一组定的照做。
#[test]
fn a_site_too_large_to_remember_is_said_to_be_unseen() {
    const LIMIT: usize = 200 << 10;
    let shelf = two_sites("bounds-full", 300);
    references::limit(&shelf.repo_id, LIMIT);
    let same = listed(&shelf);
    let bytes = references::kept_bytes(&shelf.repo_id);
    assert!(bytes <= LIMIT, "占 {bytes} 字节");
    let unseen = same.unseen.expect("没看全").count;
    assert!((1..600).contains(&unseen), "{unseen} 个没看全");
    assert_eq!((same.groups.len(), same.freeable), (300, 0));
    let again = shelf.state.list_same(&shelf.repo_id).expect("一样的");
    assert!(!again.reading, "没有变就不再读");
    assert_eq!(again.unseen.map(|files| files.count), Some(unseen));

    let pages = [0, 1].map(|at| format!("page-{at:04}.html"));
    let groups =
        pages.map(|page| group(&shelf, &format!("甲站/{page}"), &[&format!("乙站/{page}")]));
    let ask = |groups| {
        let request = DuplicateMergeRequest {
            repo_id: shelf.repo_id.clone(),
            groups,
            even_if_needed: false,
        };
        let merging = shelf
            .state
            .merge_duplicates(request, &Alone, &NeverCancelled, &|_| {});
        merging.map(|response| response.merged)
    };
    let refused = ask(groups.to_vec()).expect_err("没看全");
    assert!(refused.contains("要逐组定"), "{refused}");
    assert_eq!(ask(groups[..1].to_vec()), Ok(1));
}

/// 两份各一千页、页页互相链接要多久、占多少。
#[test]
#[ignore = "只在量快慢时跑"]
fn how_long_two_linked_sites_take() {
    let shelf = two_sites("bounds-scale", 1_000);
    for turn in 0..3 {
        let began = Instant::now();
        let same = listed(&shelf);
        println!(
            "第 {turn} 次看完 {:?}，{} 组，{} 份有人用着，占 {} 字节",
            began.elapsed(),
            same.groups.len(),
            users(&same).len(),
            references::kept_bytes(&shelf.repo_id)
        );
        assert_eq!((users(&same).len(), &same.unseen), (2_000, &None));
    }
}
