//! 替外部程序下载：件数和单件大小有上限；宿主自己的文件夹怎么写都不许指过去。

use super::*;
use std::time::Instant;

const LIMITS: DownloadLimits = DownloadLimits {
    asset_bytes: 10_000,
    batch_bytes: 10_000,
    stall: Duration::from_secs(5),
    total: Duration::from_secs(5),
    ask_every: Duration::ZERO,
    addresses: AddressRules {
        loopback_is_private: true,
    },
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
    let mut fetch = |url: &str| download.fetch(url, AskedFrom::default(), None, &target);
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
        .fetch(&endless(1, millis(50)), AskedFrom::default(), None, &target)
        .expect_err("too long");
    assert_eq!((error.code, error.retryable), ("downloadTimeout", true));
    assert!(started.elapsed() > limits.stall, "还在动就不算断");

    let started = Instant::now();
    let error = ExternalDownload::new(limits, &wanted)
        .fetch(
            &endless(1, Duration::from_secs(20)),
            AskedFrom::default(),
            None,
            &target,
        )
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
        .fetch(&endless(1, millis(20)), AskedFrom::default(), None, &target)
        .expect_err("not wanted");
    assert_eq!(error.code, "clientDisconnected");
    assert!(!target.exists());
    fs::remove_dir_all(root).expect("cleanup");
}

/// 只答一次的下载源，把收到的请求头交回来。
fn answering(answer: String) -> (String, std::sync::mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!("http://{}/a", listener.local_addr().expect("address"));
    let (send, heads) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut head = [0_u8; 4096];
        let read = stream.read(&mut head).unwrap_or_default();
        let _ = send.send(String::from_utf8_lossy(&head[..read]).to_lowercase());
        let _ = stream.write_all(answer.as_bytes());
    });
    (url, heads)
}

fn moved_to(url: &str) -> String {
    format!(
        "HTTP/1.1 302 Found\r\nLocation: {url}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )
}

/// 只带名单上的头；跳到别的主机或端口，一个也不带过去。
#[test]
fn only_known_headers_are_sent_and_none_follow_to_another_host() {
    let root = test_support::unique_temp_dir("external-headers");
    fs::create_dir_all(&root).expect("root");
    let ok = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
    let (second, second_head) = answering(ok.to_string());
    let (first, first_head) = answering(moved_to(&second));
    let headers = BTreeMap::from(
        [
            ("Referer", "https://example.test/page"),
            ("Cookie", "a=1"),
            ("Authorization", "Bearer secret"),
            ("Accept-Encoding", "gzip"),
            ("X-Forwarded-For", "127.0.0.1"),
            ("Host", "elsewhere"),
        ]
        .map(|(name, value)| (name.to_string(), value.to_string())),
    );
    ExternalDownload::new(LIMITS, &wanted)
        .fetch(
            &first,
            AskedFrom::default(),
            Some(&headers),
            &root.join("0"),
        )
        .expect("followed");
    let first = first_head.recv().expect("first head");
    for sent in ["referer: https", "cookie: a=1", "authorization: bearer"] {
        assert!(first.contains(sent), "{sent}: {first}");
    }
    let second = second_head.recv().expect("second head");
    for kept_back in ["gzip", "x-forwarded-for", "elsewhere"] {
        assert!(!first.contains(kept_back), "{kept_back}: {first}");
    }
    for kept_back in ["referer", "cookie", "authorization"] {
        assert!(!second.contains(kept_back), "{kept_back}: {second}");
    }
    fs::remove_dir_all(root).expect("cleanup");
}

/// 头一步过了，跳转到不该去的地方照样拦下；一直跳的到头为止。
#[test]
fn every_redirect_is_checked_again() {
    let root = test_support::unique_temp_dir("external-redirect");
    fs::create_dir_all(&root).expect("root");
    let target = root.join("0");
    let fetch = |limits, url: &str| {
        ExternalDownload::new(limits, &wanted)
            .fetch(url, AskedFrom::default(), None, &target)
            .expect_err("refused")
            .code
    };
    for refused in [
        "http://169.254.169.254/latest",
        "http://[::]/",
        "http://0.0.0.0/",
    ] {
        let (url, _head) = answering(moved_to(refused));
        assert_eq!(fetch(LIMITS, &url), "addressRefused", "{refused}");
    }
    let (url, _head) = answering(moved_to("file:///etc/passwd"));
    assert_eq!(fetch(LIMITS, &url), "invalidInput");
    // 正式的规矩：本机的地址怎么写都不连。
    let strict = DownloadLimits {
        addresses: AddressRules {
            loopback_is_private: false,
        },
        ..LIMITS
    };
    for url in [
        "http://127.0.0.1:9/a",
        "http://localhost:9/a",
        "http://0x7f.1/",
        "http://[::ffff:127.0.0.1]/",
    ] {
        assert_eq!(fetch(strict, url), "addressRefused", "{url}");
    }
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let around = format!("http://{}/", listener.local_addr().expect("address"));
    let answer = moved_to(&around);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.expect("stream");
            let _ = stream.read(&mut [0_u8; 1024]);
            let _ = stream.write_all(answer.as_bytes());
        }
    });
    assert_eq!(fetch(LIMITS, &around), "downloadFailed");
    assert!(!target.exists());
    fs::remove_dir_all(root).expect("cleanup");
}

