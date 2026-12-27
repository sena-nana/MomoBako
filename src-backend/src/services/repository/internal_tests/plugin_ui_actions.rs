//! 执行和撤销候选动作：名字互相占着、文件名带空格、改路径后素材换编号。

use super::*;
use crate::services::repository::test_support::test_asset_id;

const PLUGIN: &str = "user.sample";

struct Library {
    state: RepositoryState,
    root: PathBuf,
    repo_root: PathBuf,
    repo_id: String,
}

impl Library {
    /// 建一个有这些文件的资源库。
    fn new(label: &str, files: &[&str]) -> Self {
        let (state, root, repo_root, _) = create_test_state(label);
        for file in files {
            let path = repo_root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, file).unwrap();
        }
        let repo_id = create_repository_without_initial_sync(&state, &repo_root);
        let library = Self {
            state,
            root,
            repo_root,
            repo_id,
        };
        library.sync();
        library
    }

    /// 去掉来源的本地根目录能力，当网盘一类的资源库用：改路径以后重新同步，素材编号会变。
    fn without_local_root(self) -> Self {
        write_test_plugin_archive_with_manifest(
            &runtime_plugins_dir(&self.state.root).join("local-filesystem.momoplug"),
            test_plugin_manifest_json(
                LOCAL_FILESYSTEM_PLUGIN_ID,
                "Remote Filesystem",
                serde_json::json!({
                    "kind": "filesystem",
                    "category": "source",
                    "type": { "layer": "source", "kind": "filesystem" },
                    "capabilities": ["browse", "read", "write", "sync"],
                    "permissions": ["filesystem:read", "filesystem:write"],
                    "runtime": "manifest-only",
                    "source": "system"
                }),
            ),
        );
        self.sync();
        self
    }

    fn sync(&self) {
        self.state
            .sync_repository(SyncRequest {
                repo_id: self.repo_id.clone(),
            })
            .unwrap();
    }

    fn change(
        &self,
        kind: PluginUiActionKind,
        path: &str,
        before: &str,
        after: &str,
    ) -> PluginUiAction {
        PluginUiAction {
            kind,
            asset_id: test_asset_id(&self.repo_id, path),
            name: path.into(),
            path: path.into(),
            changes: vec![PluginUiChange {
                field: "x".into(),
                before: serde_json::json!(before),
                after: serde_json::json!(after),
            }],
        }
    }

    fn rename(&self, path: &str, before: &str, after: &str) -> PluginUiAction {
        self.change(PluginUiActionKind::Rename, path, before, after)
    }

    fn apply(&self, actions: Vec<PluginUiAction>) -> PluginUiActionsResult {
        self.state
            .apply_plugin_ui_actions(&self.repo_id, PLUGIN, actions)
            .unwrap()
    }

    fn undo(&self, applied: PluginUiActionsResult) {
        let operation_id = applied.operation_id.expect("batch was recorded");
        let undone = super::operation::undo_operation(&self.state, &self.repo_id, &operation_id);
        assert_eq!(undone.failures, []);
    }

    /// 文件里写的是它最初的名字，用来认出是哪一个。
    fn original(&self, path: &str) -> String {
        fs::read_to_string(self.repo_root.join(path)).unwrap_or_default()
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn names_taken_by_the_same_batch_can_shift_and_swap() {
    let library = Library::new("ui-actions-shift", &["01.mkv", "02.mkv", "a.mkv", "b.mkv"]);
    let applied = library.apply(vec![
        library.rename("01.mkv", "01", "02"),
        library.rename("02.mkv", "02", "03"),
        library.rename("a.mkv", "a", "b"),
        library.rename("b.mkv", "b", "a"),
    ]);
    assert_eq!(applied.failures, Vec::<String>::new());
    for (path, original) in [
        ("02.mkv", "01.mkv"),
        ("03.mkv", "02.mkv"),
        ("b.mkv", "a.mkv"),
        ("a.mkv", "b.mkv"),
    ] {
        assert_eq!(library.original(path), original);
    }
    library.undo(applied);
    for path in ["01.mkv", "02.mkv", "a.mkv", "b.mkv"] {
        assert_eq!(library.original(path), path);
    }
}

#[test]
fn one_bad_rename_does_not_stop_the_others() {
    let library = Library::new("ui-actions-partial", &["1.mkv", "2.mkv", "3.mkv"]);
    let applied = library.apply(vec![
        library.rename("1.mkv", "1", "同名"),
        library.rename("2.mkv", "2", "同名"),
        library.rename("3.mkv", "过时的名字", "x"),
    ]);
    assert_eq!((applied.done.len(), applied.failures.len()), (1, 2));
    assert_eq!(applied.done[0].path, "同名.mkv");
    assert_eq!(library.original("同名.mkv"), "1.mkv");
    assert_eq!(library.original("2.mkv"), "2.mkv");
}

#[test]
fn spaces_around_the_filename_do_not_break_the_extension() {
    let library = Library::new("ui-actions-space", &["番剧/ 第1集.mkv"]);
    let applied = library.apply(vec![library.rename("番剧/ 第1集.mkv", "第1集", "第一集")]);
    assert_eq!(applied.failures, Vec::<String>::new());
    assert_eq!(applied.done[0].path, "番剧/第一集.mkv");
    assert_eq!(library.original("番剧/第一集.mkv"), "番剧/ 第1集.mkv");
}

/// 同一素材先改名再移动；素材在每一步都换了编号，后一步和撤销仍然找得到它。
#[test]
fn later_steps_and_undo_follow_an_asset_whose_id_changes() {
    let library = Library::new("ui-actions-remote", &["clip.mkv"]).without_local_root();
    fs::create_dir_all(library.repo_root.join("sorted")).unwrap();
    let applied = library.apply(vec![
        library.rename("clip.mkv", "clip", "第 8 集"),
        library.change(PluginUiActionKind::Move, "clip.mkv", "", "sorted"),
    ]);
    assert_eq!(applied.failures, Vec::<String>::new());
    let moved = &applied.done[1];
    assert_eq!(moved.path, "sorted/第 8 集.mkv");
    assert_eq!(
        moved.asset_id,
        test_asset_id(&library.repo_id, "sorted/第 8 集.mkv")
    );
    assert_ne!(moved.asset_id, moved.action.asset_id);
    library.undo(applied);
    assert_eq!(library.original("clip.mkv"), "clip.mkv");
}
