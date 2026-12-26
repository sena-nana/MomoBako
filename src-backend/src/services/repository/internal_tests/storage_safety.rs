//! 打不开资源库数据库时不能丢数据：只有文件真的损坏才重建，原文件留底；升级前先备份。

use super::grouping::{downgrade, library, open};
use super::test_support::set_test_page_limit;
use super::*;

const RATING: &str = "SELECT value_json FROM metadata WHERE key = 'rating'";

/// 一个有评分的资源库。评分只存在库里，重建补不回来，拿它看旧库还在不在。
fn rated_library(name: &str) -> (RepositoryState, PathBuf, String, PathBuf) {
    let (state, root, repo_id, _) = library(name, &[("a.mp3", serde_json::json!({"rating": 5}))]);
    let database = PathBuf::from(open(&state, &repo_id).path().expect("database path"));
    (state, root, repo_id, database)
}

fn try_open(state: &RepositoryState, repo_id: &str) -> Result<Connection, String> {
    let repo = state.load_repository_record(repo_id).expect("record");
    state.open_repository_connection(
        &repo.summary.repo_id,
        &repo.summary.path,
        &repo.backend_record,
    )
}

fn rating(database: &Path) -> String {
    Connection::open(database)
        .expect("database should open")
        .query_row(RATING, [], |row| row.get(0))
        .expect("rating should stay")
}

/// 退回没有记版本号的早期库：版本读出来是 0，但里面有文件和评分。
fn forget_version(connection: &Connection) {
    downgrade(connection);
    connection
        .execute_batch("DROP TABLE schema_version; VACUUM;")
        .expect("version should be dropped");
}

fn files_in(folder: &Path, prefix: &str) -> Vec<PathBuf> {
    let mut files = fs::read_dir(folder)
        .expect("folder")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with(prefix))
        })
        .collect::<Vec<_>>();
    files.sort();
    files
}

/// 没记版本号的旧库升级时磁盘满：报错，库原样留着；腾出空间后再打开就能升级。
#[test]
fn full_disk_during_upgrade_keeps_the_database() {
    let (state, root, repo_id, database) = rated_library("disk-full-upgrade");
    forget_version(&Connection::open(&database).expect("database"));

    set_test_page_limit(Some(1));
    let error = try_open(&state, &repo_id).expect_err("upgrade should run out of space");
    set_test_page_limit(None);
    assert!(
        error.contains("schema upgrade failed") && error.contains("full"),
        "{error}"
    );
    assert_eq!(rating(&database), "5");
    assert!(files_in(database.parent().expect("folder"), "metadata.damaged-").is_empty());

    let connection = try_open(&state, &repo_id).expect("upgrade should succeed with free space");
    let kept: String = connection
        .query_row(RATING, [], |row| row.get(0))
        .expect("rating after upgrade");
    assert_eq!(kept, "5");
    drop(connection);
    fs::remove_dir_all(root).expect("cleanup");
}

/// 新建库时磁盘满留下的空文件，下次打开要当成没有库、从来源补内容，不能一直是空的。
#[test]
fn empty_database_left_by_a_full_disk_is_filled_later() {
    let (state, root, repo_id, database) = rated_library("disk-full-create");
    fs::remove_file(&database).expect("database should be removed");
    set_test_page_limit(Some(1));
    let error = try_open(&state, &repo_id).expect_err("creation should run out of space");
    set_test_page_limit(None);
    assert!(error.contains("full"), "{error}");
    assert!(database.exists());

    let connection = try_open(&state, &repo_id).expect("database should be created");
    let assets: i64 = connection
        .query_row("SELECT COUNT(*) FROM assets", [], |row| row.get(0))
        .expect("assets");
    assert_eq!(assets, 1);
    drop(connection);
    fs::remove_dir_all(root).expect("cleanup");
}

/// SQLite 打不开文件时不是损坏。WAL 的位置被一个文件夹占着，也会报「打不开」，用 root 跑测试时一样有效。
#[test]
fn unopenable_database_is_left_alone() {
    let (state, root, repo_id, database) = rated_library("cannot-open");
    let blocker = database.with_file_name("metadata.db-wal");
    assert!(!blocker.exists(), "所有连接都关了，不该还有 WAL");
    fs::create_dir(&blocker).expect("blocker");
    let before = fs::read(&database).expect("database bytes");
    let error = try_open(&state, &repo_id).expect_err("database should not open");
    assert!(error.contains("unable to open"), "{error}");
    assert_eq!(fs::read(&database).expect("database bytes"), before);

    fs::remove_dir(&blocker).expect("blocker should be removed");
    assert_eq!(rating(&database), "5");
    fs::remove_dir_all(root).expect("cleanup");
}

