//! External asset repository tests split out from the repository facade module.

use crate::services::repository::test_support::{
    create_local_repository_record_for_external_tests, create_test_state, serve_test_http_body,
    OpenGate,
};
use crate::services::repository::{ExternalAddAssetItem, ExternalAddAssetRequest};
use std::{collections::BTreeMap, fs};

#[test]
fn add_external_assets_imports_remote_url_and_metadata() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("external-add");
    let repo_id = create_local_repository_record_for_external_tests(&state, &repo_root);
    let url = serve_test_http_body(b"external body");
    let response = state.add_external_assets(
        "request-external-add".to_string(),
        ExternalAddAssetRequest {
            repo_id: repo_id.clone(),
            parent_path: None,
            request_id: None,
            items: vec![ExternalAddAssetItem {
                kind: "remoteUrl".to_string(),
                url: Some(url),
                filename: Some("captured.txt".to_string()),
                page_url: Some("http://127.0.0.1/gallery".to_string()),
                frame_url: None,
                headers: None,
                metadata: Some(BTreeMap::from([(
                    "sourceUrl".to_string(),
                    serde_json::Value::String("https://example.test/source".to_string()),
                )])),
            }],
        },
        &OpenGate::new(),
    );

    assert_eq!(response.status, "success", "{:?}", response.failed);
    assert_eq!(response.imported.len(), 1);
    assert_eq!(response.imported[0].path, "captured.txt");
    assert!(repo_root.join("captured.txt").is_file());
    let detail = state
        .load_asset_detail(&repo_id, response.imported[0].asset_id.as_deref().unwrap())
        .expect("asset detail should load");
    assert!(detail.metadata.iter().any(|entry| {
        entry.key == "sourceUrl"
            && entry.value == serde_json::Value::String("https://example.test/source".to_string())
    }));

    fs::remove_dir_all(root).expect("test temp root should be removed");
}

#[test]
fn add_external_assets_numbers_taken_names_and_reports_failures() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("external-partial");
    let repo_id = create_local_repository_record_for_external_tests(&state, &repo_root);
    let url = serve_test_http_body(b"first");

    let response = state.add_external_assets(
        "request-external-partial".to_string(),
        ExternalAddAssetRequest {
            repo_id,
            parent_path: None,
            request_id: None,
            items: vec![
                ExternalAddAssetItem {
                    kind: "remoteUrl".to_string(),
                    url: Some(url),
                    filename: Some("same.txt".to_string()),
                    page_url: Some("http://127.0.0.1/gallery".to_string()),
                    frame_url: None,
                    headers: None,
                    metadata: None,
                },
                ExternalAddAssetItem {
                    kind: "remoteUrl".to_string(),
                    url: Some(serve_test_http_body(b"second")),
                    filename: Some("same.txt".to_string()),
                    page_url: Some("http://127.0.0.1/gallery".to_string()),
                    frame_url: None,
                    headers: None,
                    metadata: None,
                },
                ExternalAddAssetItem {
                    kind: "localPath".to_string(),
                    url: None,
                    filename: None,
                    page_url: None,
                    frame_url: None,
                    headers: None,
                    metadata: None,
                },
            ],
        },
        &OpenGate::new(),
    );

    assert_eq!(response.status, "partial");
    // 重名的编号，不算失败。
    let imported = response.imported.iter().map(|one| one.path.as_str());
    assert_eq!(imported.collect::<Vec<_>>(), ["same.txt", "same (2).txt"]);
    assert_eq!(response.failed.len(), 1);
    assert!(response
        .failed
        .iter()
        .any(|failure| failure.code == "invalidInput"));
    fs::remove_dir_all(root).expect("test temp root should be removed");
}

#[test]
fn add_external_assets_rejects_invalid_target_path() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("external-target");
    let repo_id = create_local_repository_record_for_external_tests(&state, &repo_root);
    let response = state.add_external_assets(
        "request-external-target".to_string(),
        ExternalAddAssetRequest {
            repo_id,
            parent_path: Some("missing".to_string()),
            request_id: None,
            items: vec![ExternalAddAssetItem {
                kind: "remoteUrl".to_string(),
                url: Some("https://example.test/asset.txt".to_string()),
                filename: Some("asset.txt".to_string()),
                page_url: None,
                frame_url: None,
                headers: None,
                metadata: None,
            }],
        },
        &OpenGate::new(),
    );

    assert_eq!(response.status, "failed");
    assert_eq!(response.failed[0].code, "invalidTargetPath");
    fs::remove_dir_all(root).expect("test temp root should be removed");
}

/// 下载期间那个文件夹里多了同名的：编上号，不盖掉已有的；内容库里有了的不多收一份，说出是哪件。
#[test]
fn a_name_taken_while_downloading_gets_a_number() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("external-taken-name");
    let repo_id = create_local_repository_record_for_external_tests(&state, &repo_root);
    let item = |name: &str| ExternalAddAssetItem {
        kind: "remoteUrl".to_string(),
        url: Some(serve_test_http_body(name.replace("d.txt", "a.txt"))),
        filename: Some(name.to_string()),
        page_url: Some("http://127.0.0.1/gallery".to_string()),
        frame_url: None,
        headers: None,
        metadata: (name == "d.txt").then(|| {
            BTreeMap::from([
                ("originTitle".to_string(), serde_json::json!("相册")),
                ("author".to_string(), serde_json::json!("别人")),
            ])
        }),
    };
    let gate = OpenGate {
        before_import: || fs::write(repo_root.join("b.txt"), "mine").expect("write"),
    };
    let response = state.add_external_assets(
        "request-external-taken".to_string(),
        ExternalAddAssetRequest {
            repo_id: repo_id.clone(),
            parent_path: None,
            request_id: None,
            items: vec![item("a.txt"), item("b.txt"), item("d.txt")],
        },
        &gate,
    );
    let imported = response.imported.iter().map(|one| one.path.as_str());
    assert_eq!(
        imported.collect::<Vec<_>>(),
        ["a.txt", "b (2).txt", "a.txt"]
    );
    let kept = &response.imported[2];
    let detail = state.load_asset_detail(&repo_id, kept.asset_id.as_deref().expect("asset"));
    let detail = detail.expect("detail").metadata;
    let value = |key: &str| {
        detail
            .iter()
            .find(|one| one.key == key)
            .map(|one| &one.value)
    };
    // 已有的那件只补来历，别的程序带来的其他字段不写上去。
    assert_eq!(value("originTitle"), Some(&serde_json::json!("相册")));
    assert_eq!(value("author"), None);
    let known = response.imported.iter().map(|one| one.duplicate);
    assert_eq!(known.collect::<Vec<_>>(), [false, false, true]);
    assert_eq!(response.failed.len(), 0);
    assert_eq!(
        fs::read(repo_root.join("b.txt")).expect("still there"),
        b"mine"
    );
    fs::remove_dir_all(root).expect("test temp root should be removed");
}
