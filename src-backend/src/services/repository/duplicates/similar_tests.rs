//! 在真的资源库里找看着像的：后台看图、内容变了重看、定过的不再出现。

use std::time::Instant;

use super::super::test_support::*;
use super::library_tests::Shelf;
use super::merge_tests::metadata;
use super::*;
use image::{imageops, DynamicImage, Rgb, RgbImage};
use serde_json::json;

/// 画一张有内容的图，`seed` 不同的互不相干。
fn picture(seed: u32, width: u32, height: u32) -> DynamicImage {
    let shapes: Vec<_> = (0..9u32)
        .map(|at| {
            let roll = |salt: u32| {
                let mixed =
                    (seed * 7919 + at * 104_729 + salt * 1_299_709).wrapping_mul(2_654_435_761);
                f64::from(mixed >> 16) / 65_536.0
            };
            let color = [1, 2, 3].map(|salt| (roll(salt) * 255.0) as u8);
            (roll(4), roll(5), 0.08 + roll(6) * 0.3, Rgb(color))
        })
        .collect();
    let paint = |x: u32, y: u32| {
        let (x, y) = (
            f64::from(x) / f64::from(width),
            f64::from(y) / f64::from(height),
        );
        let hit = |(left, top, size, _): &&(f64, f64, f64, Rgb<u8>)| {
            (x - left).abs() < *size && (y - top).abs() < *size
        };
        shapes
            .iter()
            .rev()
            .find(hit)
            .map_or(Rgb([(x * 200.0) as u8, 120, 90]), |shape| shape.3)
    };
    DynamicImage::ImageRgb8(RgbImage::from_fn(width, height, paint))
}

fn save(shelf: &Shelf, path: &str, image: &DynamicImage) {
    let path = shelf.repo_root.join(path);
    fs::create_dir_all(path.parent().expect("上一层")).expect("建文件夹");
    image.to_rgb8().save(path).expect("存图");
}

/// 等后台都看过再交回来。
fn similar(shelf: &Shelf, closeness: Closeness) -> SimilarPictures {
    let until = Instant::now() + Duration::from_secs(60);
    loop {
        let request = SimilarRequest {
            repo_id: shelf.repo_id.clone(),
            closeness,
        };
        let found = shelf.state.list_similar(request).expect("找看着像的");
        if found.pending == 0 || Instant::now() > until {
            assert_eq!(found.pending, 0, "后台没有看完");
            return found;
        }
        thread::sleep(Duration::from_millis(30));
    }
}

/// 等后台把看着像的分好、数得出组数再交回来。
fn counted(shelf: &Shelf) -> SameFiles {
    let until = Instant::now() + Duration::from_secs(60);
    loop {
        let same = shelf.state.list_same(&shelf.repo_id).expect("一样的");
        if same.similar_count.is_some() {
            return same;
        }
        assert!(Instant::now() < until, "后台没有分好");
        thread::sleep(Duration::from_millis(30));
    }
}

fn paths(found: &SimilarPictures) -> Vec<Vec<&str>> {
    found
        .groups
        .iter()
        .map(|group| {
            let members = group.members.iter();
            members.map(|member| member.path.as_str()).collect()
        })
        .collect()
}

/// 列出来时的内容，动它们时原样交回。
fn seen(members: &[DuplicatePicture]) -> BTreeMap<String, String> {
    let mark = |member: &DuplicatePicture| (member.asset_id.clone(), member.content_key.clone());
    members.iter().map(mark).collect()
}

/// 一件素材和它现在的内容。
fn listed(shelf: &Shelf, path: &str) -> (String, String) {
    let library = library_of(&shelf.state, &shelf.repo_id);
    let id = shelf.id(path);
    let content = dismissed::content_of(&shelf.open(), &library, &id).expect("内容");
    (id, content)
}

/// 它在哪个手动组里，没有时是空的。
fn group_of(shelf: &Shelf, path: &str) -> serde_json::Value {
    let mut known = metadata(shelf, path);
    known.remove("manualGroup").unwrap_or_default()
}

