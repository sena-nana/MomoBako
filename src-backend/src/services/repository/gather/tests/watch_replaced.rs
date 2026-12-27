//! 资源库的位置上换成了别的资源库：原来那个的规则不往换上来的里收，回来以后照旧。

use super::watch::{request, Post};
use super::*;

/// 别处建好的资源库，文件夹和原来那个一样有「图」。
fn newcomer(post: &Post, id: &str) -> PathBuf {
    let folder = post.yard.bench.root.join("新来的");
    fs::create_dir_all(folder.join("图")).expect("folder");
    let backend = RepositoryBackendRecord {
        plugin_id: LOCAL_FILESYSTEM_PLUGIN_ID.to_string(),
        config: serde_json::json!({}),
    };
    let seed = RepositorySeed {
        repo_id: id,
        library_id: &LibraryId::written(id),
        name: "新来的",
        root_path: "",
        status: "ready",
    };
    let state = &post.yard.bench.state;
    initialize_repository_directory(&state.root, &folder, &seed, &backend).expect("library");
    folder
}

fn only_listed(state: &RepositoryState) -> String {
    let mut listed = state.list_repositories().expect("list");
    assert_eq!(listed.len(), 1);
    listed.remove(0).repo_id
}

#[test]
fn rules_wait_for_their_own_library() {
    for same_id in [false, true] {
        let mut post = Post::new("watch-replaced", |_| {});
        let first = post.yard.bench.repo_id.clone();
        let folder = post.yard.bench.folder.clone();
        let written = read_repository_metadata(&repository_meta_dir(&folder));
        let written = written.expect("read").expect("written").repo_id;
        let other = newcomer(&post, if same_id { written.as_str() } else { "other" });
        let aside = post.yard.bench.root.join("抽屉");
        fs::rename(&folder, &aside).expect("aside");
        fs::rename(&other, &folder).expect("newcomer");

        post.write("新.png", "新图");
        post.settle();
        assert_eq!(fs::read_dir(folder.join("图")).expect("list").count(), 0);
        let state = &post.yard.bench.state;
        let second = only_listed(state);
        assert_ne!(second, first);
        assert!(state.list_watch_rules(&second).expect("rules").is_empty());

        // 换上来的可以盯同一个文件夹，各是各的规则。
        let rule = state.save_watch_rule(WatchRuleRequest {
            repo_id: second.clone(),
            ..request(&post.yard)
        });
        let rule = rule.expect("own rule");
        state.delete_watch_rule(&rule).expect("delete");

        // 回到原处接着收，换了地方加回来的也一样。
        fs::rename(&folder, &other).expect("away");
        fs::rename(&aside, &folder).expect("back");
        post.settle();
        assert_eq!(only_listed(&post.yard.bench.state), first);
        assert!(post.has("图/新.png"));

        fs::rename(&folder, &aside).expect("aside");
        fs::rename(&other, &folder).expect("newcomer");
        assert_eq!(only_listed(&post.yard.bench.state), second);
        let path = aside.to_string_lossy().into_owned();
        let state = &post.yard.bench.state;
        let back = state.attach_repository_folder(RepositoryFolderRequest { path });
        assert_eq!(back.expect("attach").repository.repo_id, first);
        post.write("又一张.png", "又一张");
        post.settle();
        assert!(aside.join("图/又一张.png").is_file());
        assert!(!folder.join("图/又一张.png").exists());
    }
}

/// 位置上换成了没有资源库的盘：规则不往里收，什么也不写。
#[test]
fn nothing_is_collected_into_a_blank_drive() {
    let mut post = Post::new("watch-blank", |_| {});
    let folder = post.yard.bench.folder.clone();
    let aside = post.yard.bench.root.join("抽屉");
    fs::rename(&folder, &aside).expect("aside");
    fs::create_dir_all(folder.join("图")).expect("blank");
    test_support::set_test_disks(&[(&folder, "别的盘")]);
    post.write("新.png", "新图");
    post.settle();
    let inside = |folder: &Path| fs::read_dir(folder).expect("list").count();
    assert_eq!((inside(&folder), inside(&folder.join("图"))), (1, 0));

    fs::remove_dir_all(&folder).expect("unplug");
    fs::rename(&aside, &folder).expect("back");
    test_support::set_test_disks(&[]);
    // 没收成的隔一阵再试。
    post.look(300);
    post.look(303);
    assert!(post.has("图/新.png"));
}

/// 收着的时候，换上来的另起规则盯了同一个文件夹：从别处接回来的那条停用，同一个文件不收两遍。
#[test]
fn a_returning_rule_gives_way_to_the_one_in_use() {
    let mut post = Post::new("watch-gives-way", |_| {});
    let first = post.yard.bench.repo_id.clone();
    let folder = post.yard.bench.folder.clone();
    let other = newcomer(&post, "other");
    let aside = post.yard.bench.root.join("抽屉");
    fs::rename(&folder, &aside).expect("aside");
    fs::rename(&other, &folder).expect("newcomer");
    let state = &post.yard.bench.state;
    let second = only_listed(state);
    let rule = state.save_watch_rule(WatchRuleRequest {
        repo_id: second.clone(),
        ..request(&post.yard)
    });
    rule.expect("own rule");
    let path = aside.to_string_lossy().into_owned();
    let back = state.attach_repository_folder(RepositoryFolderRequest { path });
    assert_eq!(back.expect("attach").repository.repo_id, first);
    let paused = |repo_id: &str| {
        let rules = state.list_watch_rules(repo_id).expect("rules");
        assert_eq!(rules.len(), 1);
        rules[0].paused
    };
    assert_eq!([paused(&first), paused(&second)], [true, false]);
    post.write("新.png", "新图");
    post.settle();
    assert!(folder.join("图/新.png").is_file());
    assert!(!aside.join("图/新.png").exists());
}
