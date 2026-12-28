//! 同步时磁盘的几种样子：不分大小写、列到一半有人在动、链接文件夹、占着写锁很久。

use super::grouping::open;
use super::moved_files::{body, Library};
use super::sync_disk::caseless;
use super::test_plugin::{relist, relist_nothing};
use super::*;
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

fn sync(library: &Library) -> Result<SyncResult, String> {
    let request = SyncRequest {
        repo_id: library.repo_id.clone(),
    };
    let locked = |work: &mut dyn FnMut() -> Result<(), String>| work();
    library
        .state
        .sync_repository_in_steps(request, &locked, &NeverCancelled)
}

fn rate(library: &Library, path: &str) -> String {
    let id = library.asset(path).expect("asset");
    let connection = open(&library.state, &library.repo_id);
    put_test_metadata(&connection, &id, "rating", &json!(5)).expect("rating");
    id
}

fn active(library: &Library) -> i64 {
    open(&library.state, &library.repo_id)
        .query_row(
            "SELECT COUNT(*) FROM assets WHERE status != 'deleted'",
            [],
            |row| row.get(0),
        )
        .expect("count")
}

/// 不分大小写的磁盘上在程序外只改了大小写：文件和文件夹的素材编号、文件夹编号都跟过去，整库的、监听报来的
/// 都是。
#[test]
fn a_change_of_case_keeps_the_asset() {
    caseless::turn_on();
    for watched in [false, true] {
        let library = Library::new(
            &format!("on-disk-case-{watched}"),
            &[
                ("Cover.PNG", body(1)),
                ("Album/One.png", body(2)),
                ("Album/Two.png", body(3)),
            ],
        );
        let ids = ["Cover.PNG", "Album/One.png", "Album/Two.png"].map(|path| rate(&library, path));
        let folder = library.folder_id("Album").expect("folder");
        library.rename("Cover.PNG", "cover.png");
        library.rename("Album", "album");
        if watched {
            library.sync_paths(&["Cover.PNG", "cover.png", "Album", "album"]);
        } else {
            sync(&library).expect("sync");
        }
        for (path, id) in ["cover.png", "album/One.png", "album/Two.png"]
            .iter()
            .zip(&ids)
        {
            assert_eq!(library.asset(path).as_ref(), Some(id), "{path} {watched}");
            let metadata = metadata_for_asset_path(&library.state, &library.repo_id, path);
            assert_eq!(metadata["rating"], json!(5));
        }
        assert_eq!(library.folder_id("album"), Some(folder));
        assert_eq!(library.folder_id("Album"), None);
        assert_eq!(active(&library), 3);
        let again = sync(&library).expect("again");
        assert_eq!((again.changed, again.deleted_assets), (false, 0));
        library.finish();
    }
}

/// 分大小写的磁盘上，只差大小写的是两个文件：一个没列出来，另一个还在，不能当成改了写法。
#[test]
fn two_files_that_differ_by_case_are_not_one() {
    let library = Library::new("on-disk-two", &[("a.png", body(1)), ("A.png", body(2))]);
    let id = library.asset("a.png");
    relist(|_, mut answer| {
        let files = answer.as_array_mut().expect("list");
        files.retain(|file| file["relativePath"] != "a.png");
        Ok(answer)
    });
    let result = sync(&library).expect("sync");
    relist_nothing();
    assert_eq!((result.deleted_assets, result.changed), (0, false));
    assert_eq!(library.asset("a.png"), id);
    library.finish();
}

