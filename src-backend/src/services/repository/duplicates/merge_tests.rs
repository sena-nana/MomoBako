//! 并成一份的测试：接过去的都在、整件撤了两边和并之前一样，断电、别人同时改、文件变了都收得干净。

use std::cell::Cell;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};

use super::super::test_support::*;
use super::handover::merged_metadata;
use super::library_tests::Shelf;
use super::*;
use crate::services::repository::background;
use serde_json::{json, Value};

pub(super) fn undo(shelf: &Shelf, action: OperationAction) -> OperationOutcome {
    let request = OperationRequest {
        repo_id: shelf.repo_id.clone(),
        action,
        operation_id: None,
    };
    let state = &shelf.state;
    state
        .apply_operation(request, &Alone, &NeverCancelled, &mut |_| Ok(()))
        .expect("撤销或重做")
}

pub(super) fn group(shelf: &Shelf, keep: &str, drop: &[&str]) -> DuplicateMergeGroup {
    DuplicateMergeGroup {
        keep: shelf.id(keep),
        drop: drop.iter().map(|path| shelf.id(path)).collect(),
        seen: None,
    }
}

pub(super) fn merge(shelf: &Shelf, groups: Vec<DuplicateMergeGroup>) -> DuplicateMergeResponse {
    let request = DuplicateMergeRequest {
        repo_id: shelf.repo_id.clone(),
        groups,
        even_if_needed: false,
    };
    shelf
        .state
        .merge_duplicates(request, &Alone, &NeverCancelled, &|_| {})
        .expect("合并")
}

/// 库里和磁盘上和合并有关的全部，每行一样东西。时间戳和版本号不算。
pub(super) fn everything(shelf: &Shelf) -> Vec<String> {
    let connection = shelf.open();
    let mut rows = Vec::new();
    for sql in [
        "SELECT 'asset', asset_id, path, status FROM assets ORDER BY asset_id",
        "SELECT 'metadata', asset_id, key, value_json FROM metadata ORDER BY asset_id, key",
        "SELECT 'tag', * FROM tags ORDER BY 2, 3",
        "SELECT 'collection', collection_id, parent_id, name, sort_order FROM collections
         ORDER BY collection_id",
        "SELECT 'placement', container_kind, container_id, asset_id, rank, added_at FROM placements
         ORDER BY 2, 3, 4",
        "SELECT 'item', playlist_item_id, playlist_id, asset_id, sort_order, added_at
         FROM playlist_items ORDER BY 2",
        "SELECT 'shortcut', shortcut_id, label, target_path, sort_order FROM repository_shortcuts
         ORDER BY 2",
        "SELECT 'progress', asset_id, status, percent, position_ms, position_label, last_opened_at
         FROM asset_progress ORDER BY 2",
        "SELECT 'cover', path, thumbnail_path, custom FROM entry_thumbnails ORDER BY 2",
    ] {
        let mut statement = connection.prepare(sql).expect("查询");
        let columns = statement.column_count();
        let found = statement
            .query_map([], |row| {
                let cell = |at| row.get::<_, rusqlite::types::Value>(at);
                let cells = (0..columns).map(cell).collect::<Result<Vec<_>, _>>()?;
                Ok(format!("{cells:?}"))
            })
            .expect("行");
        rows.extend(found.map(|row| row.expect("行")));
    }
    rows.extend(files(shelf));
    rows
}

/// 和 `then` 一样，不一样时只说差在哪几行。
#[track_caller]
pub(super) fn assert_same(shelf: &Shelf, then: &[String]) {
    let now = everything(shelf);
    let only = |one: &[String], other: &[String]| -> Vec<String> {
        let missing = one.iter().filter(|row| !other.contains(row));
        missing.cloned().collect()
    };
    let (more, less) = (only(&now, then), only(then, &now));
    assert!(
        more.is_empty() && less.is_empty(),
        "多了 {more:#?}\n少了 {less:#?}"
    );
}

fn files(shelf: &Shelf) -> Vec<String> {
    let mut found = Vec::new();
    let mut folders = vec![shelf.repo_root.clone()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).expect("文件夹").flatten() {
            let path = entry.path();
            if entry.file_name() == ".momo" {
                continue;
            }
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let content = fs::read(&path).expect("读文件").len();
            found.push(format!("{} {content}", path.display()));
        }
    }
    found.sort();
    found
}

pub(super) fn metadata(shelf: &Shelf, path: &str) -> BTreeMap<String, Value> {
    load_metadata_map(&shelf.open(), &shelf.id(path)).expect("元数据")
}

