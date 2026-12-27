//! 出岔子的：断电、磁盘满、取消、来源中途变化、两个进程、内网地址。不管断在哪，用户的文件都不能少。

use super::*;

fn crashes(act: impl FnOnce()) -> bool {
    let crashed = catch_unwind(AssertUnwindSafe(act)).is_err();
    test_support::set_operation_crash(None);
    crashed
}

/// 进库的每一步都断一次：重新打开以后全收好，来历和标签一样不少，来源原封不动，还能撤。
#[test]
fn a_crash_at_any_step_is_finished_later() {
    for (point, after, survives) in [
        ("gather-planned", 0, true),
        ("gather-placed", 0, true),
        ("gather-placed", 1, true),
        ("gather-indexed", 0, true),
    ] {
        let case = format!("{point}-{after}");
        let yard = Yard::new("gather-crash");
        let before = yard.bench.files();
        yard.file("整个/二.png", "二");
        let mut request = yard.request(vec![
            yard.file("一.png", "一"),
            yard.outside_path("整个"),
            yard.file("旧.png", "别处/d.png"),
        ]);
        for item in &mut request.items {
            item.tags = vec!["参考".into()];
        }
        test_support::set_operation_crash(Some((point, after)));
        assert!(crashes(|| drop(yard.run(request.clone()))), "{case}");
        yard.recover();
        let files = yard.bench.files();
        assert_eq!(files.get("图/一.png").is_some(), survives, "{case}");
        assert_eq!(files["图/整个/二.png"], "二", "{case}");
        assert_eq!(files.len(), before.len() + 3, "{case}：不多不少");
        for path in ["图/一.png", "图/整个/二.png", "别处/d.png"] {
            assert_eq!(
                yard.metadata(path)["tagGroups"],
                json!(["参考"]),
                "{case} {path}"
            );
        }
        assert!(yard.staging_is_empty(), "{case}");
        assert!(yard.outside.join("整个/二.png").is_file(), "{case}");
        yard.bench.assert_consistent(&case);
        for operation in yard.bench.list() {
            let (state, repo_id) = (&yard.bench.state, &yard.bench.repo_id);
            let undone = undo_operation(state, repo_id, &operation.operation_id);
            assert_eq!(undone.failures, [], "{case}");
        }
        assert_eq!(yard.bench.files(), before, "{case}");
    }
}

/// 取到一半断了：没有计划，暂存删掉，库里什么都没多。
#[test]
fn a_crash_while_taking_leaves_nothing() {
    let yard = Yard::new("gather-crash-taking");
    let before = yard.bench.files();
    let source = yard.file("一.png", "一");
    test_support::set_gather_taken(Some(Box::new(|_| panic!("断电"))));
    assert!(crashes(|| drop(yard.gather(vec![source]))));
    test_support::set_gather_taken(None);
    assert!(!yard.staging_is_empty());
    yard.recover();
    assert!(yard.staging_is_empty());
    assert_eq!(yard.bench.files(), before);
    assert_eq!(yard.bench.list().len(), 0);
}

/// 满了的那件没收成，别的照收；没写完的不留。
#[test]
fn a_full_disk_fails_only_what_does_not_fit() {
    let yard = Yard::new("gather-full");
    let wanted = |name: &str, content: &str, index: usize| {
        yard.file(name, content);
        let path = yard.outside.join(name);
        Wanted::new(index, Source::Local { path, link: false }, "图")
    };
    let wanted = vec![
        wanted("小.txt", "1234", 0),
        wanted("大.txt", &"大".repeat(100), 1),
        wanted("也小.txt", "56", 2),
    ];
    test_support::set_gather_space(Some(10));
    let response = run_job(&yard, wanted, net::DownloadLimits::default());
    test_support::set_gather_space(None);
    assert_eq!(paths(&response), ["图/小.txt", "图/也小.txt"]);
    assert_eq!((response.failed.len(), response.failed[0].index), (1, 1));
    assert!(yard.staging_is_empty());
}