/// 列到一半在程序里移走了文件夹，来源报了错：重新扫一遍，移走的还是它，不算同步失败。报的是什么字都一样。
#[test]
fn a_folder_moved_while_listing_does_not_fail_the_sync() {
    for method in ["filesystem.listFiles", "filesystem.listTree"] {
        let files = [("甲/a.png", body(1)), ("乙/b.png", body(2))];
        let library = Rc::new(Library::new("on-disk-listing", &files));
        let id = library.asset("甲/a.png");
        fs::write(library.folder.join("新的.png"), body(3)).expect("new");
        let asked = Rc::new(Cell::new(0));
        let (inside, count) = (library.clone(), asked.clone());
        relist(move |called, answer| {
            if called != method {
                return Ok(answer);
            }
            count.set(count.get() + 1);
            if count.get() > 1 {
                return Ok(answer);
            }
            let request = json!({
                "repoId": inside.repo_id, "sourcePaths": ["甲"], "parentPath": "乙",
            });
            let request = serde_json::from_value(request).expect("request");
            let moved = inside
                .state
                .move_entries_cancellable(request, &NeverCancelled);
            moved.expect("move");
            Err("来源自己的说法".to_string())
        });
        let result = sync(&library);
        relist_nothing();
        result.expect("sync");
        assert!(library.asset("新的.png").is_some());
        assert_eq!(asked.get(), 2, "{method}");
        assert_eq!(library.asset("乙/甲/a.png"), id);
        assert_eq!(active(&library), 3);
        Rc::into_inner(library).expect("library").finish();
    }
}

/// 一直报错的最多扫三遍，然后照实报；资源库整个不在了的不再扫，也什么都不标。
#[test]
fn a_listing_that_keeps_failing_is_reported() {
    let library = Library::new("on-disk-failing", &[("a.png", body(1))]);
    let asked = Rc::new(Cell::new(0));
    let count = asked.clone();
    relist(move |_, _| {
        count.set(count.get() + 1);
        Err("一直不行".to_string())
    });
    assert_eq!(sync(&library).unwrap_err(), "一直不行");
    assert_eq!(asked.replace(0), 3);

    let (from, aside) = (
        library.folder.clone(),
        library.folder.with_file_name("走了"),
    );
    let (count, to) = (asked.clone(), aside.clone());
    relist(move |_, _| {
        count.set(count.get() + 1);
        fs::rename(&from, &to).expect("away");
        Err("找不到".to_string())
    });
    sync(&library).unwrap_err();
    relist_nothing();
    assert_eq!(asked.get(), 1);
    fs::rename(&aside, &library.folder).expect("back");
    assert_eq!(active(&library), 1);
    library.finish();
}

/// 来源跳过了一个其实还在的文件夹：标不见以前再看磁盘，里面的都留着。
#[test]
fn a_skipped_folder_is_not_taken_for_lost() {
    let files = [
        ("甲/a.png", body(1)),
        ("甲/b.png", body(2)),
        ("c.png", body(3)),
    ];
    let library = Library::new("on-disk-skipped", &files);
    let folder = library.folder_id("甲");
    relist(|_, mut answer| {
        let entries = answer.as_array_mut().expect("list");
        entries.retain(|entry| {
            let path = entry.get("relativePath").or(entry.get("path"));
            !path
                .and_then(Value::as_str)
                .expect("path")
                .starts_with("甲")
        });
        Ok(answer)
    });
    let result = sync(&library).expect("sync");
    relist_nothing();
    assert_eq!((result.deleted_assets, result.changed), (0, false));
    assert_eq!(active(&library), 3);
    assert_eq!(library.folder_id("甲"), folder);
    library.finish();
}

/// 链接过去的空文件夹来源不列出来，不当成有人在动，扫一遍就够。
#[cfg(unix)]
#[test]
fn an_emptied_linked_folder_is_scanned_once() {
    let library = Library::new("on-disk-link", &[("a.png", body(1))]);
    let outside = library.folder.with_file_name("outside");
    fs::create_dir_all(outside.join("里层")).expect("outside");
    fs::write(outside.join("里层/b.png"), body(2)).expect("file");
    std::os::unix::fs::symlink(&outside, library.folder.join("链接")).expect("link");
    let asked = Rc::new(Cell::new(0));
    let count = asked.clone();
    relist(move |method, mut answer| {
        if method == "filesystem.listTree" {
            count.set(count.get() + 1);
            let nodes = answer.as_array_mut().expect("tree");
            nodes.retain(|node| node["path"] != "链接");
        }
        Ok(answer)
    });
    sync(&library).expect("sync");
    assert_eq!(asked.replace(0), 1);
    assert!(library.folder_id("链接/里层").is_some());
    fs::remove_file(outside.join("里层/b.png")).expect("empty");
    sync(&library).expect("emptied");
    assert_eq!(asked.replace(0), 1);
    assert_eq!(library.folder_id("链接/里层"), None);
    assert!(!sync(&library).expect("again").changed);
    assert_eq!(asked.get(), 1);
    relist_nothing();
    library.finish();
}