pub(super) fn tag(shelf: &Shelf, path: &str, tags: &[&str]) {
    shelf.describe(path, "tagGroups", json!(tags));
    let tags: Vec<_> = tags.iter().map(|tag| tag.to_string()).collect();
    asset_store::replace_tags(&shelf.open(), &shelf.id(path), &tags).expect("标签");
}

/// 一行一行写进库里。
pub(super) fn put(shelf: &Shelf, sql: &str, values: &[&dyn rusqlite::ToSql]) {
    shelf.open().execute(sql, values).expect("写库");
}

fn library(shelf: &Shelf) -> LibraryKey {
    library_of(&shelf.state, &shelf.repo_id)
}

pub(super) fn collect(shelf: &Shelf, collection: &str, path: &str, rank: Option<&str>) {
    let library = library(shelf);
    put(
        shelf,
        "INSERT OR IGNORE INTO collections (collection_id, repo_id, name, created_at, updated_at)
         VALUES (?1, ?2, ?1, '', '')",
        &[&collection, &library],
    );
    put(
        shelf,
        "INSERT INTO placements (repo_id, container_kind, container_id, asset_id, rank, added_at)
         VALUES (?1, 'collection', ?2, ?3, ?4, ?5)",
        &[
            &library,
            &collection,
            &shelf.id(path),
            &rank,
            &format!("{path} 放进来"),
        ],
    );
}

pub(super) fn play(shelf: &Shelf, playlist: &str, path: &str, order: i64) {
    let library = library(shelf);
    put(
        shelf,
        "INSERT OR IGNORE INTO playlists (playlist_id, repo_id, name, player_type_id,
           player_plugin_id, player_label, file_class, created_at, updated_at)
         VALUES (?1, ?2, ?1, '', '', '', '', '', '')",
        &[&playlist, &library],
    );
    let asset_id = shelf.id(path);
    put(
        shelf,
        "INSERT INTO playlist_items VALUES (?1, ?2, ?3, ?4, ?5, '')",
        &[
            &playlist_item_id_for(playlist, &asset_id),
            &library,
            &playlist,
            &asset_id,
            &order,
        ],
    );
}

fn point_at(shelf: &Shelf, shortcut: &str, path: &str, order: i64) {
    put(
        shelf,
        "INSERT INTO repository_shortcuts VALUES (?1, ?2, ?1, 'file', ?3, NULL, ?4, '')",
        &[&shortcut, &library(shelf), &path, &order],
    );
}

fn open_at(shelf: &Shelf, path: &str, percent: f64, at: &str) {
    put(
        shelf,
        "INSERT INTO asset_progress VALUES (?1, ?2, 'inProgress', ?3, 1000, 9000, '第一章', ?4)",
        &[&shelf.id(path), &library(shelf), &percent, &at],
    );
}

fn cover(shelf: &Shelf, path: &str) {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(8, 8, image::Rgb([200, 30, 30]))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("画封面");
    let request = ThumbnailRequest {
        repo_id: shelf.repo_id.clone(),
        path: path.to_string(),
        action: Some("save".to_string()),
        source_path: None,
        source_url: None,
        image_bytes: Some(bytes.into_inner()),
        media_type: None,
    };
    shelf.state.ensure_thumbnail(request).expect("换封面");
}

pub(super) const KEEP: &str = "甲/图.txt";
pub(super) const DROP: &str = "乙/图 (1).txt";

/// 两份一样的，各有各的东西。
pub(super) fn furnished(label: &str) -> Shelf {
    let shelf = Shelf::new(
        label,
        &[(KEEP, "一样"), (DROP, "一样"), ("别的.txt", "别的")],
    );
    tag(&shelf, KEEP, &["人物"]);
    shelf.describe(KEEP, "rating", json!(0));
    shelf.describe(KEEP, "sourceUrl", json!("https://a.test/1"));
    tag(&shelf, DROP, &["参考", "人物"]);
    shelf.describe(DROP, "rating", json!(4));
    shelf.describe(DROP, "comment", json!("说明"));
    shelf.describe(DROP, "sourceUrl", json!("https://b.test/2"));
    shelf.describe(DROP, "originReferrer", json!("https://b.test/page"));
    shelf.describe(DROP, MANUAL_GROUP_KEY, json!({"id": "g", "title": "一组"}));
    // 只有多的那份在；两份都在，多的那份在前；两份都在，留下的那份在前。
    collect(&shelf, "合集一", DROP, Some("V"));
    collect(&shelf, "合集二", DROP, Some("A"));
    collect(&shelf, "合集二", KEEP, Some("B"));
    collect(&shelf, "合集三", DROP, None);
    collect(&shelf, "合集三", KEEP, Some("B"));
    play(&shelf, "播放集一", DROP, 7);
    play(&shelf, "播放集二", DROP, 1);
    play(&shelf, "播放集二", KEEP, 5);
    point_at(&shelf, "入口一", DROP, 3);
    open_at(&shelf, KEEP, 10.0, "2026-01-01T00:00:00Z");
    open_at(&shelf, DROP, 60.0, "2026-02-01T00:00:00Z");
    cover(&shelf, DROP);
    shelf
}

