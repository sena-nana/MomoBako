//! 文件系统插件的测试：扫描、列目录、文件夹树和不收的文件夹。

use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

struct TestWorkspace {
    root: PathBuf,
}

impl TestWorkspace {
    fn new(name: &str) -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock must be after unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("momobako-plugin-{name}-{unique}"));
        fs::create_dir_all(&root).expect("test root should be created");
        Self { root }
    }
}

impl Drop for TestWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn discovered_file_serializes_virtual_compat_fields() {
    let file = DiscoveredFile {
        absolute_path: PathBuf::from("C:/Repo/demo.mp3"),
        relative_path: "demo.mp3".to_string(),
        filename: "demo.mp3".to_string(),
        extension: "mp3".to_string(),
        size_bytes: 12,
        modified_at: "2026-06-14T00:00:00Z".to_string(),
        is_virtual: false,
        provider_id: None,
        provider_item_id: None,
        source_payload: None,
        local_absolute_path: Some("C:/Repo/demo.mp3".to_string()),
    };

    let value = serde_json::to_value(file).expect("file should serialize");

    assert_eq!(value.get("isVirtual"), Some(&serde_json::json!(false)));
    assert_eq!(
        value.get("localAbsolutePath"),
        Some(&serde_json::json!("C:/Repo/demo.mp3"))
    );
    assert_eq!(value.get("providerId"), Some(&serde_json::Value::Null));
    assert_eq!(value.get("providerItemId"), Some(&serde_json::Value::Null));
    assert_eq!(value.get("sourcePayload"), Some(&serde_json::Value::Null));
}

#[test]
fn filesystem_entry_serializes_virtual_compat_fields() {
    let entry = FileSystemEntry {
        path: "Albums".to_string(),
        name: "Albums".to_string(),
        kind: FileSystemEntryKind::Directory,
        extension: None,
        size_bytes: None,
        modified_at: Some("2026-06-14T00:00:00Z".to_string()),
        is_virtual: false,
        provider_id: None,
        provider_item_id: None,
        source_payload: None,
        local_absolute_path: Some("C:/Repo/Albums".to_string()),
    };

    let value = serde_json::to_value(entry).expect("entry should serialize");

    assert_eq!(value.get("isVirtual"), Some(&serde_json::json!(false)));
    assert_eq!(
        value.get("localAbsolutePath"),
        Some(&serde_json::json!("C:/Repo/Albums"))
    );
    assert_eq!(value.get("providerId"), Some(&serde_json::Value::Null));
    assert_eq!(value.get("providerItemId"), Some(&serde_json::Value::Null));
    assert_eq!(value.get("sourcePayload"), Some(&serde_json::Value::Null));
}

#[test]
fn file_search_mode_config_defaults_to_recursive() {
    assert_eq!(
        file_search_mode_from_config(None),
        FileSearchMode::Recursive
    );
    assert_eq!(
        file_search_mode_from_config(Some(&serde_json::json!("unknown"))),
        FileSearchMode::Recursive
    );
    assert_eq!(
        file_search_mode_from_config(Some(&serde_json::json!("ntfs"))),
        FileSearchMode::Ntfs
    );
    assert_eq!(
        file_search_mode_from_config(Some(&serde_json::json!("everything"))),
        FileSearchMode::Everything
    );
}

#[test]
fn recursive_search_keeps_existing_file_metadata_semantics() {
    let workspace = TestWorkspace::new("recursive-search");
    let repo_root = &workspace.root;
    fs::create_dir_all(repo_root.join("music")).expect("music dir should be created");
    fs::create_dir_all(repo_root.join(".momo")).expect("meta dir should be created");
    fs::create_dir_all(repo_root.join(".meta")).expect("legacy meta dir should be created");
    fs::write(repo_root.join("music").join("demo.flac"), b"audio").expect("file should be written");
    fs::write(repo_root.join(".momo").join("hidden.flac"), b"skip")
        .expect("hidden file should be written");
    fs::write(repo_root.join(".meta").join("legacy.flac"), b"skip")
        .expect("legacy file should be written");

    let files = collect_files_with_mode(repo_root, FileSearchMode::Recursive)
        .expect("recursive search should succeed");

    assert_eq!(files.len(), 1);
    assert_eq!(files[0].relative_path, "music/demo.flac");
    assert_eq!(files[0].filename, "demo.flac");
    assert_eq!(files[0].extension, "flac");
    assert_eq!(files[0].size_bytes, 5);
    assert!(files[0].modified_at.contains('T'));
}

