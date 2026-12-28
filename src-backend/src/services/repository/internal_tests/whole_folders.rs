//! 文件夹当一件素材：目录、全库、搜索、分组和文件夹树里都只出现一次，走进去照常列文件。

use super::*;
use crate::services::repository::test_support::install_library_kind_plugin;

fn set_metadata(connection: &Connection, repo_id: &LibraryKey, path: &str, key: &str, value: &str) {
    let changed = connection
        .execute(
            r#"
            INSERT OR REPLACE INTO metadata (asset_id, key, value_type, value_json, version, updated_at)
            SELECT asset_id, ?3, 'string', ?4, 1, ?5 FROM assets WHERE repo_id = ?1 AND path = ?2
            "#,
            params![repo_id, path, key, value, now_rfc3339()],
        )
        .expect("metadata should be written");
    assert_eq!(changed, 1, "{path}");
}

fn browse(
    state: &RepositoryState,
    repo_id: &str,
    directory: &str,
    limit: Option<usize>,
) -> FileBrowserSnapshot {
    state
        .load_file_browser(FileBrowserRequest {
            repo_id: repo_id.to_string(),
            directory_path: Some(directory.to_string()),
            include_tree: Some(true),
            special_location: None,
            offset: None,
            limit,
            sort: None,
        })
        .expect("browser should load")
}

fn names(entries: &[FileBrowserEntry]) -> Vec<&str> {
    let mut names = entries
        .iter()
        .map(|entry| entry.name.as_str())
        .collect::<Vec<_>>();
    names.sort();
    names
}

fn everything(
    state: &RepositoryState,
    repo_id: &str,
    folder: Option<&str>,
) -> Vec<FileBrowserEntry> {
    let query = EntryQuery::of(Condition::field(
        "asset.folder",
        "within",
        folder.unwrap_or_default(),
    ));
    listed_entries(state, repo_id, query)
}

/// 建一个库：`games/Night` 里有主程序和数据，`games/Day.exe` 是单个文件。
fn library(label: &str) -> (RepositoryState, PathBuf, String, Connection) {
    let (state, root, repo_root, _) = create_test_state(label);
    fs::create_dir_all(repo_root.join("games/Night/data/deep")).unwrap();
    for (path, size) in [
        ("games/Night/bin.exe", 10),
        ("games/Night/data/a.png", 20),
        ("games/Night/data/deep/setup.exe", 30),
        ("games/Night-old.txt", 1),
        ("games/Day.exe", 5),
    ] {
        fs::write(repo_root.join(path), vec![b'x'; size]).unwrap();
    }
    let repo_id = create_repository_for_path(&state, &repo_root);
    install_library_kind_plugin(
        &state,
        "user.kind-game",
        serde_json::json!({
            "id": "game", "wholeFolder": true, "match": [{ "extensions": ["exe"] }],
            "group": { "label": "版本", "by": ["series"], "title": "series" }
        }),
    );
    let repo = state.load_repository_record(&repo_id).unwrap();
    let connection = state.open_repository_connection(&repo).unwrap();
    (state, root, repo_id, connection)
}

