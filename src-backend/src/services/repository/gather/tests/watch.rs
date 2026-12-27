//! 盯着库外文件夹：写完才收、重启补收、不重复、两个进程、只看动过的地方。出岔子的在 `watch_trouble`。

use super::*;

/// 一条规则和一只可以拨的表。
pub(super) struct Post {
    pub(super) yard: Yard,
    pub(super) rule: String,
    pub(super) at: Instant,
    /// 上一轮说最晚什么时候再看。
    pub(super) next: Option<Instant>,
}

impl Post {
    pub(super) fn new(name: &str, change: impl FnOnce(&mut WatchRuleRequest)) -> Self {
        let yard = Yard::new(name);
        let mut request = request(&yard);
        change(&mut request);
        let rule = yard.bench.state.save_watch_rule(request).expect("rule");
        Self {
            yard,
            rule,
            at: Instant::now(),
            next: None,
        }
    }

    pub(super) fn write(&self, name: &str, content: &str) -> PathBuf {
        self.yard.file(name, content);
        self.yard.outside.join(name)
    }

    /// 过这么多秒再看一遍。
    pub(super) fn look(&mut self, seconds: u64) {
        let look = Look {
            everything: true,
            ..Look::default()
        };
        self.pass(seconds, &look, &|work| work());
    }

    /// 过这么多秒，系统说这几处动过。
    pub(super) fn hear(&mut self, seconds: u64, paths: &[&Path]) {
        let look = Look {
            paths: paths.iter().map(|path| path.to_path_buf()).collect(),
            heard: [self.yard.outside.clone()].into(),
            ..Look::default()
        };
        self.pass(seconds, &look, &|work| work());
    }

    pub(super) fn pass(&mut self, seconds: u64, look: &Look, locked: Locked<'_>) {
        let state = &self.yard.bench.state;
        self.at += Duration::from_secs(seconds);
        let passed = state.watching.pass(state, locked, self.at, look);
        self.next = passed.expect("pass").next;
    }

    /// 看两遍，中间隔两秒：写完了的都会收进来。
    pub(super) fn settle(&mut self) {
        self.look(0);
        self.look(2);
    }

    pub(super) fn rule(&self) -> WatchRule {
        let (state, repo_id) = (&self.yard.bench.state, &self.yard.bench.repo_id);
        let mut rules = state.list_watch_rules(repo_id).expect("rules");
        assert_eq!(rules.len(), 1);
        rules.remove(0)
    }

    pub(super) fn has(&self, path: &str) -> bool {
        self.yard.bench.folder.join(path).is_file()
    }

    pub(super) fn operations(&self) -> Vec<OperationSummary> {
        let (state, repo_id) = (&self.yard.bench.state, &self.yard.bench.repo_id);
        state.list_operations(repo_id).expect("operations")
    }
}

pub(super) fn request(yard: &Yard) -> WatchRuleRequest {
    WatchRuleRequest {
        repo_id: yard.bench.repo_id.clone(),
        parent_path: "图".to_string(),
        source_path: yard.outside.to_string_lossy().into_owned(),
        tags: vec!["截屏".to_string()],
        ..WatchRuleRequest::default()
    }
}

#[test]
fn a_finished_file_comes_in_once_with_the_tags_and_can_be_undone() {
    let mut post = Post::new("watch-once", |_| {});
    let original = post.write("新.png", "写了一半");
    post.look(0);
    post.look(1);
    fs::write(&original, "写完了，更长").expect("more");
    post.look(1);
    assert!(!post.has("图/新.png"), "还在变，不收");
    post.look(1);
    assert!(!post.has("图/新.png"), "变完还不到两秒");
    post.look(1);
    assert!(post.has("图/新.png"));
    assert!(original.is_file(), "原文件留着");
    let metadata = post.yard.metadata("图/新.png");
    assert_eq!(metadata["collectedBy"], json!("watch"));
    let tags = metadata_tags_from_tag_groups(metadata.get("tagGroups"));
    assert_eq!(tags, ["截屏"]);
    assert_eq!(post.rule().collected_today, 1);

    post.settle();
    assert_eq!(post.operations().len(), 1, "没有新的就什么都不做");
    let operation = post.operations().remove(0);
    assert!(
        operation.summary.contains("自动收进来"),
        "{}",
        operation.summary
    );

    let bench = &post.yard.bench;
    undo_operation(&bench.state, &bench.repo_id, &operation.operation_id);
    post.settle();
    assert!(!post.has("图/新.png"), "撤销了的不再收一遍");
}

