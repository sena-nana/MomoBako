//! 条目复制移动、硬链接候选与回收站流程的测试。

use super::*;

#[test]
fn copy_entries_records_linked_hardlink_member() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("copy-hardlink");
    fs::create_dir_all(repo_root.join("Copies")).expect("copies folder should be created");
    fs::write(repo_root.join("source.txt"), b"copy me").expect("source file should be written");
    let repo_id = create_repository_for_path(&state, &repo_root);

    copy_entries(
        &test_support::gather_on(&state),
        FileCopyRequest {
            repo_id: repo_id.clone(),
            source_paths: vec!["source.txt".to_string()],
            parent_path: Some("Copies".to_string()),
            mode: None,
            expected: Vec::new(),
        },
    )
    .expect("copy should complete");

    let snapshot = state
        .load_file_browser(FileBrowserRequest {
            repo_id: repo_id.clone(),
            directory_path: Some("Copies".to_string()),
            include_tree: Some(false),
            special_location: None,
            offset: None,
            limit: None,
            sort: None,
        })
        .expect("browser should load");
    let copied = snapshot
        .entries
        .iter()
        .find(|entry| entry.path == "Copies/source.txt")
        .expect("copied entry should exist");
    assert_eq!(copied.hardlink_state.as_deref(), Some("linked"));
    assert!(copied.hardlink_group_id.is_some());
    let root_snapshot = state
        .load_file_browser(FileBrowserRequest {
            repo_id: repo_id.clone(),
            directory_path: Some(String::new()),
            include_tree: Some(false),
            special_location: None,
            offset: None,
            limit: None,
            sort: None,
        })
        .expect("root browser should load");
    let source = root_snapshot
        .entries
        .iter()
        .find(|entry| entry.path == "source.txt")
        .expect("source entry should exist");
    assert_eq!(source.hardlink_state.as_deref(), Some("linked"));
    assert_eq!(source.hardlink_group_id, copied.hardlink_group_id);
    let candidates = state
        .list_hardlink_candidates(&repo_id)
        .expect("candidates should load");
    assert!(candidates.candidates.is_empty());

    fs::remove_dir_all(root).expect("test temp root should be removed");
}

#[test]
fn copy_entries_rejects_same_directory_target() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("copy-same-directory");
    fs::write(repo_root.join("source.txt"), b"copy me").expect("source file should be written");
    let repo_id = create_repository_for_path(&state, &repo_root);

    let error = copy_entries(
        &test_support::gather_on(&state),
        FileCopyRequest {
            repo_id,
            source_paths: vec!["source.txt".to_string()],
            parent_path: Some("".to_string()),
            mode: None,
            expected: Vec::new(),
        },
    )
    .expect_err("same-directory copy should fail");
    assert!(error.contains("不能复制到原目录"));

    fs::remove_dir_all(root).expect("test temp root should be removed");
}

#[test]
fn move_entries_updates_filesystem_and_asset_paths() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("move-file");
    fs::create_dir_all(repo_root.join("Archive")).expect("archive folder should be created");
    fs::write(repo_root.join("note.txt"), b"move me").expect("source file should be written");
    let repo_id = create_repository_without_initial_sync(&state, &repo_root);
    state
        .sync_repository(SyncRequest {
            repo_id: repo_id.clone(),
        })
        .expect("repository should sync");

    let snapshot = state
        .move_entries_cancellable(
            FileMoveRequest {
                repo_id: repo_id.clone(),
                source_paths: vec!["note.txt".to_string()],
                parent_path: "Archive".to_string(),
                expected: Vec::new(),
            },
            &NeverCancelled,
        )
        .expect("move should complete");

    assert!(!repo_root.join("note.txt").exists());
    assert!(repo_root.join("Archive/note.txt").is_file());
    assert!(snapshot
        .entries
        .iter()
        .any(|entry| entry.path == "Archive/note.txt"));

    let repository_snapshot = state
        .load_snapshot(&repo_id)
        .expect("repository snapshot should load");
    assert!(repository_snapshot
        .assets
        .iter()
        .any(|asset| asset.path == "Archive/note.txt"));

    fs::remove_dir_all(root).expect("test temp root should be removed");
}

