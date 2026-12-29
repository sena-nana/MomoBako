//! Eagle 资源库导入的端到端测试：长任务 `momobako.eagle.import` 走宿主内建的导入器。
//!
//! 夹具是仓库自带的 `External/EagleLibraryRichSample.library`：图片和文档、回收站、快捷方式、智能文件夹、动作、
//! 标签组、一件放在两个文件夹里的素材。
//! 导入后文件落进资源库、动作登记进资源库动作表，结果带上导入后的目录快照。

use std::fs;
use std::path::PathBuf;

use crate::services::repository::test_support::{
    create_local_repository_record_for_external_tests, create_test_state, gather_on,
    locked_without_hashing,
};
use crate::services::repository::Gather;
use crate::services::repository::{
    import_eagle_library, Alone, CollectionSaveRequest, EagleLibraryImportRequest,
    FolderInfoRequest, NeverCancelled, OperationAction, OperationRequest, SyncRequest,
};

fn sample_library() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("External")
        .join("EagleLibraryRichSample.library")
}

/// 复制模式导入样例资源库：各类对象按样例数量导入，文件写进资源库，源资源库不动，结果带上目录快照。
#[test]
fn eagle_import_copies_the_sample_library_into_the_repository() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("eagle-import-copy");
    let repo_id = create_local_repository_record_for_external_tests(&state, &repo_root);

    let response = import_eagle_library(
        &gather_on(&state),
        EagleLibraryImportRequest {
            repo_id: repo_id.clone(),
            parent_path: None,
            library_path: sample_library().to_string_lossy().to_string(),
            mode: "copy".to_string(),
        },
    )
    .expect("sample Eagle library should import");

    let summary = &response.summary;
    assert_eq!(
        (
            summary.imported_files,
            summary.imported_directories,
            summary.imported_trash_entries,
            summary.imported_shortcuts,
            summary.imported_smart_folders,
            summary.imported_repository_actions,
            summary.imported_tag_groups,
            summary.imported_collections,
        ),
        (3, 4, 1, 3, 2, 1, 3, 2),
        "{summary:?}"
    );
    let imported: Vec<_> = walk(&repo_root)
        .into_iter()
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext == "png" || ext == "doc")
        })
        .collect();
    assert_eq!(imported.len(), 2, "删掉的那件在回收站里：{imported:?}");
    assert!(
        sample_library().join("metadata.json").is_file(),
        "copy 模式不能动源资源库"
    );
    assert!(
        !response.snapshot.entries.is_empty(),
        "导入结果要带上目录快照"
    );
    // 说文件本身的几项记成 Eagle 填的，用户在 Eagle 里写的没有来源。
    let filled = |key: &str| filled_by(&repo_root, key);
    let importer = Some("eagle-importer".to_string());
    for key in ["width", "color", "palette"] {
        assert!(filled(key).contains(&importer), "{key}");
    }
    let values = |key: &str, by: &str| {
        rusqlite::Connection::open(repo_root.join(".momo/metadata.db"))
            .and_then(|connection| {
                connection
                    .prepare(&format!(
                        "SELECT value_json FROM metadata WHERE key = ?1 AND filled_by {by} ORDER BY 1"
                    ))?
                    .query_map([key], |row| row.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()
            })
            .expect("values")
    };
    assert_eq!(
        values("palette", "= 'eagle-importer'"),
        [r##"["#64589D"]"##, r##"["#ECE8E8"]"##, r##"["#FBFBFB"]"##]
    );
    assert!(!filled("comment").contains(&importer));
    assert_eq!(filled("tagGroups"), [None]);
    // 名字和文件名一样也是用户的。
    let titles = [r#""未标题-1""#, r#""未标题-2""#, r#""论文 - 副本""#];
    assert_eq!(values("title", "IS NULL"), titles);
    assert_eq!(filled("title"), [None]);
    fs::remove_dir_all(root).expect("test temp root should be removed");
}

/// 一个字段在整个资源库里都有哪些来源。
fn filled_by(repo_root: &std::path::Path, key: &str) -> Vec<Option<String>> {
    rusqlite::Connection::open(repo_root.join(".momo/metadata.db"))
        .and_then(|connection| {
            connection
                .prepare("SELECT DISTINCT filled_by FROM metadata WHERE key = ?1 ORDER BY 1")?
                .query_map([key], |row| row.get(0))?
                .collect()
        })
        .expect("origins")
}

/// Eagle 里没有名字的拿文件名顶上，记成宿主种的，插件以后读出标题换得掉。
#[test]
fn eagle_items_without_a_name_get_a_seeded_title() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("eagle-import-nameless");
    let repo_id = create_local_repository_record_for_external_tests(&state, &repo_root);
    let library = root.join("没名字.library");
    copy_folder(&sample_library(), &library);
    let mut stripped = 0;
    for info in walk(&library.join("images")) {
        if info.file_name().is_none_or(|name| name != "metadata.json") {
            continue;
        }
        let text = fs::read_to_string(&info).expect("info");
        let mut value: serde_json::Value = serde_json::from_str(&text).expect("json");
        if value["name"] == "未标题-1" {
            value.as_object_mut().expect("object").remove("name");
            fs::write(&info, value.to_string()).expect("info");
            stripped += 1;
        }
    }
    assert_eq!(stripped, 1);
    import_eagle_library(
        &gather_on(&state),
        EagleLibraryImportRequest {
            repo_id,
            parent_path: None,
            library_path: library.to_string_lossy().to_string(),
            mode: "copy".to_string(),
        },
    )
    .expect("import");
    let seeded = Some("momobako.filename".to_string());
    assert_eq!(filled_by(&repo_root, "title"), [None, seeded]);
    fs::remove_dir_all(root).expect("test temp root should be removed");
}

/// 移动模式：核对过的那些 Eagle 那边才删，删掉过的在回收站里核对；核对不占写锁。
#[test]
fn eagle_move_removes_only_what_the_library_really_has() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("eagle-import-move");
    let repo_id = create_local_repository_record_for_external_tests(&state, &repo_root);
    let library = root.join("搬家.library");
    copy_folder(&sample_library(), &library);
    let import = |library: &std::path::Path| {
        import_eagle_library(
            &Gather {
                locked: &locked_without_hashing,
                ..gather_on(&state)
            },
            EagleLibraryImportRequest {
                repo_id: repo_id.clone(),
                parent_path: None,
                library_path: library.to_string_lossy().to_string(),
                mode: "move".to_string(),
            },
        )
    };
    // 就在资源库里的，移走删掉的会是资源库自己的文件。
    let inside = repo_root.join("里面.library");
    copy_folder(&sample_library(), &inside);
    let before = walk(&inside).len();
    let error = import(&inside).expect_err("nested");
    assert!(error.contains("套在一起"), "{error}");
    assert_eq!(walk(&inside).len(), before);
    fs::remove_dir_all(&inside).expect("nested library should be removed");

    let response = import(&library).expect("move");
    assert!(response.warnings.is_empty(), "{:?}", response.warnings);
    let left = fs::read_dir(library.join("images"))
        .expect("images")
        .count();
    assert_eq!(left, 0, "收好的都移走了");
    fs::remove_dir_all(root).expect("test temp root should be removed");
}