/// 同一张图的大小两张、加一张不相干的、一份原样的复制、一部视频。
fn album(label: &str) -> Shelf {
    let shelf = Shelf::new(label, &[("片/海报.mp4", "不是图")]);
    let big = picture(1, 600, 800);
    save(&shelf, "海报.png", &big);
    let small = big.resize_exact(150, 200, imageops::FilterType::Triangle);
    save(&shelf, "下载/海报 (1).jpg", &small);
    save(&shelf, "别的.png", &picture(2, 600, 800));
    save(&shelf, "纯色.png", &DynamicImage::new_rgb8(300, 300));
    fs::copy(
        shelf.repo_root.join("海报.png"),
        shelf.repo_root.join("下载/一样的海报.png"),
    )
    .expect("复制");
    shelf.sync();
    shelf
}

/// 大的排第一；内容一样的不重复列；不是图的、一片纯色的不算漏看。
#[test]
fn a_smaller_version_is_listed_after_the_larger_one() {
    let shelf = album("similar-list");
    for path in ["海报.png", "下载/一样的海报.png"] {
        shelf.describe(path, "addedToLibraryAt", json!("2026-01-01T00:00:00Z"));
        shelf.describe(path, "shotAt", json!("2026-01-01T00:00:00Z"));
    }
    shelf.describe("下载/海报 (1).jpg", "shotAt", json!("2026-01-01T00:00:02Z"));
    let found = similar(&shelf, Closeness::Very);
    assert_eq!(found.total, 5);
    assert_eq!(paths(&found), [["海报.png", "下载/海报 (1).jpg"]]);
    let facts = &found.groups[0].facts;
    assert!(!facts.same_format);
    assert_eq!(facts.seconds_apart, Some(2));
    let sized = found.groups[0].members[0].width.is_some();
    assert_eq!(facts.same_pixels, sized.then_some(false));
    assert_eq!(facts.same_ratio, sized.then_some(true));
    let same = counted(&shelf);
    assert_eq!((same.groups.len(), same.similar_count), (1, Some(1)));
    assert_eq!(same.similar_pending, 0);
}

/// 换过内容的重新看，旧的结果不再算数；换过封面的不拿封面比。
#[test]
fn a_changed_picture_is_looked_at_again() {
    let shelf = album("similar-changed");
    assert_eq!(similar(&shelf, Closeness::Very).groups.len(), 1);
    save(&shelf, "下载/海报 (1).jpg", &picture(3, 150, 200));
    shelf.sync();
    assert_eq!(similar(&shelf, Closeness::Somewhat).groups.len(), 0);

    let library = library_of(&shelf.state, &shelf.repo_id);
    shelf
        .open()
        .execute(
            "INSERT INTO entry_thumbnails VALUES (?1, '别的.png', 'file', 'x', 1, '')",
            [&library],
        )
        .expect("换封面");
    assert_eq!(similar(&shelf, Closeness::Very).total, 4);
}

/// 一张打不开的留着下次看，别的照看；看过的不再看第二遍。
#[test]
fn an_unreadable_picture_waits_and_finished_ones_stay() {
    let shelf = album("similar-gone");
    fs::rename(
        shelf.repo_root.join("别的.png"),
        shelf.root.join("拿走.png"),
    )
    .expect("拿走");
    let request = || SimilarRequest {
        repo_id: shelf.repo_id.clone(),
        closeness: Closeness::Very,
    };
    let until = Instant::now() + Duration::from_secs(60);
    while shelf
        .state
        .list_similar(request())
        .expect("找看着像的")
        .pending
        > 1
    {
        assert!(Instant::now() < until, "后台没有看完");
        thread::sleep(Duration::from_millis(30));
    }
    // 看过的不重写：改成大写的还是大写。
    let mark = "UPDATE analysis SET payload = upper(payload) WHERE asset_id = ?1";
    shelf
        .open()
        .execute(mark, [shelf.id("海报.png")])
        .expect("改");
    fs::rename(
        shelf.root.join("拿走.png"),
        shelf.repo_root.join("别的.png"),
    )
    .expect("放回");
    let found = similar(&shelf, Closeness::Very);
    assert_eq!((found.total, found.groups.len()), (5, 1));
    let payload: String = shelf
        .open()
        .query_row(
            "SELECT payload FROM analysis WHERE asset_id = ?1",
            [shelf.id("海报.png")],
            |row| row.get(0),
        )
        .expect("指纹");
    assert_eq!(payload, payload.to_uppercase());
}