#[test]
fn move_entries_reject_same_directory_target() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("move-same-directory");
    fs::write(repo_root.join("source.txt"), b"move me").expect("source file should be written");
    let repo_id = create_repository_for_path(&state, &repo_root);

    let error = state
        .move_entries_cancellable(
            FileMoveRequest {
                repo_id,
                source_paths: vec!["source.txt".to_string()],
                parent_path: String::new(),
                expected: Vec::new(),
            },
            &NeverCancelled,
        )
        .expect_err("same-directory move should fail");
    assert!(error.contains("不能移动到原目录"));

    fs::remove_dir_all(root).expect("test temp root should be removed");
}

#[test]
fn move_entries_reject_folder_cycle_nesting() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("move-folder-cycle");
    fs::create_dir_all(repo_root.join("Scenes/Act1")).expect("nested folder should be created");
    fs::write(repo_root.join("Scenes/Act1/shot.txt"), b"scene")
        .expect("nested file should be written");
    let repo_id = create_repository_without_initial_sync(&state, &repo_root);
    state
        .sync_repository(SyncRequest {
            repo_id: repo_id.clone(),
        })
        .expect("repository should sync");

    let error = state
        .move_entries_cancellable(
            FileMoveRequest {
                repo_id,
                source_paths: vec!["Scenes".to_string()],
                parent_path: "Scenes/Act1".to_string(),
                expected: Vec::new(),
            },
            &NeverCancelled,
        )
        .expect_err("cyclic folder move should fail");
    assert!(error.contains("文件夹不能移动到自身或其子文件夹内"));

    fs::remove_dir_all(root).expect("test temp root should be removed");
}

#[test]
fn copy_entries_copy_mode_records_fallback_without_candidate() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("copy-fallback");
    fs::create_dir_all(repo_root.join("Copies")).expect("copies folder should be created");
    fs::write(repo_root.join("source.txt"), b"copy me").expect("source file should be written");
    let repo_id = create_repository_for_path(&state, &repo_root);

    copy_entries(
        &test_support::gather_on(&state),
        FileCopyRequest {
            repo_id: repo_id.clone(),
            source_paths: vec!["source.txt".to_string()],
            parent_path: Some("Copies".to_string()),
            mode: Some("copy".to_string()),
            expected: Vec::new(),
        },
    )
    .expect("copy should complete");

    let snapshot = state
        .load_file_browser(FileBrowserRequest {
            repo_id: repo_id.clone(),
            directory_path: Some("Copies".to_string()),
            include_tree: Some(false),
            special_location: None,
            offset: None,
            limit: None,
            sort: None,
        })
        .expect("browser should load");
    let copied = snapshot
        .entries
        .iter()
        .find(|entry| entry.path == "Copies/source.txt")
        .expect("copied entry should exist");
    assert_eq!(copied.hardlink_state.as_deref(), Some("copiedFallback"));
    state
        .sync_repository(SyncRequest {
            repo_id: repo_id.clone(),
        })
        .expect("sync should preserve fallback state");
    let synced_snapshot = state
        .load_file_browser(FileBrowserRequest {
            repo_id: repo_id.clone(),
            directory_path: Some("Copies".to_string()),
            include_tree: Some(false),
            special_location: None,
            offset: None,
            limit: None,
            sort: None,
        })
        .expect("browser should load after sync");
    let synced_copy = synced_snapshot
        .entries
        .iter()
        .find(|entry| entry.path == "Copies/source.txt")
        .expect("copied entry should exist after sync");
    assert_eq!(
        synced_copy.hardlink_state.as_deref(),
        Some("copiedFallback")
    );
    let candidates = state
        .list_hardlink_candidates(&repo_id)
        .expect("candidates should load");
    assert!(candidates.candidates.is_empty());

    fs::remove_dir_all(root).expect("test temp root should be removed");
}

