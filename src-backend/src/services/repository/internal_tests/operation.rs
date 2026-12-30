//! 操作记录的测试：各类事都能撤销和重做，中间一件单独撤，变过的不动，窗口之间互不相干，太旧的清掉。

use super::grouping::{library, open};
use super::*;
use serde_json::json;
use std::collections::BTreeSet;
use std::time::Instant;

pub(in super::super) fn apply(
    state: &RepositoryState,
    repo_id: &str,
    action: OperationAction,
    operation_id: Option<&str>,
) -> Result<OperationOutcome, String> {
    state.apply_operation(
        OperationRequest {
            repo_id: repo_id.to_string(),
            action,
            operation_id: operation_id.map(str::to_string),
        },
        &Alone,
        &NeverCancelled,
        &mut |_| Ok(()),
    )
}

/// Ctrl+Z。
pub(in super::super) fn undo(state: &RepositoryState, repo_id: &str) -> OperationOutcome {
    apply(state, repo_id, OperationAction::Undo, None).expect("undo")
}

/// Ctrl+Y。
pub(in super::super) fn redo(state: &RepositoryState, repo_id: &str) -> OperationOutcome {
    apply(state, repo_id, OperationAction::Redo, None).expect("redo")
}

/// 在列表里撤销一件。
pub(in super::super) fn undo_operation(
    state: &RepositoryState,
    repo_id: &str,
    operation_id: &str,
) -> OperationOutcome {
    apply(state, repo_id, OperationAction::Undo, Some(operation_id)).expect("undo")
}

