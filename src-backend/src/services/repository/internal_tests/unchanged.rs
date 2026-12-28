//! 没变的文件同步时跳过：真没变的一样都不写，该写的一样不漏；同步到一半用户改的东西盖不掉。

use super::grouping::open;
use super::moved_files::{body, Library};
use super::revision::edit;
use super::*;
use serde_json::json;
use std::cell::Cell;

fn request(library: &Library) -> SyncRequest {
    SyncRequest {
        repo_id: library.repo_id.clone(),
    }
}

/// 分段同步，第 `at` 次拿到写锁时先替用户做 `act`。返回结果和一共拿了几次锁。
fn sync_while(
    library: &Library,
    at: usize,
    act: &dyn Fn(),
    cancellation: &dyn CancellationCheck,
) -> (Result<SyncResult, String>, usize) {
    let steps = Cell::new(0);
    let locked = |work: &mut dyn FnMut() -> Result<(), String>| {
        steps.set(steps.get() + 1);
        if steps.get() == at {
            act();
        }
        work()
    };
    let result = library
        .state
        .sync_repository_in_steps(request(library), &locked, cancellation);
    (result, steps.get())
}

fn sync(library: &Library) -> SyncResult {
    sync_while(library, 0, &|| {}, &NeverCancelled)
        .0
        .expect("同步")
}

/// 数据库有没有被别的连接写过：`data_version` 不变，就是一次写入都没有。
fn data_version(connection: &Connection) -> i64 {
    connection
        .query_row("PRAGMA data_version", [], |row| row.get(0))
        .expect("data version")
}

fn write_later(library: &Library, path: &str, content: &[u8]) {
    let file = library.folder.join(path);
    fs::write(&file, content).expect("write");
    touch(library, path, 60);
}

fn touch(library: &Library, path: &str, later: u64) {
    fs::File::options()
        .write(true)
        .open(library.folder.join(path))
        .and_then(|file| file.set_modified(SystemTime::now() + Duration::from_secs(later)))
        .expect("touch");
}

fn text(library: &Library, path: &str, column: &str) -> Option<String> {
    open(&library.state, &library.repo_id)
        .query_row(
            &format!("SELECT {column} FROM assets WHERE path = ?1"),
            [path],
            |row| row.get(0),
        )
        .expect("asset")
}

fn execute(library: &Library, sql: &str) {
    open(&library.state, &library.repo_id)
        .execute_batch(sql)
        .expect("sql");
}

/// 没变过的再同步一次，素材、元数据、事件、索引队列、文件夹什么都不写；整库的、监听报来的都是。
#[test]
fn nothing_is_written_when_nothing_changed() {
    let files = [
        ("甲/a.txt", body(1)),
        ("甲/乙/b.txt", body(2)),
        ("c.txt", body(3)),
    ];
    let library = Library::new("unchanged-nothing", &files);
    fs::create_dir(library.folder.join("空的")).expect("empty folder");
    let first = sync(&library);
    assert!(first.changed, "多了一个空文件夹");
    assert_eq!((first.unchanged_assets, first.updated_assets), (3, 0));
    let watching = open(&library.state, &library.repo_id);
    let before = data_version(&watching);
    let result = sync(&library);
    assert_eq!(
        (
            result.scanned_files,
            result.unchanged_assets,
            result.updated_assets
        ),
        (3, 3, 0)
    );
    assert_eq!((result.created_events, result.changed), (0, false));
    assert_eq!(data_version(&watching), before, "整库同步写了数据库");
    library.sync_paths(&["c.txt", "甲", "甲/a.txt"]);
    assert_eq!(data_version(&watching), before, "监听报来的写了数据库");
    let events = "SELECT COUNT(*) FROM events WHERE event_type = 'asset.scanned'";
    let events: i64 = watching
        .query_row(events, [], |row| row.get(0))
        .expect("events");
    assert_eq!(events, 0);
    drop(watching);
    library.finish();
}