/// 名字由网址定的换成能用的，写明的不合规就说清；暂存只按编号，名字管不到写在哪。
#[test]
fn a_downloaded_name_cannot_leave_the_staging_folder() {
    let named = |url: &str, filename: Option<&str>| {
        let item = serde_json::json!({ "kind": "remoteUrl", "url": url, "filename": filename });
        external_item_filename(&serde_json::from_value(item).expect("item"), 3)
    };
    for (url, name) in [
        ("https://e.test/a/photo.jpg:large?x=1", "photo.jpg_large"),
        ("https://e.test/C%3Aevil.txt", "C_evil.txt"),
        ("https://e.test/..%2F..%2Fpasswd", ".._.._passwd"),
        ("https://e.test/%a中.png", "%a中.png"),
        ("https://e.test/%E5%9B%BE.png%", "图.png%"),
        ("https://e.test/.git", "_.git"),
        ("https://e.test/nul", "_nul"),
    ] {
        assert_eq!(named(url, None).as_deref(), Ok(name), "{url}");
    }
    for filename in ["C:evil.txt", "a:b", "nul.txt", "a.", ".momo", "a/b"] {
        assert!(
            named("https://e.test/a", Some(filename)).is_err(),
            "{filename}"
        );
    }

    let root = test_support::unique_temp_dir("external-staged");
    let context = ExternalAssetImportContext {
        parent_path: String::new(),
        target_dir: root.join("library"),
        staging_root: root.join("staging"),
    };
    let mut download = ExternalDownload::new(LIMITS, &wanted);
    let mut names = PlannedNames::default();
    let mut stage = |index: usize, filename: &'static str| {
        let url = serve_test_http_body(filename.as_bytes());
        let item = serde_json::json!({ "kind": "remoteUrl", "url": url, "filename": filename });
        let item = serde_json::from_value(item).expect("item");
        stage_external_asset_item(index, &item, false, &context, &mut names, &mut download)
    };
    let staged = [stage(0, "A.txt"), stage(1, "图.txt")].map(|one| one.expect("staged"));
    for (index, asset) in staged.iter().enumerate() {
        assert_eq!(
            asset.staged_path,
            root.join("staging").join(index.to_string())
        );
        assert_eq!(
            fs::read(&asset.staged_path).expect("file"),
            asset.name.as_bytes()
        );
    }
    // 只差大小写的在不分大小写的系统上先算重名。
    assert_eq!(stage(2, "a.txt").is_err(), NAMES_FOLD);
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
