//! 智能文件夹的条件当场改、排队存：存着的时候又改过，只接着存最后一份；没存上时重读整棵树。

use super::*;

const REPO: &str = "repo";

fn folder(id: &str, parent: Option<&str>, tag: &str) -> SidebarSmartFolder {
    SidebarSmartFolder {
        id: id.into(),
        parent_id: parent.map(str::to_string),
        name: id.into(),
        query: EntryQuery::of(Condition::field("tags", "is", vec![tag])),
        inherits: true,
        detached_by_upgrade: true,
        children: Vec::new(),
    }
}

/// 「外」→「中」→「里」三层。
fn sidebar() -> SidebarState {
    let mut middle = folder("中", Some("外"), "乙");
    middle.children = vec![folder("里", Some("中"), "丙")];
    let mut outer = folder("外", None, "甲");
    outer.children = vec![middle];
    let mut sidebar = SidebarState::default();
    sidebar.bind_repository(Some(REPO), false);
    sidebar.apply_smart_folders(REPO, Ok(vec![outer]));
    sidebar.take_effects();
    sidebar
}

fn saves(sidebar: &mut SidebarState) -> Vec<SmartFolderUpdateRequest> {
    let effects = sidebar.take_effects().into_iter();
    effects
        .filter_map(|effect| match effect {
            SidebarEffect::SaveSmartQuery(request) => Some(request),
            _ => None,
        })
        .collect()
}

fn tag(name: &str) -> Condition {
    Condition::field("tags", "is", vec![name])
}

#[test]
fn quick_changes_are_saved_one_after_another() {
    let mut sidebar = sidebar();
    for name in ["一", "二", "三"] {
        sidebar.set_smart_condition("里", tag(name));
    }
    let first = saves(&mut sidebar);
    assert_eq!(first.len(), 1, "先存的还没回来");
    assert_eq!(first[0].query.condition, tag("一"));
    let folder = sidebar.smart_folder("里").expect("里");
    assert_eq!(folder.query.condition, tag("三"), "界面不等");

    let stale = sidebar.smart_folders.clone();
    let done = sidebar.note_smart_query_saved(REPO, "里", Ok(stale));
    assert_eq!(done, Ok(None), "还有没存的，先不重查");
    let last = saves(&mut sidebar);
    assert_eq!(last.len(), 1);
    assert_eq!(last[0].query.condition, tag("三"), "中间那份不用存");
    let tree = sidebar.smart_folders.clone();
    let done = sidebar.note_smart_query_saved(REPO, "里", Ok(tree));
    assert_eq!(done, Ok(Some("里".into())));
}

#[test]
fn a_failed_save_reads_the_tree_again() {
    let mut sidebar = sidebar();
    sidebar.set_smart_condition("里", tag("一"));
    sidebar.take_effects();
    let failed = sidebar.note_smart_query_saved(REPO, "里", Err("磁盘满了".into()));
    assert_eq!(failed, Err("磁盘满了".into()));
    let reread = sidebar.take_effects();
    assert!(
        reread
            .iter()
            .any(|effect| matches!(effect, SidebarEffect::LoadSmartFolders { .. })),
        "{reread:?}"
    );
}

/// 条件一层层带下来，到不沿用上一级的那层为止。
#[test]
fn conditions_come_down_until_a_level_opts_out() {
    let mut sidebar = sidebar();
    assert_eq!(sidebar.inherited_conditions("里"), [tag("乙"), tag("甲")]);
    sidebar.set_smart_inherits("中", false);
    assert_eq!(sidebar.inherited_conditions("里"), [tag("乙")]);
    let middle = sidebar.smart_folder("中").expect("中");
    assert!(!middle.detached_by_upgrade, "自己改过就不再提升级");
    assert!(!saves(&mut sidebar)[0].inherits);
}