/// 文件夹的时间是它自己和里面文件最晚的那个。监听只看了其中几个文件，不能拿它们把时间改早，不然下次整库同步
/// 又要改回来。
#[test]
fn a_partial_look_does_not_turn_a_folder_back() {
    let files = [("甲/a.txt", body(1)), ("甲/乙/b.txt", body(2))];
    let library = Library::new("unchanged-folder-time", &files);
    touch(&library, "甲/乙/b.txt", 60);
    sync(&library);
    let watching = open(&library.state, &library.repo_id);
    let before = data_version(&watching);
    library.sync_paths(&["甲/a.txt"]);
    library.sync_paths(&["甲"]);
    assert_eq!(data_version(&watching), before, "监听报来的写了数据库");
    assert!(!sync(&library).changed);

    write_later(&library, "甲/a.txt", &body(3));
    touch(&library, "甲/a.txt", 120);
    library.sync_paths(&["甲", "甲/a.txt"]);
    assert!(!sync(&library).changed, "变晚了的监听就记对了");
    drop(watching);
    library.finish();
}

/// 大小一样、换了内容的，靠修改时间认出来重新算哈希；只碰了修改时间的把时间记上，不算换了内容。
#[test]
fn a_same_sized_change_is_still_noticed() {
    let library = Library::new(
        "unchanged-same-size",
        &[("a.txt", body(1)), ("b.txt", body(2))],
    );
    let hashes = || ["a.txt", "b.txt"].map(|path| text(&library, path, "hash"));
    let times = || ["a.txt", "b.txt"].map(|path| text(&library, path, "modified_at"));
    let (before, stamped) = (hashes(), times());
    write_later(&library, "a.txt", &body(9));
    touch(&library, "b.txt", 60);
    let result = sync(&library);
    assert_eq!((result.updated_assets, result.unchanged_assets), (2, 0));
    let after = hashes();
    assert_ne!(after[0], before[0]);
    assert_eq!(after[1], before[1]);
    assert_ne!(times()[1], stamped[1]);
    assert_eq!(sync(&library).unchanged_assets, 2);
    library.finish();
}

/// 硬链接成员的状态、标着待检查的、没有内容哈希的旧记录，和文件自己没变也照样核对。
#[test]
fn records_that_do_not_add_up_are_checked_again() {
    let library = Library::new(
        "unchanged-records",
        &[("a.txt", body(1)), ("b.txt", body(1))],
    );
    let hash = text(&library, "a.txt", "hash").expect("hash");
    execute(
        &library,
        &format!(
            "INSERT INTO hardlink_groups (group_id, repo_id, content_hash, size_bytes, created_at, updated_at)
             SELECT 'g', repo_id, '{hash}', size_bytes, '', '' FROM assets WHERE path = 'a.txt';
             INSERT INTO hardlink_members (group_id, repo_id, asset_id, path, link_state, linked_at, verified_at)
             SELECT 'g', repo_id, asset_id, path, 'linked', '', '' FROM assets;"
        ),
    );
    let state = |path: &str| -> String {
        open(&library.state, &library.repo_id)
            .query_row(
                "SELECT link_state FROM hardlink_members WHERE path = ?1",
                [path],
                |row| row.get(0),
            )
            .expect("member")
    };
    assert_eq!(sync(&library).unchanged_assets, 2, "核对过的不用再写");
    execute(
        &library,
        "UPDATE hardlink_members SET link_state = 'broken'",
    );
    assert_eq!(sync(&library).updated_assets, 2);
    assert_eq!(state("a.txt"), "linked");
    write_later(&library, "b.txt", &body(7));
    sync(&library);
    assert_eq!(
        (state("a.txt"), state("b.txt")),
        ("linked".into(), "broken".into())
    );

    execute(
        &library,
        "UPDATE assets SET status = 'modified' WHERE path = 'a.txt'",
    );
    assert_eq!(sync(&library).updated_assets, 1);
    assert_eq!(text(&library, "a.txt", "status").as_deref(), Some("synced"));
    execute(
        &library,
        "UPDATE assets SET hash = 'size:6000' WHERE path = 'a.txt'",
    );
    assert_eq!(sync(&library).updated_assets, 1);
    assert_eq!(text(&library, "a.txt", "hash"), Some(hash));
    library.finish();
}

