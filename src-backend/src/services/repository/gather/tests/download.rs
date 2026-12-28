//! 从网上取：大小、时间都有上限，途中随时能停；连哪里、带什么头，每一步跳转都重新核对。

use super::*;
use crate::services::repository::gather::{
    address::AddressRules,
    net::{Download, DownloadLimits, Received, Request},
};
use crate::services::repository::test_support::serve_test_http_body;

const LIMITS: DownloadLimits = DownloadLimits {
    item_bytes: 10_000,
    batch_bytes: 10_000,
    stall: Duration::from_secs(5),
    total: Duration::from_secs(5),
    addresses: AddressRules {
        loopback_is_private: true,
    },
};

fn fetch_with(
    download: &mut Download<'_>,
    url: &str,
    headers: &BTreeMap<String, String>,
    target: &Path,
) -> Result<Received, Failure> {
    let request = Request {
        url,
        headers,
        from: &AskedFrom::default(),
        refuse_pages: false,
    };
    download.fetch(&request, target, &|_, _| {})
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
    let root = test_support::unique_temp_dir("gather-limit");
    fs::create_dir_all(&root).expect("root");
    let target = root.join("asset");
    let limits = DownloadLimits {
        item_bytes: 5,
        batch_bytes: 8,
        ..LIMITS
    };
    let mut download = Download::new(limits, &NeverCancelled);
    let mut fetch = |url: &str| fetch_with(&mut download, url, &BTreeMap::new(), &target);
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
    let root = test_support::unique_temp_dir("gather-slow");
    fs::create_dir_all(&root).expect("root");
    let target = root.join("asset");
    let millis = Duration::from_millis;
    let limits = DownloadLimits {
        stall: millis(400),
        total: millis(1200),
        ..LIMITS
    };
    let started = Instant::now();
    let fetch = |limits, stop: &dyn CancellationCheck, url: &str| {
        let mut download = Download::new(limits, stop);
        fetch_with(&mut download, url, &BTreeMap::new(), &target).expect_err("stopped")
    };
    let error = fetch(limits, &NeverCancelled, &endless(1, millis(50)));
    assert_eq!((error.code, error.retryable), ("downloadTimeout", true));
    assert!(started.elapsed() > limits.stall, "还在动就不算断");

    let started = Instant::now();
    let silent = endless(1, Duration::from_secs(20));
    let error = fetch(limits, &NeverCancelled, &silent);
    assert_eq!((error.code, error.retryable), ("downloadFailed", true));
    assert!(started.elapsed() < Duration::from_secs(5));

    fetch(
        LIMITS,
        &StopAfter(AtomicUsize::new(3)),
        &endless(1, millis(20)),
    );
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
    let root = test_support::unique_temp_dir("gather-headers");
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
    let mut download = Download::new(LIMITS, &NeverCancelled);
    fetch_with(&mut download, &first, &headers, &root.join("0")).expect("followed");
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
    let root = test_support::unique_temp_dir("gather-redirect");
    fs::create_dir_all(&root).expect("root");
    let target = root.join("0");
    let fetch = |limits, url: &str| {
        fetch_with(
            &mut Download::new(limits, &NeverCancelled),
            url,
            &BTreeMap::new(),
            &target,
        )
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

/// 名字由网址定的换成能用的，暂存只按编号，名字管不到写在哪。
#[test]
fn a_name_from_an_address_is_made_usable() {
    for (url, name) in [
        ("https://e.test/a/photo.jpg:large?x=1", "photo.jpg_large"),
        ("https://e.test/C%3Aevil.txt", "C_evil.txt"),
        ("https://e.test/..%2F..%2Fpasswd", ".._.._passwd"),
        ("https://e.test/%a中.png", "%a中.png"),
        ("https://e.test/%E5%9B%BE.png%", "图.png%"),
        ("https://e.test/.git", "_.git"),
        ("https://e.test/nul", "_nul"),
    ] {
        let found = naming::name_from_url(url).expect(url);
        assert_eq!(naming::usable(&found), name, "{url}");
    }
    let long = format!("{}.png", "长".repeat(83));
    assert_eq!(naming::usable(&long), long);
    let numbered = naming::numbered(&long, false, 12);
    assert!(numbered.ends_with(" (12).png"), "{numbered}");
    assert_eq!(entry_name_problem(&numbered), None);
}

/// 从网页拖来的去内网，要说出在哪个网页上，公网的网页不行；用户自己粘贴的网址照办。
#[test]
fn a_dropped_page_cannot_lead_into_the_private_network() {
    let yard = Yard::new("gather-private");
    let collect = |method, from_page, page: Option<&str>| {
        let mut request = yard.request(vec![GatherSource::Url {
            url: test_support::serve_test_http_body(b"inside"),
            headers: BTreeMap::new(),
            from_page,
        }]);
        request.method = method;
        let metadata = page.map(|page| ("originReferrer".to_string(), json!(page)));
        request.items[0].metadata.extend(metadata);
        let failed = yard.run(request).failed;
        failed.first().map(|one| one.code.clone())
    };
    let refused = Some("privateAddressRefused".to_string());
    let public = Some("https://1.1.1.1/");
    assert_eq!(collect(GatherMethod::WebDrop, false, None), refused);
    assert_eq!(collect(GatherMethod::WebDrop, true, public), refused);
    assert_eq!(collect(GatherMethod::Paste, true, None), refused);
    assert_eq!(collect(GatherMethod::Paste, false, None), None);
    let near = Some("http://127.0.0.1/");
    assert_eq!(collect(GatherMethod::WebDrop, true, near), None);
}