fn copy_folder(from: &std::path::Path, to: &std::path::Path) {
    fs::create_dir_all(to).expect("folder");
    for entry in fs::read_dir(from).expect("read").flatten() {
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_folder(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).expect("copy");
        }
    }
}

/// 不是 Eagle 资源库的目录按失败交回，资源库里不多出文件。
#[test]
fn eagle_import_rejects_a_folder_that_is_not_an_eagle_library() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("eagle-import-invalid");
    let repo_id = create_local_repository_record_for_external_tests(&state, &repo_root);
    let not_a_library = root.join("plain-folder");
    fs::create_dir_all(&not_a_library).expect("plain folder should be created");

    let error = import_eagle_library(
        &gather_on(&state),
        EagleLibraryImportRequest {
            repo_id,
            parent_path: None,
            library_path: not_a_library.to_string_lossy().to_string(),
            mode: "copy".to_string(),
        },
    )
    .expect_err("a plain folder is not an Eagle library");

    assert!(!error.is_empty());
    fs::remove_dir_all(root).expect("test temp root should be removed");
}

fn walk(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)
        .expect("directory should be readable")
        .flatten()
    {
        let path = entry.path();
        if path.file_name().is_some_and(|name| name == ".momo") {
            continue;
        }
        if path.is_dir() {
            files.extend(walk(&path));
        } else {
            files.push(path);
        }
    }
    files
}

