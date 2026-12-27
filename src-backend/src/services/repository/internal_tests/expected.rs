//! 照着旧清单动手：路径上已经换成别的文件时，一个也不动，并说清是哪几个。

use super::*;

struct Stale {
    state: RepositoryState,
    root: PathBuf,
    repo_root: PathBuf,
    repo_id: String,
    /// 列的时候每条路径是哪一件。
    seen: Vec<ExpectedEntry>,
}

/// 列完以后 `a.txt` 改名叫 `b.txt`，原来的 `a.txt` 换成了另一个文件；`c.txt` 没变。
fn stale(label: &str) -> Stale {
    let (state, root, repo_root, _) = create_test_state(label);
    fs::create_dir_all(repo_root.join("到这")).unwrap();
    for (name, body) in [("a.txt", "原来的"), ("c.txt", "没变")] {
        fs::write(repo_root.join(name), body).unwrap();
    }
    let repo_id = create_repository_for_path(&state, &repo_root);
    let list = state
        .list_entries(&repo_id, EntryQuery::default(), None)
        .unwrap()
        .list;
    let seen = list.rows.into_iter().map(|row| ExpectedEntry {
        path: row.path,
        asset_id: row.asset_id,
    });
    let stale = Stale {
        seen: seen.collect(),
        state,
        root,
        repo_root,
        repo_id,
    };
    let renamed = FileRenameRequest {
        repo_id: stale.repo_id.clone(),
        path: "a.txt".into(),
        new_name: "b.txt".into(),
        expected: stale.of(&["a.txt"]),
    };
    stale.state.rename_entry(renamed).unwrap();
    fs::write(stale.repo_root.join("a.txt"), "另一个").unwrap();
    let sync = SyncRequest {
        repo_id: stale.repo_id.clone(),
    };
    stale.state.sync_repository(sync).unwrap();
    stale
}

impl Stale {
    fn of(&self, paths: &[&str]) -> Vec<ExpectedEntry> {
        let found = self.seen.iter();
        found
            .filter(|entry| paths.contains(&entry.path.as_str()))
            .cloned()
            .collect()
    }

    fn files(&self) -> Vec<String> {
        let mut found = ["a.txt", "b.txt", "c.txt", "到这/a.txt", "到这/c.txt"]
            .into_iter()
            .filter(|path| self.repo_root.join(path).exists())
            .map(str::to_string)
            .collect::<Vec<_>>();
        found.sort();
        found
    }
}

#[test]
fn a_stale_path_moves_nothing() {
    let stale = stale("expected-stale");
    let state = &stale.state;
    let repo_id = stale.repo_id.clone();
    let paths = || vec!["c.txt".to_string(), "a.txt".to_string()];
    let expected = || stale.of(&["a.txt", "c.txt"]);
    let refused = |what: &str, result: Result<(), String>| {
        let error = result.expect_err(what);
        assert!(
            error.contains("a.txt") && !error.contains("c.txt"),
            "{what}：{error}"
        );
        assert_eq!(stale.files(), ["a.txt", "b.txt", "c.txt"], "{what}");
    };
    let moving = |source_paths, expected| {
        let request = FileMoveRequest {
            repo_id: repo_id.clone(),
            source_paths,
            parent_path: "到这".into(),
            expected,
        };
        state
            .move_entries_cancellable(request, &NeverCancelled)
            .map(|_| ())
    };
    refused("移动", moving(paths(), expected()));
    let request = FileCopyRequest {
        repo_id: repo_id.clone(),
        source_paths: paths(),
        parent_path: Some("到这".into()),
        mode: None,
        expected: expected(),
    };
    let copied = copy_entries(&test_support::gather_on(state), request);
    refused("复制", copied.map(|_| ()));
    let rename = |path: &str| FileRenameItem {
        path: path.into(),
        new_name: format!("新{path}"),
    };
    let request = FileBatchRenameRequest {
        repo_id: repo_id.clone(),
        items: vec![rename("c.txt"), rename("a.txt")],
        expected: expected(),
    };
    refused("批量改名", state.rename_entries(request).map(|_| ()));
    let request = FileRenameRequest {
        repo_id: repo_id.clone(),
        path: "a.txt".into(),
        new_name: "新.txt".into(),
        expected: expected(),
    };
    refused("改名", state.rename_entry(request).map(|_| ()));
    let request = PlaylistItemsByPathsAddRequest {
        repo_id: repo_id.clone(),
        playlist_id: "哪张都行".into(),
        paths: paths(),
        expected: expected(),
    };
    let added = state.add_playlist_items_by_paths(request);
    refused("加进播放集", added.map(|_| ()));
    refused("删除", state.ensure_unchanged(&repo_id, &expected()));

    // 没变的那个照常移动。
    moving(vec!["c.txt".into()], stale.of(&["c.txt"])).unwrap();
    assert_eq!(stale.files(), ["a.txt", "b.txt", "到这/c.txt"]);
    fs::remove_dir_all(&stale.root).unwrap();
}

/// 变了很多时只写出前几个和总数。
#[test]
fn a_long_refusal_names_only_the_first_few() {
    let stale = stale("expected-many");
    let gone = (0..300).map(|index| ExpectedEntry {
        path: format!("不在{index}.txt"),
        asset_id: format!("no-{index}"),
    });
    let gone = gone.collect::<Vec<_>>();
    let error = stale.state.ensure_unchanged(&stale.repo_id, &gone);
    let error = error.unwrap_err();
    assert!(
        error.contains("300 项") && error.ends_with("不在4.txt 等"),
        "{error}"
    );
    fs::remove_dir_all(&stale.root).unwrap();
}

/// 整理的预览里，变了的那个留在原处并说明。
#[test]
fn organizing_leaves_a_changed_file_alone() {
    let stale = stale("expected-organize");
    let request = OrganizePreviewRequest {
        repo_id: stale.repo_id.clone(),
        paths: vec!["a.txt".into(), "c.txt".into()],
        template: "到这/新{title}".into(),
        expected: stale.of(&["a.txt", "c.txt"]),
    };
    let items = stale.state.preview_organize(request).unwrap().items;
    assert_eq!(items[0].status, OrganizePreviewStatus::Conflict);
    assert!(items[0].reason.as_deref().unwrap().contains("已经变了"));
    assert_ne!(items[1].reason, items[0].reason);
    fs::remove_dir_all(&stale.root).unwrap();
}