#[test]
fn confirm_hardlink_candidate_rejects_changed_file() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("confirm-hardlink-changed");
    fs::write(repo_root.join("source.txt"), b"same bytes").expect("source file should be written");
    let repo_id = create_repository_for_path(&state, &repo_root);
    fs::write(repo_root.join("copy.txt"), b"same bytes").expect("copy file should be written");
    state
        .sync_repository(SyncRequest {
            repo_id: repo_id.clone(),
        })
        .expect("sync should create candidate");
    let candidate_id = state
        .list_hardlink_candidates(&repo_id)
        .expect("candidates should load")
        .candidates
        .first()
        .expect("candidate should exist")
        .candidate_id
        .clone();

    fs::write(repo_root.join("copy.txt"), b"changed bytes").expect("copy file should be modified");
    let error = state
        .confirm_hardlink_candidate(HardlinkConfirmRequest {
            repo_id: repo_id.clone(),
            candidate_id,
        })
        .expect_err("changed candidate should fail");
    assert!(error.contains("no longer valid"));
    let bytes = fs::read(repo_root.join("copy.txt")).expect("copy file should still exist");
    assert_eq!(bytes, b"changed bytes");
    let candidates = state
        .list_hardlink_candidates(&repo_id)
        .expect("candidates should load after rejection");
    assert!(candidates.candidates.is_empty());

    fs::remove_dir_all(root).expect("test temp root should be removed");
}

#[test]
fn hardlink_candidate_list_filters_stale_records() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("hardlink-stale-candidate");
    fs::write(repo_root.join("source.txt"), b"same bytes").expect("source file should be written");
    let repo_id = create_repository_for_path(&state, &repo_root);
    fs::write(repo_root.join("copy.txt"), b"same bytes").expect("copy file should be written");
    state
        .sync_repository(SyncRequest {
            repo_id: repo_id.clone(),
        })
        .expect("sync should create candidate");
    assert_eq!(
        state
            .list_hardlink_candidates(&repo_id)
            .expect("candidate should load")
            .candidates
            .len(),
        1
    );

    fs::write(repo_root.join("copy.txt"), b"different bytes")
        .expect("copy file should be modified");
    state
        .sync_repository(SyncRequest {
            repo_id: repo_id.clone(),
        })
        .expect("sync should mark candidate stale");
    assert!(state
        .list_hardlink_candidates(&repo_id)
        .expect("stale candidates should be filtered")
        .candidates
        .is_empty());

    fs::remove_dir_all(root).expect("test temp root should be removed");
}

#[test]
fn delete_entry_moves_to_trash_then_permanently_deletes() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("trash-delete");
    let repo_id = create_repository_without_initial_sync(&state, &repo_root);
    fs::write(repo_root.join("note.txt"), "plain text").expect("test file should be written");
    state
        .sync_repository(SyncRequest {
            repo_id: repo_id.clone(),
        })
        .expect("repository should sync");

    state
        .delete_entry(FileDeleteRequest {
            repo_id: repo_id.clone(),
            path: "note.txt".to_string(),
            mode: None,
        })
        .expect("file should move to trash");

    assert!(!repo_root.join("note.txt").exists());
    let trash_dir = repository_trash_dir(&repo_root);
    let trash_entries = fs::read_dir(&trash_dir)
        .expect("trash directory should be readable")
        .collect::<Result<Vec<_>, _>>()
        .expect("trash entries should be readable");
    assert_eq!(trash_entries.len(), 1);
    let trash_path = trash_entries[0].file_name().to_string_lossy().to_string();

    let trash_snapshot = state
        .load_file_browser(FileBrowserRequest {
            repo_id: repo_id.clone(),
            directory_path: Some(String::new()),
            include_tree: Some(false),
            special_location: Some("trash".to_string()),
            offset: None,
            limit: None,
            sort: None,
        })
        .expect("trash browser should load");
    let trash_entry = trash_snapshot
        .entries
        .iter()
        .find(|entry| entry.path == trash_path)
        .expect("trash entry should be listed");
    assert_eq!(
        trash_entry.metadata.get("originalPath"),
        Some(&serde_json::Value::String("note.txt".to_string()))
    );
    assert!(trash_entry
        .metadata
        .get("deletedAt")
        .and_then(serde_json::Value::as_str)
        .is_some());

    let snapshot = state
        .load_snapshot(&repo_id)
        .expect("snapshot should load after trash delete");
    assert!(snapshot.assets.is_empty());

    state
        .delete_entry(FileDeleteRequest {
            repo_id,
            path: trash_path,
            mode: Some("permanentDelete".to_string()),
        })
        .expect("trash entry should be permanently deleted");

    assert_eq!(
        fs::read_dir(trash_dir)
            .expect("trash directory should still exist")
            .count(),
        0
    );

    fs::remove_dir_all(root).expect("test temp root should be removed");
}

