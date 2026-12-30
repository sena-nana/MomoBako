//! 次序还没记好就换了地方的测试：别的地方照常读，回来也不会停在读取中；记好、没记成、取消都不再挡着。

use super::*;
use crate::backend::services::repository::{
    Condition, FileBrowserEntry, FileBrowserSnapshot, RepositoryStructureCacheState,
};
use crate::dispatch::task_guard::tests::InlineHost;
use crate::shell::conditions::fields::TEXT;
use crate::shell::sidebar::{ShortcutId, SidebarMessage, reveal};
use crate::shell::view_harness::ShellHarness;
use crate::shell::workspace_switch_tests::{BETA, finish_switch};

/// 一次改次序的几种结局。
fn endings() -> [Result<(), String>; 3] {
    [Ok(()), Err("磁盘满了".into()), Err(CANCELLED.into())]
}

/// 正看着最外层这个文件夹，里面有三个文件，还有一个空的合集。
fn folder() -> ShellViewModel {
    let mut model = collection(Vec::new(), true);
    click(&mut model, "");
    arrive(&mut model, "", &["a", "b", "c"]);
    model.collections.take_effects();
    assert_eq!(seen(&model), ["a", "b", "c"]);
    model
}

/// 点侧栏里的一个文件夹，和界面一样当场交出去。返回去读了哪几个文件夹。
fn click(model: &mut ShellViewModel, path: &str) {
    let open = SidebarMessage::OpenFolder(path.into());
    model.reduce(ShellMessage::Sidebar(open));
    model.stage_browses();
}

fn snapshot(model: &ShellViewModel, path: &str, names: &[&str]) -> FileBrowserSnapshot {
    let entries = names.iter().map(|name| FileBrowserEntry {
        work_folder: None,
        thumbnail_size: None,
        asset_kind: None,
        asset_group: None,
        path: name.to_string(),
        name: name.to_string(),
        kind: "file".into(),
        extension: Some("png".into()),
        size_bytes: None,
        size_label: None,
        modified_at: None,
        asset_id: Some(format!("id-{name}")),
        status: None,
        thumbnail_path: None,
        thumbnail_custom: false,
        hardlink_group_id: None,
        hardlink_state: None,
        tags: Vec::new(),
        alias_paths: Vec::new(),
        folder_metadata: None,
        metadata: std::collections::BTreeMap::new(),
        is_virtual: false,
        provider_id: None,
        provider_item_id: None,
        source_payload: None,
        local_absolute_path: None,
    });
    FileBrowserSnapshot {
        repo_id: model.workspace.active_repo_id.clone().expect("有资源库"),
        root_path: String::new(),
        backend_plugin_id: String::new(),
        backend_kind: String::new(),
        cache_state: RepositoryStructureCacheState::Ready,
        indexed_at: None,
        current_path: path.into(),
        total_entries: names.len(),
        loaded_count: names.len(),
        next_offset: None,
        has_more: false,
        sort: model.browse_sort(path, false),
        special_location: None,
        tree: None,
        entries: entries.collect(),
    }
}

/// 一个文件夹读回来了。
fn arrive(model: &mut ShellViewModel, path: &str, names: &[&str]) {
    let loaded = snapshot(model, path, names);
    model.reduce(ShellMessage::FileBrowserLoaded(Ok(loaded)));
}

/// 读回来的换上了，不停在读取中。
fn reads(model: &mut ShellViewModel, path: &str, names: &[&str], when: &str) {
    arrive(model, path, names);
    assert!(!model.files.loading, "{when}：还停在读取中");
    assert_eq!(seen(model), names, "{when}");
}

/// 列表自己去读了几次文件夹。
fn browses(model: &mut ShellViewModel) -> usize {
    let effects = format!("{:?}", model.files.take_effects());
    effects.matches("Browse").count()
}

/// 在最外层把最后一个拖到最前面，返回还没记好的那一次。
fn dragged() -> (ShellViewModel, String) {
    let mut model = folder();
    drop_on(&mut model, "c", "a");
    assert_eq!(seen(&model), ["c", "a", "b"]);
    let (task_id, _) = one_order(&mut model);
    (model, task_id)
}

