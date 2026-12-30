//! 正常走完的：结果、查重、重名、来历、标签、撤销。

use super::*;

#[test]
fn files_and_folders_are_collected_with_origin_and_one_undo() {
    let yard = Yard::new("gather-basic");
    let before = yard.bench.files();
    yard.file("整个/内/一.png", "一");
    let sources = vec![yard.file("新.png", "新的一张"), yard.outside_path("整个")];
    fs::write(yard.outside.join("整个/空.txt"), "").expect("empty");
    let mut request = yard.request(sources);
    request.items[0].tags = vec!["参考".into(), " ".into()];
    request.items[0]
        .metadata
        .insert("originReferrer".into(), json!("https://www.site.test/p"));
    let response = yard.run(request);
    assert_eq!(paths(&response), ["图/新.png", "图/整个"]);
    assert_eq!((response.failed.len(), response.duplicates.len()), (0, 0));
    assert!(yard.staging_is_empty());
    let metadata = yard.metadata("图/新.png");
    assert_eq!(metadata["tagGroups"], json!(["参考"]));
    assert_eq!(metadata["collectedBy"], json!("drop"));
    assert_eq!(metadata["title"], json!("新.png"), "没写过的标题先填文件名");
    assert!(yard
        .metadata("图/整个/内/一.png")
        .contains_key("collectedAt"));
    assert!(yard.bench.files().contains_key("图/整个/空.txt"));

    let listed = yard.bench.list();
    assert_eq!(listed[0].summary, "拖进来 2 项");
    assert_eq!(
        Some(&listed[0].operation_id),
        response.operation_id.as_ref()
    );
    assert_eq!(yard.bench.undo().failures, []);
    assert_eq!(yard.bench.files(), before);
    assert_eq!(yard.bench.redo().failures, []);
    assert_eq!(yard.metadata("图/新.png")["tagGroups"], json!(["参考"]));
    yard.bench.assert_consistent("重做以后");
}

#[test]
fn taken_names_get_a_number() {
    let yard = Yard::new("gather-names");
    yard.file("内/x.txt", "x");
    let response = yard.gather(vec![
        yard.file("a.png", "另一张"),
        yard.file("别的/A.PNG", "又一张"),
        yard.outside_path("内"),
    ]);
    assert_eq!(
        paths(&response),
        ["图/a (2).png", "图/A (3).PNG", "图/内 (2)"]
    );
    assert_eq!(yard.bench.files()["图/a.png"], "图/a.png", "原来的没动");
}

/// 一批还没放完，前面放好的就被用户改了：撤的时候留着它，收回别的。
#[test]
fn a_file_changed_while_the_rest_is_still_coming_survives_undo() {
    let yard = Yard::new("gather-edited");
    yard.file("夹/内/二.txt", "二");
    yard.file("夹/三.txt", "三");
    let folder = yard.bench.folder.clone();
    test_support::set_gather_placing(Some(Box::new(move |target| {
        if target.ends_with("末.txt") {
            fs::write(folder.join("图/一.txt"), "用户改过了").expect("edit");
            fs::write(folder.join("图/夹/内/二.txt"), "用户也改了").expect("edit");
        }
    })));
    yard.gather(vec![
        yard.file("一.txt", "一"),
        yard.outside_path("夹"),
        yard.file("末.txt", "末"),
    ]);
    test_support::set_gather_placing(None);
    assert_eq!(yard.bench.undo().failures.len(), 2);
    let files = yard.bench.files();
    assert_eq!(files["图/一.txt"], "用户改过了");
    assert_eq!(files["图/夹/内/二.txt"], "用户也改了");
    assert!(!files.contains_key("图/夹/三.txt") && !files.contains_key("图/末.txt"));
}

/// 名字定好以后，别的程序刚好放了同名的：换个序号，撤销时不碰它的。
#[test]
fn a_name_taken_at_the_last_moment_is_left_alone() {
    let yard = Yard::new("gather-race");
    let mut first = true;
    test_support::set_gather_placing(Some(Box::new(move |target| {
        if std::mem::take(&mut first) {
            fs::write(target, "别的程序放的").expect("rival");
        }
    })));
    let response = yard.gather(vec![yard.file("新.png", "新的一张")]);
    test_support::set_gather_placing(None);
    assert_eq!(paths(&response), ["图/新 (2).png"]);
    yard.bench.undo();
    let files = yard.bench.files();
    assert_eq!(files["图/新.png"], "别的程序放的");
    assert!(!files.contains_key("图/新 (2).png"));
}