/// 改名对话框开着的时候条件又改过：改名存的是最新的条件。
#[test]
fn renaming_keeps_conditions_changed_meanwhile() {
    let mut sidebar = sidebar();
    let folder = sidebar.smart_folder("里").expect("里").clone();
    sidebar.open_smart_draft(SmartFolderDraft::from_folder(&folder));
    sidebar.set_smart_condition("里", tag("新"));
    sidebar.set_smart_field(SmartFolderField::Name, "换个名".into());
    sidebar.submit_smart_folder(Some(REPO));
    let effects = sidebar.take_effects().into_iter();
    let request = effects.into_iter().find_map(|effect| match effect {
        SidebarEffect::UpdateSmartFolder(request) => Some(request),
        _ => None,
    });
    let request = request.expect("改名请求");
    assert_eq!(request.name, "换个名");
    assert_eq!(request.query.condition, tag("新"));
}

/// 几个智能文件夹接连改：各存各的，等着的不会互相盖掉，读回来的树也不把没存的退回去。
#[test]
fn changes_to_several_folders_are_all_saved() {
    let mut sidebar = sidebar();
    sidebar.set_smart_condition("里", tag("一"));
    let old = sidebar.smart_folders.clone();
    sidebar.set_smart_condition("里", tag("二"));
    sidebar.set_smart_condition("外", tag("三"));
    assert_eq!(saves(&mut sidebar).len(), 1);

    let done = sidebar.note_smart_query_saved(REPO, "里", Ok(old.clone()));
    assert_eq!(done, Ok(None));
    let shown = |sidebar: &SidebarState, id: &str| {
        sidebar.smart_folder(id).expect(id).query.condition.clone()
    };
    assert_eq!(shown(&sidebar, "里"), tag("二"));
    assert_eq!(shown(&sidebar, "外"), tag("三"));
    let next = saves(&mut sidebar);
    assert_eq!((next.len(), next[0].smart_folder_id.as_str()), (1, "里"));

    // 换到别的资源库，等着的照样存完，也不碰新库的。
    sidebar.bind_repository(Some("另一个"), false);
    let done = sidebar.note_smart_query_saved(REPO, "里", Ok(old));
    assert_eq!(done, Ok(None));
    let last = saves(&mut sidebar);
    assert_eq!(last.len(), 1);
    assert_eq!(last[0].repo_id, REPO);
    assert_eq!(last[0].query.condition, tag("三"));
    assert!(sidebar.smart_folders.is_empty());
}

/// 对话框正在改名时，等着的条件先不发；回来以后照新名字存，不把名字改回去。删掉的不再存。
#[test]
fn a_waiting_condition_follows_the_dialog() {
    let mut sidebar = sidebar();
    sidebar.set_smart_condition("里", tag("一"));
    sidebar.set_smart_condition("里", tag("二"));
    sidebar.set_smart_condition("中", tag("三"));
    assert_eq!(saves(&mut sidebar).len(), 1);
    let folder = sidebar.smart_folder("里").expect("里").clone();
    sidebar.open_smart_draft(SmartFolderDraft::from_folder(&folder));
    sidebar.set_smart_field(SmartFolderField::Name, "新名字".into());
    sidebar.submit_smart_folder(Some(REPO));
    let tree = sidebar.smart_folders.clone();
    let done = sidebar.note_smart_query_saved(REPO, "里", Ok(tree.clone()));
    assert_eq!(done, Ok(None));
    assert!(saves(&mut sidebar).is_empty(), "对话框还没存完");

    let mut renamed = tree;
    let middle = &mut renamed[0].children[0];
    middle.children[0].name = "新名字".into();
    assert!(sidebar.note_smart_saved(REPO, Ok(renamed.clone())));
    let next = saves(&mut sidebar);
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].name, "新名字");
    assert_eq!(next[0].query.condition, tag("二"));

    renamed[0].children.clear();
    let done = sidebar.note_smart_query_saved(REPO, "里", Ok(renamed));
    assert_eq!(done, Ok(Some("里".into())));
    assert!(saves(&mut sidebar).is_empty(), "「中」已经删掉");
}

/// 换了资源库以后，旧库的没存上照样说出来。
#[test]
fn a_failure_in_the_previous_library_is_told() {
    let mut sidebar = sidebar();
    sidebar.set_smart_condition("里", tag("一"));
    sidebar.bind_repository(Some("另一个"), false);
    sidebar.take_effects();
    let failed = sidebar.note_smart_query_saved(REPO, "里", Err("磁盘满了".into()));
    assert!(failed.is_err_and(|error| error.contains("磁盘满了")));
    assert!(sidebar.take_effects().is_empty(), "不重读新库的树");
}