/// 「不是一回事」以后不再出现；撤了又出来；后来的一张让整组再出来问一遍；其中一张换了内容，那一对就不算数了。
#[test]
fn a_dismissed_group_stays_away_until_something_changes() {
    let shelf = album("similar-dismissed");
    let found = similar(&shelf, Closeness::Very);
    let request = KeepAllRequest {
        repo_id: shelf.repo_id.clone(),
        seen: seen(&found.groups[0].members),
        kind: DuplicateKind::Similar,
    };
    let operation = shelf.state.keep_all_duplicates(request.clone());
    assert!(operation.expect("都留着").is_some());
    assert_eq!(similar(&shelf, Closeness::Very).groups.len(), 0);
    assert_eq!(similar(&shelf, Closeness::Somewhat).groups.len(), 0);
    // 定过的再定一次，不留记录。
    let again = shelf.state.keep_all_duplicates(request.clone());
    assert_eq!(again.expect("都留着"), None);

    let undo = OperationRequest {
        repo_id: shelf.repo_id.clone(),
        action: OperationAction::Undo,
        operation_id: None,
    };
    let undone = shelf
        .state
        .apply_operation(undo, &Alone, &NeverCancelled, &mut |_| Ok(()))
        .expect("撤销");
    assert_eq!(undone.failures, []);
    assert_eq!(similar(&shelf, Closeness::Very).groups.len(), 1);

    shelf.state.keep_all_duplicates(request).expect("都留着");
    let small = picture(1, 300, 400);
    save(&shelf, "后来的.png", &small);
    shelf.sync();
    let found = similar(&shelf, Closeness::Very);
    // 只问新来的和最大的那张，定过的两张不一起再问。
    assert_eq!(paths(&found), [["海报.png", "后来的.png"]]);
    fs::remove_file(shelf.repo_root.join("后来的.png")).expect("删掉");
    shelf.sync();
    assert_eq!(similar(&shelf, Closeness::Very).groups.len(), 0);

    let again = picture(1, 160, 212);
    save(&shelf, "下载/海报 (1).jpg", &again);
    shelf.sync();
    assert_eq!(similar(&shelf, Closeness::Very).groups.len(), 1);
}

/// 内容一样的也能「都留着」，多出一份再问。
#[test]
fn copies_that_are_kept_are_not_listed_again() {
    let shelf = Shelf::new("same-kept", &[("a", "一"), ("b", "一")]);
    let keep = |paths: &[&str]| {
        let request = KeepAllRequest {
            repo_id: shelf.repo_id.clone(),
            seen: paths.iter().map(|path| listed(&shelf, path)).collect(),
            kind: DuplicateKind::Same,
        };
        shelf.state.keep_all_duplicates(request)
    };
    let groups = || {
        let same = shelf.state.list_same(&shelf.repo_id).expect("一样的");
        (same.groups.len(), same.freeable)
    };
    assert_eq!(groups(), (1, 3));
    assert!(keep(&["a"]).is_err());
    keep(&["b", "a"]).expect("都留着");
    assert_eq!(groups(), (0, 0));
    fs::write(shelf.repo_root.join("c"), "一").expect("写文件");
    shelf.sync();
    assert_eq!(groups().0, 1);
    keep(&["c", "a", "b"]).expect("都留着");
    assert_eq!(groups().0, 0);
}

/// 要独占资源库时叫得停后台，停着的时候不再开始。
#[test]
fn the_background_look_can_be_paused() {
    let shelf = album("similar-paused");
    let request = SimilarRequest {
        repo_id: shelf.repo_id.clone(),
        closeness: Closeness::Very,
    };
    shelf.state.list_similar(request.clone()).expect("开始看");
    let paused = background::pause(&shelf.root).expect("叫停");
    let looked = || {
        shelf
            .open()
            .query_row("SELECT COUNT(*) FROM analysis", [], |row| {
                row.get::<_, i64>(0)
            })
            .expect("数")
    };
    let then = looked();
    shelf.state.list_similar(request).expect("再问");
    thread::sleep(Duration::from_millis(200));
    assert_eq!(looked(), then);
    drop(paused);
    assert_eq!(similar(&shelf, Closeness::Very).groups.len(), 1);
}

/// 合成了一组的不再问；拆开以后又出现。只有一部分在组里的照样列。
#[test]
fn pictures_already_put_into_one_group_are_left_out() {
    let shelf = album("similar-combined");
    let group = json!({ "id": "g1", "title": "海报" });
    assert_eq!(similar(&shelf, Closeness::Very).groups.len(), 1);
    shelf.describe("海报.png", "manualGroup", group.clone());
    assert_eq!(similar(&shelf, Closeness::Very).groups.len(), 1);
    shelf.describe("下载/海报 (1).jpg", "manualGroup", group);
    assert_eq!(similar(&shelf, Closeness::Very).groups.len(), 0);
    assert_eq!(counted(&shelf).similar_count, Some(0));
    shelf.describe(
        "海报.png",
        "manualGroup",
        json!({ "id": "g2", "title": "海报" }),
    );
    assert_eq!(similar(&shelf, Closeness::Very).groups.len(), 1);
}