#[test]
fn recursive_search_keeps_hidden_non_internal_directories() {
    let workspace = TestWorkspace::new("recursive-hidden-dir");
    let repo_root = &workspace.root;
    fs::create_dir_all(repo_root.join(".hidden")).expect("hidden dir should be created");
    fs::create_dir_all(repo_root.join(".momo")).expect("meta dir should be created");
    fs::write(repo_root.join(".hidden").join("cover.jpg"), b"image")
        .expect("hidden file should be written");
    fs::write(repo_root.join(".momo").join("skip.jpg"), b"skip")
        .expect("internal file should be written");
    // 别的写法在 Windows 上指的是同一个文件夹。
    fs::create_dir_all(repo_root.join(".MOMO.")).expect("meta dir written another way");
    fs::write(repo_root.join(".MOMO.").join("skip.jpg"), b"skip")
        .expect("internal file should be written");

    let files = collect_files_with_mode(repo_root, FileSearchMode::Recursive)
        .expect("recursive search should succeed");

    assert_eq!(files.len(), 1);
    assert_eq!(files[0].relative_path, ".hidden/cover.jpg");
}

/// 版本库和装依赖带来的文件夹在扫描、文件夹树和列目录里都没有，名字相近的照收。
#[test]
fn version_control_and_dependency_folders_are_not_listed() {
    let workspace = TestWorkspace::new("unlisted-folders");
    let repo_root = &workspace.root;
    for path in [
        "app/.git/HEAD",
        "app/web/node_modules/d/logo.png",
        "app/web/Node_Modules/e.js",
        "app/.gitignore",
        "app/web/index.js",
        "node_modules_notes/a.txt",
    ] {
        let path = repo_root.join(path);
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        fs::write(path, b"x").expect("file");
    }
    // 子模块里的 `.git` 是一个文件。
    fs::create_dir_all(repo_root.join("app/sub")).expect("submodule");
    fs::write(repo_root.join("app/sub/.git"), b"gitdir: x").expect("git file");

    let files = collect_files(repo_root).expect("scan");
    let paths = files.iter().map(|file| file.relative_path.as_str());
    assert_eq!(
        paths.collect::<Vec<_>>(),
        [
            "app/.gitignore",
            "app/web/index.js",
            "node_modules_notes/a.txt"
        ]
    );
    let tree = build_directory_tree(repo_root).expect("tree");
    let app = &tree[0];
    let children = app.children.iter().map(|node| node.path.as_str());
    assert_eq!(children.collect::<Vec<_>>(), ["app/sub", "app/web"]);
    assert_eq!(app.children[0].file_count, 0);
    assert!(app.children[1].children.is_empty());
    let entries = local_directory_entries(repo_root, &repo_root.join("app")).expect("entries");
    assert!(entries.iter().all(|entry| entry.name != ".git"));
    assert!(is_inside_unlisted_dir(
        repo_root,
        &repo_root.join("app/web/node_modules/d/logo.png")
    ));
}

#[test]
fn list_directory_page_returns_paginated_entries() {
    let workspace = TestWorkspace::new("directory-page");
    fs::create_dir_all(workspace.root.join("albums")).expect("albums dir should be created");
    fs::write(workspace.root.join("albums").join("b.flac"), b"b").expect("b should be written");
    fs::write(workspace.root.join("albums").join("a.flac"), b"a").expect("a should be written");

    let more = serde_json::json!({ "directoryPath": "albums", "offset": 1, "limit": 1 });
    let value = asked(&workspace, "listDirectoryPage", more).expect("directory page should load");

    assert_eq!(value.get("totalEntries"), Some(&serde_json::json!(2)));
    let entries = value
        .get("entries")
        .and_then(serde_json::Value::as_array)
        .expect("entries should be an array");
    assert_eq!(entries.len(), 1);
}

#[test]
fn unavailable_index_search_falls_back_to_recursive_scan() {
    fn unavailable(_repo_root: &Path) -> Result<Vec<DiscoveredFile>, String> {
        Err("not available".to_string())
    }

    let workspace = TestWorkspace::new("fallback-search");
    fs::write(workspace.root.join("demo.mp3"), b"audio").expect("file should be written");

    let files = collect_files_with_fallback(&workspace.root, "Test", unavailable)
        .expect("fallback search should succeed");

    assert_eq!(files.len(), 1);
    assert_eq!(files[0].relative_path, "demo.mp3");
}