/// 该接过去的都接过去，撤了两边和并之前一样，重做、再撤也一样。
#[test]
fn everything_moves_to_the_kept_copy_and_comes_back() {
    let shelf = furnished("merge-all");
    let before = everything(&shelf);
    let response = merge(&shelf, vec![group(&shelf, KEEP, &[DROP])]);
    assert_eq!((response.merged, response.trashed), (1, 1));
    assert_eq!(response.failures, []);
    assert!(!shelf.repo_root.join(DROP).exists());

    let kept = metadata(&shelf, KEEP);
    assert_eq!(kept["tagGroups"], json!(["人物", "参考"]));
    assert_eq!(kept["rating"], json!(4));
    assert_eq!(kept["comment"], json!("说明"));
    assert_eq!(kept["sourceUrl"], json!("https://a.test/1"));
    assert_eq!(kept["originReferrer"], json!("https://b.test/page"));
    assert_eq!(kept["moreSourceUrls"], json!(["https://b.test/2"]));
    assert_eq!(kept[MANUAL_GROUP_KEY], json!({"id": "g", "title": "一组"}));
    let connection = shelf.open();
    let rows = |sql: &str| {
        let mut statement = connection.prepare(sql).expect("查询");
        let found = statement.query_map([shelf.id(KEEP)], |row| row.get::<_, String>(0));
        found
            .expect("行")
            .collect::<Result<Vec<_>, _>>()
            .expect("行")
    };
    assert_eq!(
        rows("SELECT container_id || ' ' || rank FROM placements WHERE asset_id = ?1 ORDER BY 1"),
        ["合集一 V", "合集三 B", "合集二 A"]
    );
    assert_eq!(
        rows("SELECT playlist_id || ' ' || sort_order FROM playlist_items WHERE asset_id = ?1 ORDER BY 1"),
        ["播放集一 7", "播放集二 1"]
    );
    let left: i64 = connection
        .query_row(
            "SELECT (SELECT COUNT(*) FROM placements WHERE asset_id != ?1)
                  + (SELECT COUNT(*) FROM playlist_items WHERE asset_id != ?1)",
            [shelf.id(KEEP)],
            |row| row.get(0),
        )
        .expect("数");
    assert_eq!(left, 0);
    assert_eq!(
        rows("SELECT CAST(percent AS TEXT) FROM asset_progress WHERE asset_id = ?1"),
        ["60.0"]
    );
    let pointed: String = connection
        .query_row("SELECT target_path FROM repository_shortcuts", [], |row| {
            row.get(0)
        })
        .expect("入口");
    assert_eq!(pointed, KEEP);
    let shown: String = connection
        .query_row(
            "SELECT thumbnail_path FROM entry_thumbnails WHERE path = ?1 AND custom = 1",
            [KEEP],
            |row| row.get(0),
        )
        .expect("封面");
    assert!(Path::new(&shown).is_file());
    drop(connection);

    let after = everything(&shelf);
    let undone = undo(&shelf, OperationAction::Undo);
    assert_eq!(undone.failures, []);
    assert_same(&shelf, &before);
    assert_eq!(undo(&shelf, OperationAction::Redo).failures, []);
    assert_same(&shelf, &after);
    assert_eq!(undo(&shelf, OperationAction::Undo).failures, []);
    assert_same(&shelf, &before);
}