/// 没记好就点别的文件夹，再点回来：都读得出来。记完以后眼前是别处也不再挡着原来那里。
#[test]
fn another_folder_opens_while_an_order_is_recorded() {
    for ending in endings() {
        let (mut model, task_id) = dragged();
        // 拖之前发出的读取这时才回来，不冲掉刚排好的。
        arrive(&mut model, "", &["a", "b", "c"]);
        assert_eq!(seen(&model), ["c", "a", "b"]);

        click(&mut model, "别处");
        assert!(model.files.loading);
        reads(&mut model, "别处", &["x", "y"], "没记好就换文件夹");
        click(&mut model, "");
        reads(&mut model, "", &["a", "c", "b"], "没记好又回来");
        click(&mut model, "别处");
        reads(&mut model, "别处", &["x", "y"], "又去别处");
        model.files.take_effects();

        recorded(&mut model, task_id, ending.clone());
        assert_eq!(browses(&mut model), 0, "不去读不相干的地方");
        click(&mut model, "");
        reads(&mut model, "", &["c", "a", "b"], "记完以后回来");
        let ctx = FileContext::from_model(&model);
        assert!(model.files.reload_silent(&ctx), "{ending:?}：照常重读");
        reads(&mut model, "", &["b", "a", "c"], "记完以后重读");
    }
}

/// 再点一次正看着的那个文件夹也不冲掉刚排好的；接着去别处照样读得出来。
#[test]
fn clicking_the_same_folder_again_changes_nothing() {
    let (mut model, _) = dragged();
    click(&mut model, "");
    arrive(&mut model, "", &["a", "b", "c"]);
    assert_eq!(seen(&model), ["c", "a", "b"]);
    click(&mut model, "别处");
    reads(&mut model, "别处", &["x"], "再点一次以后换文件夹");
}

/// 最外层和回收站的路径都是空的，不是一处。
#[test]
fn the_trash_is_another_place() {
    let (mut model, _) = dragged();
    let trash = SidebarMessage::SelectShortcut(ShortcutId::Trash);
    model.reduce(ShellMessage::Sidebar(trash));
    model.stage_browses();
    let loaded = FileBrowserSnapshot {
        special_location: Some("trash".into()),
        sort: model.browse_sort("", true),
        ..snapshot(&model, "", &["扔掉的"])
    };
    model.reduce(ShellMessage::FileBrowserLoaded(Ok(loaded)));
    assert!(!model.files.loading, "还停在读取中");
    assert_eq!(seen(&model), ["扔掉的"]);
    let ctx = FileContext::from_model(&model);
    assert!(model.files.reload_silent(&ctx), "回收站照常重读");
}

/// 点侧栏的分类再点回「全部」不会重新打开文件夹。次序在这期间没记成的，回来时自己重读，不留着没记成的样子。
#[test]
fn a_folder_left_for_a_category_is_read_again() {
    for ending in endings() {
        let (mut model, task_id) = dragged();
        let pick = |model: &mut ShellViewModel, id| {
            let shortcut = SidebarMessage::SelectShortcut(id);
            model.reduce(ShellMessage::Sidebar(shortcut));
            model.stage_browses();
        };
        pick(&mut model, ShortcutId::Untagged);
        model.files.take_effects();
        recorded(&mut model, task_id, ending.clone());
        assert_eq!(browses(&mut model), 0, "还没露出来");
        pick(&mut model, ShortcutId::All);
        assert!(browses(&mut model) > 0, "{ending:?}：回来要重读");
        reads(&mut model, "", &["a", "b", "c"], "从分类回来");
    }
}

