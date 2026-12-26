//! 替外部程序下载：件数和单件大小有上限；宿主自己的文件夹怎么写都不许指过去。

use super::*;

#[test]
fn a_download_stops_at_the_limit() {
    let root = test_support::unique_temp_dir("external-limit");
    fs::create_dir_all(&root).expect("root");
    let target = root.join("asset");
    let fetch = |url: &str, limit| download_remote_asset(url, None, &target, limit);
    fetch(&serve_test_http_body(b"12345"), 5).expect("exactly the limit");
    assert_eq!(fs::read(&target).expect("asset"), b"12345");
    let declared = fetch(&serve_test_http_body(b"123456"), 5).expect_err("over the limit");
    assert_eq!(
        (declared.code, declared.retryable),
        ("assetTooLarge", false)
    );

    // 不说多长的，下到超出为止。
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!("http://{}/a", listener.local_addr().expect("address"));
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let _ = stream.read(&mut [0_u8; 1024]);
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
        while stream.write_all(&[0; 4096]).is_ok() {}
    });
    assert_eq!(
        fetch(&url, 10_000).expect_err("endless").code,
        "assetTooLarge"
    );
    fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn a_request_holds_a_limited_number_of_items() {
    let (state, root, _, _) = create_test_state("external-count");
    let items = |count: usize| -> ExternalAddAssetRequest {
        let item = serde_json::json!({ "kind": "remoteUrl", "url": "https://example.test/a" });
        serde_json::from_value(serde_json::json!({ "repoId": "none", "items": vec![item; count] }))
            .expect("request")
    };
    let code = |count| {
        let response = state.add_external_assets("one".into(), items(count), || Ok(()));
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
