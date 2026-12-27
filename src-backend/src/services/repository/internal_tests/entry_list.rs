//! 清单和按编号取内容合起来，和整行的旧查法给的一样；翻页中途库变了的几种情况。

use super::*;
use crate::services::repository::test_support::install_library_kind_plugin;

fn library(label: &str) -> (RepositoryState, PathBuf, String, Connection) {
    let (state, root, repo_root, _) = create_test_state(label);
    fs::create_dir_all(repo_root.join("games/Night/data")).unwrap();
    for (path, size) in [
        ("games/Night/bin.exe", 10),
        ("games/Night/data/a.txt", 20),
        ("1.mp3", 1),
        ("2.mp3", 2),
        ("10.mp3", 3),
        ("notes.txt", 5),
    ] {
        fs::write(repo_root.join(path), vec![b'x'; size]).unwrap();
    }
    let repo_id = create_repository_for_path(&state, &repo_root);
    install_library_kind_plugin(
        &state,
        "user.kind-game",
        serde_json::json!({
            "id": "game", "wholeFolder": true, "match": [{ "extensions": ["exe"] }]
        }),
    );
    let repo = state.load_repository_record(&repo_id).unwrap();
    let connection = state
        .open_repository_connection(&repo_id, &repo.summary.path, &repo.backend_record)
        .unwrap();
    (state, root, repo_id, connection)
}

fn put(connection: &Connection, id: &str, key: &str, value: serde_json::Value) {
    asset_store::put_metadata(connection, id, key, &value, &now_rfc3339()).unwrap();
}

fn load(state: &RepositoryState, repo_id: &str, folder: &str, ids: &[&String]) -> EntryPage {
    state
        .load_entries(EntryPageRequest {
            repo_id: repo_id.to_string(),
            folder: folder.to_string(),
            asset_ids: ids.iter().map(|id| id.to_string()).collect(),
        })
        .expect("page")
}