/// 离开进了合集，次序在这期间记完：回到文件夹时重读，读回来的用得上。在合集里排完去文件夹也一样。
#[test]
fn a_folder_left_for_a_collection_is_read_again() {
    for ending in endings() {
        let (mut model, task_id) = dragged();
        send(&mut model, CollectionMessage::Open("a".into()));
        model.files.take_effects();
        recorded(&mut model, task_id, ending.clone());
        model.inspect.leave_collection();
        reveal(&mut model);
        send(&mut model, CollectionMessage::CloseMenu);
        assert!(browses(&mut model) > 0, "{ending:?}：回来要重读");
        reads(&mut model, "", &["b", "c", "a"], "从合集回来");

        send(&mut model, CollectionMessage::Open("a".into()));
        model.files.set_virtual_rows(["a", "b"].map(row).to_vec());
        model.collections.take_effects();
        drop_on(&mut model, "b", "a");
        let (task_id, _) = one_order(&mut model);
        click(&mut model, "");
        reads(&mut model, "", &["a", "b", "c"], "合集没记好就去文件夹");
        recorded(&mut model, task_id, ending);
        send(&mut model, CollectionMessage::Open("a".into()));
        model.sidebar.take_effects();
        model.sidebar.smart_loading = false;
        model.sidebar.requery_quietly();
        assert_eq!(queries(&mut model), 1, "合集照常重查");
    }
}

/// 在整个资源库里找着的时候记完，清掉条件回到文件夹：去读，读回来的用得上。没记完就清掉也看得到东西。
#[test]
fn clearing_a_search_returns_to_the_folder() {
    for ending in endings() {
        let (mut model, task_id) = dragged();
        model.inspect.criteria.items = vec![Condition::field(TEXT, "contains", "猫")];
        model.inspect.leave_collection();
        reveal(&mut model);
        assert_eq!(container(&model), None, "整个资源库里找");
        model.files.take_effects();
        recorded(&mut model, task_id, ending.clone());
        model.inspect.criteria.items.clear();
        reveal(&mut model);
        assert!(browses(&mut model) > 0, "{ending:?}：回来要重读");
        reads(&mut model, "", &["b", "c", "a"], "清掉条件");
    }
}

/// 换到别的资源库：同一个路径也不是一处，照常读；换回来时已经记完，也照常读。
#[test]
fn another_library_is_not_held() {
    for ending in endings() {
        let (mut model, task_id) = dragged();
        let home = model.workspace.active_repo_id.clone();
        let mut other = model.workspace.active_repository().expect("有").clone();
        other.repo_id = "另一个".into();
        model.workspace.repositories.push(other);
        model.workspace.active_repo_id = Some("另一个".into());
        model.files.loading = true;
        reads(&mut model, "", &["x", "y"], "换了资源库");
        let ctx = FileContext::from_model(&model);
        assert!(model.files.reload_silent(&ctx), "别的资源库照常重读");
        reads(&mut model, "", &["y", "x"], "别的资源库重读");

        recorded(&mut model, task_id, ending);
        model.workspace.active_repo_id = home;
        let ctx = FileContext::from_model(&model);
        assert!(model.files.reload_silent(&ctx));
        reads(&mut model, "", &["b", "a", "c"], "换回来");
    }
}

/// 甲处没记好，去别处拖、换排序，或者在甲处换成时间线再换回来：甲处还是只等它自己记好。回来先看读到的，之后
/// 静默读回来的旧次序不再换上；记好才重读。
#[test]
fn another_place_does_not_let_go_of_the_first() {
    for how in ["拖", "换排序", "时间线"] {
        for ending in endings() {
            let (mut model, first) = dragged();
            let show = |model: &mut ShellViewModel, mode| {
                let message = FilesMessage::SetDisplayMode(mode);
                model.reduce(ShellMessage::Files(message));
            };
            if how == "时间线" {
                show(&mut model, DisplayMode::Timeline);
                assert!(browses(&mut model) > 0);
                reads(&mut model, "", &["b", "a", "c"], "时间线照常读");
                show(&mut model, DisplayMode::Grid);
                assert!(browses(&mut model) > 0);
            } else {
                click(&mut model, "别处");
                reads(&mut model, "别处", &["别处/x", "别处/y"], "别处");
                if how == "拖" {
                    drop_on(&mut model, "别处/y", "别处/x");
                } else {
                    choose(&mut model, SortField::SizeBytes);
                    reads(&mut model, "别处", &["别处/y", "别处/x"], "换了排序");
                }
                click(&mut model, "");
            }
            reads(&mut model, "", &["a", "b", "c"], "回来先看读到的");
            let ctx = FileContext::from_model(&model);
            model.files.take_effects();
            assert!(!model.files.reload_silent(&ctx), "{how}：甲处还没记好");
            arrive(&mut model, "", &["b", "c", "a"]);
            assert_eq!(seen(&model), ["a", "b", "c"], "{how}：迟到的旧次序");

            recorded(&mut model, first, ending.clone());
            assert!(browses(&mut model) > 0, "{how} {ending:?}：重读");
            reads(&mut model, "", &["c", "a", "b"], "记完以后");
            let ctx = FileContext::from_model(&model);
            assert!(model.files.reload_silent(&ctx), "{how}：不再挡");
        }
    }
}