#[test]
fn what_was_there_before_the_rule_stays_out_and_what_came_while_closed_comes_in() {
    let yard = Yard::new("watch-restart");
    yard.file("早就有.png", "旧");
    let rule = yard.bench.state.save_watch_rule(request(&yard));
    let mut post = Post {
        rule: rule.expect("rule"),
        yard,
        at: Instant::now(),
        next: None,
    };
    post.settle();
    assert!(!post.has("图/早就有.png"));

    // 程序没开的时候落下的。
    post.write("里面/落下的.png", "新");
    for passing in [
        ".隐藏.png",
        "下到一半.png.crdownload",
        "~$表.xlsx",
        "x.tmp",
        "片.mkv",
        "片.mkv.!qB",
    ] {
        post.write(passing, passing);
    }
    let root = post.yard.bench.state.root_path();
    post.yard.bench.state = RepositoryState::from_root(root);
    post.yard.bench.state.ensure_initialized().expect("reopen");
    post.settle();
    assert!(post.has("图/里面/落下的.png"), "下级文件夹照样子收");
    assert_eq!(post.rule().collected_today, 1);
    assert!(!post.has("图/早就有.png"));

    // 下载完了，尾巴没了才收。
    fs::remove_file(post.yard.outside.join("片.mkv.!qB")).expect("done");
    post.settle();
    assert!(post.has("图/片.mkv"));
}

#[test]
fn only_the_process_with_the_lock_collects() {
    let mut post = Post::new("watch-two", |_| {});
    post.look(0);
    let mut other = RepositoryState::from_root(post.yard.bench.state.root_path());
    other.ensure_initialized().expect("second");
    post.write("新.png", "新");
    for seconds in [0, 3, 6] {
        let at = post.at + Duration::from_secs(seconds);
        let look = Look {
            everything: true,
            ..Look::default()
        };
        let passed = other.watching.pass(&other, &|work| work(), at, &look);
        passed.expect("pass");
    }
    assert!(!post.has("图/新.png"), "没拿到锁的不收");
    let rules = other.list_watch_rules(&post.yard.bench.repo_id);
    assert!(rules.expect("rules")[0].other_process);

    // 拿着锁的退出以后，另一个接手。
    std::mem::swap(&mut post.yard.bench.state, &mut other);
    drop(other);
    post.at += Duration::from_secs(10);
    post.settle();
    assert!(post.has("图/新.png"));
    assert!(!post.rule().other_process);
}

#[test]
fn a_failed_file_is_tried_again_later() {
    let mut post = Post::new("watch-retry", |_| {});
    post.write("新.png", "新");
    test_support::set_gather_space(Some(1));
    post.settle();
    test_support::set_gather_space(None);
    assert!(!post.has("图/新.png"));
    assert!(post.rule().problem.is_some());
    post.look(5);
    assert!(!post.has("图/新.png"), "歇一会儿再试");
    post.look(60);
    assert!(post.has("图/新.png"));
    assert_eq!(post.rule().problem, None);
}