/// 同一张图的五个大小，大的在前。
fn five_sizes(label: &str) -> Shelf {
    let shelf = Shelf::new(label, &[]);
    for (at, width) in [600, 480, 420, 360, 300].into_iter().enumerate() {
        let size = picture(1, width, width / 3 * 4);
        save(&shelf, &format!("{at}.png"), &size);
    }
    shelf.sync();
    shelf
}

/// 一组太大时用户只看到、只定了前几张：没定过的下次排在前面，没看过的不跟着定。
#[test]
fn only_the_pictures_the_user_saw_are_settled() {
    let shelf = five_sizes("similar-part-settled");
    let members = |shelf: &Shelf| similar(shelf, Closeness::Very).groups.remove(0).members;
    let order = |members: &[DuplicatePicture]| {
        let names = members.iter().map(|member| member.filename.clone());
        names.collect::<String>().replace(".png", "")
    };
    let first = members(&shelf);
    assert_eq!(order(&first), "01234");
    let request = |members: &[DuplicatePicture]| KeepAllRequest {
        repo_id: shelf.repo_id.clone(),
        kind: DuplicateKind::Similar,
        seen: seen(members),
    };
    let settle = |members: &[DuplicatePicture]| shelf.state.keep_all_duplicates(request(members));
    settle(&first[..3]).expect("不是一回事");
    let second = members(&shelf);
    assert_eq!(order(&second), "034");
    // 和最大的那张都定过了，剩下的几张自己还像，接着问。
    settle(&second).expect("不是一回事");
    // 三和四刚说过不是一回事，不同时列。
    assert_eq!(order(&members(&shelf)), "13");
}

/// 合成一组也只动看到的；剩下的后来并进同一组，用户起的名字不变。
#[test]
fn combining_the_rest_joins_the_same_group() {
    let shelf = five_sizes("similar-part-combined");
    let combine = |members: &[DuplicatePicture], title: &str| {
        let request = CombineRequest {
            repo_id: shelf.repo_id.clone(),
            title: title.into(),
            seen: seen(members),
        };
        shelf.state.combine_similar(request)
    };
    let groups = || similar(&shelf, Closeness::Very).groups;
    let first = groups().remove(0).members;
    combine(&first[..2], "海报").expect("合成一组");
    let second = groups().remove(0).members;
    let names: Vec<_> = second.iter().map(|member| &*member.filename).collect();
    assert_eq!(names, ["0.png", "2.png", "3.png", "4.png"]);
    combine(&second, "另一个名字").expect("并进来");
    assert_eq!(groups().len(), 0);
    let group = |path: &str| metadata(&shelf, path)["manualGroup"].clone();
    assert_eq!(group("1.png")["title"], "海报");
    assert!((0..5).all(|at| group(&format!("{at}.png")) == group("0.png")));
}

/// 三十张里定过二十四张：下一屏只有第一张和没定过的，留一张、合成一组都碰不到定过的。
#[test]
fn settled_pictures_are_not_shown_or_moved_again() {
    let shelf = Shelf::new("similar-second-screen", &[]);
    for at in 0..30 {
        let width = 600 - at * 9;
        let size = picture(1, width, width / 3 * 4);
        save(&shelf, &format!("{at:02}.png"), &size);
    }
    shelf.sync();
    let members = || similar(&shelf, Closeness::Very).groups.remove(0).members;
    let first = members();
    assert_eq!(first.len(), 30);
    let request = KeepAllRequest {
        repo_id: shelf.repo_id.clone(),
        kind: DuplicateKind::Similar,
        seen: seen(&first[..24]),
    };
    let settled = shelf.state.keep_all_duplicates(request).expect("记下");
    let second = members();
    let names = |members: &[DuplicatePicture]| -> Vec<String> {
        members
            .iter()
            .map(|member| member.filename.clone())
            .collect()
    };
    let all = names(&first);
    let wanted = [&all[..1], &all[24..]].concat();
    assert_eq!(names(&second), wanted);

    let undo = OperationRequest {
        repo_id: shelf.repo_id.clone(),
        action: OperationAction::Undo,
        operation_id: settled,
    };
    shelf
        .state
        .apply_operation(undo, &Alone, &NeverCancelled, &mut |_| Ok(()))
        .expect("撤销");
    let combine = |members: &[DuplicatePicture]| {
        let request = CombineRequest {
            repo_id: shelf.repo_id.clone(),
            title: "连拍".into(),
            seen: seen(members),
        };
        shelf.state.combine_similar(request).expect("合成一组")
    };
    combine(&members()[..24]);
    assert_eq!(names(&members()), wanted);
    combine(&members());
    assert_eq!(similar(&shelf, Closeness::Very).groups.len(), 0);
}