/// 不见了又原样回来的，恢复成在用的同一件。
#[test]
fn a_file_that_came_back_is_restored() {
    let library = Library::new("unchanged-back", &[("a.txt", body(1)), ("b.txt", body(2))]);
    let asset = library.asset("a.txt");
    let aside = library.folder.with_file_name("aside.txt");
    fs::rename(library.folder.join("a.txt"), &aside).expect("away");
    let gone = sync(&library);
    assert_eq!((gone.deleted_assets, gone.changed), (1, true));
    assert_eq!(library.asset("a.txt"), None);
    fs::rename(&aside, library.folder.join("a.txt")).expect("back");
    let back = sync(&library);
    assert_eq!((back.updated_assets, back.changed), (1, true));
    assert_eq!(library.asset("a.txt"), asset);
    assert_eq!(text(&library, "a.txt", "missing_since"), None);
    library.finish();
}

/// 默认元数据只写了一半的、整份换过的、换了版本的解析插件没读过的，都不算补齐。
#[test]
fn half_written_defaults_are_completed() {
    let library = Library::new(
        "unchanged-defaults",
        &[("a.txt", body(1)), ("b.txt", body(2))],
    );
    let seeded = |path: &str| metadata_for_asset_path(&library.state, &library.repo_id, path);
    let full = seeded("a.txt");
    execute(
        &library,
        "DELETE FROM metadata WHERE key IN ('rating', 'fileCreatedAt')
           AND asset_id = (SELECT asset_id FROM assets WHERE path = 'a.txt');
         UPDATE assets SET defaults_from = NULL;",
    );
    let result = sync(&library);
    assert_eq!((result.updated_assets, result.unchanged_assets), (1, 1));
    assert_eq!(
        seeded("a.txt").keys().collect::<Vec<_>>(),
        full.keys().collect::<Vec<_>>()
    );
    assert!(["a.txt", "b.txt"]
        .iter()
        .all(|path| text(&library, path, "defaults_from").is_some()));
    assert_eq!(sync(&library).updated_assets, 0);

    // 少了一项的，不管从哪里少的，同一个事务里就不算补齐了。
    let connection = open(&library.state, &library.repo_id);
    let id = library.asset("b.txt").expect("asset");
    asset_store::remove_metadata(&connection, &id, "rating").expect("remove");
    drop(connection);
    assert_eq!(text(&library, "b.txt", "defaults_from"), None);
    assert_eq!(sync(&library).updated_assets, 1);
    assert!(seeded("b.txt").contains_key("rating"));
    library.finish();
}