fn run_job(yard: &Yard, wanted: Vec<Wanted>, limits: net::DownloadLimits) -> GatherResponse {
    let collector = Collector {
        origin: Origin::watch(),
        kind: OperationKind::Import,
        code: "watch".to_string(),
        sentence: Sentence::counted("收进来"),
        note: None,
    };
    test_support::gather_on(&yard.bench.state)
        .run_job(Job {
            limits,
            ..Job::new(&yard.bench.repo_id, "图", wanted, collector)
        })
        .expect("job")
}

struct StopAt {
    left: AtomicUsize,
}

impl CancellationCheck for StopAt {
    fn is_cancelled(&self) -> bool {
        let left = self.left.load(Ordering::Relaxed);
        self.left.store(left.saturating_sub(1), Ordering::Relaxed);
        left == 0
    }
}

/// 在哪一步取消都一样：要么整批都收了，要么什么都没多，暂存不留。
#[test]
fn cancelling_collects_all_or_nothing() {
    let yard = Yard::new("gather-cancel");
    let before = yard.bench.files();
    let sources = vec![yard.file("一.png", "一"), yard.file("整个/二.png", "二")];
    let mut stopped = 0;
    loop {
        let stop = StopAt {
            left: AtomicUsize::new(stopped),
        };
        match yard.try_run(yard.request(sources.clone()), &stop) {
            Err(_) => {
                assert_eq!(yard.bench.files(), before, "{stopped}");
                assert!(yard.staging_is_empty(), "{stopped}");
                stopped += 1;
            }
            Ok(response) => {
                assert_eq!(response.collected.len(), 2);
                break;
            }
        }
    }
    assert!(stopped > 5, "只停了 {stopped} 次");
}

#[test]
fn a_source_that_keeps_changing_is_not_collected() {
    let yard = Yard::new("gather-changing");
    let source = yard.file("录像.mp4", "0");
    let changes = std::rc::Rc::new(std::cell::Cell::new(0));
    let hook = |times: usize| {
        let changes = changes.clone();
        changes.set(0);
        test_support::set_gather_taken(Some(Box::new(move |path: &Path| {
            if changes.get() < times {
                changes.set(changes.get() + 1);
                let grown = "0".repeat(changes.get() + 1);
                fs::write(path, grown).expect("grow");
            }
        })));
    };
    hook(usize::MAX);
    let response = yard.gather(vec![source.clone()]);
    assert_eq!(response.failed[0].code, "sourceChanged");
    assert!(response.failed[0].retryable);
    assert!(!yard.bench.files().contains_key("图/录像.mp4"));
    // 只变了一次的重取一遍就好，收进来的是变过以后的。
    hook(1);
    assert_eq!(yard.gather(vec![source]).collected.len(), 1);
    test_support::set_gather_taken(None);
    assert_eq!(yard.bench.files()["图/录像.mp4"], "00");
}

/// 取好以后、进库以前原文件被改了：硬链接来的那份也跟着变了，不能收。
#[test]
fn a_source_changed_before_the_commit_is_not_collected() {
    let yard = Yard::new("gather-changed-late");
    let source = yard.file("一.txt", "一");
    let path = yard.outside.join("一.txt");
    let response = Gather {
        locked: &|work| {
            let mut file = OpenOptions::new().append(true).open(&path).expect("open");
            file.write_all(b"more").expect("append");
            work()
        },
        ..test_support::gather_on(&yard.bench.state)
    }
    .run(yard.request(vec![source]))
    .expect("gather");
    assert_eq!(response.failed[0].code, "sourceChanged");
    assert_eq!(response.collected, []);
}