/// 没有读权限时报错，文件不动。root 不受权限限制，这时跳过，由上一条测试兜底。
#[cfg(unix)]
#[test]
fn unreadable_database_is_left_alone() {
    use std::os::unix::fs::PermissionsExt;
    let (state, root, repo_id, database) = rated_library("no-permission");
    let allow = |mode| {
        fs::set_permissions(&database, fs::Permissions::from_mode(mode)).expect("permissions");
    };
    allow(0o000);
    if File::open(&database).is_ok() {
        eprintln!("当前用户不受文件权限限制，跳过。");
    } else {
        let result = try_open(&state, &repo_id);
        allow(0o600);
        result.expect_err("database should not open");
        assert_eq!(rating(&database), "5");
    }
    fs::remove_dir_all(root).expect("cleanup");
}

/// 文件损坏时重建，原来的库连同 WAL、SHM 改成同一个名字留底，一个字节都不少。
#[test]
fn damaged_database_is_kept_and_rebuilt() {
    let (state, root, repo_id, database) = rated_library("damaged");
    let folder = database.parent().expect("folder");
    let damaged = vec![b'x'; 8192];
    fs::write(&database, &damaged).expect("damage");
    fs::write(folder.join("metadata.db-wal"), b"wal").expect("wal");
    fs::write(folder.join("metadata.db-shm"), b"shm").expect("shm");

    let connection = try_open(&state, &repo_id).expect("database should be rebuilt");
    let assets: i64 = connection
        .query_row("SELECT COUNT(*) FROM assets", [], |row| row.get(0))
        .expect("assets");
    assert_eq!(assets, 1);
    let kept = files_in(folder, "metadata.damaged-");
    assert_eq!(kept.len(), 3, "{kept:?}");
    assert_eq!(fs::read(&kept[0]).expect("kept database"), damaged);
    let name = kept[0].to_string_lossy().into_owned();
    assert!(name.ends_with(".db"), "{name}");
    assert_eq!(fs::read(format!("{name}-wal")).expect("kept wal"), b"wal");
    drop(connection);
    fs::remove_dir_all(root).expect("cleanup");
}

/// 没记版本号但有内容的库也先备份；升级失败时按升级失败报，不按新库处理。
#[test]
fn unversioned_database_with_files_is_backed_up() {
    let (state, root, repo_id, database) = rated_library("version-zero");
    let connection = Connection::open(&database).expect("database");
    forget_version(&connection);
    connection
        .execute_batch("CREATE TABLE asset_progress (wrong INTEGER);")
        .expect("obstacle");
    let error = try_open(&state, &repo_id).expect_err("upgrade should fail");
    assert!(error.contains("schema upgrade failed"), "{error}");
    assert_eq!(rating(&database), "5");
    let backup = database.with_file_name("backups").join("metadata-v0.db");
    assert_eq!(rating(&backup), "5");

    connection
        .execute_batch("DROP TABLE asset_progress;")
        .expect("obstacle should go");
    drop(connection);
    drop(try_open(&state, &repo_id).expect("upgrade should succeed"));
    assert_eq!(rating(&database), "5");
    fs::remove_dir_all(root).expect("cleanup");
}

/// 上次备份到一半崩溃留下的临时文件会清掉，别的文件不动。
#[test]
fn stale_backup_drafts_are_removed() {
    let (state, root, repo_id, database) = rated_library("stale-drafts");
    downgrade(&Connection::open(&database).expect("database"));
    let backups = database.with_file_name("backups");
    fs::create_dir_all(&backups).expect("backups");
    for name in [
        "metadata-v3.41.ThreadId(2).tmp",
        "metadata-v3.db",
        "用户.tmp",
    ] {
        fs::write(backups.join(name), b"old").expect("old file");
    }
    drop(try_open(&state, &repo_id).expect("upgrade"));
    let left = files_in(&backups, "")
        .iter()
        .map(|path| {
            path.file_name()
                .expect("name")
                .to_string_lossy()
                .into_owned()
        })
        .collect::<Vec<_>>();
    assert_eq!(left, ["metadata-v3.db", "metadata-v4.db", "用户.tmp"]);
    assert_eq!(rating(&backups.join("metadata-v4.db")), "5");
    fs::remove_dir_all(root).expect("cleanup");
}