/// 来源报的随便哪一样变了都要写：载荷、标签、状态、封面、本机路径，和被别人改掉的镜像字段。
#[test]
fn whatever_the_source_reports_is_compared() {
    let _lock = playback_test_lock();
    let (state, root, repo_root, _) = create_test_state("unchanged-source");
    let repo_id = create_netease_repository_without_initial_sync(&state, &repo_root, json!({}));
    let repo = state.load_repository_record(&repo_id).expect("record");
    let song = |change: serde_json::Value| -> DiscoveredFile {
        let mut file = json!({
            "relativePath": "歌单/a.mp3", "filename": "a.mp3", "extension": "mp3",
            "sizeBytes": 5, "modifiedAt": "2026-06-14T00:00:00Z", "isVirtual": true,
            "providerId": "netease", "providerItemId": "1", "tags": ["一", "二"],
            "sourcePayload": { "album": "专辑", "songId": 1 }, "status": "synced",
        });
        for (key, value) in change.as_object().expect("object") {
            file[key] = value.clone();
        }
        serde_json::from_value(file).expect("file")
    };
    let mirror = vec!["album".to_string()];
    let mut connection = state.open_repository_connection(&repo).expect("open");
    let sources = DefaultSources::load(&state.root);
    let write = |tx: &Transaction<'_>| {
        let store = Within(tx);
        let run = SyncRun::new(
            &state.root,
            &repo,
            &store,
            &NeverCancelled,
            "scan",
            mirror.clone(),
        );
        let known = run.load_known(tx).expect("known");
        let (none, held) = (HashSet::new(), HeldMoves::default());
        run.write_changed(&mut [song(json!({}))], &known, &none, &held, &|_| false)
            .expect("write");
        run.finish(1)
    };
    let tx = connection.transaction().expect("tx");
    assert_eq!(write(&tx).created_assets, 1);
    let need = |file: DiscoveredFile| {
        let known = Known::load(&tx, &repo, &mirror).expect("known");
        known.need(&file, false, &sources)
    };
    // 测试里没有宿主接插件调用，解析插件都没答上来，所以还要再问；素材自己不用写。
    let same = |need: Need| !matches!(need, Need::Write);
    assert!(same(need(song(json!({})))));
    assert!(same(need(song(json!({ "tags": ["二", "一"] })))));
    for change in [
        json!({ "tags": ["一"] }),
        json!({ "tags": ["一", "三"] }),
        json!({ "tags": [] }),
        json!({ "sourcePayload": { "album": "别的", "songId": 1 } }),
        json!({ "sourcePayload": { "album": "专辑", "songId": 2 } }),
        json!({ "status": "online" }),
        json!({ "providerItemId": "2" }),
        json!({ "localAbsolutePath": "/别处/a.mp3" }),
        json!({ "thumbnailLocalAbsolutePath": "/封面.jpg" }),
        json!({ "sizeBytes": 6 }),
        json!({ "modifiedAt": "2026-06-15T00:00:00Z" }),
        json!({ "isVirtual": false }),
    ] {
        assert_eq!(need(song(change.clone())), Need::Write, "{change}");
    }
    let version = |tx: &Transaction<'_>| -> i64 {
        tx.query_row("SELECT version FROM assets", [], |row| row.get(0))
            .expect("version")
    };
    let before = version(&tx);
    assert_eq!(write(&tx).updated_assets, 0);
    assert_eq!(version(&tx), before);
    tx.execute(
        "UPDATE metadata SET value_json = '\"我的\"' WHERE key = 'album'",
        [],
    )
    .expect("edit");
    assert_eq!(need(song(json!({}))), Need::Write, "镜像字段照来源的写回");
    assert_eq!(write(&tx).updated_assets, 1);
    assert!(same(need(song(json!({})))));

    // 用户自己换过封面的，来源报什么都不盖；别的变了要写时也留着。
    let covered = |cover: &str| json!({ "thumbnailLocalAbsolutePath": cover });
    let cover = || {
        load_entry_thumbnail_record(&tx, &repo.library, "歌单/a.mp3", "file")
            .expect("cover")
            .map(|record| (record.path, record.custom))
    };
    let write_song = |change: serde_json::Value| {
        let store = Within(&tx);
        let origin = "scan";
        let keys = mirror.clone();
        let run = SyncRun::new(&state.root, &repo, &store, &NeverCancelled, origin, keys);
        let known = run.load_known(&tx).expect("known");
        let (none, held) = (HashSet::new(), HeldMoves::default());
        run.write_changed(&mut [song(change)], &known, &none, &held, &|_| false)
            .expect("write");
    };
    write_song(covered("/来源.jpg"));
    assert_eq!(cover(), Some(("/来源.jpg".to_string(), false)));
    assert!(same(need(song(covered("/来源.jpg")))));
    upsert_entry_thumbnail_record(&tx, &repo.library, "歌单/a.mp3", "file", "/我的.png", true)
        .expect("custom");
    tx.execute("UPDATE assets SET thumbnail_path = NULL", [])
        .expect("clear");
    for source in ["/来源.jpg", "/来源换了.jpg"] {
        assert!(same(need(song(covered(source)))), "{source}");
        let mut change = covered(source);
        change["tags"] = json!([source]);
        assert_eq!(need(song(change.clone())), Need::Write);
        write_song(change);
        assert_eq!(cover(), Some(("/我的.png".to_string(), true)));
        let row: Option<String> = tx
            .query_row("SELECT thumbnail_path FROM assets", [], |row| row.get(0))
            .expect("row");
        assert_eq!(row, None);
        write_song(covered(source));
    }
    drop(tx);
    drop(connection);
    drop(state);
    fs::remove_dir_all(root).expect("cleanup");
}

