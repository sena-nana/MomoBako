//! 外部程序收东西：件数有上限；宿主自己的文件夹怎么写都不许指过去。

use super::*;

#[test]
fn a_request_holds_a_limited_number_of_items() {
    let (state, root, _, _) = create_test_state("external-count");
    let items = |count: usize| -> ExternalAddAssetRequest {
        let item = serde_json::json!({ "kind": "remoteUrl", "url": "https://example.test/a" });
        serde_json::from_value(serde_json::json!({ "repoId": "none", "items": vec![item; count] }))
            .expect("request")
    };
    let code = |count| {
        let response =
            state.add_external_assets("one".into(), items(count), &test_support::OpenGate::new());
        response.failed[0].code.clone()
    };
    assert_eq!(
        code(external_assets::MAX_EXTERNAL_ITEMS + 1),
        "tooManyItems"
    );
    assert_eq!(code(external_assets::MAX_EXTERNAL_ITEMS), "repoNotFound");
    fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn the_library_folder_is_reserved_however_it_is_written() {
    for name in [".momo", ".MOMO", ".Momo.", ".momo. . ", ".Meta"] {
        assert!(is_internal_repository_dir(name), "{name}");
        assert!(normalize_relative_path(&format!("a/{name}/b"), true).is_err());
        assert!(validate_new_entry_name(name).is_err());
    }
    for name in ["momo", ".momo2", "..", ".mo mo"] {
        assert!(!is_internal_repository_dir(name), "{name}");
    }
}

/// Windows 的短名、指过去的链接，写法上看不出来，要看真实路径。
#[cfg(unix)]
#[test]
fn another_name_for_the_library_folder_is_seen_through() {
    use std::os::unix::fs::symlink;

    let (state, root, repo_root, _) = create_test_state("external-short-name");
    let repo_id =
        test_support::create_local_repository_record_for_external_tests(&state, &repo_root);
    let internal = repo_root.join(REPO_META_DIR).join("cache");
    fs::create_dir_all(&internal).expect("internal");
    fs::create_dir_all(repo_root.join("PHOTOS~1")).expect("ordinary");
    symlink(repo_root.join(REPO_META_DIR), repo_root.join("MOMO~1")).expect("short name");
    symlink(&internal, repo_root.join("plain")).expect("link");
    for path in ["MOMO~1", "MOMO~1/cache", "MOMO~1/not-there-yet"] {
        assert!(
            resolve_repository_relative_path(&repo_root, path).is_err(),
            "{path}"
        );
    }
    assert!(resolve_repository_relative_path(&repo_root, "PHOTOS~1/new").is_ok());
    for (path, code) in [
        ("MOMO~1/cache", "invalidTargetPath"),
        ("plain", "invalidTargetPath"),
    ] {
        let request = serde_json::json!({
            "repoId": repo_id,
            "parentPath": path,
            "items": [{ "kind": "remoteUrl", "url": "http://127.0.0.1:9/a", "filename": "a" }],
        });
        let response = state.add_external_assets(
            "one".into(),
            serde_json::from_value(request).expect("request"),
            &test_support::OpenGate::new(),
        );
        assert_eq!(response.failed[0].code, code, "{path}");
    }
    fs::remove_dir_all(root).expect("cleanup");
}