/// 断在移文件的哪一步，重新打开以后都做完，还能整件撤。
#[test]
fn an_interrupted_merge_is_finished_and_can_be_undone() {
    let mut crashed = 0;
    for (point, after) in [("recorded", 0), ("moved", 0), ("recorded", 1), ("moved", 1)] {
        let shelf = furnished("merge-crash");
        for (path, content) in [("丙/一.txt", "又一组"), ("丙/二.txt", "又一组")] {
            fs::create_dir_all(shelf.repo_root.join("丙")).expect("建文件夹");
            fs::write(shelf.repo_root.join(path), content).expect("写文件");
        }
        shelf.sync();
        tag(&shelf, "丙/二.txt", &["丙的"]);
        let before = everything(&shelf);
        let groups = vec![
            group(&shelf, KEEP, &[DROP]),
            group(&shelf, "丙/一.txt", &["丙/二.txt"]),
        ];
        set_operation_crash(Some((point, after)));
        let died = catch_unwind(AssertUnwindSafe(|| merge(&shelf, groups))).is_err();
        set_operation_crash(None);
        assert!(died, "{point}-{after}");
        crashed += 1;
        shelf
            .state
            .recover_operations(&shelf.repo_id, &Alone)
            .expect("恢复");
        // 已经登记的那几组接过来的和进回收站的都齐，没轮到的一样没动。
        assert!(!shelf.repo_root.join(DROP).exists(), "{point}-{after}");
        assert_eq!(metadata(&shelf, KEEP)["rating"], json!(4));
        let second = !shelf.repo_root.join("丙/二.txt").exists();
        assert_eq!(second, after == 1, "{point}-{after}");
        let tagged = metadata(&shelf, "丙/一.txt").get("tagGroups") == Some(&json!(["丙的"]));
        assert_eq!(tagged, second, "{point}-{after}");
        let listed = shelf.state.list_operations(&shelf.repo_id).expect("清单");
        assert_eq!(listed.len(), 1);
        assert_eq!(undo(&shelf, OperationAction::Undo).failures, []);
        assert_same(&shelf, &before);
    }
    assert_eq!(crashed, 4);
}

/// 撤到一半断了，重新打开以后接着撤完。
#[test]
fn an_interrupted_undo_brings_everything_back() {
    for point in ["recorded", "moved"] {
        let shelf = furnished("merge-undo-crash");
        let before = everything(&shelf);
        merge(&shelf, vec![group(&shelf, KEEP, &[DROP])]);
        set_operation_crash(Some((point, 0)));
        let undoing = || undo(&shelf, OperationAction::Undo);
        assert!(catch_unwind(AssertUnwindSafe(undoing)).is_err());
        set_operation_crash(None);
        shelf
            .state
            .recover_operations(&shelf.repo_id, &Alone)
            .expect("恢复");
        assert_same(&shelf, &before);
    }
}

/// 内容不再一样的那一组不并，一样东西都不动，别的组照并。
#[test]
fn a_group_that_is_no_longer_identical_is_left_alone() {
    let files = [
        ("一/a.txt", "一样"),
        ("二/a.txt", "一样"),
        ("一/b.txt", "也一样"),
        ("二/b.txt", "也一样"),
    ];
    let shelf = Shelf::new("merge-changed", &files);
    // 大小没变，内容变了，资源库还不知道。
    fs::write(shelf.repo_root.join("二/a.txt"), "不样").expect("改文件");
    let groups = vec![
        group(&shelf, "一/a.txt", &["二/a.txt"]),
        group(&shelf, "一/b.txt", &["二/b.txt"]),
    ];
    let response = merge(&shelf, groups);
    assert_eq!((response.merged, response.failures.len()), (1, 1));
    assert_eq!(response.failures[0].keep, shelf.id("一/a.txt"));
    assert!(shelf.repo_root.join("二/a.txt").exists());
    assert!(!shelf.repo_root.join("二/b.txt").exists());
}

/// 拿到写锁以前先出点事。
struct Before<'a>(&'a dyn Fn());

impl WriteHold for Before<'_> {
    fn hold(&self, work: &mut dyn FnMut() -> Result<(), String>) -> Result<(), String> {
        (self.0)();
        work()
    }

    fn outside(&self, work: &mut dyn FnMut()) -> Result<(), String> {
        work();
        Ok(())
    }
}

/// 核对完、还没拿到写锁时文件又改了、挪了，那一组不动。
#[test]
fn a_file_changed_after_the_check_is_left_alone() {
    for moves in [false, true] {
        let files = [("一/a.txt", "一样"), ("二/a.txt", "一样")];
        let shelf = Shelf::new("merge-late", &files);
        let request = DuplicateMergeRequest {
            repo_id: shelf.repo_id.clone(),
            groups: vec![group(&shelf, "一/a.txt", &["二/a.txt"])],
            even_if_needed: false,
        };
        let late = Before(&|| {
            let path = shelf.repo_root.join("二/a.txt");
            if moves {
                fs::rename(&path, shelf.repo_root.join("二/别名.txt")).expect("改名");
            } else {
                fs::write(&path, "用户刚写的").expect("改文件");
            }
        });
        let state = &shelf.state;
        let response = state
            .merge_duplicates(request, &late, &NeverCancelled, &|_| {})
            .expect("合并");
        assert_eq!((response.merged, response.failures.len()), (0, 1));
        assert_eq!(response.operation_id, None);
        assert_eq!(files_count(&shelf), 2);
    }
}

pub(super) fn files_count(shelf: &Shelf) -> usize {
    files(shelf).len()
}