/// 一条路径上的素材的全部元数据和来源，入库时间这类各是各的不算。标签一起带上。
fn described(repo_root: &std::path::Path, path: &str) -> Vec<(String, String, Option<String>)> {
    let own = ["addedToLibraryAt", "fileCreatedAt", "thumbnailPalette"];
    let connection =
        rusqlite::Connection::open(repo_root.join(".momo/metadata.db")).expect("database");
    let mut rows = connection
        .prepare(
            "SELECT m.key, m.value_json, m.filled_by FROM metadata m JOIN assets a USING (asset_id)
             WHERE a.path = ?1 AND a.status != 'deleted'
             UNION ALL
             SELECT '标签', t.tag, NULL FROM tags t JOIN assets a USING (asset_id)
             WHERE a.path = ?1 AND a.status != 'deleted' ORDER BY 1, 2",
        )
        .expect("query")
        .query_map([path], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .and_then(Iterator::collect::<Result<Vec<(String, String, Option<String>)>, _>>)
        .expect("rows");
    rows.retain(|(key, ..)| !own.contains(&key.as_str()));
    rows
}

fn paths(repo_root: &std::path::Path, extension: &str) -> Vec<String> {
    let found = walk(repo_root).into_iter();
    let found = found.filter(|path| path.extension().is_some_and(|it| it == extension));
    let mut found = found
        .map(|path| {
            let path = path.strip_prefix(repo_root).expect("inside");
            path.to_string_lossy().replace('\\', "/")
        })
        .collect::<Vec<_>>();
    found.sort();
    found
}

/// 改夹具里的一份 JSON。
fn edit_json(path: &std::path::Path, change: impl FnOnce(&mut serde_json::Value)) {
    let text = fs::read_to_string(path).expect("json file");
    let mut value: serde_json::Value = serde_json::from_str(&text).expect("json");
    change(&mut value);
    fs::write(path, value.to_string()).expect("write json");
}

/// 在 Eagle 里放在四个文件夹的一件：文件只有一份，另外三个是同名同层次的合集；文件夹的说明、图标、颜色也带过来。
/// 撤销一起拿走，重做一起回来；用户改过名字、说明以后再导一次，不换掉也不多出一套。
#[test]
fn an_eagle_item_in_several_folders_is_one_file_in_collections() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("eagle-import-collections");
    let repo_id = create_local_repository_record_for_external_tests(&state, &repo_root);
    let library = root.join("几处.library");
    copy_folder(&sample_library(), &library);
    edit_json(&library.join("metadata.json"), |value| {
        let folders = value["folders"].as_array_mut().expect("folders");
        folders[0]["description"] = serde_json::json!("定稿放这里");
        folders[1]["description"] = serde_json::json!("往年的");
        folders[1]["icon"] = serde_json::json!("star");
        folders[1]["iconColor"] = serde_json::json!("red");
        folders.push(serde_json::json!({ "id": "folder-post", "name": "投稿: 候选" }));
    });
    for info in walk(&library.join("images")) {
        if info.ends_with("metadata.json") {
            edit_json(&info, |value| {
                if value["name"] == "论文 - 副本" {
                    value["star"] = serde_json::json!(3);
                    value["folders"] = serde_json::json!([
                        "folder-design",
                        "folder-docs",
                        "folder-moodboard",
                        "folder-post"
                    ]);
                }
            });
        }
    }
    let import = || {
        let request = EagleLibraryImportRequest {
            repo_id: repo_id.clone(),
            parent_path: None,
            library_path: library.to_string_lossy().to_string(),
            mode: "copy".to_string(),
        };
        import_eagle_library(&gather_on(&state), request).expect("import")
    };
    let summary = import().summary;
    assert_eq!(
        (summary.imported_files, summary.imported_collections),
        (3, 5)
    );

    let place = ["Design/论文 - 副本.doc"];
    assert_eq!(paths(&repo_root, "doc"), place, "磁盘上只有一份");
    let file = repo_root.join(place[0]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(file.metadata().expect("file").nlink(), 1, "也没有硬链接");
    }
    assert!(file.is_file());
    let first = described(&repo_root, place[0]);
    let value = |key: &str| {
        let found = first.iter().find(|(known, ..)| known == key);
        found.map(|(_, value, by)| (value.as_str(), by.as_deref()))
    };
    assert_eq!(value("rating"), Some(("3", None)));
    assert_eq!(value("width"), Some(("4962", Some("eagle-importer"))));

    let collections = || {
        let all = state.list_collections(&repo_id).expect("collections");
        let name = |id: &str| {
            let found = all.iter().find(|one| one.collection_id == id);
            found.expect("parent").name.clone()
        };
        let shown = all.iter().map(|one| {
            let parent = one.parent_id.as_deref().map(name).unwrap_or_default();
            (
                format!("{parent}/{}", one.name),
                one.count,
                one.note.clone(),
            )
        });
        shown.collect::<Vec<_>>()
    };
    let expected = [
        ("/Design", 0, Some("定稿放这里")),
        ("Design/Moodboard", 1, None),
        ("/Archive", 0, Some("往年的")),
        ("Archive/Docs", 1, None),
        ("/投稿: 候选", 1, None),
    ];
    let expected =
        expected.map(|(name, count, note)| (name.to_string(), count, note.map(str::to_string)));
    assert_eq!(collections(), expected);
    let info = |path: &str| {
        let infos = state.list_folder_info(&repo_id).expect("infos");
        infos.get(path).cloned().unwrap_or_default()
    };
    let archive = info("Archive");
    assert_eq!(archive.note.as_deref(), Some("往年的"));
    assert_eq!(archive.icon.as_deref(), Some("star"));
    assert_eq!(archive.color.as_deref(), Some("red"));

    let step = |action| {
        let request = OperationRequest {
            repo_id: repo_id.clone(),
            action,
            operation_id: None,
        };
        let done = state.apply_operation(request, &Alone, &NeverCancelled, &mut |_| Ok(()));
        let done = done.expect("operation");
        assert!(done.failures.is_empty(), "{action:?}：{:?}", done.failures);
    };
    assert_eq!(state.list_operations(&repo_id).expect("list").len(), 1);
    step(OperationAction::Undo);
    let folders = || ["Design", "Archive", "投稿_ 候选"].map(|name| repo_root.join(name).exists());
    assert_eq!(folders(), [false; 3], "Eagle 里已经删掉的那件也不留下");
    assert!(paths(&repo_root, "doc").is_empty());
    assert!(collections().is_empty());
    step(OperationAction::Redo);
    assert_eq!(paths(&repo_root, "doc"), place);
    assert_eq!(described(&repo_root, place[0]), first);
    assert_eq!(collections(), expected);
    assert_eq!(info("Archive"), archive);

    // 用户往 Archive 里放了东西再撤：放进去的留着，Eagle 里删掉的那件还在回收站，不回到库里。
    fs::write(repo_root.join("Archive/我的.txt"), "我的").expect("own file");
    let request = OperationRequest {
        repo_id: repo_id.clone(),
        action: OperationAction::Undo,
        operation_id: None,
    };
    let undone = state.apply_operation(request, &Alone, &NeverCancelled, &mut |_| Ok(()));
    let failures = undone.expect("undo").failures;
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert_eq!(folders(), [false, true, false]);
    assert!(repo_root.join("Archive/我的.txt").exists());
    assert!(!repo_root.join("Archive/未标题-2.png").exists());
    step(OperationAction::Redo);
    assert!(!repo_root.join("Archive/未标题-2.png").exists());
    assert_eq!(paths(&repo_root, "doc"), place);

    // 用户改过的，再导一次不动。
    let docs = state.list_collections(&repo_id).expect("collections");
    let docs = docs.iter().find(|one| one.name == "Docs").expect("docs");
    let renamed = CollectionSaveRequest {
        repo_id: repo_id.clone(),
        collection_id: Some(docs.collection_id.clone()),
        name: Some("文档".to_string()),
        ..CollectionSaveRequest::default()
    };
    state.save_collection(renamed).expect("rename");
    let request = FolderInfoRequest {
        repo_id: repo_id.clone(),
        path: "Archive".to_string(),
        note: Some("我写的".to_string()),
        ..FolderInfoRequest::default()
    };
    state.set_folder_info(request).expect("note");
    import();
    let names = collections().into_iter().map(|(name, ..)| name);
    let names = names.collect::<Vec<_>>();
    let expected = [
        "/Design",
        "Design/Moodboard",
        "/Archive",
        "Archive/文档",
        "/投稿: 候选",
    ];
    assert_eq!(names, expected);
    assert_eq!(info("Archive").note.as_deref(), Some("我写的"));
    assert_eq!(paths(&repo_root, "doc"), place);

    // 用户清空了的也是用户改的。
    let request = FolderInfoRequest {
        repo_id: repo_id.clone(),
        path: "Archive".to_string(),
        note: Some(String::new()),
        icon: Some(String::new()),
        color: Some(String::new()),
        ..FolderInfoRequest::default()
    };
    state.set_folder_info(request).expect("clear");
    import();
    let cleared = info("Archive");
    assert_eq!(
        (cleared.note, cleared.icon, cleared.color),
        (None, None, None)
    );
    fs::remove_dir_all(root).expect("test temp root should be removed");
}