#[test]
fn a_duplicate_only_brings_its_tags_and_origin() {
    let yard = Yard::new("gather-duplicate");
    let before = yard.bench.files();
    // 内容和库里的「别处/d.png」一样，另外两件彼此一样。
    let sources = vec![
        yard.file("旧.png", "别处/d.png"),
        yard.file("新.png", "新的一张"),
        yard.file("新的副本.png", "新的一张"),
        yard.file("空一.txt", ""),
        yard.file("空二.txt", ""),
    ];
    let mut request = yard.request(sources);
    for (at, tag, url) in [
        (0, "旧图", "https://a.test/1"),
        (2, "副本", "https://a.test/2"),
    ] {
        request.items[at].tags = vec![tag.into()];
        request.items[at]
            .metadata
            .insert("sourceUrl".into(), json!(url));
    }
    let response = yard.run(request.clone());
    assert_eq!(
        paths(&response),
        ["图/新.png", "图/空一.txt", "图/空二.txt"]
    );
    let known = |at: usize| {
        let one = &response.duplicates[at];
        (one.index, one.path.as_str(), one.merged)
    };
    assert_eq!(known(0), (0, "别处/d.png", true));
    assert_eq!(known(1), (2, "图/新.png", true));
    let old = yard.metadata("别处/d.png");
    assert_eq!(old["tagGroups"], json!(["旧图"]));
    assert_eq!(old["sourceUrl"], json!("https://a.test/1"));
    assert!(!old.contains_key("collectedBy"), "它不是这次收的");
    assert_eq!(yard.metadata("图/新.png")["tagGroups"], json!(["副本"]));
    let listed = yard.bench.list();
    assert_eq!(listed[0].summary, "拖进来 3 项");
    assert_eq!(listed[0].note.as_deref(), Some("还有 2 项库里有了"));

    // 换个网址再来一次：什么都不多，新网址排在后面。
    request.items.truncate(1);
    request.items[0]
        .metadata
        .insert("sourceUrl".into(), json!("https://b.test/"));
    let again = yard.run(request);
    assert_eq!(paths(&again), [""; 0]);
    assert_eq!(
        yard.metadata("别处/d.png")["moreSourceUrls"],
        json!(["https://b.test/"])
    );
    assert_eq!(
        yard.bench.list()[0].summary,
        "拖进来的库里都有了，标签和来历并了过去"
    );

    // 并过去的标签也跟着撤。
    yard.bench.undo();
    yard.bench.undo();
    assert_eq!(yard.bench.files(), before);
    assert_eq!(
        yard.metadata("别处/d.png")
            .get("tagGroups")
            .unwrap_or(&json!([])),
        &json!([])
    );
}

#[test]
fn a_duplicate_can_be_kept_or_take_the_place_of_the_old_one() {
    let yard = Yard::new("gather-choice");
    let source = yard.file("旧.png", "别处/d.png");
    let mut request = yard.request(vec![source]);
    request.on_duplicate = DuplicateChoice::KeepBoth;
    assert_eq!(paths(&yard.run(request.clone())), ["图/旧.png"]);
    yard.bench.undo();

    // 界面上「还是收」不用再取一遍，从库里那件复制。
    request.items[0].source = GatherSource::Library {
        path: "别处/d.png".into(),
    };
    request.items[0].name = Some("旧.png".into());
    assert_eq!(paths(&yard.run(request.clone())), ["图/旧.png"]);
    assert_eq!(yard.bench.files()["别处/d.png"], "别处/d.png");
    yard.bench.undo();

    let before = yard.bench.files();
    let id = yard.bench.id("别处/d.png").to_string();
    request.on_duplicate = DuplicateChoice::Replace;
    for source in [
        GatherSource::Library {
            path: "别处/d.png".into(),
        },
        yard.outside_path("旧.png"),
    ] {
        request.items[0].source = source;
        let replaced = yard.run(request.clone()).duplicates.remove(0);
        assert!(replaced.replaced);
        assert_eq!(
            (replaced.path.as_str(), replaced.asset_id.as_ref()),
            ("图/旧.png", Some(&id))
        );
        yard.bench.assert_consistent("换掉旧的");
        assert_eq!(yard.bench.undo().failures, []);
        assert_eq!(yard.bench.files(), before);
    }
}

/// 从自己这里拖出去又拖回来，或者在对话框里选了库里的文件：不多出一份。
#[test]
fn what_is_already_in_the_library_is_recognised() {
    let yard = Yard::new("gather-own");
    let before = yard.bench.files();
    let inside = |path: &str| GatherSource::Path {
        path: yard.bench.folder.join(path).to_string_lossy().to_string(),
    };
    let response = yard.gather(vec![inside("别处/d.png"), inside("图/内"), inside("")]);
    assert_eq!(response.collected, []);
    assert_eq!(response.duplicates.len(), 2);
    assert_eq!(response.failed.len(), 1, "资源库自己不能收进自己");
    assert_eq!(response.operation_id, None);
    assert_eq!(yard.bench.files(), before);
}