/// 几百个文件分成几个事务写：中途取消，写好的留着，再来一次接着写完。从没做完过一次的一直不算同步过。
#[test]
fn an_interrupted_sync_is_finished_by_the_next_one() {
    struct Enough<'a>(&'a Library);
    impl CancellationCheck for Enough<'_> {
        fn is_cancelled(&self) -> bool {
            let count = "SELECT COUNT(*) > 1 FROM assets";
            let connection = open(&self.0.state, &self.0.repo_id);
            connection
                .query_row(count, [], |row| row.get(0))
                .expect("count")
        }
    }
    for first in [false, true] {
        let name = format!("unchanged-interrupted-{first}");
        let library = Library::new(&name, &[("起.txt", body(1))]);
        if first {
            execute(&library, "UPDATE repositories SET first_synced_at = NULL");
        }
        for index in 0..700 {
            let file = library.folder.join(format!("{index}.txt"));
            fs::write(file, index.to_string()).expect("file");
        }
        let synced = || library.state.list_repositories().expect("list")[0].synced;
        let count = || -> i64 {
            open(&library.state, &library.repo_id)
                .query_row("SELECT COUNT(*) FROM assets", [], |row| row.get(0))
                .expect("count")
        };
        assert_eq!(synced(), !first);
        let (stopped, _) = sync_while(&library, 0, &|| {}, &Enough(&library));
        assert_eq!(stopped.unwrap_err(), "repository operation cancelled");
        let kept = count();
        assert!(kept > 1 && (first || kept < 701), "{kept}");
        assert_eq!(synced(), !first);
        assert_eq!(sync(&library).created_assets, 701 - kept);
        assert_eq!(count(), 701);
        assert!(synced());
        library.finish();
    }
}

/// 不管在哪一段之前插进来：用户刚改的名、移的位置、写的字段、删的文件、建的文件夹都留着，没有被当成丢失的。
#[test]
fn what_the_user_does_meanwhile_is_kept() {
    let mut at = 1;
    loop {
        let library = Library::new(
            &format!("unchanged-meanwhile-{at}"),
            &[
                ("改名.txt", body(1)),
                ("移动.txt", body(2)),
                ("写字段.txt", body(3)),
                ("删掉.txt", body(4)),
                ("夹/里面.txt", body(5)),
                ("外面删的.txt", body(6)),
                ("外面改名.txt", body(7)),
                ("安静的.txt", body(8)),
            ],
        );
        let ids = [
            "改名.txt",
            "移动.txt",
            "写字段.txt",
            "夹/里面.txt",
            "外面改名.txt",
        ]
        .map(|path| library.asset(path).expect("asset"));
        // 前一半在程序外都变过，同步有活要干；后来插进来的操作碰的就是它们。
        for (path, seed) in [
            ("改名.txt", 11),
            ("移动.txt", 12),
            ("写字段.txt", 13),
            ("夹/里面.txt", 15),
        ] {
            write_later(&library, path, &body(seed));
        }
        fs::remove_file(library.folder.join("外面删的.txt")).expect("remove");
        library.rename("外面改名.txt", "外面改过.txt");
        fs::write(library.folder.join("新的.txt"), body(20)).expect("new");
        fs::create_dir(library.folder.join("目标")).expect("folder");
        let act = || {
            let state = &library.state;
            let repo_id = library.repo_id.clone();
            let rename = |path: &str, new_name: &str| {
                let request = json!({ "repoId": repo_id, "path": path, "newName": new_name });
                state
                    .rename_entry(serde_json::from_value(request).expect("request"))
                    .expect("rename");
            };
            rename("改名.txt", "改过.txt");
            rename("夹", "夹子");
            rename("新的.txt", "新名字.txt");
            state
                .move_entries_cancellable(
                    serde_json::from_value(json!({
                        "repoId": repo_id, "sourcePaths": ["移动.txt"], "parentPath": "目标",
                    }))
                    .expect("request"),
                    &NeverCancelled,
                )
                .expect("move");
            state
                .delete_entry(
                    serde_json::from_value(json!({
                        "repoId": repo_id, "path": "删掉.txt", "mode": "trash",
                    }))
                    .expect("request"),
                )
                .expect("delete");
            edit(state, &repo_id, &ids[2], "comment", json!("我写的"));
        };
        let (result, steps) = sync_while(&library, at, &act, &NeverCancelled);
        if at > steps {
            library.finish();
            break;
        }
        result.expect("同步");
        let paths = [
            "改过.txt",
            "目标/移动.txt",
            "写字段.txt",
            "夹子/里面.txt",
            "外面改过.txt",
        ];
        for (path, id) in paths.iter().zip(&ids) {
            assert_eq!(
                library.asset(path).as_deref(),
                Some(id.as_str()),
                "第 {at} 段：{path}"
            );
        }
        assert_eq!(
            metadata_for_asset_path(&library.state, &library.repo_id, "写字段.txt")["comment"],
            json!("我写的")
        );
        assert!(library.asset("新名字.txt").is_some(), "第 {at} 段");
        for path in [
            "改名.txt",
            "移动.txt",
            "删掉.txt",
            "夹/里面.txt",
            "外面删的.txt",
            "新的.txt",
        ] {
            assert_eq!(library.asset(path), None, "第 {at} 段：{path}");
        }
        let connection = open(&library.state, &library.repo_id);
        let folders = connection
            .prepare("SELECT path FROM directories WHERE path != '' ORDER BY path")
            .expect("prepare")
            .query_map([], |row| row.get::<_, String>(0))
            .expect("query")
            .collect::<Result<Vec<_>, _>>()
            .expect("folders");
        assert_eq!(folders, ["夹子", "目标"], "第 {at} 段");
        drop(connection);
        // 全都跟上以后再来一次，没有还差着的。
        sync(&library);
        let last = sync(&library);
        assert_eq!(
            (last.updated_assets, last.deleted_assets, last.changed),
            (0, 0, false)
        );
        library.finish();
        at += 1;
    }
    assert!(at > 4, "分段太少，没有试到：{at}");
}

