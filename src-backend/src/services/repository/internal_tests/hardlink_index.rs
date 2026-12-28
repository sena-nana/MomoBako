//! 找内容一样的素材走哪个索引、取哪一件，以及很多文件大小或者内容相同时首次同步要多久。

use super::super::sync_hardlink::EXISTING_COPY_SQL;
use super::*;
use std::time::Instant;

/// 新文件和谁一样，查的时候一步步怎么走。
fn plan(connection: &Connection) -> String {
    let mut statement = connection
        .prepare(&format!("EXPLAIN QUERY PLAN {EXISTING_COPY_SQL}"))
        .expect("plan");
    let steps = statement
        .query_map(params!["", "", "", 0], |row| row.get::<_, String>(3))
        .expect("plan");
    steps
        .collect::<Result<Vec<_>, _>>()
        .expect("plan")
        .join("\n")
}

/// 逐个新文件都要问，只能照排好序的索引取第一条。
#[test]
fn the_same_content_is_found_without_sorting() {
    let (state, root, repo_root, _) = create_test_state("hardlink-plan");
    let repo_id = create_repository_without_initial_sync(&state, &repo_root);
    let repo = state.load_repository_record(&repo_id).expect("repository");
    let open = || state.open_repository_connection(&repo).expect("open");
    let wanted = "SEARCH assets USING INDEX idx_assets_repo_content \
                  (repo_id=? AND hash=? AND size_bytes=?)";
    let connection = open();
    assert_eq!(plan(&connection), wanted);

    // 版本号一样、还是旧索引的库，打开时换掉。
    connection
        .execute_batch(
            "DROP INDEX idx_assets_repo_content;
             CREATE INDEX idx_assets_repo_hash ON assets(repo_id, hash);",
        )
        .expect("old index");
    assert!(plan(&connection).contains("USE TEMP B-TREE"));
    drop(connection);
    let connection = open();
    assert_eq!(plan(&connection), wanted);
    let old = "SELECT COUNT(*) FROM sqlite_master WHERE name = 'idx_assets_repo_hash'";
    let old = connection.query_row(old, [], |row| row.get::<_, i64>(0));
    assert_eq!(old.expect("old index"), 0);
    drop((connection, state));
    fs::remove_dir_all(root).expect("cleanup");
}

/// 换了索引，挑中的还是原来那一件：最近改过的，同一时刻的取先登记的，删掉的和自己不算。
#[test]
fn the_same_copy_is_picked_as_before() {
    let (state, root, repo_root, _) = create_test_state("hardlink-pick");
    for index in 0..240 {
        fs::write(repo_root.join(format!("{index:03}.bin")), "一样").expect("file");
    }
    let repo_id = create_repository_without_initial_sync(&state, &repo_root);
    let synced = state.sync_repository(SyncRequest {
        repo_id: repo_id.clone(),
    });
    synced.expect("sync");
    let repo = state.load_repository_record(&repo_id).expect("repository");
    let connection = state.open_repository_connection(&repo).expect("open");
    // 四种内容、两种大小，更新时间大多撞在一起，有几件删掉了。
    connection
        .execute_batch(
            "UPDATE assets SET hash = 'sha256:' || (rowid % 4), size_bytes = rowid % 2,
               updated_at = '2026-01-0' || (1 + rowid * 7 % 3) || 'T00:00:00Z',
               status = CASE rowid % 5 WHEN 0 THEN 'deleted' ELSE 'synced' END",
        )
        .expect("shape");
    // 原来走的是按大小的索引，再排序。
    let before =
        EXISTING_COPY_SQL.replace("FROM assets", "FROM assets INDEXED BY idx_assets_repo_size");
    let mut statement = connection
        .prepare("SELECT asset_id, hash, size_bytes FROM assets")
        .expect("assets");
    let rows = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .expect("assets")
        .collect::<Result<Vec<(String, String, i64)>, _>>()
        .expect("assets");
    assert_eq!(rows.len(), 240);
    for (asset_id, hash, size) in rows {
        let pick = |sql: &str| {
            let values = params![repo.library, asset_id, hash, size];
            let picked = connection.query_row(sql, values, |row| row.get::<_, String>(1));
            picked.expect("same content")
        };
        assert_eq!(pick(EXISTING_COPY_SQL), pick(&before));
    }
    drop(statement);
    drop((connection, state));
    fs::remove_dir_all(root).expect("cleanup");
}

/// 两万个文件的首次同步，只打印不判断：
/// `cargo test --release -p momobako-backend --lib hardlink_index -- --ignored --nocapture`。
#[test]
#[ignore = "造几遍两万个文件，慢"]
fn the_first_sync_of_many_alike_files() {
    type Content = fn(usize) -> String;
    let shapes: [(&str, Content); 3] = [
        ("大小都不同", |index| "x".repeat(index + 1)),
        ("大小相同、内容不同", |index| format!("{index:06}")),
        ("内容完全相同", |_| "一样".to_string()),
    ];
    for (name, content) in shapes {
        let (state, root, repo_root, _) = create_test_state("hardlink-scale");
        for index in 0..20_000 {
            let folder = repo_root.join(format!("{:03}", index / 100));
            fs::create_dir_all(&folder).expect("folder");
            fs::write(folder.join(format!("{index}.bin")), content(index)).expect("file");
        }
        let repo_id = create_repository_without_initial_sync(&state, &repo_root);
        for round in ["首次同步", "再同步一次"] {
            let request = SyncRequest {
                repo_id: repo_id.clone(),
            };
            let started = Instant::now();
            let synced = state.sync_repository(request).expect("sync");
            let spent = started.elapsed();
            println!("{name}，{round}：{}，{spent:?}", synced.scanned_files);
        }
        let repo = state.load_repository_record(&repo_id).expect("repository");
        println!(
            "{}",
            plan(&state.open_repository_connection(&repo).expect("open"))
        );
        fs::remove_dir_all(root).ok();
    }
}
