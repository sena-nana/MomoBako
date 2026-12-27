//! 盯着库外文件夹时出岔子的：和资源库套在一起、原文件移不走、收过又变了、断电。用户的文件一个都不能少。

use super::watch::Post;
use super::*;

/// 移走一个文件，中途不停。
fn move_away(
    state: &RepositoryState,
    file: &Path,
    stamp: &(i64, String),
    kept: &Path,
) -> Result<(), String> {
    let original = Original {
        entry: file,
        file,
        stamp: Some(stamp.clone()),
        kept: kept.to_path_buf(),
        rule_id: None,
    };
    take_away(state, &[original], &NeverCancelled).remove(0)
}

#[test]
fn the_original_goes_only_after_the_library_copy_checks_out() {
    let mut post = Post::new("watch-move", |request| request.move_original = true);
    let original = post.write("搬.png", "要搬的");
    post.settle();
    assert!(!original.exists(), "核对过了才移走");
    let kept = post.yard.bench.folder.join("图/搬.png");
    assert_eq!(fs::read_to_string(&kept).expect("kept"), "要搬的");
    assert_eq!(post.rule().problem, None);

    // 库里已经有一样的，也是核对过那一份才移走。
    let twin = post.write("一样.png", "要搬的");
    post.settle();
    assert!(!twin.exists());
    assert!(!post.has("图/一样.png"));

    // 库里那份对不上，或者原文件又变了，都不删。
    let original = post.write("再搬.png", "要搬的");
    let state = &post.yard.bench.state;
    let stamp = operation::file_stamp(&original).expect("stamp");
    fs::write(&kept, "坏掉了").expect("damage");
    let error = move_away(state, &original, &stamp, &kept).expect_err("differs");
    assert!(error.contains("对不上"), "{error}");
    fs::write(&kept, "要搬的").expect("mend");
    let error = move_away(state, &original, &(1, stamp.1), &kept).expect_err("changed");
    assert!(error.contains("又变了"), "{error}");
    assert!(original.is_file());
}

/// 同一份内容的两个名字只去掉外面那个；其实是同一个文件、是链接、在资源库里的都不动。
#[test]
fn an_original_that_is_the_library_copy_is_never_removed() {
    let post = Post::new("watch-same-file", |_| {});
    let state = &post.yard.bench.state;
    let kept = post.yard.bench.folder.join("图/a.png");
    let stamp = operation::file_stamp(&kept).expect("stamp");
    let linked = post.yard.outside.join("另一个名字.png");
    fs::hard_link(&kept, &linked).expect("link");
    move_away(state, &linked, &stamp, &kept).expect("one name goes");
    assert!(!linked.exists() && kept.is_file());
    assert_eq!(fs::read_dir(&post.yard.outside).expect("list").count(), 0);

    let error = move_away(state, &kept, &stamp, &kept).expect_err("itself");
    assert!(error.contains("就在资源库"), "{error}");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&kept, &linked).expect("symlink");
        let error = move_away(state, &linked, &stamp, &kept).expect_err("a link");
        assert!(error.contains("链接"), "{error}");
        // 上级是指进库里的链接。
        let door = post.yard.outside.join("门");
        std::os::unix::fs::symlink(post.yard.bench.folder.join("图"), &door).expect("door");
        let error = move_away(state, &door.join("a.png"), &stamp, &kept).expect_err("inside");
        assert!(error.contains("就在资源库"), "{error}");
    }
    assert!(kept.is_file());
}

/// 把一个文件夹登记成资源库。
fn attach(post: &Post, path: PathBuf) -> RepositorySummary {
    fs::create_dir_all(&path).expect("folder");
    let path = path.to_string_lossy().into_owned();
    let state = &post.yard.bench.state;
    let attached = state.attach_repository_folder(RepositoryFolderRequest { path });
    attached.expect("attach").repository
}

