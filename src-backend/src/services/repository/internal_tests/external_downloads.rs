//! 替外部程序下载：件数和单件大小有上限；宿主自己的文件夹怎么写都不许指过去。

use super::*;
use std::time::Instant;

const LIMITS: DownloadLimits = DownloadLimits {
    asset_bytes: 10_000,
    batch_bytes: 10_000,
    stall: Duration::from_secs(5),
    total: Duration::from_secs(5),
    ask_every: Duration::ZERO,
};

fn wanted() -> Result<(), ExternalRequestError> {
    Ok(())
}

/// 不说多长、每隔一会儿发几个字节、一直不停的下载源。
fn endless(bytes: usize, pause: Duration) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!("http://{}/a", listener.local_addr().expect("address"));
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let _ = stream.read(&mut [0_u8; 1024]);
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
        while stream.write_all(&vec![0; bytes]).is_ok() {
            thread::sleep(pause);
        }
    });
    url
}

#[test]
fn a_download_stops_at_the_size_limits() {
    let root = test_support::unique_temp_dir("external-limit");
    fs::create_dir_all(&root).expect("root");
    let target = root.join("asset");
    let limits = DownloadLimits {
        asset_bytes: 5,
        batch_bytes: 8,
        ..LIMITS
    };
    let mut download = ExternalDownload::new(limits, &wanted);
    let mut fetch = |url: &str| download.fetch(url, None, &target);
    fetch(&serve_test_http_body(b"12345")).expect("exactly the limit");
    assert_eq!(fs::read(&target).expect("asset"), b"12345");
    // 写明超了的不下，不说多长的下到超出为止；都不留半截文件，也不占整批的大小。
    for url in [
        serve_test_http_body(b"123456"),
        endless(4096, Duration::ZERO),
    ] {
        let error = fetch(&url).expect_err("over the limit");
        assert_eq!((error.code, error.retryable), ("assetTooLarge", false));
    }
    let error = fetch(&serve_test_http_body(b"1234")).expect_err("over the batch limit");
    assert_eq!((error.code, error.retryable), ("batchTooLarge", false));
    fetch(&endless(1, Duration::ZERO)).expect_err("endless");
    assert!(!target.exists());
    fetch(&serve_test_http_body(b"123")).expect("the rest of the batch");
    fs::remove_dir_all(root).expect("cleanup");
}

/// 慢慢来的不算断，一直没动静的才算；再慢也有总时限，不要了随时停。
#[test]
fn a_slow_download_goes_on_until_it_stalls_or_is_not_wanted() {
    let root = test_support::unique_temp_dir("external-slow");
    fs::create_dir_all(&root).expect("root");
    let target = root.join("asset");
    let millis = Duration::from_millis;
    let limits = DownloadLimits {
        stall: millis(400),
        total: millis(1200),
        ..LIMITS
    };
    let started = Instant::now();
    let error = ExternalDownload::new(limits, &wanted)
        .fetch(&endless(1, millis(50)), None, &target)
        .expect_err("too long");
    assert_eq!((error.code, error.retryable), ("downloadTimeout", true));
    assert!(started.elapsed() > limits.stall, "还在动就不算断");

    let started = Instant::now();
    let error = ExternalDownload::new(limits, &wanted)
        .fetch(&endless(1, Duration::from_secs(20)), None, &target)
        .expect_err("silent");
    assert_eq!((error.code, error.retryable), ("downloadFailed", true));
    assert!(started.elapsed() < Duration::from_secs(5));

    let asked = std::cell::Cell::new(0);
    let until_third = || {
        asked.set(asked.get() + 1);
        if asked.get() < 3 {
            return Ok(());
        }
        Err(ExternalRequestError {
            code: "clientDisconnected",
            message: "gone".to_string(),
            retryable: false,
        })
    };
    let error = ExternalDownload::new(LIMITS, &until_third)
        .fetch(&endless(1, millis(20)), None, &target)
        .expect_err("not wanted");
    assert_eq!(error.code, "clientDisconnected");
    assert!(!target.exists());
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