/// 有一个文件进不了回收站，这一组整个退回，后面的照并；撤销只撤并好的。
#[test]
fn a_group_that_cannot_be_trashed_is_put_back() {
    let files = [
        ("一/a.txt", "一样"),
        ("二/a.txt", "一样"),
        ("三/a.txt", "一样"),
        ("一/b.txt", "也一样"),
        ("二/b.txt", "也一样"),
    ];
    let shelf = Shelf::new("merge-stuck", &files);
    tag(&shelf, "二/a.txt", &["标签"]);
    collect(&shelf, "合集", "三/a.txt", Some("V"));
    let before = everything(&shelf);
    let gone = shelf.repo_root.join("三/a.txt");
    let aside = shelf.root.join("拿走的");
    let (from, to) = (gone.clone(), aside.clone());
    // 第一个移完以后，第二个被别的程序拿走了。
    interrupt_operation(move || fs::rename(from, to).expect("拿走"));
    let groups = vec![
        group(&shelf, "一/a.txt", &["二/a.txt", "三/a.txt"]),
        group(&shelf, "一/b.txt", &["二/b.txt"]),
    ];
    let response = merge(&shelf, groups);
    assert_eq!((response.merged, response.failures.len()), (1, 1));
    assert!(shelf.repo_root.join("二/a.txt").exists());
    fs::rename(aside, gone).expect("放回来");
    shelf.sync();
    let undone = undo(&shelf, OperationAction::Undo);
    assert_eq!(undone.failures, []);
    assert_same(&shelf, &before);
    let redone = undo(&shelf, OperationAction::Redo);
    assert_eq!(redone.failures, []);
    assert!(shelf.repo_root.join("二/a.txt").exists());
    assert!(!shelf.repo_root.join("二/b.txt").exists());
}

/// 接封面时先复制了一张，这一组后来没并成，那一张不留在缓存里。
#[test]
fn a_group_put_back_leaves_no_cover_behind() {
    let shelf = furnished("merge-cover-left");
    fs::write(shelf.repo_root.join("丁.txt"), "一样").expect("写文件");
    shelf.sync();
    let kept_covers = || {
        let repo = shelf.state.load_repository_record(&shelf.repo_id);
        let root = shelf
            .state
            .repository_thumbnail_root(&repo.expect("资源库"));
        let mut found = Vec::new();
        let mut folders = vec![root.expect("缩略图目录")];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
                match entry.path().is_dir() {
                    true => folders.push(entry.path()),
                    false => found.push(entry.path()),
                }
            }
        }
        found.sort();
        found
    };
    let before = kept_covers();
    let taken = shelf.repo_root.join("丁.txt");
    interrupt_operation(move || fs::remove_file(taken).expect("拿走"));
    let response = merge(&shelf, vec![group(&shelf, KEEP, &[DROP, "丁.txt"])]);
    assert_eq!((response.merged, response.failures.len()), (0, 1));
    assert_eq!(kept_covers(), before);
}

/// 数着拿了几次写锁。
#[derive(Default)]
struct Counted(Cell<usize>);

impl WriteHold for Counted {
    fn hold(&self, work: &mut dyn FnMut() -> Result<(), String>) -> Result<(), String> {
        self.0.set(self.0.get() + 1);
        Alone.hold(work)
    }

    fn outside(&self, work: &mut dyn FnMut()) -> Result<(), String> {
        Alone.outside(work)
    }
}

/// 一批里几组都退了回来，也只在最后重扫一次，不是每组一次。
#[test]
fn several_groups_put_back_are_scanned_once() {
    /// 每组移走第一个以后，把第二个拿走。
    fn take_next(mut left: Vec<PathBuf>) {
        let Some(next) = left.pop() else { return };
        interrupt_operation(move || {
            fs::remove_file(next).expect("拿走");
            take_next(left);
        });
    }
    let holds = |count: usize| {
        let shelf = Shelf::new("merge-one-scan", &[]);
        let path = |at: usize, folder: &str| format!("{folder}/{at}.txt");
        for at in 0..3 {
            for folder in ["一", "二", "三"] {
                let file = shelf.repo_root.join(path(at, folder));
                fs::create_dir_all(file.parent().expect("上一层")).expect("建文件夹");
                fs::write(file, format!("第 {at} 组")).expect("写文件");
            }
        }
        shelf.sync();
        let groups = (0..count)
            .map(|at| group(&shelf, &path(at, "一"), &[&path(at, "二"), &path(at, "三")]))
            .collect();
        let gone = (0..count).rev();
        take_next(
            gone.map(|at| shelf.repo_root.join(path(at, "三")))
                .collect(),
        );
        let request = DuplicateMergeRequest {
            repo_id: shelf.repo_id.clone(),
            groups,
            even_if_needed: false,
        };
        let turn = Counted::default();
        let merged = shelf
            .state
            .merge_duplicates(request, &turn, &NeverCancelled, &|_| {});
        assert_eq!(merged.expect("合并").failures.len(), count);
        turn.0.get()
    };
    // 剩下没动的组多，扫一次要写的步数会多一点。
    assert!(holds(3) <= holds(1));
}