/// 规则建好以后才套上资源库：里面、外面、就是它、自己的库搬过来、盘又拔了，都停下说明，一个文件也不删。
#[test]
fn a_library_that_appears_around_a_rule_stops_it() {
    type Change = fn(&Post);
    let cases: [(&str, Change); 5] = [
        ("就是它", |post| {
            attach(post, post.yard.outside.join("盯"));
        }),
        ("在它外面", |post| {
            attach(post, post.yard.outside.clone());
        }),
        ("在它里面", |post| {
            attach(post, post.yard.outside.join("盯/里面/库"));
        }),
        ("自己的库搬过来", |post| {
            let to = post.yard.outside.join("盯/搬来的库");
            fs::rename(&post.yard.bench.folder, &to).expect("move");
            let request = RepositoryRelocateRequest {
                repo_id: post.yard.bench.repo_id.clone(),
                path: to.to_string_lossy().into_owned(),
            };
            let moved = post.yard.bench.state.relocate_repository(request);
            moved.expect("relocate");
        }),
        ("盘又拔了", |post| {
            let drive = post.yard.outside.join("盯/盘");
            attach(post, drive.join("库"));
            fs::rename(&drive, post.yard.bench.root.join("拔下来的盘")).expect("unplug");
        }),
    ];
    for (case, change) in cases {
        let mut post = Post::new("watch-nested", |request| {
            request.move_original = true;
            request.source_path = format!("{}/盯", request.source_path);
            fs::create_dir_all(&request.source_path).expect("source");
        });
        post.settle();
        assert_eq!(post.rule().problem, None, "{case}");
        let original = post.write("盯/图.png", "唯一的一份");
        change(&post);
        let problem = post.rule().problem.unwrap_or_default();
        assert!(problem.contains("套在一起"), "{case}：{problem}");
        post.settle();
        post.settle();
        assert_eq!(fs::read_to_string(&original).expect(case), "唯一的一份");
        assert!(!post.has("图/图.png"), "{case}");
        assert_eq!(post.rule().collected_today, 0, "{case}");
    }

    // 不相干的库拔了盘，别的规则照常收；套着的库不要了以后接着收。
    let mut post = Post::new("watch-nested-over", |_| {});
    let elsewhere = post.yard.bench.root.join("另一块盘");
    attach(&post, elsewhere.join("库"));
    fs::remove_dir_all(elsewhere).expect("unplug");
    post.write("一.png", "一");
    post.settle();
    assert!(post.has("图/一.png"));
    let nested = attach(&post, post.yard.outside.join("里面"));
    post.write("二.png", "二");
    post.settle();
    assert!(!post.has("图/二.png"));
    let state = &post.yard.bench.state;
    let gone = RepositoryDeleteRequest {
        repo_id: nested.repo_id,
        mode: RepositoryDeleteMode::RecordOnly,
        library: None,
    };
    state.delete_repository(gone).expect("forget");
    post.write("里面/别人的.png", "别人的");
    post.settle();
    assert!(post.has("图/二.png"));
    assert!(!post.has("图/里面/别人的.png"), "还带着资源库数据的跳过");
}

/// 没能移走的一直报，重开程序也一样，直到移走为止。
#[test]
fn an_original_that_cannot_go_is_reported_until_it_does() {
    let mut post = Post::new("watch-stuck", |request| request.move_original = true);
    let original = post.write("搬.png", "要搬的");
    let kept = post.yard.bench.folder.join("图/搬.png");
    post.look(0);
    let damaged = kept.clone();
    let look = Look::default();
    post.pass(2, &look, &|work| {
        work()?;
        fs::write(&damaged, "坏掉了").map_err(io_error)
    });
    let stuck = |post: &Post| {
        let problem = post.rule().problem.unwrap_or_default();
        assert!(problem.contains("原文件没能移走"), "{problem}");
        assert!(original.is_file());
    };
    stuck(&post);
    post.look(5);
    stuck(&post);
    let root = post.yard.bench.state.root_path();
    post.yard.bench.state = RepositoryState::from_root(root);
    post.settle();
    stuck(&post);
    assert_eq!(post.operations().len(), 1, "不再收一遍");
    fs::write(&kept, "要搬的").expect("mend");
    post.look(60);
    assert!(!original.exists());
    assert_eq!(post.rule().problem, None);
}

/// 收早了、后来又长大的：等久一点，换掉那件，编号和标签都在，能撤。改得面目全非的另收一份。
#[test]
fn a_file_that_goes_on_growing_takes_the_place_of_its_beginning() {
    let mut post = Post::new("watch-grown", |_| {});
    let original = post.write("片.mkv", "开头");
    post.settle();
    let id = |post: &Post| {
        let (state, repo_id) = (&post.yard.bench.state, &post.yard.bench.repo_id);
        let ids = state.asset_ids_at(repo_id, &["图/片.mkv".to_string()]);
        ids.expect("ids").remove("图/片.mkv").expect("asset")
    };
    let first = id(&post);
    fs::write(&original, "开头，后来的").expect("grow");
    post.settle();
    post.look(20);
    assert_eq!(
        post.yard.bench.files()["图/片.mkv"],
        "开头",
        "收过的等久一点"
    );
    post.look(30);
    assert_eq!(post.yard.bench.files()["图/片.mkv"], "开头，后来的");
    assert!(!post.has("图/片 (2).mkv"));
    assert_eq!(id(&post), first);
    let tags = post.yard.metadata("图/片.mkv")["tagGroups"].clone();
    assert_eq!(tags, json!(["截屏"]));
    let bench = &post.yard.bench;
    bench.assert_consistent("换掉以后");

    let last = bench.list().remove(0);
    let undone = undo_operation(&bench.state, &bench.repo_id, &last.operation_id);
    assert_eq!(undone.failures, []);
    assert_eq!(bench.files()["图/片.mkv"], "开头");
    assert_eq!(id(&post), first);
    bench.assert_consistent("撤了以后");

    // 内容不是接着原来的，另收一份，库里那份不动。
    fs::write(&original, "完全另一段内容").expect("rewrite");
    post.look(0);
    post.look(60);
    let files = post.yard.bench.files();
    assert_eq!(files["图/片.mkv"], "开头");
    assert_eq!(files["图/片 (2).mkv"], "完全另一段内容");
}