/// 另一个 MomoBako 正在收的暂存不碰；它没了以后才收拾。
#[test]
fn another_process_that_is_still_collecting_is_left_alone() {
    let yard = Yard::new("gather-two");
    let staging = Staging::create(&yard.bench.folder).expect("staging");
    let (name, path) = staging.slot();
    fs::write(&path, "正在取").expect("write");
    yard.recover();
    assert!(staging.path(&name).is_file());
    // 两边同时收同名的，各得一个名字。
    let other = RepositoryState::from_root(yard.bench.state.root_path());
    let sources = [
        yard.file("左/同名.png", "左"),
        yard.file("右/同名.png", "右"),
    ];
    thread::scope(|scope| {
        for (state, source) in [&yard.bench.state, &other].into_iter().zip(sources) {
            let request = yard.request(vec![source]);
            scope.spawn(move || {
                let response = test_support::gather_on(state).run(request).expect("gather");
                assert_eq!(response.collected.len(), 1);
            });
        }
    });
    let files = yard.bench.files();
    assert!(files.contains_key("图/同名.png") && files.contains_key("图/同名 (2).png"));
    drop(staging);
    assert!(yard.staging_is_empty());
}

#[test]
fn staged_bytes_work_once_and_only_by_their_token() {
    let yard = Yard::new("gather-bytes");
    let state = &yard.bench.state;
    let token = state.stage_bytes("png", b"pixels").expect("stage");
    assert!(state.stage_bytes("../x", b"").is_err());
    let mut request = yard.request(vec![GatherSource::Staged {
        token: token.clone(),
    }]);
    request.items[0].name = Some("截屏 14:02.png".into());
    request.method = GatherMethod::Screenshot;
    assert_eq!(paths(&yard.run(request.clone())), ["图/截屏 14_02.png"]);
    let again = yard.run(request.clone());
    assert_eq!(again.failed[0].code, "sourceGone");
    for token in ["../registry.db", "..", "", "a/b.png", ".hidden"] {
        request.items[0].source = GatherSource::Staged {
            token: token.into(),
        };
        assert_eq!(
            yard.run(request.clone()).failed[0].code,
            "sourceGone",
            "{token}"
        );
    }
}

/// 本机的网站跳到哪、写成什么样都一样拦。
#[test]
fn local_addresses_are_refused_before_and_after_redirects() {
    static ASKED: AtomicBool = AtomicBool::new(false);
    let yard = Yard::new("gather-net");
    let inner = test_support::serve_test_http_body(b"secret");
    let url = |url: &str| Source::Url {
        url: url.to_string(),
        headers: BTreeMap::new(),
        refuse_pages: true,
    };
    let guarded = net::DownloadLimits {
        reach: net::is_public,
        ..Default::default()
    };
    let response = run_job(
        &yard,
        vec![
            Wanted::new(0, url(&inner), "图"),
            Wanted::new(1, url("file:///etc/hosts"), "图"),
        ],
        guarded,
    );
    assert_eq!(response.failed[0].code, "addressNotAllowed");
    assert_eq!(response.failed[1].code, "invalidInput");

    // 第一站放行，跳转以后的那一站不放行。
    let hop = redirecting(&inner);
    let once = net::DownloadLimits {
        reach: |_| !ASKED.swap(true, Ordering::SeqCst),
        ..Default::default()
    };
    let response = run_job(&yard, vec![Wanted::new(0, url(&hop), "图")], once);
    assert_eq!(
        response.failed[0].code, "addressNotAllowed",
        "{:?}",
        response.failed
    );

    let small = net::DownloadLimits {
        item_bytes: 5,
        ..Default::default()
    };
    let response = run_job(&yard, vec![Wanted::new(0, url(&inner), "图")], small);
    assert_eq!(response.failed[0].code, "assetTooLarge");
    assert!(yard.staging_is_empty());
}

fn redirecting(to: &str) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!("http://{}/a.png", listener.local_addr().expect("address"));
    let answer = format!(
        "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let _ = stream.read(&mut [0_u8; 1024]);
        let _ = stream.write_all(answer.as_bytes());
    });
    url
}