#[test]
fn a_rule_follows_its_folder_and_refuses_overlaps() {
    let mut post = Post::new("watch-rules", |_| {});
    let state = &post.yard.bench.state;
    let refuse = |change: &dyn Fn(&mut WatchRuleRequest)| {
        let mut request = request(&post.yard);
        change(&mut request);
        state.save_watch_rule(request).expect_err("refused")
    };
    let inside = post.yard.outside.join("里面");
    fs::create_dir_all(&inside).expect("inside");
    assert!(refuse(&|_| {}).contains("已经有一条规则"));
    assert!(
        refuse(&|request| request.source_path = inside.to_string_lossy().into()).contains("里面")
    );
    let library = post
        .yard
        .bench
        .folder
        .join("图")
        .to_string_lossy()
        .to_string();
    assert!(refuse(&|request| request.source_path = library.clone()).contains("资源库"));
    assert!(refuse(&|request| request.source_path = "没有这个".into()).contains("找不到"));

    // 停下时落下的，接着盯以后补上。
    let paused = |paused: bool| WatchRuleRequest {
        rule_id: Some(post.rule.clone()),
        paused,
        ..request(&post.yard)
    };
    state.save_watch_rule(paused(true)).expect("pause");
    post.yard.file("停着时.png", "一");
    let resume = paused(false);
    post.settle();
    assert!(!post.has("图/停着时.png"));
    post.yard
        .bench
        .state
        .save_watch_rule(resume)
        .expect("resume");
    post.settle();
    assert!(post.has("图/停着时.png"));

    // 文件夹改了名还是收进它。
    let bench = &post.yard.bench;
    let renamed = FileRenameRequest {
        repo_id: bench.repo_id.clone(),
        path: "图".to_string(),
        new_name: "新图".to_string(),
        expected: Vec::new(),
    };
    bench.state.rename_entry(renamed).expect("rename");
    post.write("再来.png", "二");
    post.settle();
    assert!(post.has("新图/再来.png"));
    assert_eq!(post.rule().parent_path, "新图");

    let state = &post.yard.bench.state;
    state.delete_watch_rule(&post.rule).expect("delete");
    let left = state.list_watch_rules(&post.yard.bench.repo_id);
    assert!(left.expect("rules").is_empty());
}

/// 平时只看通知提到的地方，别处动了也不知道；隔一阵整个看一遍时才补上。
#[test]
fn only_the_places_that_changed_are_looked_at() {
    let mut post = Post::new("watch-hear", |_| {});
    post.hear(0, &[]);
    let one = post.write("一.png", "一");
    post.write("二.png", "二");
    let folder = post.write("夹/三.png", "三");
    let folder = folder.parent().expect("folder").to_path_buf();
    let elsewhere = post.yard.bench.root.join("别处.png");
    post.hear(0, &[&one, &folder, &elsewhere]);
    post.hear(2, &[]);
    assert!(post.has("图/一.png") && post.has("图/夹/三.png"));
    assert!(!post.has("图/二.png"), "没有提到它");
    // 通知来了，可是到时候又变了：重新等。
    fs::write(post.yard.outside.join("四.png"), "写了一半").expect("half");
    let four = post.yard.outside.join("四.png");
    post.hear(0, &[&four]);
    fs::write(&four, "写完了，更长").expect("more");
    post.hear(2, &[]);
    assert!(!post.has("图/四.png"));
    post.hear(2, &[]);
    assert!(post.has("图/四.png"));
    // 从上次看完算起，留一点余地。
    post.hear(10 * 60 + 5, &[]);
    post.hear(2, &[]);
    assert!(post.has("图/二.png"));
}

/// 真的后台线程：听到通知就收；停下以后线程已经走完，不再碰任何东西。
#[test]
fn the_worker_collects_until_it_is_stopped() {
    let mut yard = Yard::new("watch-worker");
    let root = yard.bench.state.root_path();
    let state = std::mem::replace(&mut yard.bench.state, RepositoryState::from_root(root));
    let state = Arc::new(state);
    state.save_watch_rule(request(&yard)).expect("rule");
    start_watching(&state, Arc::new(Mutex::new(()))).expect("worker");
    // 第一遍看过、开始听通知以后再放，免得测的是第一遍。
    thread::sleep(Duration::from_millis(500));
    yard.file("新.png", "新");
    let collected = yard.bench.folder.join("图/新.png");
    let started = Instant::now();
    while !collected.is_file() && started.elapsed() < Duration::from_secs(20) {
        thread::sleep(Duration::from_millis(50));
    }
    assert!(collected.is_file());
    state.stop_watching();
    yard.file("停了以后.png", "停");
    thread::sleep(Duration::from_millis(2600));
    assert!(!yard.bench.folder.join("图/停了以后.png").exists());
    assert_eq!(Arc::strong_count(&state), 1);
}