/// 放到一半断电，接着放完的也算收过：不再收一遍，用户挪走了的、撤了的也不再回来。
#[test]
fn what_is_finished_after_a_crash_counts_as_collected() {
    for (point, moved_away) in [
        ("gather-placed", false),
        ("gather-placed", true),
        ("gather-indexed", false),
        ("gather-planned", false),
    ] {
        let mut post = Post::new("watch-crash", |_| {});
        post.write("一.png", "一");
        post.write("二.png", "二");
        post.look(0);
        test_support::set_operation_crash(Some((point, 0)));
        let crashed = catch_unwind(AssertUnwindSafe(|| post.look(2)));
        test_support::set_operation_crash(None);
        assert!(crashed.is_err(), "{point}");
        if moved_away {
            let placed = post.yard.bench.folder.join("图/一.png");
            fs::rename(placed, post.yard.bench.root.join("挪走了.png")).expect("move");
        }
        post.yard.recover();
        assert_eq!(post.has("图/一.png"), !moved_away, "{point}");
        assert!(post.has("图/二.png"), "{point}");
        let before = post.operations().len();
        post.settle();
        assert_eq!(post.operations().len(), before, "{point}：又收了一遍");
        for operation in post.operations() {
            let bench = &post.yard.bench;
            undo_operation(&bench.state, &bench.repo_id, &operation.operation_id);
        }
        post.settle();
        assert!(!post.has("图/二.png"), "{point}：撤了的又回来了");
        assert!(!post.has("图/一.png"), "{point}");
    }
}

/// 换掉旧的那件时断电：要么换好了，要么两份都在，旧的不会没了。
#[test]
fn a_crash_while_replacing_loses_nothing() {
    for point in [
        "gather-planned",
        "gather-made-way",
        "gather-placed",
        "gather-indexed",
    ] {
        let mut post = Post::new("watch-replace-crash", |_| {});
        let original = post.write("片.mkv", "开头");
        post.settle();
        fs::write(&original, "开头，后来的").expect("grow");
        post.look(0);
        test_support::set_operation_crash(Some((point, 0)));
        let crashed = catch_unwind(AssertUnwindSafe(|| post.look(30)));
        test_support::set_operation_crash(None);
        assert!(crashed.is_err(), "{point}");
        post.yard.recover();
        let bench = &post.yard.bench;
        assert_eq!(bench.files()["图/片.mkv"], "开头，后来的", "{point}");
        assert!(!post.has("图/片 (2).mkv"), "{point}");
        assert!(
            !bench.in_trash("图/片.mkv").is_empty(),
            "{point}：旧的在回收站"
        );
        bench.assert_consistent(point);
    }
}

/// 放好以后断了电，用户又把它挪到库里别处：来历和标签补到那一件上，也算收过，原文件照样移走。
#[test]
fn what_was_moved_inside_the_library_after_a_crash_is_described_there() {
    let mut post = Post::new("watch-crash-moved", |request| request.move_original = true);
    let original = post.write("一.png", "一");
    post.look(0);
    test_support::set_operation_crash(Some(("gather-indexed", 0)));
    let crashed = catch_unwind(AssertUnwindSafe(|| post.look(2)));
    test_support::set_operation_crash(None);
    assert!(crashed.is_err());
    let folder = post.yard.bench.folder.clone();
    fs::rename(folder.join("图/一.png"), folder.join("别处/一.png")).expect("move");
    let (state, repo_id) = (&post.yard.bench.state, &post.yard.bench.repo_id);
    let request = SyncRequest {
        repo_id: repo_id.clone(),
    };
    state.sync_repository(request).expect("sync");
    post.yard.recover();
    assert_eq!(
        post.yard.metadata("别处/一.png")["tagGroups"],
        json!(["截屏"])
    );
    post.settle();
    assert!(!post.has("图/一.png"));
    assert!(!original.exists());
}