#[test]
fn a_list_and_its_pages_add_up_to_the_whole_rows() {
    let (state, root, repo_id, connection) = library("list-pages");
    let all = state
        .list_entries(&repo_id, EntryQuery::default(), None)
        .unwrap()
        .list;
    let id_of = |path: &str| {
        let row = all.rows.iter().find(|row| row.path == path).unwrap();
        row.asset_id.clone()
    };
    let lead = id_of("games/Night/bin.exe");
    put(&connection, &lead, "folderLevels", serde_json::json!(1));
    put(&connection, &id_of("2.mp3"), "rating", serde_json::json!(4));
    let inside = Condition::field("asset.folder", "within", "games/Night");
    for condition in [Condition::default(), inside.clone()] {
        let query = EntryQuery::of(condition);
        let list = state
            .list_entries(&repo_id, query.clone(), None)
            .unwrap()
            .list;
        let old = whole_rows(&state, &repo_id, &query);
        // 一页两条地取回来，接起来就是全部。
        let ids = list
            .rows
            .iter()
            .map(|row| &row.asset_id)
            .collect::<Vec<_>>();
        let pages = ids.chunks(2).flat_map(|ids| {
            let page = load(&state, &repo_id, &list.folder, ids);
            assert_eq!(page.revision, list.revision);
            page.entries
        });
        assert_eq!(
            serde_json::to_value(pages.collect::<Vec<_>>()).unwrap(),
            serde_json::to_value(old).unwrap()
        );
    }
    // 从外面看只有整个文件夹那一件，走进去才有里面的。
    let hidden = id_of("games/Night/data/a.txt");
    assert!(load(&state, &repo_id, "", &[&hidden]).entries.is_empty());
    assert_eq!(
        load(&state, &repo_id, "games/Night", &[&hidden])
            .entries
            .len(),
        1
    );
    // 放在哪看整个文件夹：`games/Night` 不在最外层，三首歌和说明在。
    let outermost = Condition::field("asset.folder", "empty", serde_json::Value::Null);
    let list = state
        .list_entries(&repo_id, EntryQuery::of(outermost), None)
        .unwrap()
        .list;
    assert_eq!(list.total, 4);

    state
        .create_smart_folder(SmartFolderMutationRequest {
            repo_id: repo_id.clone(),
            smart_folder_id: Some("inside".to_string()),
            parent_id: None,
            name: "里面".to_string(),
            query: EntryQuery::of(inside.clone()),
            inherits: true,
        })
        .unwrap();
    let saved = state.list_smart_folder(&repo_id, "inside", None).unwrap();
    let unsaved = state
        .list_entries(&repo_id, EntryQuery::of(inside), None)
        .unwrap();
    assert_eq!(saved.list, unsaved.list);
    assert_eq!(saved.list.folder, "games/Night");
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

/// 列完以后改了一件、删了一件：取到的是现在的内容，删掉的不给，版本不一样，重列一次就对上了。
#[test]
fn a_change_while_paging_is_noticed() {
    let (state, root, repo_id, connection) = library("list-changed");
    let mp3 = || {
        let query = EntryQuery::of(Condition::field("asset.extension", "is", "mp3"));
        state.list_entries(&repo_id, query, None).unwrap().list
    };
    let paths = |list: &EntryList| {
        let paths = list.rows.iter().map(|row| row.path.clone());
        paths.collect::<Vec<_>>()
    };
    let list = mp3();
    assert_eq!(paths(&list), ["1.mp3", "2.mp3", "10.mp3"]);
    let ids = list
        .rows
        .iter()
        .map(|row| &row.asset_id)
        .collect::<Vec<_>>();
    put(&connection, ids[0], "rating", serde_json::json!(5));
    asset_store::mark_asset_deleted(&connection, ids[1], &now_rfc3339()).unwrap();
    let place = asset_store::AssetLocation {
        path: "0.mp3",
        filename: "0.mp3",
        extension: "mp3",
        modified_at: None,
    };
    asset_store::relocate_asset(&connection, ids[2], &place).unwrap();
    let missing = "没有这个".to_string();
    let page = load(&state, &repo_id, "", &[ids[2], &missing, ids[1], ids[0]]);
    let found = page.entries.iter().map(|entry| entry.path.as_str());
    assert_eq!(found.collect::<Vec<_>>(), ["0.mp3", "1.mp3"]);
    assert_eq!(page.entries[1].metadata["rating"], serde_json::json!(5));
    assert_ne!(page.revision, list.revision);
    let again = mp3();
    assert_eq!(paths(&again), ["0.mp3", "1.mp3"]);
    assert_eq!(again.revision, page.revision);
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}

/// 自定义的缩略图也算有图，宽高量它的；有原图宽高的用原图的。
#[test]
fn pictures_are_known_before_the_page_is_read() {
    let (state, root, repo_id, connection) = library("list-pictured");
    let picture = root.join("cover.png");
    image::RgbImage::new(30, 20).save(&picture).unwrap();
    let list = || {
        let list = state
            .list_entries(&repo_id, EntryQuery::default(), None)
            .unwrap()
            .list;
        let rows = list.rows.into_iter();
        rows.map(|row| (row.path.clone(), row))
            .collect::<BTreeMap<_, _>>()
    };
    let before = list();
    assert!(before
        .values()
        .all(|row| !row.pictured && row.aspect.is_none()));
    let stored = picture.to_string_lossy();
    for path in ["1.mp3", "2.mp3"] {
        asset_store::set_asset_thumbnail(&connection, &before[path].asset_id, Some(&stored))
            .unwrap();
    }
    put(
        &connection,
        &before["2.mp3"].asset_id,
        "width",
        serde_json::json!(100),
    );
    put(
        &connection,
        &before["2.mp3"].asset_id,
        "height",
        serde_json::json!(200),
    );
    connection
        .execute(
            "INSERT INTO entry_thumbnails (repo_id, path, kind, thumbnail_path, custom, updated_at)
             VALUES (?1, '10.mp3', 'file', ?2, 1, '')",
            [&repo_id, stored.as_ref()],
        )
        .unwrap();
    let after = list();
    let look = |path: &str| (after[path].pictured, after[path].aspect);
    assert_eq!(look("1.mp3"), (true, Some(1.5)));
    assert_eq!(look("2.mp3"), (true, Some(0.5)));
    assert_eq!(look("10.mp3"), (true, Some(1.5)));
    assert_eq!(look("notes.txt"), (false, None));
    drop(connection);
    fs::remove_dir_all(root).unwrap();
}