/// 两张早就说过不是一回事，后来扫到一张更大的和它们都像：不把那两张又摆到一起。
#[test]
fn two_settled_pictures_do_not_share_a_screen() {
    let shelf = Shelf::new("similar-larger-later", &[]);
    for (name, width) in [("小.png", 300), ("中.png", 420)] {
        save(&shelf, name, &picture(1, width, width / 3 * 4));
    }
    shelf.sync();
    let settle = |members: &[DuplicatePicture]| {
        let request = KeepAllRequest {
            repo_id: shelf.repo_id.clone(),
            kind: DuplicateKind::Similar,
            seen: seen(members),
        };
        shelf.state.keep_all_duplicates(request).expect("记下")
    };
    settle(&similar(&shelf, Closeness::Very).groups[0].members);
    save(&shelf, "大.png", &picture(1, 600, 800));
    shelf.sync();
    let found = similar(&shelf, Closeness::Very);
    assert_eq!(paths(&found), [["大.png", "中.png"]]);
    settle(&found.groups[0].members);
    let found = similar(&shelf, Closeness::Very);
    assert_eq!(paths(&found), [["大.png", "小.png"]]);
}

/// 看到的几张分在两个手动组里：不替用户并组、也不拆，说得出是哪两组。
#[test]
fn pictures_of_two_groups_are_not_combined() {
    let shelf = five_sizes("similar-two-groups");
    let combine = |paths: &[&str], title: &str| {
        let seen = paths.iter().map(|path| listed(&shelf, path)).collect();
        shelf.state.combine_similar(CombineRequest {
            repo_id: shelf.repo_id.clone(),
            title: title.into(),
            seen,
        })
    };
    combine(&["0.png", "1.png"], "海报").expect("合成一组");
    combine(&["2.png", "3.png"], "草稿").expect("合成一组");
    let count = || {
        shelf
            .state
            .list_operations(&shelf.repo_id)
            .expect("清单")
            .len()
    };
    let before = count();
    let error = combine(&["0.png", "2.png", "4.png"], "新的").expect_err("不能并");
    assert!(
        error.contains("「海报」") && error.contains("「草稿」"),
        "{error}"
    );
    let title = |path: &str| group_of(&shelf, path)["title"].clone();
    let titles = ["0.png", "1.png", "2.png", "3.png", "4.png"].map(title);
    assert_eq!(
        titles,
        [
            json!("海报"),
            json!("海报"),
            json!("草稿"),
            json!("草稿"),
            json!(null)
        ]
    );
    assert_eq!(count(), before);
}

/// 并进已有的组：清单里说并进了哪一组，撤销只拿出新来的，原来那一组还在。
#[test]
fn joining_a_group_can_be_undone() {
    let shelf = five_sizes("similar-join-undo");
    let combine = |paths: &[&str], title: &str| {
        let request = CombineRequest {
            repo_id: shelf.repo_id.clone(),
            title: title.into(),
            seen: paths.iter().map(|path| listed(&shelf, path)).collect(),
        };
        shelf.state.combine_similar(request).expect("合成一组")
    };
    combine(&["0.png", "1.png"], "海报");
    let joined = combine(&["0.png", "2.png", "3.png"], "别的名字");
    let last = shelf
        .state
        .list_operations(&shelf.repo_id)
        .expect("清单")
        .remove(0);
    assert_eq!(last.summary, "把 2 项并进「海报」");
    let undo = OperationRequest {
        repo_id: shelf.repo_id.clone(),
        action: OperationAction::Undo,
        operation_id: joined.operation_id,
    };
    shelf
        .state
        .apply_operation(undo, &Alone, &NeverCancelled, &mut |_| Ok(()))
        .expect("撤销");
    let group = |path: &str| group_of(&shelf, path);
    assert_eq!(group("0.png")["title"], "海报");
    assert_eq!(group("0.png"), group("1.png"));
    assert_eq!([group("2.png"), group("3.png")], [json!(null), json!(null)]);
}