#[test]
fn trash_restore_all_and_empty_keep_directory_metadata() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("trash-restore");
    let repo_id = create_repository_without_initial_sync(&state, &repo_root);
    fs::create_dir_all(repo_root.join("Scenes/Act1")).expect("test directory should be written");
    fs::write(repo_root.join("Scenes/Act1/shot.txt"), "plain text")
        .expect("test nested file should be written");
    fs::write(repo_root.join("loose.txt"), "plain text").expect("test file should be written");
    state
        .sync_repository(SyncRequest {
            repo_id: repo_id.clone(),
        })
        .expect("repository should sync");

    state
        .delete_entry(FileDeleteRequest {
            repo_id: repo_id.clone(),
            path: "loose.txt".to_string(),
            mode: None,
        })
        .expect("file should move to trash");
    assert!(!repo_root.join("loose.txt").exists());

    state
        .mutate_trash(TrashMutationRequest {
            repo_id: repo_id.clone(),
            action: "restore".to_string(),
            path: Some(trash_path_of(&repo_root, "loose.txt")),
        })
        .expect("file should restore from trash");
    assert!(repo_root.join("loose.txt").exists());

    state
        .delete_entry(FileDeleteRequest {
            repo_id: repo_id.clone(),
            path: "Scenes".to_string(),
            mode: None,
        })
        .expect("directory should move to trash");
    assert!(!repo_root.join("Scenes").exists());
    let trashed_scenes = trash_path_of(&repo_root, "Scenes");
    assert!(repository_trash_dir(&repo_root)
        .join(&trashed_scenes)
        .join("Act1/shot.txt")
        .exists());

    let nested_trash_snapshot = state
        .load_file_browser(FileBrowserRequest {
            repo_id: repo_id.clone(),
            directory_path: Some(format!("{trashed_scenes}/Act1")),
            include_tree: Some(false),
            special_location: Some("trash".to_string()),
            offset: None,
            limit: None,
            sort: None,
        })
        .expect("nested trash browser should load");
    let nested_entry = nested_trash_snapshot
        .entries
        .iter()
        .find(|entry| entry.path == format!("{trashed_scenes}/Act1/shot.txt"))
        .expect("nested trash entry should be listed");
    assert_eq!(
        nested_entry.metadata.get("originalPath"),
        Some(&serde_json::Value::String(
            "Scenes/Act1/shot.txt".to_string()
        ))
    );
    assert!(nested_entry
        .metadata
        .get("deletedAt")
        .and_then(serde_json::Value::as_str)
        .is_some());

    state
        .mutate_trash(TrashMutationRequest {
            repo_id: repo_id.clone(),
            action: "restoreAll".to_string(),
            path: None,
        })
        .expect("all trash entries should restore");
    assert!(repo_root.join("Scenes/Act1/shot.txt").exists());
    assert_eq!(
        fs::read_dir(repository_trash_dir(&repo_root))
            .expect("trash directory should exist")
            .count(),
        0
    );

    state
        .delete_entry(FileDeleteRequest {
            repo_id: repo_id.clone(),
            path: "loose.txt".to_string(),
            mode: None,
        })
        .expect("file should move to trash again");
    state
        .mutate_trash(TrashMutationRequest {
            repo_id,
            action: "empty".to_string(),
            path: None,
        })
        .expect("trash should empty");
    assert!(!repo_root.join("loose.txt").exists());
    assert_eq!(
        fs::read_dir(repository_trash_dir(&repo_root))
            .expect("trash directory should exist")
            .count(),
        0
    );

    fs::remove_dir_all(root).expect("test temp root should be removed");
}