/// 一直往后添的：先换几次，再多就一天一次，重开程序也一样。
#[test]
fn a_file_that_never_stops_growing_is_collected_once_a_day() {
    let mut post = Post::new("watch-log", |_| {});
    let original = post.write("日志.txt", "开头");
    post.settle();
    let mut text = "开头".to_string();
    let mut grow = |post: &mut Post, wait: u64| {
        text.push_str("，又一句");
        fs::write(&original, &text).expect("grow");
        post.look(0);
        post.look(wait);
        post.yard.bench.files()["图/日志.txt"] == text
    };
    for wait in [30, 60, 120] {
        assert!(grow(&mut post, wait), "{wait}");
    }
    assert!(!grow(&mut post, 60 * 60));
    let root = post.yard.bench.state.root_path();
    post.yard.bench.state = RepositoryState::from_root(root.clone());
    assert!(!grow(&mut post, 60 * 60), "重开以后还记得");
    let registry = Connection::open(root.join(REGISTRY_FILE_NAME)).expect("registry");
    registry
        .execute("UPDATE watch_seen SET seen_at = '2020-01-01T00:00:00Z'", [])
        .expect("a day later");
    post.yard.bench.state = RepositoryState::from_root(root);
    assert!(grow(&mut post, 10 * 60));
    assert!(!post.has("图/日志 (2).txt"));
}

/// 一直被占着的越等越久，占了很久才告诉用户，放开了就收。
#[test]
fn a_busy_file_is_asked_about_less_and_less_and_then_reported() {
    let mut post = Post::new("watch-busy", |_| {});
    let original = post.write("录像.mkv", "录着");
    test_support::set_busy(Some(original.clone()));
    post.look(0);
    post.look(2);
    let mut waits = Vec::new();
    for _ in 0..7 {
        let next = post.next.expect("next") - post.at;
        waits.push(next.as_secs());
        post.look(next.as_secs());
    }
    assert_eq!(waits, [2, 4, 8, 16, 32, 60, 60]);
    assert_eq!(post.rule().problem, None);
    post.look(10 * 60);
    let problem = post.rule().problem.unwrap_or_default();
    assert!(problem.contains("一直被别的程序占着"), "{problem}");
    test_support::set_busy(None);
    post.look(60);
    assert!(post.has("图/录像.mkv"));
    assert_eq!(post.rule().problem, None);
}

/// 换成长大的那件以后，旧内容的缩略图不再用；撤回来也一样。用户自己换的留着。
#[test]
fn the_thumbnail_of_the_old_content_goes() {
    let mut post = Post::new("watch-grown-thumbnail", |_| {});
    let original = post.write("片.txt", "开头");
    post.settle();
    let set = |post: &Post, custom: bool| {
        let bench = &post.yard.bench;
        let (_, connection) = open_repository(&bench.state, &bench.repo_id).expect("open");
        let ids = bench
            .state
            .asset_ids_at(&bench.repo_id, &["图/片.txt".into()]);
        let id = ids.expect("ids").remove("图/片.txt").expect("asset");
        let drawn = "/缩略图/旧的.jpg";
        asset_store::set_asset_thumbnail(&connection, &id, Some(drawn)).expect("asset");
        upsert_entry_thumbnail_record(
            &connection,
            &test_support::library_of(&bench.state, &bench.repo_id),
            "图/片.txt",
            "file",
            drawn,
            custom,
        )
        .expect("entry");
    };
    let shown = |post: &Post| {
        let bench = &post.yard.bench;
        let (_, connection) = open_repository(&bench.state, &bench.repo_id).expect("open");
        connection
            .query_row(
                "SELECT thumbnail_path FROM assets WHERE path = '图/片.txt'",
                [],
                |row| row.get::<_, Option<String>>(0),
            )
            .expect("asset")
    };
    set(&post, false);
    fs::write(&original, "开头，后来的").expect("grow");
    post.look(0);
    post.look(30);
    assert_eq!(post.yard.bench.files()["图/片.txt"], "开头，后来的");
    assert_eq!(shown(&post), None);
    set(&post, false);
    let bench = &post.yard.bench;
    let last = bench.list().remove(0);
    undo_operation(&bench.state, &bench.repo_id, &last.operation_id);
    assert_eq!(bench.files()["图/片.txt"], "开头");
    assert_eq!(shown(&post), None);
}