/// 列出来以后换过内容的，「不是一回事」「合成一组」都不做，说得出是哪一张。
#[test]
fn a_picture_changed_since_is_not_settled_or_combined() {
    let shelf = album("similar-stale");
    let members = similar(&shelf, Closeness::Very).groups.remove(0).members;
    save(&shelf, "下载/海报 (1).jpg", &picture(1, 160, 212));
    shelf.sync();
    let settled = shelf.state.keep_all_duplicates(KeepAllRequest {
        repo_id: shelf.repo_id.clone(),
        kind: DuplicateKind::Similar,
        seen: seen(&members),
    });
    let combined = shelf.state.combine_similar(CombineRequest {
        repo_id: shelf.repo_id.clone(),
        title: "海报".into(),
        seen: seen(&members),
    });
    for error in [settled.map(|_| ()), combined.map(|_| ())] {
        assert!(error.expect_err("不能做").contains("海报 (1).jpg"));
    }
    assert_eq!(similar(&shelf, Closeness::Very).groups.len(), 1);
    assert!(shelf
        .state
        .list_operations(&shelf.repo_id)
        .expect("清单")
        .is_empty());
}

/// 看着像的也说得出被谁用着。
#[test]
fn a_similar_picture_says_who_uses_it() {
    let shelf = album("similar-part-of");
    fs::write(
        shelf.repo_root.join("下载/页.html"),
        "<img src='海报 (1).jpg'>",
    )
    .expect("写网页");
    shelf.sync();
    let members = similar(&shelf, Closeness::Very).groups.remove(0).members;
    let users = members.iter().map(|member| {
        let part_of = member.part_of.as_ref();
        part_of.map(|part_of| (&*part_of.name, part_of.link))
    });
    let users: Vec<_> = users.collect();
    assert_eq!(users, [None, Some(("页.html", PartLink::Uses))]);
}

/// 「一样的」不等着分组：头一次没有组数，后台分好了才有；改了标签不重分，换了图要重分。
#[test]
fn the_count_of_similar_groups_is_worked_out_in_the_background() {
    let shelf = album("similar-count");
    similar(&shelf, Closeness::Somewhat);
    let first = shelf.state.list_same(&shelf.repo_id).expect("一样的");
    assert_eq!((first.similar_count, first.similar_pending), (None, 0));
    assert_eq!(counted(&shelf).similar_count, Some(1));
    shelf.describe("别的.png", "note", json!("改了别的"));
    assert_eq!(counted(&shelf).similar_count, Some(1));
    save(&shelf, "下载/海报 (1).jpg", &picture(3, 150, 200));
    shelf.sync();
    let stale = shelf.state.list_same(&shelf.repo_id).expect("一样的");
    assert_eq!(stale.similar_count, None, "变了还没重分的不说");
    similar(&shelf, Closeness::Very);
    assert_eq!(counted(&shelf).similar_count, Some(0));
}

/// 图还没看完时先用刚分过的，不每问一次就重分；定过的照样马上不列。
#[test]
fn unfinished_pictures_do_not_regroup_on_every_question() {
    let shelf = album("similar-unfinished");
    let found = similar(&shelf, Closeness::Very);
    // 来了一张永远打不开的，一直有一张没看。
    save(&shelf, "打不开.png", &picture(1, 300, 400));
    shelf.sync();
    fs::remove_file(shelf.repo_root.join("打不开.png")).expect("拿走");
    let ask = || {
        let request = SimilarRequest {
            repo_id: shelf.repo_id.clone(),
            closeness: Closeness::Very,
        };
        shelf.state.list_similar(request).expect("找看着像的")
    };
    let unfinished = ask();
    assert_eq!(unfinished.pending, 1);
    assert_eq!(unfinished.groups[0].members.len(), 2);
    let members = &found.groups[0].members;
    let request = KeepAllRequest {
        repo_id: shelf.repo_id.clone(),
        seen: seen(members),
        kind: DuplicateKind::Similar,
    };
    shelf.state.keep_all_duplicates(request).expect("都留着");
    assert_eq!(ask().groups.len(), 0);
}