#[test]
fn directory_listing_sorts_before_paging_and_keeps_folders_first() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("browser-sort");
    fs::create_dir_all(repo_root.join("zeta")).expect("folder should be created");
    for (name, size) in [("a.txt", 30), ("B.md", 10), ("c.txt", 20)] {
        fs::write(repo_root.join(name), vec![b'x'; size]).expect("test file should be written");
    }
    let repo_id = create_repository_for_path(&state, &repo_root);
    let page = |sort: Option<(&str, &str)>, offset: usize, limit: usize| {
        state.load_file_browser(FileBrowserRequest {
            repo_id: repo_id.clone(),
            directory_path: None,
            include_tree: Some(false),
            special_location: None,
            offset: Some(offset),
            limit: Some(limit),
            sort: sort.map(|(field, direction)| SearchSort {
                field: field.to_string(),
                direction: direction.to_string(),
            }),
        })
    };
    let names = |sort| {
        page(sort, 0, 10)
            .expect("listing should load")
            .entries
            .into_iter()
            .map(|entry| entry.name)
            .collect::<Vec<_>>()
    };

    assert_eq!(names(None), ["zeta", "a.txt", "B.md", "c.txt"]);
    assert_eq!(
        names(Some(("name", "desc"))),
        ["zeta", "c.txt", "B.md", "a.txt"]
    );
    assert_eq!(
        names(Some(("sizeBytes", "asc"))),
        ["zeta", "B.md", "c.txt", "a.txt"]
    );
    assert_eq!(
        names(Some(("extension", "asc"))),
        ["zeta", "B.md", "a.txt", "c.txt"],
        "类型相同的按名称排"
    );
    let second = page(Some(("sizeBytes", "desc")), 2, 2).expect("second page should load");
    assert_eq!(
        second
            .entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>(),
        ["c.txt", "B.md"],
        "先排序再分页"
    );
    assert_eq!(
        second.sort.map(|sort| sort.field).as_deref(),
        Some("sizeBytes")
    );
    let ids = page(None, 0, 10)
        .expect("listing should load")
        .entries
        .into_iter()
        .filter_map(|entry| Some((entry.name, entry.asset_id?)))
        .collect::<BTreeMap<_, _>>();
    let connection = {
        let record = state.load_repository_record(&repo_id).expect("record");
        state
            .open_repository_connection(&record)
            .expect("repository should open")
    };
    for (name, value) in [("a.txt", "10"), ("B.md", "\"9\""), ("c.txt", "[]")] {
        connection
            .execute(
                "INSERT INTO metadata (asset_id, key, value_type, value_json, updated_at) VALUES (?1, 'trackNumber', 'json', ?2, '')",
                params![ids[name], value],
            )
            .expect("metadata should be written");
    }
    // 开着连接时 Windows 删不掉下面的临时目录。
    drop(connection);
    assert_eq!(
        names(Some(("metadata.trackNumber", "asc"))),
        ["zeta", "B.md", "a.txt", "c.txt"],
        "按数字比，空值在最后"
    );
    assert_eq!(
        names(Some(("metadata.trackNumber", "desc"))),
        ["zeta", "a.txt", "B.md", "c.txt"]
    );
    assert!(page(Some(("color", "asc")), 0, 10).is_err());
    assert!(page(Some(("metadata.", "asc")), 0, 10).is_err());
    assert!(page(Some(("name", "up")), 0, 10).is_err());

    drop(state);
    fs::remove_dir_all(root).expect("test root should be removed");
}