/// 并完以后用户又改过的，撤的时候留着并说明。
#[test]
fn what_changed_later_survives_the_undo() {
    let shelf = furnished("merge-later");
    merge(&shelf, vec![group(&shelf, KEEP, &[DROP])]);
    put(
        &shelf,
        "UPDATE playlist_items SET sort_order = 99 WHERE playlist_id = '播放集二'",
        &[],
    );
    let undone = undo(&shelf, OperationAction::Undo);
    assert!(!undone.failures.is_empty());
    let kept: i64 = shelf
        .open()
        .query_row(
            "SELECT sort_order FROM playlist_items WHERE playlist_id = '播放集二' AND asset_id = ?1",
            [shelf.id(KEEP)],
            |row| row.get(0),
        )
        .expect("播放集");
    assert_eq!(kept, 99);
    assert!(shelf.repo_root.join(DROP).exists());
}

/// 硬链接的那份换成和它的文件夹同名的合集，上面几层一起；同名的已经有就用它，撤销以后都没有了。
#[test]
fn a_hard_link_leaves_a_collection_named_like_its_folder() {
    let shelf = Shelf::new(
        "merge-link",
        &[("风景/海.mp4", "视频"), ("别的.txt", "别的")],
    );
    let folder = shelf.repo_root.join("素材/视频素材");
    fs::create_dir_all(&folder).expect("建文件夹");
    fs::hard_link(shelf.repo_root.join("风景/海.mp4"), folder.join("海.mp4")).expect("硬链接");
    shelf.sync();
    collect(&shelf, "素材", "别的.txt", None);
    let before = everything(&shelf);
    let response = merge(
        &shelf,
        vec![group(&shelf, "风景/海.mp4", &["素材/视频素材/海.mp4"])],
    );
    assert_eq!(response.merged, 1);
    let connection = shelf.open();
    let (name, parent, asset): (String, String, String) = connection
        .query_row(
            "SELECT name, parent_id, asset_id FROM collections
             JOIN placements ON container_id = collection_id WHERE parent_id IS NOT NULL",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("合集");
    drop(connection);
    assert_eq!((name.as_str(), parent.as_str()), ("视频素材", "素材"));
    assert_eq!(asset, shelf.id("风景/海.mp4"));
    assert_eq!(undo(&shelf, OperationAction::Undo).failures, []);
    assert_same(&shelf, &before);
}

/// 两组之间能停：并好的留着能撤，后面的没动。
#[test]
fn a_merge_can_be_stopped_between_groups() {
    struct Stop(AtomicBool);
    impl CancellationCheck for Stop {
        fn is_cancelled(&self) -> bool {
            self.0.load(Ordering::Relaxed)
        }
    }
    let files = [
        ("一/a", "一"),
        ("二/a", "一"),
        ("一/b", "二"),
        ("二/b", "二"),
    ];
    let shelf = Shelf::new("merge-stop", &files);
    let request = DuplicateMergeRequest {
        repo_id: shelf.repo_id.clone(),
        groups: vec![
            group(&shelf, "一/a", &["二/a"]),
            group(&shelf, "一/b", &["二/b"]),
        ],
        even_if_needed: false,
    };
    let stop = Stop(AtomicBool::new(false));
    let seen = Cell::new(0);
    let report = |progress: DuplicateMergeProgress| {
        if progress.phase == "merge" {
            seen.set(seen.get() + 1);
            stop.0.store(true, Ordering::Relaxed);
        }
    };
    let response = shelf
        .state
        .merge_duplicates(request, &Alone, &stop, &report)
        .expect("合并");
    assert!(response.cancelled);
    assert_eq!((seen.get(), response.merged), (1, 1));
    assert!(!shelf.repo_root.join("二/a").exists() && shelf.repo_root.join("二/b").exists());
    let listed = shelf.state.list_operations(&shelf.repo_id).expect("清单");
    assert_eq!(listed[0].summary, "把 1 组重复的并成一份");
    undo(&shelf, OperationAction::Undo);
    assert!(shelf.repo_root.join("二/a").exists());
}

/// 同一件不能并两次，一组至少两份。
#[test]
fn a_request_that_makes_no_sense_is_refused() {
    let shelf = Shelf::new("merge-refused", &[("a", "一"), ("b", "一"), ("c", "一")]);
    for groups in [
        vec![group(&shelf, "a", &[])],
        vec![group(&shelf, "a", &["a"])],
        vec![group(&shelf, "a", &["b"]), group(&shelf, "b", &["c"])],
    ] {
        let request = DuplicateMergeRequest {
            repo_id: shelf.repo_id.clone(),
            groups,
            even_if_needed: false,
        };
        let refused = shelf
            .state
            .merge_duplicates(request, &Alone, &NeverCancelled, &|_| {});
        assert!(refused.is_err());
    }
    assert_eq!(files_count(&shelf), 3);
}

/// 文件归来源自己管的（挂载的 Eagle 库），进了它的回收站撤不回来，不能并。
#[test]
fn a_library_owned_by_its_source_is_not_merged() {
    let shelf = Shelf::new("merge-mounted", &[("一/a", "一"), ("二/a", "一")]);
    let request = DuplicateMergeRequest {
        repo_id: shelf.repo_id.clone(),
        groups: vec![group(&shelf, "一/a", &["二/a"])],
        even_if_needed: false,
    };
    let listed = shelf.state.list_same(&shelf.repo_id).expect("一样的");
    assert_eq!(listed.groups.len(), 1);
    assert_eq!(listed.managed_by, None, "自己的文件夹，能并");
    Connection::open(&shelf.state.registry_path)
        .and_then(|registry| {
            registry.execute(
                "UPDATE repositories SET backend_plugin_id = 'somebody.elses.library'",
                [],
            )
        })
        .expect("换来源");
    let refused = shelf
        .state
        .merge_duplicates(request, &Alone, &NeverCancelled, &|_| {});
    assert!(refused.expect_err("不能并").contains("撤不回来"));
    assert_eq!(files_count(&shelf), 2);
}

/// 看着像的只要和列出来时一样；换过内容、同步过了也认得出。
#[test]
fn similar_files_only_have_to_be_as_they_were_listed() {
    let shelf = Shelf::new("merge-similar", &[("大.png", "大的"), ("小.jpg", "小")]);
    let listed = |shelf: &Shelf| {
        let ids = [shelf.id("大.png"), shelf.id("小.jpg")];
        let connection = shelf.open();
        let key =
            |id: &String| dismissed::content_of(&connection, &library(shelf), id).expect("内容");
        ids.iter().map(|id| (id.clone(), key(id))).collect()
    };
    let mut wanted = group(&shelf, "大.png", &["小.jpg"]);
    wanted.seen = Some(listed(&shelf));
    fs::write(shelf.repo_root.join("小.jpg"), "换了一张").expect("换内容");
    shelf.sync();
    let response = merge(&shelf, vec![wanted.clone()]);
    assert_eq!((response.merged, response.failures.len()), (0, 1));
    wanted.seen = Some(listed(&shelf));
    assert_eq!(merge(&shelf, vec![wanted]).merged, 1);
    assert!(!shelf.repo_root.join("小.jpg").exists());
}

/// 留下的那份自己有的不盖掉，网址不重复，备注算有说明。
#[test]
fn the_kept_copy_only_gets_what_it_lacks() {
    let of = |value: Value| serde_json::from_value::<BTreeMap<_, _>>(value).expect("元数据");
    let mine = of(json!({
        "rating": 3, "note": "自己的备注", "link": "https://a.test", "tagGroups": ["甲"]
    }));
    let theirs = [
        of(json!({
            "rating": 5, "comment": "别人的", "link": "https://a.test",
            "moreSourceUrls": ["https://b.test", "https://a.test"], "tagGroups": ["甲"]
        })),
        of(json!({ "sourceUrl": "https://b.test", "originReferrer": "https://c.test" })),
        of(json!({ "link": "https://d.test", "originReferrer": "https://c.test" })),
    ];
    let expected = of(json!({
        "sourceUrl": "https://b.test", "originReferrer": "https://c.test",
        "moreSourceUrls": ["https://b.test", "https://d.test"]
    }));
    assert_eq!(merged_metadata(&mine, &theirs), expected);
    assert_eq!(merged_metadata(&expected, &[]), BTreeMap::new());
    let unrated = of(json!({ "rating": 0 }));
    let rated = [of(json!({ "rating": 2 })), of(json!({ "rating": 4 }))];
    assert_eq!(
        merged_metadata(&unrated, &rated),
        of(json!({ "rating": 4 }))
    );
}

/// 用户填过的都接过来，不照固定的单子：作者、系列、标题、自定义字段。插件读的、文件名顶上的可以换掉；
/// 两边都填过又不同的，留下的那份不动；宽高、收入时间这些说文件自己的不接。
#[test]
fn whatever_the_user_filled_in_is_carried_over() {
    let shelf = Shelf::new("merge-fields", &[(KEEP, "一样"), (DROP, "一样")]);
    let read_by_plugin = |path: &str, key: &str| {
        let sql = "UPDATE metadata SET filled_by = 'some.parser' WHERE asset_id = ?1 AND key = ?2";
        let changed = shelf.open().execute(sql, [&shelf.id(path), key]);
        assert_eq!(changed.expect("记来源"), 1);
    };
    for (key, mine, theirs) in [
        ("author", Value::Null, json!("甲")),
        ("series", json!(""), json!("系列一")),
        ("title", Value::Null, json!("真正的名字")),
        ("我的字段", Value::Null, json!({"a": 1})),
        ("favorite", json!(false), json!(true)),
        ("circle", json!("读出来的"), json!("用户改的")),
        ("year", json!(2001), json!(1999)),
        ("genre", Value::Null, json!("读出来的")),
        ("width", Value::Null, json!(800)),
        ("collectedAt", Value::Null, json!("2020-01-01T00:00:00Z")),
    ] {
        if !mine.is_null() {
            shelf.describe(KEEP, key, mine);
        }
        shelf.describe(DROP, key, theirs);
    }
    read_by_plugin(KEEP, "circle");
    read_by_plugin(DROP, "genre");
    let before = everything(&shelf);
    let collected = metadata(&shelf, KEEP)["addedToLibraryAt"].clone();
    merge(&shelf, vec![group(&shelf, KEEP, &[DROP])]);
    let now = metadata(&shelf, KEEP);
    assert_eq!(now["author"], json!("甲"));
    assert_eq!(now["series"], json!("系列一"));
    assert_eq!(now["title"], json!("真正的名字"));
    assert_eq!(now["我的字段"], json!({"a": 1}));
    assert_eq!(now["favorite"], json!(true));
    assert_eq!(now["circle"], json!("用户改的"));
    assert_eq!(now["year"], json!(2001));
    assert_eq!(now["addedToLibraryAt"], collected);
    for left in ["genre", "width", "collectedAt"] {
        assert_eq!(now.get(left), None, "{left}");
    }
    assert_eq!(undo(&shelf, OperationAction::Undo).failures, []);
    assert_same(&shelf, &before);
}

/// 几组一起并时，会让别的东西缺文件的、引用还没读完的整批不做；明说知道的、只并一组的照做。
#[test]
fn a_batch_does_not_break_what_uses_the_copies() {
    let shelf = Shelf::new(
        "duplicate-batch-used",
        &[
            (
                "甲/index.html",
                "<img src='img/a.png'><img src='img/c.png'><img src='img/d.png'>",
            ),
            ("甲/img/a.png", "一"),
            ("乙/a.png", "一"),
            ("甲/别的.png", "二"),
            ("乙/别的.png", "二"),
            ("甲/img/c.png", "三"),
            ("丙/c.png", "三"),
            ("甲/img/d.png", "四"),
            ("丙/d.png", "四"),
            ("丙/e.png", "五"),
            ("丁/e.png", "五"),
        ],
    );
    let groups = |keep: &str, drop: &str| {
        vec![
            group(&shelf, keep, &[drop]),
            group(&shelf, "甲/别的.png", &["乙/别的.png"]),
        ]
    };
    let ask = |groups, even_if_needed| {
        let request = DuplicateMergeRequest {
            repo_id: shelf.repo_id.clone(),
            groups,
            even_if_needed,
        };
        let merging = shelf
            .state
            .merge_duplicates(request, &Alone, &NeverCancelled, &|_| {});
        merging.map(|response| response.merged)
    };
    let before = everything(&shelf);
    let torn = ask(groups("乙/a.png", "甲/img/a.png"), false).expect_err("会缺图");
    assert!(torn.contains("index.html"), "{torn}");
    let paused = background::pause(&shelf.repo_root).expect("独占");
    references::forget(&shelf.repo_id);
    let unread = ask(groups("甲/img/a.png", "乙/a.png"), false).expect_err("还没读完");
    assert!(unread.contains("还没看完"), "{unread}");
    assert_eq!(everything(&shelf), before, "一组都没动");
    drop(paused);
    assert_eq!(ask(groups("甲/img/a.png", "乙/a.png"), false), Ok(2));
    // 明说知道的照做，只并一组的也照做。
    let one = vec![group(&shelf, "丙/c.png", &["甲/img/c.png"])];
    assert_eq!(ask(one, false), Ok(1));
    let known = vec![
        group(&shelf, "丙/d.png", &["甲/img/d.png"]),
        group(&shelf, "丙/e.png", &["丁/e.png"]),
    ];
    assert_eq!(ask(known, true), Ok(2));
}