/// 同步到一半位置上换成了别的资源库：后面的都不写，新来的一个字节也不动。
#[test]
fn a_library_swapped_in_meanwhile_is_not_written() {
    let library = Library::new("unchanged-swapped", &[("a.txt", body(1))]);
    let other = Library::new("unchanged-newcomer", &[("b.txt", body(2))]);
    execute(&other, "PRAGMA wal_checkpoint(TRUNCATE)");
    let aside = library.folder.with_file_name("aside");
    let contents = |folder: &Path| {
        let database = repository_meta_dir(folder).join("metadata.db");
        let connection = Connection::open(database).expect("open");
        let read = |sql: &str| -> i64 {
            connection
                .query_row(sql, [], |row| row.get(0))
                .expect("count")
        };
        (
            read("SELECT COUNT(*) FROM assets"),
            read("SELECT SUM(version) FROM assets"),
        )
    };
    let before = contents(&other.folder);
    for at in 2..4 {
        write_later(&library, "a.txt", &body(at as u8 + 10));
        let swap = || {
            fs::rename(&library.folder, &aside).expect("aside");
            fs::rename(&other.folder, &library.folder).expect("newcomer");
        };
        let (result, steps) = sync_while(&library, at, &swap, &NeverCancelled);
        assert_eq!(steps, at, "换掉以后不再往下写");
        result.expect_err("换了资源库");
        assert_eq!(contents(&library.folder), before);
        fs::rename(&library.folder, &other.folder).expect("newcomer back");
        fs::rename(&aside, &library.folder).expect("back");
    }
    other.finish();
    library.finish();
}

/// 旧库没有这两列：补上以后，有内容的算同步过，默认元数据下次同步核对一遍就记上。
#[test]
fn an_older_library_opens_at_once_and_is_checked_once() {
    let library = Library::new("unchanged-upgrade", &[("a.txt", body(1))]);
    execute(
        &library,
        "ALTER TABLE assets DROP COLUMN defaults_from;
         ALTER TABLE repositories DROP COLUMN first_synced_at;",
    );
    assert!(library.state.list_repositories().expect("list")[0].synced);
    assert_eq!(text(&library, "a.txt", "defaults_from"), None);
    let result = sync(&library);
    assert_eq!((result.updated_assets, result.changed), (0, false));
    assert!(text(&library, "a.txt", "defaults_from").is_some());
    library.finish();
}