/// 写锁按时间分段：写够了就提交，剩下的接着写，不漏也不重。
#[test]
fn a_slow_write_is_split_by_time() {
    struct Counted<'a>(&'a Transaction<'a>, RefCell<Vec<usize>>);
    impl SyncStore for Counted<'_> {
        fn read(
            &self,
            work: &mut dyn FnMut(&Transaction<'_>) -> Result<(), String>,
        ) -> Result<(), String> {
            work(self.0)
        }
        fn write(
            &self,
            work: &mut dyn FnMut(&Transaction<'_>) -> Result<(), String>,
        ) -> Result<(), String> {
            self.1.borrow_mut().push(0);
            work(self.0)
        }
    }
    let library = Library::new("on-disk-slices", &[("a.png", body(1))]);
    let repo = library
        .state
        .load_repository_record(&library.repo_id)
        .expect("record");
    let mut connection = open(&library.state, &library.repo_id);
    let tx = connection.transaction().expect("tx");
    let store = Counted(&tx, RefCell::default());
    let root = &library.state.root;
    let run = SyncRun::new(root, &repo, &store, &NeverCancelled, "scan", Vec::new());
    let mut written = Vec::new();
    let mut write = |slice: Duration| {
        run.slice.set(slice);
        store.1.borrow_mut().clear();
        written.clear();
        run.write_in_slices(&[1, 2, 3, 4], |_, item| {
            written.push(*item);
            *store.1.borrow_mut().last_mut().expect("slice") += 1;
            Ok(())
        })
        .expect("write");
        assert_eq!(written, [1, 2, 3, 4]);
        store.1.borrow().clone()
    };
    assert_eq!(write(Duration::ZERO), [1, 1, 1, 1]);
    assert_eq!(write(Duration::from_secs(60)), [4]);
    drop(tx);
    drop(connection);
    library.finish();
}

/// 自己换过封面的文件换了内容：封面留着，素材行上的还是空的。
#[test]
fn a_custom_cover_survives_new_content() {
    let library = Library::new("on-disk-cover", &[("a.png", body(1))]);
    let repo = library
        .state
        .load_repository_record(&library.repo_id)
        .expect("record");
    let connection = open(&library.state, &library.repo_id);
    upsert_entry_thumbnail_record(
        &connection,
        &repo.library,
        "a.png",
        "file",
        "/我的.png",
        true,
    )
    .expect("custom");
    fs::write(library.folder.join("a.png"), vec![9; 7000]).expect("changed");
    assert_eq!(sync(&library).expect("sync").updated_assets, 1);
    let cover = load_entry_thumbnail_record(&connection, &repo.library, "a.png", "file")
        .expect("cover")
        .expect("kept");
    assert_eq!((cover.path.as_str(), cover.custom), ("/我的.png", true));
    let row: Option<String> = connection
        .query_row("SELECT thumbnail_path FROM assets", [], |row| row.get(0))
        .expect("row");
    assert_eq!(row, None);
    drop(connection);
    library.finish();
}

/// 问插件的途中同一个文件夹里又有增减：划掉的只是读到的那个记号，新记的留给下一次。
#[test]
fn a_folder_noted_again_while_asking_stays_noted() {
    let library = Library::new("on-disk-noted", &[("a.png", body(1))]);
    let connection = open(&library.state, &library.repo_id);
    let repo = library.state.load_repository_record(&library.repo_id);
    let key = repo.expect("record").library;
    for folder in ["甲", "乙"] {
        note_folder(&connection, &key, folder).expect("note");
    }
    let asked = load_noted_folders(&connection, &key).expect("noted");
    assert_eq!(asked.len(), 2);
    note_neighbours(&connection, &key, "甲/b.png").expect("again");
    settle_folders(&connection, &key, &asked).expect("settle");
    let left = load_noted_folders(&connection, &key).expect("left");
    assert_eq!(left.keys().collect::<Vec<_>>(), ["甲"]);
    drop(connection);
    library.finish();
}

/// 分批的列表途中丢了：什么来源都从头再列，算在三遍里；收齐以前什么都不标。
#[test]
fn a_listing_lost_halfway_starts_over() {
    let files = [("甲/a.png", body(1)), ("甲/b.png", body(2))];
    let library = Library::new("on-disk-page-lost", &files);
    fs::write(library.folder.join("新的.png"), body(3)).expect("new");
    let from = library.folder.clone();
    let aside = library.folder.with_file_name("on-disk-page-lost-aside");
    let asked = Rc::new(Cell::new(0));
    let (count, lost) = (asked.clone(), Rc::new(Cell::new(2)));
    let losing = lost.clone();
    let mut second = Vec::new();
    relist(move |called, mut answer| {
        if called != "filesystem.listFiles" {
            return Ok(answer);
        }
        count.set(count.get() + 1);
        if second.is_empty() {
            second = answer.as_array_mut().expect("list").split_off(1);
            return Ok(json!({ "entries": answer, "nextCursor": "后面的" }));
        }
        let rest = std::mem::take(&mut second);
        if losing.get() == 0 {
            return Ok(json!({ "entries": rest }));
        }
        losing.set(losing.get() - 1);
        // 根目录看起来不在，就和没有本机文件夹的来源一样，别的错不会重扫。
        fs::rename(&from, &aside).expect("away");
        let (from, aside) = (from.clone(), aside.clone());
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(100));
            fs::rename(&aside, &from).expect("back");
        });
        Err("momobako.page_lost：分批的列表已经不在了".to_string())
    });
    let result = sync(&library).expect("第三遍收齐");
    assert_eq!((asked.replace(0), result.deleted_assets), (6, 0));
    assert_eq!(active(&library), 3);

    lost.set(3);
    let error = sync(&library).unwrap_err();
    relist_nothing();
    assert!(error.starts_with("momobako.page_lost"), "{error}");
    assert_eq!(asked.get(), 6);
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert_eq!(active(&library), 3, "没收齐的不拿来标丢失");
    library.finish();
}

/// 列文件时用户取消了：交回的是取消，不当成列文件出错再扫一遍；没取消的照旧。
#[test]
fn a_cancelled_listing_is_not_listed_again() {
    struct Cancelled(bool);
    impl CancellationCheck for Cancelled {
        fn is_cancelled(&self) -> bool {
            self.0
        }
    }
    let library = Library::new("on-disk-cancelled-listing", &[("a.png", body(1))]);
    let repo = library.state.load_repository_record(&library.repo_id);
    let repo = repo.expect("record");
    let store = InSteps::new(&library.state, &repo.library, None);
    for (cancelled, error) in [(true, CANCELLED), (true, "列不出来"), (false, "列不出来")] {
        let stop = Cancelled(cancelled);
        let root = &library.state.root;
        let run = SyncRun::new(root, &repo, &store, &stop, "scan", Vec::new());
        let answer = run.listing(Err::<(), _>(error.to_string()));
        let expected = if cancelled { CANCELLED } else { error };
        assert_eq!(answer.unwrap_err(), expected);
        assert_eq!(run.listing_failed.get(), !cancelled);
    }
    library.finish();
}
