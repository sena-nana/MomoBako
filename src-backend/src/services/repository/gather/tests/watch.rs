//! 盯着库外文件夹：写完才收、重启补收、不重复、两个进程、移走原文件。

use super::*;

/// 一条规则和一只可以拨的表。
struct Post {
    yard: Yard,
    rule: String,
    at: Instant,
}

impl Post {
    fn new(name: &str, change: impl FnOnce(&mut WatchRuleRequest)) -> Self {
        let yard = Yard::new(name);
        let mut request = request(&yard);
        change(&mut request);
        let rule = yard.bench.state.save_watch_rule(request).expect("rule");
        Self {
            yard,
            rule,
            at: Instant::now(),
        }
    }

    fn write(&self, name: &str, content: &str) -> PathBuf {
        self.yard.file(name, content);
        self.yard.outside.join(name)
    }

    /// 过这么多秒再看一遍。
    fn look(&mut self, seconds: u64) {
        let state = &self.yard.bench.state;
        self.at += Duration::from_secs(seconds);
        let passed = state.watching.pass(state, &|work| work(), self.at);
        passed.expect("pass");
    }

    /// 看两遍，中间隔两秒：写完了的都会收进来。
    fn settle(&mut self) {
        self.look(0);
        self.look(2);
    }

    fn rule(&self) -> WatchRule {
        let (state, repo_id) = (&self.yard.bench.state, &self.yard.bench.repo_id);
        let mut rules = state.list_watch_rules(repo_id).expect("rules");
        assert_eq!(rules.len(), 1);
        rules.remove(0)
    }

    fn has(&self, path: &str) -> bool {
        self.yard.bench.folder.join(path).is_file()
    }

    fn operations(&self) -> Vec<OperationSummary> {
        let (state, repo_id) = (&self.yard.bench.state, &self.yard.bench.repo_id);
        state.list_operations(repo_id).expect("operations")
    }
}

fn request(yard: &Yard) -> WatchRuleRequest {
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
    };
    post.settle();
    assert!(!post.has("图/早就有.png"));

    // 程序没开的时候落下的。
    post.write("里面/落下的.png", "新");
    for passing in [".隐藏.png", "下到一半.png.crdownload", "~$表.xlsx", "x.tmp"] {
        post.write(passing, passing);
    }
    let root = post.yard.bench.state.root_path();
    post.yard.bench.state = RepositoryState::from_root(root);
    post.yard.bench.state.ensure_initialized().expect("reopen");
    post.settle();
    assert!(post.has("图/里面/落下的.png"), "下级文件夹照样子收");
    assert_eq!(post.rule().collected_today, 1);
    assert!(!post.has("图/早就有.png"));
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
        other
            .watching
            .pass(&other, &|work| work(), at)
            .expect("pass");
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
    let stamp = operation::file_stamp(&original).expect("stamp");
    fs::write(&kept, "坏掉了").expect("damage");
    let error = take_away(&original, &stamp, &kept).expect_err("differs");
    assert!(error.contains("对不上"), "{error}");
    fs::write(&kept, "要搬的").expect("mend");
    let error = take_away(&original, &(1, stamp.1), &kept).expect_err("changed");
    assert!(error.contains("又变了"), "{error}");
    assert!(original.is_file());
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