#[test]
fn a_whole_folder_is_one_entry_until_you_step_in() {
    let (state, root, repo_id, connection) = library("whole-folder");
    assert_eq!(
        names(&browse(&state, &repo_id, "games", None).entries).len(),
        3
    );
    set_metadata(
        &connection,
        &library_of(&state, &repo_id),
        "games/Night/bin.exe",
        "folderLevels",
        "1",
    );
    // 里面还有一个也说自己是一件的，算外面那件的一部分。
    set_metadata(
        &connection,
        &library_of(&state, &repo_id),
        "games/Night/data/deep/setup.exe",
        "folderLevels",
        "1",
    );

    let listed = browse(&state, &repo_id, "games", None);
    assert_eq!(
        names(&listed.entries),
        ["Day.exe", "Night", "Night-old.txt"]
    );
    let night = listed
        .entries
        .iter()
        .find(|entry| entry.name == "Night")
        .unwrap();
    assert_eq!(
        (night.kind.as_str(), night.path.as_str()),
        ("file", "games/Night/bin.exe")
    );
    assert_eq!(
        (night.asset_kind.as_deref(), night.size_bytes),
        (Some("game"), Some(60))
    );
    let folder = night.work_folder.as_ref().unwrap();
    assert_eq!(
        (folder.path.as_str(), folder.file_count),
        ("games/Night", 3)
    );
    let games = &listed.tree.unwrap()[0];
    assert_eq!((games.file_count, games.children.len()), (3, 0));

    // 整个库、上层文件夹：只有一条；走进去：照常一个个列。
    for scope in [None, Some("games")] {
        let all = everything(&state, &repo_id, scope);
        assert_eq!(names(&all), ["Day.exe", "Night", "Night-old.txt"]);
        assert!(all
            .iter()
            .any(|entry| entry.work_folder.is_some() && entry.size_bytes == Some(60)));
    }
    let inside = browse(&state, &repo_id, "games/Night", None);
    assert_eq!(names(&inside.entries), ["bin.exe", "data"]);
    assert!(inside
        .entries
        .iter()
        .all(|entry| entry.work_folder.is_none()));
    assert_eq!(
        everything(&state, &repo_id, Some("games/Night/data")).len(),
        2
    );

    // 搜索按文件夹的名字找得到，里面的文件不出来。
    let search = |query: &str| {
        let request = SearchRequest {
            repo_id: Some(repo_id.clone()),
            query: EntryQuery::of(Condition::field("asset.text", "contains", query)),
            ..SearchRequest::default()
        };
        let found = state.search_assets(request).unwrap();
        found
            .results
            .into_iter()
            .map(|hit| hit.filename)
            .collect::<Vec<_>>()
    };
    assert_eq!(search("a.png"), Vec::<String>::new());
    assert_eq!(search("night").len(), 2);

    let snapshot = state.load_snapshot(&repo_id).unwrap();
    assert_eq!(snapshot.repository.asset_count, 3);
    assert_eq!(
        snapshot
            .assets
            .iter()
            .filter(|asset| asset.within_work)
            .count(),
        2
    );

    let request = serde_json::json!({
        "repoId": repo_id, "template": "整理/{title}", "paths": ["games/Night/bin.exe"]
    });
    let preview = state
        .preview_organize(serde_json::from_value(request).unwrap())
        .unwrap();
    assert!(preview.items[0].reason.as_deref().unwrap().contains("整体"));

    // 改回普通文件夹后，里面那个又自成一件。
    set_metadata(
        &connection,
        &library_of(&state, &repo_id),
        "games/Night/bin.exe",
        "folderLevels",
        "0",
    );
    let listed = browse(&state, &repo_id, "games", None);
    assert!(listed.entries.iter().any(|entry| entry.kind == "directory"));
    assert_eq!(names(&everything(&state, &repo_id, None)).len(), 5);
    drop(connection);
    fs::remove_dir_all(root).expect("test temp root should be removed");
}

#[test]
fn whole_folders_group_with_files_and_never_reach_the_top() {
    let (state, root, repo_id, connection) = library("whole-folder-groups");
    set_metadata(
        &connection,
        &library_of(&state, &repo_id),
        "games/Night/bin.exe",
        "folderLevels",
        "1",
    );
    for path in [
        "games/Night/bin.exe",
        "games/Night/data/deep/setup.exe",
        "games/Day.exe",
    ] {
        set_metadata(
            &connection,
            &library_of(&state, &repo_id),
            path,
            "series",
            "\"Sky\"",
        );
    }
    for limit in [None, Some(2)] {
        let listed = browse(&state, &repo_id, "games", limit);
        let counts = listed
            .entries
            .iter()
            .filter_map(|entry| entry.asset_group.as_ref());
        let counts = counts.map(|group| group.count).collect::<Vec<_>>();
        assert!(
            !counts.is_empty() && counts.iter().all(|count| *count == 2),
            "{counts:?}"
        );
    }
    let day = asset_id_for_path(&library_of(&state, &repo_id), "games/Day.exe");
    let group = state.list_group_members(&repo_id, &day).unwrap().unwrap();
    let mut titles = group
        .members
        .iter()
        .map(|item| item.title.as_str())
        .collect::<Vec<_>>();
    titles.sort();
    assert_eq!(titles, ["Day", "Night"]);
    // 数到最外层的不算，整个库不能变成一件。
    set_metadata(
        &connection,
        &library_of(&state, &repo_id),
        "games/Night/bin.exe",
        "folderLevels",
        "3",
    );
    assert_eq!(names(&everything(&state, &repo_id, None)).len(), 5);
    drop(connection);
    fs::remove_dir_all(root).expect("test temp root should be removed");
}