/// 改一条路径上一个字段的值，不经过程序，来源清空：摆成以前的版本留下的样子。值空着就是没有这一项。
fn set_field(repo_root: &std::path::Path, path: &str, key: &str, value: Option<&str>) {
    let connection =
        rusqlite::Connection::open(repo_root.join(".momo/metadata.db")).expect("database");
    let asset = "asset_id = (SELECT asset_id FROM assets WHERE path = ?1)";
    match value {
        Some(value) => connection.execute(
            &format!(
                "UPDATE metadata SET value_json = ?3, filled_by = NULL WHERE {asset} AND key = ?2"
            ),
            [path, key, value],
        ),
        None => connection.execute(
            &format!("DELETE FROM metadata WHERE {asset} AND key = ?2"),
            [path, key],
        ),
    }
    .expect("field");
}

/// 以前的版本没导进颜色、宽高和评分：再导一次就补上，用户评过的不动，不多收文件；撤销又回到 0。
#[test]
fn importing_again_completes_what_an_older_version_left_out() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("eagle-import-again");
    let repo_id = create_local_repository_record_for_external_tests(&state, &repo_root);
    let import = || {
        let request = EagleLibraryImportRequest {
            repo_id: repo_id.clone(),
            parent_path: None,
            library_path: sample_library().to_string_lossy().to_string(),
            mode: "copy".to_string(),
        };
        import_eagle_library(&gather_on(&state), request).expect("import")
    };
    import();
    let files = || {
        let files = walk(&repo_root).into_iter();
        let files = files.filter(|path| !path.starts_with(repo_root.join(".momo")));
        files.collect::<std::collections::BTreeSet<_>>()
    };
    let before = files();
    let docs = paths(&repo_root, "doc");
    let picture = paths(&repo_root, "png")
        .into_iter()
        .find(|path| path.ends_with("未标题-1.png") && !path.starts_with(".momo"))
        .expect("picture");
    for path in docs.iter().chain([&picture]) {
        for key in ["width", "height", "color", "palette"] {
            set_field(&repo_root, path, key, None);
        }
        set_field(&repo_root, path, "rating", Some("0"));
    }
    set_field(&repo_root, &picture, "rating", Some("3"));

    let field = |path: &str, key: &str| {
        let found = described(&repo_root, path);
        let found = found.into_iter().find(|(known, ..)| known == key);
        found.map(|(_, value, by)| (value, by))
    };
    import();
    let importer = Some("eagle-importer".to_string());
    for path in &docs {
        assert_eq!(field(path, "rating"), Some(("4".into(), None)), "{path}");
        assert_eq!(
            field(path, "width"),
            Some(("4962".into(), importer.clone()))
        );
        let color = Some((r##""#FBFBFB""##.into(), importer.clone()));
        assert_eq!(field(path, "color"), color);
    }
    assert_eq!(field(&picture, "rating"), Some(("3".into(), None)));
    assert_eq!(field(&picture, "height"), Some(("1080".into(), importer)));
    assert_eq!(files(), before);

    let undo = OperationRequest {
        repo_id: repo_id.clone(),
        action: OperationAction::Undo,
        operation_id: None,
    };
    let undone = state.apply_operation(undo, &Alone, &NeverCancelled, &mut |_| Ok(()));
    assert!(undone.expect("undo").failures.is_empty());
    for path in &docs {
        assert_eq!(field(path, "rating"), Some(("0".into(), None)));
        assert_eq!(field(path, "width"), None);
    }
    fs::remove_dir_all(root).expect("test temp root should be removed");
}

/// 库里已经有同一件：空着的宽高记成 Eagle 填的，备注算用户的，已有的标题不换；撤销又都空着。
#[test]
fn facts_added_to_an_existing_asset_belong_to_the_importer() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("eagle-import-existing");
    let source = walk(&sample_library().join("images"))
        .into_iter()
        .find(|path| path.file_name().is_some_and(|name| name == "未标题-1.png"))
        .expect("sample");
    fs::copy(source, repo_root.join("原来的.png")).expect("copy");
    let repo_id = create_local_repository_record_for_external_tests(&state, &repo_root);
    state
        .sync_repository(SyncRequest {
            repo_id: repo_id.clone(),
        })
        .expect("sync");
    let before = described(&repo_root, "原来的.png");
    let request = EagleLibraryImportRequest {
        repo_id: repo_id.clone(),
        parent_path: None,
        library_path: sample_library().to_string_lossy().to_string(),
        mode: "copy".to_string(),
    };
    import_eagle_library(&gather_on(&state), request).expect("import");

    let after = described(&repo_root, "原来的.png");
    let value = |key: &str| {
        let found = after.iter().find(|(known, ..)| known == key);
        found.map(|(_, value, by)| (value.as_str(), by.as_deref()))
    };
    assert_eq!(value("width"), Some(("1920", Some("eagle-importer"))));
    assert_eq!(value("height"), Some(("1080", Some("eagle-importer"))));
    assert_eq!(
        value("title"),
        Some((r#""原来的.png""#, Some("momobako.filename")))
    );
    assert_eq!(value("comment"), Some((r#""用于受保护目录回归""#, None)));
    assert_eq!(value("rating"), Some(("5", None)));
    let request = OperationRequest {
        repo_id,
        action: OperationAction::Undo,
        operation_id: None,
    };
    state
        .apply_operation(request, &Alone, &NeverCancelled, &mut |_| Ok(()))
        .expect("undo");
    assert_eq!(described(&repo_root, "原来的.png"), before);
    fs::remove_dir_all(root).expect("test temp root should be removed");
}

/// 库里已经有同一件，放在别处的：它在 Eagle 里的第一个文件夹也做成合集，不然那边的归类就丢了；已经在那个
/// 文件夹里的不用。从 Eagle 导进来以后用户自己搬走的，再导一次不替他补；另一个 Eagle 库里的同一件照样补。
#[test]
fn an_asset_already_in_the_library_keeps_its_first_eagle_folder() {
    let picture = walk(&sample_library().join("images"))
        .into_iter()
        .find(|path| path.file_name().is_some_and(|name| name == "未标题-1.png"))
        .expect("sample");
    // 每种情形从空的资源库开始：先放一份在 `start`（空的不放），导入，再搬到别处导一次。
    let run = |case: &str, start: Option<&str>| {
        let (state, root, repo_root, _thumbnail_root) =
            create_test_state(&format!("eagle-first-{case}"));
        if let Some(start) = start {
            let start = repo_root.join(start);
            fs::create_dir_all(start.parent().expect("parent")).expect("folder");
            fs::copy(&picture, start).expect("copy");
        }
        let repo_id = create_local_repository_record_for_external_tests(&state, &repo_root);
        let sync = || {
            let request = SyncRequest {
                repo_id: repo_id.clone(),
            };
            state.sync_repository(request).expect("sync");
        };
        sync();
        let import = |library: &std::path::Path| {
            let request = EagleLibraryImportRequest {
                repo_id: repo_id.clone(),
                parent_path: None,
                library_path: library.to_string_lossy().to_string(),
                mode: "copy".to_string(),
            };
            import_eagle_library(&gather_on(&state), request).expect("import");
            let all = state.list_collections(&repo_id).expect("collections");
            let filled = all.into_iter().filter(|one| one.name != "Docs");
            let filled = filled.filter(|one| one.count > 0);
            filled.map(|one| one.name).collect::<Vec<_>>()
        };
        let first = import(&sample_library());
        let folder = repo_root.join("自己放的");
        fs::create_dir_all(&folder).expect("folder");
        let now = paths(&repo_root, "png");
        let now = now.iter().find(|path| !path.contains("未标题-2"));
        let now = repo_root.join(now.expect("picture"));
        fs::rename(now, folder.join("搬来的.png")).expect("move");
        sync();
        let again = import(&sample_library());

        let other = root.join("另一个.library");
        copy_folder(&sample_library(), &other);
        for info in walk(&other.join("images")) {
            if info.ends_with("metadata.json") {
                edit_json(&info, |value| {
                    let id = value["id"].as_str().unwrap_or_default().to_string();
                    value["id"] = serde_json::json!(format!("{id}-2"));
                });
            }
        }
        let other = import(&other);
        fs::remove_dir_all(root).expect("test temp root should be removed");
        (first, again, other)
    };
    let mood = vec!["Moodboard".to_string()];
    let none = Vec::<String>::new();
    let (first, ..) = run("elsewhere", Some("原来的.png"));
    assert_eq!(first, mood);
    let (first, ..) = run("there", Some("Design/Moodboard/原来的.png"));
    assert_eq!(first, none);
    assert_eq!(run("imported", None), (none.clone(), none, mood));
}

/// 更早的版本没留下 Eagle 里的编号，只知道是从 Eagle 来的：时间对不上的是另一个资源库的，照样补上第一个文件夹；
/// 收进 Eagle 的时间对得上的是这个资源库的；只剩创建时间、又一样的分不清，不补，但是在结果里说。
#[test]
fn an_asset_from_an_older_version_is_told_apart_by_its_times() {
    const IMPORTED: i64 = 1_782_000_000_000;
    // `times` 改两个资源库里那些图的时间：先导 `first`，搬走，抹掉编号，再导 `second`。
    let run = |case: &str, first: &[(&str, i64)], second: &[(&str, i64)]| {
        let (state, root, repo_root, _thumbnail_root) =
            create_test_state(&format!("eagle-older-{case}"));
        let library = |name: &str, times: &[(&str, i64)]| {
            let to = root.join(name);
            copy_folder(&sample_library(), &to);
            for info in walk(&to.join("images")) {
                if info.ends_with("metadata.json") {
                    edit_json(&info, |value| {
                        for (key, time) in times {
                            value[*key] = serde_json::json!(time);
                        }
                    });
                }
            }
            to
        };
        let (first, second) = (library("一.library", first), library("二.library", second));
        let repo_id = create_local_repository_record_for_external_tests(&state, &repo_root);
        let import = |library: &std::path::Path| {
            let request = EagleLibraryImportRequest {
                repo_id: repo_id.clone(),
                parent_path: None,
                library_path: library.to_string_lossy().to_string(),
                mode: "copy".to_string(),
            };
            import_eagle_library(&gather_on(&state), request).expect("import")
        };
        import(&first);
        let now = paths(&repo_root, "png");
        let now = now.iter().find(|path| path.ends_with("未标题-1.png"));
        let now = repo_root.join(now.expect("picture"));
        fs::rename(now, repo_root.join("搬走的.png")).expect("move");
        let request = SyncRequest {
            repo_id: repo_id.clone(),
        };
        state.sync_repository(request).expect("sync");
        rusqlite::Connection::open(repo_root.join(".momo/metadata.db"))
            .and_then(|connection| connection.execute("DELETE FROM eagle_items", []))
            .expect("older");
        let warnings = import(&second).warnings.into_iter();
        let warnings = warnings.filter(|one| one.warning_type == "uncertainSource");
        let reasons = warnings.map(|one| one.reason.unwrap_or_default());
        let reasons = reasons.collect::<Vec<_>>();
        let all = state.list_collections(&repo_id).expect("collections");
        let filed = all
            .iter()
            .any(|one| one.name == "Moodboard" && one.count > 0);
        fs::remove_dir_all(root).expect("test temp root should be removed");
        (filed, reasons)
    };
    let (here, there) = (
        [("importedAt", IMPORTED)],
        [("importedAt", IMPORTED + 60_000)],
    );
    assert_eq!(run("same", &here, &here), (false, Vec::new()));
    assert_eq!(run("other", &here, &there), (true, Vec::new()));
    let created = [("btime", IMPORTED)];
    assert_eq!(run("created", &[], &created), (true, Vec::new()));
    let (filed, reasons) = run("unsure", &[], &[]);
    assert!(!filed);
    let [reason] = &reasons[..] else {
        panic!("应当说一次：{reasons:?}");
    };
    assert!(
        reason.contains("搬走的.png") && reason.contains("Moodboard"),
        "{reason}"
    );
}