/// 批量重命名：互换名字能改成，素材跟着文件走；已有的文件不覆盖；两个文件同名整批拒绝。
#[test]
fn batch_rename_swaps_names_and_never_overwrites() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("batch-rename");
    for name in ["a.txt", "b.txt", "c.txt", "d.txt", "taken.txt"] {
        fs::write(repo_root.join(name), name).expect("test file should be written");
    }
    let repo_id = create_repository_for_path(&state, &repo_root);
    let rename = |items: &[(&str, &str)]| {
        state.rename_entries(FileBatchRenameRequest {
            repo_id: repo_id.clone(),
            items: items
                .iter()
                .map(|(path, new_name)| FileRenameItem {
                    path: path.to_string(),
                    new_name: new_name.to_string(),
                })
                .collect(),
            expected: Vec::new(),
        })
    };
    let asset = |path: &str| {
        let listing = state
            .load_file_browser(FileBrowserRequest {
                repo_id: repo_id.clone(),
                directory_path: None,
                include_tree: Some(false),
                special_location: None,
                offset: None,
                limit: None,
                sort: None,
            })
            .expect("listing should load");
        let found = listing.entries.into_iter().find(|entry| entry.path == path);
        found.and_then(|entry| entry.asset_id)
    };
    let first = asset("a.txt").expect("asset should be indexed");

    assert!(rename(&[("a.txt", "x.txt"), ("b.txt", "X.txt")]).is_err());
    assert!(rename(&[("a.txt", "x/y.txt")]).is_err());
    assert!(repo_root.join("a.txt").exists(), "整批拒绝时一个也不改");

    let response = rename(&[
        ("a.txt", "b.txt"),
        ("b.txt", "c.txt"),
        ("c.txt", "a.txt"),
        ("d.txt", "taken.txt"),
    ])
    .expect("batch rename should run");
    assert_eq!(response.renamed.len(), 3);
    assert_eq!(response.failures.len(), 1);
    assert_eq!(response.failures[0].path, "d.txt");
    let read = |name: &str| fs::read_to_string(repo_root.join(name)).expect("file should exist");
    assert_eq!(
        ["a.txt", "b.txt", "c.txt", "d.txt", "taken.txt"].map(read),
        ["c.txt", "a.txt", "b.txt", "d.txt", "taken.txt"]
    );
    assert_eq!(asset("b.txt"), Some(first.clone()), "素材跟着文件走");
    assert!(
        response
            .renamed
            .iter()
            .all(|item| !item.path.contains("momobako-rename")),
        "报告里是原来的名字"
    );

    let back = response
        .renamed
        .iter()
        .map(|item| (item.new_path.as_str(), item.path.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(rename(&back).expect("undo should run").renamed.len(), 3);
    assert_eq!(asset("a.txt"), Some(first));
    assert_eq!(read("a.txt"), "a.txt");
    let cased = rename(&[("a.txt", "A.txt")]).expect("case-only rename should run");
    assert_eq!(cased.renamed[0].new_path, "A.txt");
    assert_eq!(read("A.txt"), "a.txt");

    drop(state);
    fs::remove_dir_all(root).expect("test root should be removed");
}

/// 一页一张的散图照页码走：数字按大小比，不管补没补零，也不管指没指定按名称排；分页前就排好。
#[test]
fn numbered_pictures_are_listed_in_page_order() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("browser-pages");
    for name in ["10.jpg", "2.jpg", "1.jpg", "003.jpg", "P11.jpg", "p4.jpg"] {
        fs::write(repo_root.join(name), b"x").expect("test file should be written");
    }
    let repo_id = create_repository_for_path(&state, &repo_root);
    let names = |sort: Option<&str>, offset: usize, limit: usize| {
        let request = FileBrowserRequest {
            repo_id: repo_id.clone(),
            directory_path: None,
            include_tree: Some(false),
            special_location: None,
            offset: Some(offset),
            limit: Some(limit),
            sort: sort.map(|direction| SearchSort {
                field: "name".into(),
                direction: direction.into(),
            }),
        };
        let page = state
            .load_file_browser(request)
            .expect("listing should load");
        let entries = page.entries.into_iter();
        entries.map(|entry| entry.name).collect::<Vec<_>>()
    };
    let pages = ["1.jpg", "2.jpg", "003.jpg", "10.jpg", "p4.jpg", "P11.jpg"];
    assert_eq!(names(None, 0, 10), pages);
    assert_eq!(names(Some("asc"), 0, 10), pages);
    assert_eq!(names(None, 2, 2), pages[2..4], "先排序再分页");
    assert_eq!(names(Some("desc"), 0, 1), ["P11.jpg"]);

    fs::remove_dir_all(root).expect("test temp root should be removed");
}

