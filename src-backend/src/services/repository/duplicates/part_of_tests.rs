//! 成套里共用的文件：说得出是哪一套，不进「全部并好」，用户单独并的照样能并、能撤。

use super::super::test_support::*;
use super::library_tests::Shelf;
use super::merge_tests::*;
use super::*;
use serde_json::json;

/// 装好声明了这几种类型的插件，`nearby` 是会用到旁边文件的扩展名。
fn with_plugins(shelf: &Shelf, nearby: &[&str]) {
    for (id, kind) in [
        (
            "test.library.game",
            json!({ "id": "game", "wholeFolder": true, "match": [{ "extensions": ["exe"] }] }),
        ),
        (
            "test.library.series",
            json!({
                "id": "series", "match": [{ "extensions": ["ep"] }],
                "group": { "label": "系列", "by": ["show"], "title": "show", "order": ["number"] }
            }),
        ),
    ] {
        install_library_kind_plugin(&shelf.state, id, kind);
    }
    install_contributing_plugin(
        &shelf.state,
        "test.parser.nearby",
        json!({ "nearbyFiles": { "extensions": nearby } }),
    );
}

/// 每组里：路径，和它在哪一套里。
fn listed(shelf: &Shelf) -> (Vec<Vec<(String, Option<String>)>>, i64) {
    let same = shelf.state.list_same(&shelf.repo_id).expect("一样的");
    let groups = same.groups.iter().map(|group| {
        let mut copies: Vec<_> = group
            .copies
            .iter()
            .map(|copy| {
                let set = copy.picture.part_of.as_ref().map(|set| set.name.clone());
                (copy.picture.path.clone(), set)
            })
            .collect();
        copies.sort();
        copies
    });
    (groups.collect(), same.freeable)
}

fn named(path: &str, set: Option<&str>) -> (String, Option<String>) {
    (path.to_string(), set.map(str::to_string))
}

/// 模型的贴图（在旁边的子文件夹里）、整个工程里的文件：各说在哪一套里，不算省得下的。
#[test]
fn files_a_set_needs_are_not_part_of_merging_everything() {
    let shelf = Shelf::new(
        "part-of",
        &[
            ("模型甲/甲.gltf", "甲"),
            ("模型甲/textures/木.png", "木纹"),
            ("模型乙/乙.gltf", "乙"),
            ("模型乙/textures/木.png", "木纹"),
            ("工程/run.exe", "程序"),
            ("工程/src/readme.txt", "一样的说明"),
            ("别处/readme.txt", "一样的说明"),
            ("散的/一.txt", "散的"),
            ("散的/二.txt", "散的"),
        ],
    );
    with_plugins(&shelf, &["GLTF"]);
    shelf.describe("工程/run.exe", "folderLevels", json!(1));
    for (path, at) in [("别处/readme.txt", 1), ("工程/src/readme.txt", 2)] {
        let at = format!("2026-01-0{at}T00:00:00Z");
        shelf.describe(path, "addedToLibraryAt", json!(at));
    }
    let (mut groups, freeable) = listed(&shelf);
    groups.sort();
    assert_eq!(
        groups,
        [
            vec![
                named("别处/readme.txt", None),
                named("工程/src/readme.txt", Some("工程"))
            ],
            vec![named("散的/一.txt", None), named("散的/二.txt", None)],
            vec![
                named("模型乙/textures/木.png", Some("乙.gltf")),
                named("模型甲/textures/木.png", Some("甲.gltf")),
            ],
        ]
    );
    assert_eq!(freeable, "散的".len() as i64);
    // 用户自己定的照样并，也照样能撤。
    let before = everything(&shelf);
    let chosen = group(
        &shelf,
        "模型甲/textures/木.png",
        &["模型乙/textures/木.png"],
    );
    assert_eq!(merge(&shelf, vec![chosen]).merged, 1);
    assert_eq!(undo(&shelf, OperationAction::Undo).failures, []);
    assert_same(&shelf, &before);
}

/// 只有留下的那份在一套里时，移走的是散的，照样算在全部并好里。
#[test]
fn only_what_would_be_moved_away_counts() {
    let shelf = Shelf::new(
        "part-of-kept",
        &[
            ("模型/甲.gltf", "甲"),
            ("模型/木.png", "木纹"),
            ("下载/木.png", "木纹"),
        ],
    );
    with_plugins(&shelf, &["gltf"]);
    let freeable = |kept_first: bool| {
        let first = if kept_first {
            "模型/木.png"
        } else {
            "下载/木.png"
        };
        for path in ["模型/木.png", "下载/木.png"] {
            let at = if path == first { 1 } else { 2 };
            shelf.describe(
                path,
                "addedToLibraryAt",
                json!(format!("2026-01-0{at}T00:00:00Z")),
            );
        }
        listed(&shelf).1
    };
    assert_eq!(freeable(true), "木纹".len() as i64);
    assert_eq!(freeable(false), 0);
}

/// 两套东西里同一张封面；同一套里重复的一集、散在两处的同一套，并完还有一份，不算拆散。最外层不当成一套的文件夹。
#[test]
fn a_cover_shared_by_two_series_is_left_to_the_user() {
    let shelf = Shelf::new(
        "part-of-series",
        &[
            ("甲/1.ep", "甲一"),
            ("甲/2.ep", "甲二"),
            ("甲/封面.png", "同一张"),
            ("乙/1.ep", "乙一"),
            ("乙/2.ep", "乙二"),
            ("乙/封面.png", "同一张"),
            ("别处/1.ep", "甲一"),
            ("散.txt", "最外层"),
            ("下载/散.txt", "最外层"),
        ],
    );
    with_plugins(&shelf, &[]);
    for (path, show, number) in [
        ("甲/1.ep", "甲", 1),
        ("甲/2.ep", "甲", 2),
        ("别处/1.ep", "甲", 1),
        ("乙/1.ep", "乙", 1),
        ("乙/2.ep", "乙", 2),
    ] {
        shelf.describe(path, "show", json!(show));
        shelf.describe(path, "number", json!(number));
    }
    let (mut groups, freeable) = listed(&shelf);
    groups.sort();
    assert_eq!(
        groups,
        [
            vec![named("下载/散.txt", None), named("散.txt", None)],
            vec![
                named("乙/封面.png", Some("乙")),
                named("甲/封面.png", Some("甲"))
            ],
            vec![named("别处/1.ep", None), named("甲/1.ep", None)],
        ]
    );
    assert_eq!(freeable, ("最外层".len() + "甲一".len()) as i64);
}
