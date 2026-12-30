//! 十万个文件的资源库打开到首屏要多久，一步一步量，只打印不判断。很慢，平时不跑：
//! `cargo test --release -p momobako-backend --lib open_scale -- --ignored --nocapture`。

use super::search_scale::{describe, sample_path, ASSETS};
use super::*;
use std::time::Instant;

/// 界面打开资源库时依次等：资源库列表、同步、摘要、首屏目录；其余的在首屏以后各读各的。
#[test]
#[ignore = "造十万个文件，很慢"]
fn opening_a_large_library_step_by_step() {
    let (state, root, repo_root, thumbnail_root) = create_test_state("open-scale");
    for index in 0..ASSETS {
        let path = repo_root.join(sample_path(index));
        if index < 1_400 {
            fs::create_dir_all(path.parent().expect("folder")).expect("folder");
        }
        fs::write(&path, format!("{index:06}")).expect("file");
        // 大小参差不齐，不占地方。
        let file = OpenOptions::new().write(true).open(&path).expect("open");
        file.set_len(6 + index as u64 % 20_000).expect("size");
    }
    let repo_id = create_repository_without_initial_sync(&state, &repo_root);
    let timed = |name: &str, run: &dyn Fn() -> usize| {
        let started = Instant::now();
        let count = run();
        println!("  {name}：{count}，{:?}", started.elapsed());
    };
    let sync = || {
        let request = SyncRequest {
            repo_id: repo_id.clone(),
        };
        let synced = state.sync_repository(request).expect("sync");
        synced.scanned_files as usize
    };
    timed("第一次同步", &sync);
    let repo = state.load_repository_record(&repo_id).expect("repository");
    let mut connection = state.open_repository_connection(&repo).expect("connection");
    fs::create_dir_all(&thumbnail_root).expect("thumbnails");
    let thumbnail = thumbnail_root.join("cover.png");
    image::RgbImage::new(30, 20)
        .save(&thumbnail)
        .expect("cover");
    let tx = connection.transaction().expect("transaction");
    for index in 0..ASSETS {
        let id = "SELECT asset_id FROM assets WHERE repo_id = ?1 AND path = ?2";
        let id = tx.query_row(
            id,
            [repo.library.as_str(), sample_path(index).as_str()],
            |row| row.get::<_, String>(0),
        );
        describe(&tx, &id.expect("asset"), index);
    }
    let covered = "UPDATE assets SET thumbnail_path = ?1 WHERE extension != 'pdf'";
    tx.execute(covered, [thumbnail.to_string_lossy()])
        .expect("covers");
    tx.commit().expect("commit");

    let kinds = AssetKinds::load(&state);
    let browse = || {
        let request = FileBrowserRequest {
            repo_id: repo_id.clone(),
            directory_path: None,
            include_tree: Some(false),
            special_location: None,
            offset: Some(0),
            limit: Some(200),
            sort: None,
        };
        state
            .load_file_browser(request)
            .expect("browse")
            .entries
            .len()
    };
    let facets = |fields: &[&str]| {
        let scope = EntryScope {
            repo_id: repo_id.clone(),
            condition: Condition::default(),
            ..EntryScope::default()
        };
        let request = FacetRequest {
            scope,
            fields: fields.iter().map(|field| field.to_string()).collect(),
            limit: None,
        };
        state.load_facets(request).expect("facets").facets.len()
    };
    // 头一遍索引还没建，写完元数据第一次打开就是这样。
    for round in ["索引还没建", "平时", "平时"] {
        println!("{round}：");
        timed("资源库列表", &|| {
            state.list_repositories().expect("list").len()
        });
        timed("同步，没有变化", &sync);
        timed("同步以后等着重新索引", &|| {
            let queued = "SELECT COUNT(*) FROM asset_index_queue";
            let queued = connection.query_row(queued, [], |row| row.get::<_, i64>(0));
            queued.expect("queue") as usize
        });
        timed("摘要", &|| {
            state
                .load_snapshot(&repo_id)
                .expect("snapshot")
                .assets
                .len()
        });
        timed("首屏目录", &browse);
        timed("  摘要里读全部素材", &|| {
            let marked =
                super::super::whole_folder::marked_assets(&connection, &repo.library, &kinds);
            marked.expect("assets").len()
        });
        timed("首屏以后：认类型的两个字段", &|| {
            facets(&["libraryKind", "asset.extension"])
        });
        timed("首屏以后：四个字段的数量", &|| {
            facets(&["asset.kind", "tags", "rating", "artist"])
        });
        timed("首屏以后：最近使用", &|| {
            state
                .list_continue_entries(&repo_id)
                .expect("continue")
                .len()
        });
        timed("首屏以后：播放集的成员", &|| {
            let memberships = state.list_playlist_memberships(&repo_id);
            memberships.expect("memberships").memberships.len()
        });
        if round == "索引还没建" {
            let started = Instant::now();
            while search_index::revisions(&connection, &kinds)
                .expect("revisions")
                .content
                .is_none()
            {
                state
                    .list_entries(&repo_id, EntryQuery::default(), None)
                    .expect("list");
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            println!("  索引建好 {:?}", started.elapsed());
        }
    }
    // 外部改了 40 件、加了 30 件、删了 30 件，散在各个文件夹里。
    for index in 0..100 {
        let path = repo_root.join(sample_path(index * 991));
        match index % 10 {
            0..4 => fs::write(&path, format!("外部改过 {index}")).expect("changed"),
            4..7 => fs::write(path.with_file_name(format!("外部加的 {index}.txt")), "新")
                .expect("added"),
            _ => fs::remove_file(&path).expect("removed"),
        }
    }
    timed("同步，变了 100 件", &sync);
    timed("同步以后等着重新索引", &|| {
        let queued = "SELECT COUNT(*) FROM asset_index_queue";
        let queued = connection.query_row(queued, [], |row| row.get::<_, i64>(0));
        queued.expect("queue") as usize
    });
    // 摘要交给界面以后，换成侧栏计数、搜索建议各用的那几份。
    let snapshot = state.load_snapshot(&repo_id).expect("snapshot");
    timed("界面里抄一份素材", &|| {
        snapshot.assets.clone().len()
    });
    timed("界面里抄路径和标签", &|| {
        let assets = snapshot.assets.iter();
        let copied = assets.map(|asset| (asset.path.clone(), asset.tags.clone()));
        copied.collect::<Vec<_>>().len()
    });
    fs::remove_dir_all(root).ok();
}
