//! 文件夹当一件素材：目录、全库、搜索、分组和文件夹树里都只出现一次，走进去照常列文件。

use super::*;
use crate::services::repository::test_support::install_library_kind_plugin;

fn set_metadata(connection: &Connection, repo_id: &str, path: &str, key: &str, value: &str) {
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
    let filter = serde_json::json!({ "pathPrefix": folder });
    state
        .query_entries(repo_id, serde_json::from_value(filter).unwrap())
        .expect("entries should load")
        .results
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
    let connection = state
        .open_repository_connection(&repo_id, &repo.summary.path, &repo.backend_record)
        .unwrap();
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
        &repo_id,
        "games/Night/bin.exe",
        "folderLevels",
        "1",
    );
    // 里面还有一个也说自己是一件的，算外面那件的一部分。
    set_metadata(
        &connection,
        &repo_id,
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
        let request = serde_json::json!({ "query": query, "repoId": repo_id });
        let found = state
            .search_assets(serde_json::from_value(request).unwrap())
            .unwrap();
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
        &repo_id,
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
        &repo_id,
        "games/Night/bin.exe",
        "folderLevels",
        "1",
    );
    for path in [
        "games/Night/bin.exe",
        "games/Night/data/deep/setup.exe",
        "games/Day.exe",
    ] {
        set_metadata(&connection, &repo_id, path, "series", "\"Sky\"");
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
    let day = asset_id_for_path(&repo_id, "games/Day.exe");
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
        &repo_id,
        "games/Night/bin.exe",
        "folderLevels",
        "3",
    );
    assert_eq!(names(&everything(&state, &repo_id, None)).len(), 5);
    drop(connection);
    fs::remove_dir_all(root).expect("test temp root should be removed");
}