/// 几个线程同时打开损坏的库：只重建一次、只留一份底，重建后各自写的内容一条不丢。
#[test]
fn concurrent_opens_rebuild_a_damaged_database_once() {
    const THREADS: usize = 4;
    let (state, root, repo_id, database) = rated_library("damaged-race");
    let folder = database.parent().expect("folder");
    for round in 0..25 {
        for old in files_in(folder, "metadata.d") {
            fs::remove_file(old).expect("old file");
        }
        // 单数轮是损坏，双数轮是缺失，两种重建走同一把锁。
        let damaged = round % 2 == 1;
        if damaged {
            fs::write(&database, vec![b'x'; 8192]).expect("damage");
        }
        let start = std::sync::Barrier::new(THREADS);
        thread::scope(|scope| {
            for writer in 0..THREADS {
                let (state, repo_id, start) = (&state, &repo_id, &start);
                scope.spawn(move || {
                    start.wait();
                    let connection = try_open(state, repo_id).expect("open");
                    let asset_id: String = connection
                        .query_row("SELECT asset_id FROM assets", [], |row| row.get(0))
                        .expect("asset should be visible right after opening");
                    upsert_metadata_value(
                        &connection,
                        &asset_id,
                        &format!("writer-{writer}"),
                        &serde_json::json!(round),
                    )
                    .expect("write");
                });
            }
        });
        let written: i64 = Connection::open(&database)
            .expect("database")
            .query_row(
                "SELECT COUNT(*) FROM metadata WHERE key LIKE 'writer-%' AND value_json = ?1",
                [round.to_string()],
                |row| row.get(0),
            )
            .expect("writes");
        assert_eq!(written as usize, THREADS, "round {round}");
        let kept = files_in(folder, "metadata.damaged-")
            .into_iter()
            .filter(|path| path.extension().is_some_and(|extension| extension == "db"))
            .count();
        assert_eq!(kept, usize::from(damaged), "round {round}");
    }
    fs::remove_dir_all(root).expect("cleanup");
}

/// 打开完好的库只拿读锁：别的线程正拿着读锁时也能打开；重建占着写锁时要等。
#[test]
fn intact_opens_do_not_wait_for_each_other() {
    let (state, root, repo_id, database) = rated_library("shared-lock");
    let lock = storage_lock(&database);
    let opened = std::sync::atomic::AtomicBool::new(false);
    let is_open = || opened.load(std::sync::atomic::Ordering::SeqCst);
    let shared = lock.read().expect("shared");
    thread::scope(|scope| {
        scope
            .spawn(|| drop(try_open(&state, &repo_id).expect("open")))
            .join()
            .expect("open while another thread is opening");
    });
    drop(shared);
    let exclusive = lock.write().expect("exclusive");
    thread::scope(|scope| {
        scope.spawn(|| {
            drop(try_open(&state, &repo_id).expect("open"));
            opened.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        thread::sleep(Duration::from_millis(100));
        assert!(!is_open(), "重建期间不该打开");
        drop(exclusive);
    });
    assert!(is_open());
    fs::remove_dir_all(root).expect("cleanup");
}

/// 更新版本的程序升级过的库：不打开、不备份、一个字节都不改，但仍留在资源库列表里，也不拖垮别的库。
#[test]
fn a_database_from_a_newer_version_is_refused_untouched() {
    let (state, root, repo_id, database) = rated_library("newer-version");
    Connection::open(&database)
        .expect("database")
        .execute_batch(&format!(
            "UPDATE schema_version SET version = {}; PRAGMA journal_mode = DELETE;",
            REPO_SCHEMA_VERSION + 1
        ))
        .expect("newer version");
    let before = fs::read(&database).expect("bytes");

    let error = try_open(&state, &repo_id).expect_err("newer database should be refused");
    assert!(error.contains("请先更新 MomoBako"), "{error}");
    let listed = state.list_repositories().expect("list should still work");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].asset_count, 0);

    // 从登记表里拿掉再导入同一个文件夹，也在登记以前就拒绝。
    let folder = listed[0].path.clone();
    Connection::open(&state.registry_path)
        .expect("registry")
        .execute("DELETE FROM repositories", [])
        .expect("forget");
    let error = state
        .import_repository(RepositoryMutationRequest {
            repo_id: None,
            name: "again".into(),
            path: folder,
            backend_plugin_id: None,
            backend_config: None,
            skip_initial_sync: false,
        })
        .expect_err("import should be refused");
    assert!(error.contains("请先更新 MomoBako"), "{error}");
    assert!(state.list_repositories().expect("list").is_empty());

    assert_eq!(fs::read(&database).expect("bytes"), before);
    assert!(!database.with_file_name("backups").exists());
    fs::remove_dir_all(root).expect("cleanup");
}