#[test]
fn empty_index_search_falls_back_to_recursive_scan_when_visible_entries_exist() {
    fn empty(_repo_root: &Path) -> Result<Vec<DiscoveredFile>, String> {
        Ok(Vec::new())
    }

    let workspace = TestWorkspace::new("empty-index-fallback-search");
    fs::create_dir_all(workspace.root.join("albums")).expect("albums dir should be created");
    fs::write(workspace.root.join("albums").join("demo.mp3"), b"audio")
        .expect("file should be written");

    let files = collect_files_with_fallback(&workspace.root, "Test", empty)
        .expect("empty index search should fall back to recursive scan");

    assert_eq!(files.len(), 1);
    assert_eq!(files[0].relative_path, "albums/demo.mp3");
}

/// 列的途中没了的子条目跳过，别的照列；根目录自己没了要报错，不能当成空的资源库。
#[test]
fn entries_that_vanish_are_skipped_but_a_lost_root_is_an_error() {
    let workspace = TestWorkspace::new("vanished");
    let root = &workspace.root;
    fs::create_dir_all(root.join("a/b")).expect("folder");
    fs::write(root.join("a/b/kept.txt"), b"kept").expect("file");
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join("nowhere"), root.join("a/broken")).expect("link");

    let paths = |files: Vec<DiscoveredFile>| {
        let paths = files.into_iter().map(|file| file.relative_path);
        paths.collect::<Vec<_>>()
    };
    assert_eq!(paths(collect_files(root).expect("files")), ["a/b/kept.txt"]);
    let listed = local_directory_entries(root, &root.join("a")).expect("entries");
    let names = listed.iter().map(|entry| entry.name.as_str());
    assert_eq!(names.collect::<Vec<_>>(), ["b"]);
    assert!(build_directory_node(root, "a/gone")
        .expect("gone")
        .is_none());
    assert!(build_directory_node(root, "a/b/kept.txt/x")
        .expect("under a file")
        .is_none());

    let lost = root.join("lost");
    assert!(collect_files(&lost).is_err());
    assert!(build_directory_tree(&lost).is_err());
}

/// 一边列一边有人删了又建：每次都列得出来，没动过的一个不少。
#[test]
fn listing_survives_folders_moving_underneath() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let workspace = TestWorkspace::new("moving");
    let root = &workspace.root;
    for index in 0..20 {
        fs::create_dir_all(root.join(format!("still/{index}"))).expect("folder");
        fs::write(root.join(format!("still/{index}/a.txt")), b"a").expect("file");
    }
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                for index in 0..20 {
                    let folder = root.join(format!("busy/{index}/deep"));
                    let _ = fs::create_dir_all(&folder);
                    let _ = fs::write(folder.join("b.txt"), b"b");
                }
                let _ = fs::remove_dir_all(root.join("busy"));
            }
        });
        let results = (0..150)
            .map(|_| {
                let files = collect_files(root)?;
                let tree = build_directory_tree(root)?;
                let still = |file: &&DiscoveredFile| file.relative_path.starts_with("still/");
                Ok((files.iter().filter(still).count(), tree.len()))
            })
            .collect::<Result<Vec<_>, String>>();
        done.store(true, Ordering::Relaxed);
        let results = results.expect("listing");
        assert!(results
            .iter()
            .all(|(files, tree)| *files == 20 && *tree >= 1));
    });
}

fn asked(workspace: &TestWorkspace, method: &str, more: Value) -> Result<Value, String> {
    let mut payload = serde_json::json!({ "repoRoot": workspace.root });
    for (key, value) in more.as_object().into_iter().flatten() {
        payload[key] = value.clone();
    }
    handle_call(PluginCallEnvelope {
        method: format!("filesystem.{method}"),
        payload,
        runtime: Default::default(),
    })
}

/// 一批批取到完。
fn paged(workspace: &TestWorkspace, method: &str, limit: usize) -> Vec<Vec<Value>> {
    let mut batches = Vec::new();
    let mut page = serde_json::json!({ "maxBytes": 2_000_000, "limit": limit });
    loop {
        let more = serde_json::json!({ "page": page, "directoryPath": "" });
        let answer = asked(workspace, method, more).expect("取一批");
        batches.push(answer["entries"].as_array().expect("有 entries").clone());
        match answer.get("nextCursor") {
            Some(cursor) => page["cursor"] = cursor.clone(),
            None => return batches,
        }
    }
}