#[test]
fn a_folder_is_a_duplicate_only_when_everything_matches() {
    let yard = Yard::new("gather-folder");
    let folder = |yard: &Yard| {
        yard.file("一套/一.png", "一");
        yard.file("一套/深/二.png", "二");
        yard.outside_path("一套")
    };
    assert_eq!(paths(&yard.gather(vec![folder(&yard)])), ["图/一套"]);
    let again = yard.gather(vec![folder(&yard)]);
    assert_eq!(again.duplicates[0].path, "图/一套");
    assert!(again.duplicates[0].is_folder);
    yard.file("一套/三.png", "三");
    assert_eq!(paths(&yard.gather(vec![folder(&yard)])), ["图/一套 (2)"]);
}

#[test]
fn folder_tags_follow_the_folder() {
    let yard = Yard::new("gather-rules");
    let set = |path: &str, tags: &[&str]| {
        let request = FolderTagsRequest {
            repo_id: yard.bench.repo_id.clone(),
            path: path.into(),
            tags: tags.iter().map(|tag| tag.to_string()).collect(),
        };
        yard.bench.state.set_folder_tags(request).expect("rule")
    };
    assert_eq!(set("图", &["图片", " 图片", ""]), ["图片"]);
    set("", &["全部"]);
    set("图/内", &["里面"]);
    yard.bench.rename("图", "画").expect("rename");
    let mut request = yard.request(vec![yard.file("新.png", "新的一张")]);
    request.parent_path = Some("画/内".into());
    request.items[0].tags = vec!["全部".into()];
    yard.run(request.clone());
    assert_eq!(
        yard.metadata("画/内/新.png")["tagGroups"],
        json!(["全部", "图片", "里面"])
    );
    // 并过的旧名字，规则里写着的、别的程序带来的都换成现在的。
    let (_, connection) =
        open_repository(&yard.bench.state, &yard.bench.repo_id).expect("repository");
    connection
        .execute(
            "INSERT INTO tag_info (repo_id, normalized, name, merged_into, updated_at)
             SELECT repo_id, '图片', '图片', '画作', '' FROM repositories",
            [],
        )
        .expect("pointer");
    let mut request = yard.request(vec![yard.file("又一张.png", "又一张")]);
    request.parent_path = Some("画".into());
    request.items[0].tags = vec!["图片".into(), "画作".into(), "乙".into()];
    yard.run(request);
    assert_eq!(
        yard.metadata("画/又一张.png")["tagGroups"],
        json!(["画作", "乙", "全部"])
    );
    let read = |path: &str| yard.bench.state.folder_tags(&yard.bench.repo_id, path);
    assert_eq!(read("画").expect("rule"), ["图片"]);
    assert_eq!(read("别处").expect("rule"), [""; 0]);
    set("画", &[]);
    assert_eq!(read("画").expect("rule"), [""; 0]);
}

/// 取的时候算过的哈希直接用，拿着写锁时一个文件也不从头读。
#[test]
fn nothing_is_hashed_again_under_the_write_lock() {
    let yard = Yard::new("gather-hash-once");
    yard.file("整个/内/二.png", "二");
    let request = yard.request(vec![yard.file("一.png", "一"), yard.outside_path("整个")]);
    let response = Gather {
        locked: &|work| test_support::locked_without_hashing(work),
        ..test_support::gather_on(&yard.bench.state)
    }
    .run(request)
    .expect("gather");
    assert_eq!(response.collected.len(), 2);
    yard.bench.assert_consistent("哈希是取的时候算的");
    // 索引里的哈希是对的，查重认得出来。
    let again = yard.gather(vec![yard.outside_path("一.png"), yard.outside_path("整个")]);
    assert_eq!((again.collected.len(), again.duplicates.len()), (0, 2));
}

/// 文件夹没有放标签和来历的地方，有要并的就说没有并。
#[test]
fn a_duplicate_folder_says_that_nothing_was_merged() {
    let yard = Yard::new("gather-folder-unmerged");
    yard.file("整个/一.png", "一");
    yard.gather(vec![yard.outside_path("整个")]);
    let mut request = yard.request(vec![yard.outside_path("整个")]);
    let plain = yard.run(request.clone()).duplicates.remove(0);
    assert!(plain.is_folder && !plain.merged && !plain.unmerged);
    request.items[0].tags = vec!["参考".into()];
    let tagged = yard.run(request).duplicates.remove(0);
    assert!(!tagged.merged && tagged.unmerged);
}