/// 来源资源库（Eagle 这样的）的回收站：第一层列得出文件夹和散着的文件，一层层打开也对，只列这一层的。
///
/// 测试里只有本机文件系统插件有适配器，让它不提供本机根目录，就和这类来源走一样的路。
#[test]
fn the_top_of_a_source_trash_is_listed() {
    let (state, root, _, _) = create_test_state("source-trash");
    install_local_filesystem_test_plugin(&state);
    write_test_plugin_archive_with_manifest(
        &runtime_plugins_dir(&state.root).join("local-filesystem.momoplug"),
        test_plugin_manifest_json(
            LOCAL_FILESYSTEM_PLUGIN_ID,
            "Managed",
            serde_json::json!({
                "kind": "filesystem",
                "category": "source",
                "type": { "layer": "source", "kind": "filesystem" },
                "capabilities": ["browse", "read", "write", "sync"],
                "permissions": ["filesystem:read", "filesystem:write"],
                "runtime": "manifest-only"
            }),
        ),
    );
    let folder = root.join("素材.library");
    fs::create_dir_all(&folder).expect("library");
    let request = RepositoryMutationRequest {
        repo_id: None,
        name: "素材".to_string(),
        path: folder.to_string_lossy().to_string(),
        backend_plugin_id: Some(LOCAL_FILESYSTEM_PLUGIN_ID.to_string()),
        backend_config: None,
        skip_initial_sync: false,
    };
    let created = state.create_repository(request).expect("library");
    let repo_id = created.repository.repo_id;
    let connection = super::grouping::open(&state, &repo_id);
    let library = library_of(&state, &repo_id);
    for path in ["散的.png", "图/一.png", "图/里/二.png", "图片/三.png"] {
        connection
            .execute(
                "INSERT INTO source_trash_entries VALUES (?1, ?2, ?2, 'file', '1', NULL)",
                params![library, path],
            )
            .expect("trash entry");
    }
    drop(connection);
    let listed = |path: &str| {
        let request = FileBrowserRequest {
            repo_id: repo_id.clone(),
            directory_path: Some(path.to_string()),
            include_tree: Some(false),
            special_location: Some("trash".to_string()),
            offset: None,
            limit: None,
            sort: None,
        };
        let entries = state.load_file_browser(request).expect("trash").entries;
        let entries = entries.into_iter();
        entries
            .map(|entry| format!("{} {}", entry.kind, entry.path))
            .collect::<Vec<_>>()
    };
    assert_eq!(listed("图"), ["directory 图/里", "file 图/一.png"]);
    assert_eq!(listed("图/里"), ["file 图/里/二.png"]);
    assert_eq!(
        listed(""),
        ["directory 图", "directory 图片", "file 散的.png"]
    );
    fs::remove_dir_all(root).expect("cleanup");
}