fn listed(entries: &[Value], field: &str) -> Vec<String> {
    let name = |entry: &Value| entry[field].as_str().unwrap_or_default().to_string();
    entries.iter().map(name).collect()
}

/// 分批交的合起来和整份交的一样；没写 `page` 的旧式请求照以前整份交。
#[test]
fn paged_listings_add_up_to_the_whole_one() {
    let workspace = TestWorkspace::new("paged");
    fs::create_dir_all(workspace.root.join("乙/深/更深")).expect("文件夹");
    fs::create_dir_all(workspace.root.join("甲")).expect("文件夹");
    for name in ["乙/1.txt", "乙/深/2.txt", "甲/3.txt", "4.txt", "5.txt"] {
        fs::write(workspace.root.join(name), "x").expect("文件");
    }
    for method in ["listFiles", "listDirectory"] {
        let whole = asked(
            &workspace,
            method,
            serde_json::json!({ "directoryPath": "" }),
        );
        let whole = whole.expect("整份");
        let batches = paged(&workspace, method, 2);
        assert!(batches.len() > 1, "{method}");
        assert_eq!(Value::Array(batches.concat()), whole, "{method}");
    }
    let whole = asked(&workspace, "listTree", serde_json::json!({})).expect("整份");
    assert_eq!(listed(whole.as_array().expect("树"), "path"), ["乙", "甲"]);
    assert_eq!(whole[0]["children"][0]["children"][0]["path"], "乙/深/更深");
    let flat = paged(&workspace, "listTree", 2).concat();
    assert_eq!(listed(&flat, "path"), ["乙", "乙/深", "乙/深/更深", "甲"]);
    assert!(flat
        .iter()
        .all(|node| node["children"] == serde_json::json!([])));
    assert_eq!(flat[0]["fileCount"], 1);
}

/// 取的途中文件增减、改名都不影响这一份：不重、不漏，和开始时一样。
#[test]
fn a_paged_listing_does_not_shift_when_files_come_and_go() {
    let workspace = TestWorkspace::new("paged-changes");
    for at in 0..9 {
        fs::write(workspace.root.join(format!("{at}.txt")), "x").expect("文件");
    }
    let page = |cursor: Option<&Value>| {
        let mut page = serde_json::json!({ "limit": 3 });
        if let Some(cursor) = cursor {
            page["cursor"] = cursor.clone();
        }
        asked(&workspace, "listFiles", serde_json::json!({ "page": page })).expect("取一批")
    };
    let first = page(None);
    fs::remove_file(workspace.root.join("0.txt")).expect("删");
    fs::write(workspace.root.join("00.txt"), "x").expect("加");
    fs::rename(workspace.root.join("8.txt"), workspace.root.join("01.txt")).expect("改名");
    let second = page(first.get("nextCursor"));
    let third = page(second.get("nextCursor"));
    assert!(third.get("nextCursor").is_none());
    let batches = [first, second, third].map(|answer| answer["entries"].as_array().cloned());
    let all = batches.into_iter().flatten().flatten().collect::<Vec<_>>();
    let names = (0..9).map(|at| format!("{at}.txt")).collect::<Vec<_>>();
    assert_eq!(listed(&all, "relativePath"), names);
}

/// 一页装不下时少交几条，照实报总数，说清从哪里接着取。
#[test]
fn a_directory_page_too_big_for_one_answer_says_where_to_go_on() {
    let workspace = TestWorkspace::new("big-page");
    for at in 0..20_050 {
        fs::write(workspace.root.join(format!("{at:05}")), "").expect("文件");
    }
    let mut names = Vec::new();
    let mut offset = 10;
    let mut pages = 0;
    loop {
        let more = serde_json::json!({ "directoryPath": "", "offset": offset, "limit": 1_000_000 });
        let page = asked(&workspace, "listDirectoryPage", more).expect("一页");
        assert_eq!(page["totalEntries"], 20_050);
        names.extend(listed(page["entries"].as_array().expect("entries"), "name"));
        pages += 1;
        match page.get("nextOffset").and_then(Value::as_u64) {
            Some(next) => offset = next as usize,
            None => break,
        }
    }
    assert!(pages > 1);
    let wanted = (10..20_050)
        .map(|at| format!("{at:05}"))
        .collect::<Vec<_>>();
    assert_eq!(names, wanted);
}