/// 从切换列表真的换库：「重复的」读着的上一个库停下来，同一步里新的库不被没记好的次序挡着；记好以后换回来，
/// 读的还是记好的。
#[test]
fn switching_forgets_duplicates_and_holds_no_order() {
    let switch = |model: &mut ShellViewModel, repo_id: &str| {
        let select = SidebarMessage::SelectRepositoryFromSwitcher(repo_id.into());
        model.reduce(ShellMessage::Sidebar(select));
    };
    for ending in endings() {
        let (mut model, task_id) = dragged();
        let home = model.workspace.active_repo_id.clone().expect("有资源库");
        let mut other = model.workspace.active_repository().expect("有").clone();
        other.repo_id = BETA.into();
        model.workspace.repositories.push(other);
        model.reduce(ShellMessage::SetWorkspacePanel(WorkspacePanel::Duplicates));
        model.duplicates.take_effects();

        switch(&mut model, BETA);
        assert_eq!(model.workspace.active_repo_id.as_deref(), Some(BETA));
        let effects = format!("{:?}", model.duplicates.take_effects());
        let forgets = effects.contains("Forget") && effects.contains(&home);
        assert!(forgets, "停下上一个库的：{effects}");
        finish_switch(&mut model, BETA);
        assert_eq!(seen(&model), ["cover.png"]);
        let ctx = FileContext::from_model(&model);
        assert!(model.files.reload_silent(&ctx), "新的库照常重读");
        reads(&mut model, "", &["y", "x"], "新的库重读");

        recorded(&mut model, task_id, ending);
        assert_eq!(seen(&model), ["y", "x"], "不动现在这个库的");
        switch(&mut model, &home);
        finish_switch(&mut model, &home);
        let ctx = FileContext::from_model(&model);
        assert!(model.files.reload_silent(&ctx), "换回来照常重读");
        reads(&mut model, "", &["c", "a", "b"], "换回来");
    }
}

/// 次序没记好就关：画面上问一句，等着回答时那次次序照样在画下一帧时交出去；交完再关就不问了。
#[test]
fn an_order_is_handed_over_while_closing_asks() {
    let mut model = folder();
    drop_on(&mut model, "c", "a");
    let mut app = crate::MomoBakoApplication {
        shell: model,
        ..Default::default()
    };
    assert!(!crate::window_host::may_quit(&mut app), "先问");
    let harness = ShellHarness::mount_at(app.shell, 1440.0, 900.0);
    let asking = harness.keyed("close-confirm-accept");
    assert!(asking.is_some(), "问在画面上");

    let host = InlineHost::new();
    let mut after = ShellViewModel::default();
    harness.prepare(|app| {
        crate::dispatch::queued(app, &host);
        after = std::mem::take(&mut app.shell);
    });
    let mut delivered = std::mem::take(&mut *host.threaded.lock().expect("没有毒"));
    delivered.retain(|message| {
        use ShellMessage::Collections;
        matches!(message, Collections(CollectionMessage::Ordered { .. }))
    });
    assert_eq!(delivered.len(), 1, "交出去一次");
    assert!(after.input.pending_close, "还问着");
    after.reduce(delivered.remove(0));
    after.input.answer_close(false);
    let mut app = crate::MomoBakoApplication {
        shell: after,
        ..Default::default()
    };
    assert!(crate::window_host::may_quit(&mut app), "没有等着的了");
}