/// 主文件单独移走以后只是普通文件，不能把新的位置认成一件；整个文件夹一起动照旧。
#[test]
fn a_main_file_that_leaves_its_folder_is_plain_again() {
    let (state, root, repo_id, connection) = library("whole-folder-left");
    let lead = "games/Night/bin.exe";
    set_metadata(
        &connection,
        &library_of(&state, &repo_id),
        lead,
        "folderLevels",
        "1",
    );
    let repo = state.load_repository_record(&repo_id).unwrap();
    let repo_root = PathBuf::from(&repo.summary.path);
    let (asset_id, version) = connection
        .query_row(
            "SELECT asset_id, version FROM assets WHERE path = ?1",
            [lead],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
        )
        .unwrap();
    state
        .update_asset_metadata(MetadataUpdateRequest {
            repo_id: repo_id.clone(),
            asset_id: asset_id.clone(),
            expected_version: version,
            metadata: BTreeMap::from([("rating".to_string(), serde_json::json!(4))]),
            source: Some("test".to_string()),
        })
        .expect("rating should be saved");
    for folder in ["moved", "downloads"] {
        fs::create_dir_all(repo_root.join(folder)).unwrap();
        fs::write(repo_root.join(folder).join("mine.txt"), b"x").unwrap();
    }
    let step = |source: &str, target: &str| {
        let request = FileMoveRequest {
            repo_id: repo_id.clone(),
            source_paths: vec![source.to_string()],
            parent_path: target.to_string(),
            expected: Vec::new(),
        };
        state
            .move_entries_cancellable(request, &NeverCancelled)
            .expect("move should succeed");
    };
    let whole = |directory: &str| {
        let listed = browse(&state, &repo_id, directory, None).entries;
        let mut found = listed.iter().filter_map(|entry| entry.work_folder.as_ref());
        found.next().map(|folder| folder.path.clone())
    };
    step("games/Night", "moved");
    assert_eq!(whole("moved").as_deref(), Some("moved/Night"));
    step("moved/Night/bin.exe", "downloads");
    assert_eq!(whole(""), None);
    assert_eq!(whole("downloads"), None);
    let listed = browse(&state, &repo_id, "downloads", None);
    assert!(names(&listed.entries).contains(&"bin.exe"));
    let kept: i64 = connection
        .query_row(
            "SELECT count(*) FROM revisions WHERE asset_id = ?1
             AND (before_json LIKE '%folderLevels%' OR after_json LIKE '%folderLevels%')",
            [&asset_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(kept, 0, "撤销评分时不能带回来");
    drop(connection);
    fs::remove_dir_all(root).expect("test temp root should be removed");
}

/// 互为别名的素材共用评分，代表哪个文件夹各是各的。
#[test]
fn aliases_do_not_share_the_folder_they_stand_for() {
    let (state, root, repo_id, connection) = library("whole-folder-aliases");
    let (lead, copy) = ("games/Night/bin.exe", "games/Day.exe");
    connection
        .execute(
            "INSERT INTO asset_alias_groups (alias_group_id, repo_id, source, created_at, updated_at)
             VALUES ('pair', ?1, 'test', '', '')",
            [&library_of(&state, &repo_id)],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO asset_alias_members (alias_group_id, repo_id, asset_id, path, role, created_at)
             SELECT 'pair', repo_id, asset_id, path, 'member', '' FROM assets WHERE path IN (?1, ?2)",
            [lead, copy],
        )
        .unwrap();
    let value = |path: &str, key: &str| {
        connection
            .query_row(
                "SELECT value_json FROM metadata JOIN assets USING (asset_id)
                 WHERE path = ?1 AND key = ?2",
                [path, key],
                |row| row.get::<_, String>(0),
            )
            .ok()
    };
    for (path, rating) in [(lead, 4), (copy, 2)] {
        let mut metadata = BTreeMap::from([("rating".to_string(), serde_json::json!(rating))]);
        if path == lead {
            metadata.insert("folderLevels".into(), serde_json::json!(1));
        }
        let (asset_id, version) = connection
            .query_row(
                "SELECT asset_id, version FROM assets WHERE path = ?1",
                [path],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            )
            .unwrap();
        state
            .update_asset_metadata(MetadataUpdateRequest {
                repo_id: repo_id.clone(),
                asset_id,
                expected_version: version,
                metadata,
                source: Some("test".to_string()),
            })
            .expect("rating should be saved");
        for path in [lead, copy] {
            let saved = value(path, "rating");
            assert_eq!(saved, Some(rating.to_string()), "{path}");
        }
        assert_eq!(value(lead, "folderLevels").as_deref(), Some("1"));
        assert_eq!(value(copy, "folderLevels"), None);
    }
    drop(connection);
    fs::remove_dir_all(root).expect("test temp root should be removed");
}