/// 一个装着几个文件的资源库，测完自己删掉。文件内容就是它最初的路径。
pub(in super::super) struct Bench {
    pub(in super::super) state: RepositoryState,
    pub(in super::super) root: PathBuf,
    pub(in super::super) folder: PathBuf,
    pub(in super::super) repo_id: String,
    ids: BTreeMap<String, String>,
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Bench {
    pub(in super::super) fn new(name: &str) -> Self {
        let files = ["图/a.png", "图/b.png", "图/内/c.png", "别处/d.png"];
        let files = files.map(|path| (path, json!({"title": path})));
        let (state, root, repo_id, ids) = library(name, &files);
        let folder = PathBuf::from(
            &state
                .load_repository_record(&repo_id)
                .expect("record")
                .summary
                .path,
        );
        Self {
            state,
            root,
            folder,
            repo_id,
            ids,
        }
    }

    pub(in super::super) fn id(&self, path: &str) -> &str {
        &self.ids[path]
    }

    /// 磁盘上的全部文件和内容，文件夹以 `/` 结尾。
    pub(in super::super) fn files(&self) -> BTreeMap<String, String> {
        fn walk(root: &Path, folder: &Path, found: &mut BTreeMap<String, String>) {
            for entry in fs::read_dir(folder).expect("folder").flatten() {
                let path = entry.path();
                let relative = path.strip_prefix(root).expect("inside");
                let relative = relative.to_string_lossy().replace('\\', "/");
                if relative.starts_with(".momo") {
                    continue;
                }
                if path.is_dir() {
                    found.insert(format!("{relative}/"), String::new());
                    walk(root, &path, found);
                } else {
                    found.insert(relative, fs::read_to_string(&path).expect("content"));
                }
            }
        }
        let mut found = BTreeMap::new();
        walk(&self.folder, &self.folder, &mut found);
        found
    }

    /// 最初那几个素材还是原来的编号和标题，在库里的位置和磁盘上一样。
    pub(in super::super) fn assert_consistent(&self, case: &str) {
        let synced = self
            .state
            .sync_repository(SyncRequest {
                repo_id: self.repo_id.clone(),
            })
            .expect("sync");
        assert_eq!(
            (synced.created_assets, synced.deleted_assets),
            (0, 0),
            "{case}：索引和磁盘对不上"
        );
        let files = self.files();
        let connection = open(&self.state, &self.repo_id);
        for (original, asset_id) in &self.ids {
            let (path, status): (String, String) = connection
                .query_row(
                    "SELECT path, status FROM assets WHERE asset_id = ?1",
                    [asset_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap_or_else(|_| panic!("{case}：{original} 的素材没了"));
            if status == "deleted" {
                assert!(!files.values().any(|content| content == original), "{case}");
                continue;
            }
            assert_eq!(files.get(&path), Some(original), "{case}：记在 {path}");
            let title = &metadata_for_asset_path(&self.state, &self.repo_id, &path)["title"];
            assert_eq!(title, &json!(original), "{case}");
        }
    }

    pub(in super::super) fn list(&self) -> Vec<OperationSummary> {
        self.state.list_operations(&self.repo_id).expect("list")
    }

    pub(in super::super) fn undo(&self) -> OperationOutcome {
        undo(&self.state, &self.repo_id)
    }

    pub(in super::super) fn redo(&self) -> OperationOutcome {
        redo(&self.state, &self.repo_id)
    }

    pub(in super::super) fn relocate(&self, paths: &[&str], parent: &str) -> Result<(), String> {
        let request = FileMoveRequest {
            repo_id: self.repo_id.clone(),
            source_paths: paths.iter().map(|path| path.to_string()).collect(),
            parent_path: parent.to_string(),
            expected: Vec::new(),
        };
        let moved = self
            .state
            .move_entries_cancellable(request, &NeverCancelled);
        moved.map(|_| ())
    }

    pub(in super::super) fn rename(&self, path: &str, name: &str) -> Result<(), String> {
        let request = FileRenameRequest {
            repo_id: self.repo_id.clone(),
            path: path.to_string(),
            new_name: name.to_string(),
            expected: Vec::new(),
        };
        self.state.rename_entry(request).map(|_| ())
    }

    pub(in super::super) fn delete(
        &self,
        paths: &[&str],
        mode: Option<&str>,
    ) -> Result<(), String> {
        let paths = paths
            .iter()
            .map(|path| path.to_string())
            .collect::<Vec<_>>();
        self.state
            .delete_entries(&self.repo_id, &paths, mode, &NeverCancelled)
            .map(|_| ())
    }

    pub(in super::super) fn trash(&self, action: &str, path: Option<&str>) -> Result<(), String> {
        let request = TrashMutationRequest {
            repo_id: self.repo_id.clone(),
            action: action.to_string(),
            path: path.map(str::to_string),
        };
        self.state.mutate_trash(request).map(|_| ())
    }

    pub(in super::super) fn copy(&self, paths: &[&str], parent: &str) {
        let request = FileCopyRequest {
            repo_id: self.repo_id.clone(),
            source_paths: paths.iter().map(|path| path.to_string()).collect(),
            parent_path: Some(parent.to_string()),
            mode: Some("copy".to_string()),
            expected: Vec::new(),
        };
        copy_entries(&test_support::gather_on(&self.state), request).expect("copy");
    }

    /// 从 `original` 删掉的东西在回收站里的哪儿，最近删的那个。
    pub(in super::super) fn in_trash(&self, original: &str) -> String {
        trash_path_of(&self.folder, original)
    }

    /// 从资源库外面收进来：两个文件和一个装着文件的文件夹。
    pub(in super::super) fn import(&self, parent: &str) {
        let outside = self.root.join("外面");
        fs::create_dir_all(outside.join("整个")).expect("folder");
        for name in ["新一.png", "新二.png", "整个/新三.png"] {
            fs::write(outside.join(name), name).expect("file");
        }
        let items = ["新一.png", "新二.png", "整个"].map(|name| GatherItem {
            source: GatherSource::Path {
                path: outside.join(name).to_string_lossy().to_string(),
            },
            name: None,
            metadata: BTreeMap::new(),
            tags: Vec::new(),
        });
        let request = GatherRequest {
            repo_id: self.repo_id.clone(),
            parent_path: Some(parent.to_string()),
            method: GatherMethod::Picker,
            on_duplicate: DuplicateChoice::Merge,
            items: items.to_vec(),
        };
        let gathered = test_support::gather_on(&self.state).run(request);
        assert_eq!(gathered.expect("import").failed, []);
    }

    fn rating(&self, path: &str) -> serde_json::Value {
        let metadata = metadata_for_asset_path(&self.state, &self.repo_id, path);
        metadata.get("rating").cloned().unwrap_or(json!(0))
    }

    fn edit(&self, original: &str, key: &str, value: serde_json::Value) {
        super::revision::edit(&self.state, &self.repo_id, self.id(original), key, value);
    }
}

type Act = fn(&Bench);

/// 每一类动文件的事，和它在列表里怎么说。
pub(in super::super) const ACTS: &[(&str, Act)] = &[
    ("把 2 项移到「别处」", |bench| {
        bench
            .relocate(&["图/a.png", "图/b.png"], "别处")
            .expect("move");
    }),
    ("把「内」移到资源库最外层", |bench| {
        bench.relocate(&["图/内"], "").expect("move folder");
    }),
    ("改了「改名.png」的名字", |bench| {
        bench.rename("图/a.png", "改名.png").expect("rename");
    }),
    ("改了「图片」的名字", |bench| {
        bench.rename("图", "图片").expect("rename folder");
    }),
    ("删了 2 项到回收站", |bench| {
        bench.delete(&["图/a.png", "图/内"], None).expect("delete");
    }),
    ("去掉了文件夹「内」", |bench| {
        bench
            .delete(&["图/内"], Some("moveToParent"))
            .expect("flatten");
    }),
    ("把 2 项复制到「别处」", |bench| {
        bench.copy(&["图/a.png", "图/内"], "别处");
    }),
    ("收进来 3 项", |bench| bench.import("别处")),
    ("新建了文件夹「空的」", |bench| {
        let request = FileCreateRequest {
            repo_id: bench.repo_id.clone(),
            parent_path: Some("图".to_string()),
            name: "空的".to_string(),
        };
        bench.state.create_directory(request).expect("create");
    }),
    ("新建了文件「空.txt」", |bench| {
        let request = FileCreateRequest {
            repo_id: bench.repo_id.clone(),
            parent_path: Some("图".to_string()),
            name: "空.txt".to_string(),
        };
        bench.state.create_file(request).expect("create");
    }),
];

/// 撤销回到做之前，重做回到做之后，再撤一次还能回来；素材编号和元数据一直跟着。
#[test]
fn every_kind_of_file_change_goes_back_and_forth() {
    for (summary, act) in ACTS {
        let bench = Bench::new("operation-kinds");
        let before = bench.files();
        act(&bench);
        let after = bench.files();
        assert_ne!(before, after, "{summary}");
        bench.assert_consistent(summary);
        let listed = bench.list();
        assert_eq!(listed.len(), 1, "{summary}：一件事只记一次");
        assert_eq!(&listed[0].summary, summary);
        assert!(listed[0].own && listed[0].can_undo && !listed[0].samples.is_empty());
        for round in ["第一遍", "第二遍"] {
            let case = format!("{summary} {round}");
            let undone = bench.undo();
            assert_eq!(undone.failures, [], "{case}");
            assert!(undone.files_changed && undone.changed > 0, "{case}");
            assert_eq!(bench.files(), before, "{case}");
            bench.assert_consistent(&case);
            assert!(bench.list().is_empty(), "{case}：撤完的不列");
            let redone = bench.redo();
            assert_eq!(redone.failures, [], "{case}");
            assert_eq!(bench.files(), after, "{case}");
            bench.assert_consistent(&case);
        }
        assert!(bench.redo().operation.is_none());
    }
}

/// 从回收站放回也是一件事；已经有同名文件夹时合并进去。
#[test]
fn restoring_from_the_trash_can_be_undone() {
    let bench = Bench::new("operation-restore");
    let before = bench.files();
    bench.delete(&["图"], None).expect("delete");
    let deleted = bench.files();
    fs::create_dir_all(bench.folder.join("图/内")).expect("folder");
    bench.trash("restoreAll", None).expect("restore");
    assert_eq!(bench.files(), before);
    bench.assert_consistent("放回");
    assert_eq!(bench.list()[0].summary, "从回收站放回 3 项");
    assert_eq!(bench.undo().failures, []);
    bench.assert_consistent("撤销放回");
    let left = bench.files();
    assert!(left
        .keys()
        .all(|path| path.ends_with('/') || deleted.contains_key(path)));
    assert_eq!(bench.redo().failures, []);
    assert_eq!(bench.files(), before);
    bench.assert_consistent("重做放回");
}

/// 单独撤中间一件：后面做的留着，只退自己动过的字段。
#[test]
fn an_earlier_operation_goes_back_on_its_own() {
    let bench = Bench::new("operation-middle");
    bench.edit("图/a.png", "rating", json!(4));
    bench.edit("图/a.png", "comment", json!("后来写的"));
    bench.rename("图/a.png", "新名.png").expect("rename");
    let listed = bench.list();
    let rated = &listed[2];
    assert_eq!(rated.summary, "改了「图/a.png」的评分");
    let undone = undo_operation(&bench.state, &bench.repo_id, &rated.operation_id);
    assert_eq!((undone.changed, undone.failures.len()), (1, 0));
    assert_eq!(undone.asset_ids, [bench.id("图/a.png")]);
    assert_eq!(bench.rating("图/新名.png"), json!(0));
    let metadata = metadata_for_asset_path(&bench.state, &bench.repo_id, "图/新名.png");
    assert_eq!(metadata["comment"], json!("后来写的"));
    assert!(bench.files().contains_key("图/新名.png"));
    assert_eq!(bench.list().len(), 2);
}

/// 后来又变过的不动，逐件说明；没变的照退，问题解决以后还能再撤。
#[test]
fn what_changed_since_is_left_alone_and_reported() {
    let bench = Bench::new("operation-changed");
    bench
        .relocate(&["图/a.png", "图/b.png"], "别处")
        .expect("move");
    let moved = bench.list()[0].operation_id.clone();
    bench.rename("别处/a.png", "又改了.png").expect("rename");
    fs::write(bench.folder.join("图/b.png"), "别人的").expect("taken");
    let undone = undo_operation(&bench.state, &bench.repo_id, &moved);
    let failures = undone
        .failures
        .iter()
        .map(|failure| failure.path.as_str())
        .collect::<BTreeSet<_>>();
    assert_eq!(failures, BTreeSet::from(["别处/a.png", "别处/b.png"]));
    assert_eq!(undone.changed, 0);
    let files = bench.files();
    assert_eq!(files["别处/又改了.png"], "图/a.png");
    assert_eq!(files["图/b.png"], "别人的");
    let listed = bench.list();
    let left = listed
        .iter()
        .find(|item| item.operation_id == moved)
        .expect("没退成的还在");
    assert!(
        left.can_undo
            && left
                .note
                .as_deref()
                .is_some_and(|note| note.contains("没有退回"))
    );

    fs::remove_file(bench.folder.join("图/b.png")).expect("让位");
    let undone = undo_operation(&bench.state, &bench.repo_id, &moved);
    assert_eq!((undone.changed, undone.failures.len()), (1, 1));
    assert_eq!(bench.files()["图/b.png"], "图/b.png");
}

/// 收进来以后内容改过的，撤销时不收走。
#[test]
fn an_imported_file_edited_since_is_kept() {
    let bench = Bench::new("operation-import-edited");
    bench.import("别处");
    fs::write(bench.folder.join("别处/新一.png"), "改过很多很多内容").expect("edit");
    let undone = bench.undo();
    assert_eq!((undone.changed, undone.failures.len()), (2, 1));
    assert_eq!(undone.failures[0].path, "别处/新一.png");
    let files = bench.files();
    assert!(files.contains_key("别处/新一.png") && !files.contains_key("别处/新二.png"));
}

/// 彻底删掉的回不来，列表里说清楚。
#[test]
fn what_left_the_trash_for_good_cannot_come_back() {
    let bench = Bench::new("operation-gone");
    bench
        .delete(&["图/a.png", "图/b.png"], None)
        .expect("delete");
    bench
        .delete(&[&bench.in_trash("图/a.png")], Some("permanentDelete"))
        .expect("delete for good");
    let listed = bench.list();
    assert_eq!(listed.len(), 1, "彻底删除不是能撤的事");
    assert_eq!(
        listed[0].note.as_deref(),
        Some("其中 1 项已经彻底删掉，回不来")
    );
    assert!(listed[0].can_undo);
    let undone = bench.undo();
    assert_eq!((undone.changed, undone.failures.len()), (1, 1));
    assert_eq!(bench.files()["图/b.png"], "图/b.png");
    let left = &bench.list()[0];
    assert!(!left.can_undo);
    assert_eq!(left.note.as_deref(), Some("已经彻底删掉，回不来"));
}

/// 撤销以后做了新的事，没重做的作废。
#[test]
fn a_new_operation_drops_what_could_be_redone() {
    let bench = Bench::new("operation-redo-dropped");
    bench.rename("图/a.png", "一.png").expect("rename");
    bench.rename("图/b.png", "二.png").expect("rename");
    bench.undo();
    bench.undo();
    let peek = || {
        bench
            .state
            .peek_operation(&bench.repo_id, OperationAction::Redo)
    };
    let next = peek().expect("peek").expect("能重做的一件");
    let redone = bench.redo();
    let operation = redone.operation.expect("重做了一件");
    assert_eq!(operation.operation_id, next.operation_id, "先问的就是它");
    assert!(bench.files().contains_key("图/一.png"), "先撤的后重做");
    bench.edit("别处/d.png", "rating", json!(3));
    assert!(bench.redo().operation.is_none());
    assert!(bench.files().contains_key("图/b.png"));
}

/// Ctrl+Z 只管这个窗口里用户自己做的；别的窗口和别的程序做的只能在列表里撤。
#[test]
fn undo_only_reaches_what_this_window_did() {
    let bench = Bench::new("operation-session");
    bench.rename("图/a.png", "一.png").expect("rename");
    let other = RepositoryState::from_root(bench.state.root_path());
    assert!(undo(&other, &bench.repo_id).operation.is_none());
    assert!(!other.list_operations(&bench.repo_id).expect("list")[0].own);

    let mut operation = Operation::begin(
        &bench.state,
        &bench.repo_id,
        Origin::app("别的程序"),
        OperationKind::Move,
        |count| format!("别的程序移了 {count} 项"),
    )
    .expect("begin");
    let moves = [("图/b.png".to_string(), "别处/b.png".to_string())];
    let moved = operation.relocate(&moves, &NeverCancelled).expect("move");
    assert_eq!(moved, [Ok(())]);
    let outside = operation.finish(None).expect("finish").expect("recorded");

    let detail = |path| {
        let id = bench.id(path);
        let detail = bench.state.load_asset_detail(&bench.repo_id, id);
        detail.expect("detail").can_undo
    };
    assert!(detail("图/a.png") && !detail("图/b.png"));
    let undone = bench.undo();
    assert!(undone
        .moved
        .iter()
        .any(|moved| moved.new_path == "图/a.png"));
    assert!(bench.undo().operation.is_none());
    let listed = bench.list();
    assert_eq!((listed.len(), listed[0].own), (1, false));
    assert_eq!(listed[0].actor, "app:别的程序");
    assert_eq!(
        undo_operation(&bench.state, &bench.repo_id, &outside).changed,
        1
    );
    assert_eq!(bench.redo().changed, 1, "重做的还是自己那一件");
    assert!(bench.files().contains_key("图/b.png"));
}

/// 一项也没做成的不留记录；一批里做成的照样能撤。
#[test]
fn only_what_was_done_is_recorded() {
    let bench = Bench::new("operation-partial");
    assert!(bench.rename("图/a.png", "b.png").is_err());
    assert!(bench.list().is_empty());
    fs::write(bench.folder.join("别处/b.png"), "别人的").expect("taken");
    let mut operation = Operation::begin(
        &bench.state,
        &bench.repo_id,
        bench.state.desktop_origin(),
        OperationKind::Move,
        |count| format!("移了 {count} 项"),
    )
    .expect("begin");
    let moves = ["a.png", "b.png"].map(|name| (format!("图/{name}"), format!("别处/{name}")));
    let results = operation.relocate(&moves, &NeverCancelled).expect("move");
    assert!(results[0].is_ok() && results[1].is_err());
    drop(operation);
    assert_eq!(bench.list()[0].summary, "移了 1 项");
    let undone = bench.undo();
    assert_eq!((undone.changed, undone.failures.len()), (1, 0));
}

/// 90 天以前的和 2,000 件以外的清掉；没做完的和还能退回的整理计划留着。
#[test]
fn old_records_are_removed() {
    let bench = Bench::new("operation-prune");
    let connection = open(&bench.state, &bench.repo_id);
    let insert = |id: &str, sequence: i64, kind: &str, state: &str, created: &str| {
        connection
            .execute(
                "INSERT INTO operations (operation_id, repo_id, sequence, kind, summary, actor, state, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, '一件事', 'ui', ?5, ?6, ?6)",
                params![id, bench.repo_id, sequence, kind, state, created],
            )
            .expect("insert");
    };
    let old = "2020-01-01T00:00:00Z";
    let recent = now_rfc3339();
    insert("old", 1, "move", "done", old);
    insert("old-plan", 2, "organize", "done", old);
    insert("old-undone-plan", 3, "organize", "undone", old);
    insert("beyond", 4, "move", "done", &recent);
    insert("half-tags", 5, "tag", "done", old);
    connection
        .execute(
            "INSERT INTO tag_changes (change_id, repo_id, operation_id, from_json, updated_at)
             VALUES ('c', ?1, 'half-tags', '[]', ?2)",
            params![bench.repo_id, old],
        )
        .expect("unfinished");
    for index in 0..2_000 {
        insert(&format!("n{index}"), 10 + index, "move", "done", &recent);
    }
    bench.rename("图/a.png", "一.png").expect("rename");
    let left = |id: &str| {
        connection
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM operations WHERE operation_id = ?1)",
                [id],
                |row| row.get::<_, bool>(0),
            )
            .expect("exists")
    };
    let kept = [
        "old",
        "old-plan",
        "old-undone-plan",
        "beyond",
        "half-tags",
        "n0",
        "n1",
    ]
    .map(left);
    assert_eq!(kept, [false, true, false, false, true, false, true]);
}

/// 同一时刻只有一个进程能动：别人拿着恢复锁时，这边报错，也不去收拾别人正在做的。
#[test]
fn another_process_holding_the_lock_is_not_disturbed() {
    let bench = Bench::new("operation-lock");
    bench.rename("图/a.png", "一.png").expect("rename");
    let connection = open(&bench.state, &bench.repo_id);
    let database = PathBuf::from(connection.path().expect("path"));
    let lock = File::open(database.with_file_name("operations.lock")).expect("lock file");
    lock.try_lock().expect("别的进程拿着");
    connection
        .execute("UPDATE operations SET state = 'running'", [])
        .expect("正在做");
    bench
        .state
        .recover_operations(&bench.repo_id, &Alone)
        .expect("不等也不收拾");
    let state: String = connection
        .query_row("SELECT state FROM operations", [], |row| row.get(0))
        .expect("state");
    assert_eq!(state, "running");
    let error = bench.rename("图/b.png", "二.png").expect_err("占着");
    assert!(error.contains("另一个 MomoBako"), "{error}");
    drop(lock);
    bench.rename("图/b.png", "二.png").expect("放开以后可以");
}

/// 说好了最多等到什么时候的（关窗口存字）：别的进程拿着恢复锁、正写着数据库时，连着几件一共也只等到那时，
/// 什么也没写；放开以后照常。平常的写不受影响。
#[test]
fn a_write_with_a_deadline_does_not_outwait_another_process() {
    let bench = Bench::new("operation-deadline");
    let id = super::collections::save(&bench, "甲", None).collection_id;
    let note = |text: &str| {
        let request = CollectionSaveRequest {
            repo_id: bench.repo_id.clone(),
            collection_id: Some(id.clone()),
            note: Some(text.to_string()),
            ..CollectionSaveRequest::default()
        };
        bench.state.save_collection(request).map(drop)
    };
    let kept = || {
        let list = bench.state.list_collections(&bench.repo_id).expect("list");
        list[0].note.clone()
    };
    let limit = Duration::from_millis(400);
    let hurried = || {
        let started = Instant::now();
        let until = Some(started + limit);
        for text in ["一", "二"] {
            waiting_until(until, || note(text)).expect_err("占着");
        }
        let took = started.elapsed();
        assert!(took >= limit, "等过：{took:?}");
        assert!(took < limit * 3, "一共只等这么久：{took:?}");
        assert_eq!(kept(), None);
    };
    let connection = open(&bench.state, &bench.repo_id);
    let database = PathBuf::from(connection.path().expect("path"));
    let lock = File::open(database.with_file_name("operations.lock")).expect("lock file");
    lock.try_lock().expect("别的进程拿着");
    hurried();
    drop(lock);
    connection.execute_batch("BEGIN IMMEDIATE").expect("正写着");
    hurried();
    connection.execute_batch("ROLLBACK").expect("写完");
    waiting_until(Some(Instant::now() + limit), || note("三")).expect("放开了");
    assert_eq!(kept().as_deref(), Some("三"));
}
