//! 侧栏投影的回归：取值对、同一状态两次投影相等；哪些消息只改哪一块，和侧栏无关的消息一块都不改。
//! 按键对照写 Store 列表的回归在 `shell/row_sync/tests.rs`。

use super::{FolderRow, FooterView, SidebarView};
use crate::backend::services::repository::{Condition, FileTreeNode};
use crate::shell::sidebar::SidebarTree;
use crate::shell::{ShellMessage, ShellViewModel, SidebarMessage, ThumbnailFrame, WorkspacePanel};

fn scene(name: &str) -> ShellViewModel {
    crate::shell::acceptance_scene(name)
}

fn sidebar(message: SidebarMessage) -> ShellMessage {
    ShellMessage::Sidebar(message)
}

/// 场景仓库的目录树：assets 下面一个 covers，`counts` 是两个目录各自的文件数。
pub(crate) fn tree_loaded(model: &ShellViewModel, counts: (usize, usize)) -> ShellMessage {
    let tree = vec![FileTreeNode {
        path: "assets".into(),
        label: "assets".into(),
        file_count: counts.0,
        children: vec![FileTreeNode {
            path: "assets/covers".into(),
            label: "covers".into(),
            file_count: counts.1,
            children: Vec::new(),
        }],
    }];
    let repo_id = model.workspace.active_repo_id.clone().expect("场景有仓库");
    sidebar(SidebarMessage::SidebarTreeLoaded {
        repo_id,
        result: Ok(SidebarTree::from_nodes(&tree)),
    })
}

fn folder(path: &str, label: &str, depth: u16, has_children: bool) -> FolderRow {
    FolderRow {
        path: path.into(),
        label: label.into(),
        depth,
        has_children,
        expanded: false,
        active: false,
        branch: false,
        count: 0,
        drop_target: false,
        look: Default::default(),
    }
}

#[test]
fn projection_reads_the_sidebar_state() {
    let model = scene("live-files-plain");
    let view = SidebarView::project(&model);
    assert_eq!(view.head.name, "默认资源库");
    assert_eq!(view.status, crate::shell::status::StatusLine::Hidden);
    assert!(view.folders.folders);
    assert!(!view.nav.locked);
    assert_eq!(
        view.nav.shortcuts[0],
        (2, true),
        "全部：两个文件，文件面板的全部分类是当前项"
    );
    assert_eq!(
        view.nav.shortcuts[1],
        (1, false),
        "未分类：根目录下的 cover.png"
    );
    assert_eq!(view.nav.actions, 0);
    assert!(view.quick.is_empty());
    assert!(!view.playlists.expanded);
    assert_eq!(view.playlists.hint, Some("还没有播放集。"));
    assert!(view.folders.tree);
    assert_eq!(view.folders.hint, None);
    assert_eq!(
        view.folder_rows,
        vec![folder("assets", "assets", 1, true)],
        "收起的 assets 不列出子目录"
    );
    assert_eq!(view.smart.hint, Some("还没有智能文件夹。"));
    assert_eq!(
        view.footer,
        FooterView {
            settings: false,
            extensions: false,
            logs: false,
            tasks_open: false,
            tasks: 0
        }
    );
    assert_eq!(SidebarView::project(&model), view, "同一状态的投影相等");

    let missing = SidebarView::project(&scene("missing"));
    assert!(missing.nav.locked, "资源库丢失时导航锁住");
    assert_eq!(
        missing.folders.hint,
        Some("资源库文件夹丢失，请先在主视图修复。")
    );
    assert!(!missing.folders.tree);
}

/// 侧栏上亮着的每一行：「全部」和文件夹。
fn lit(model: &ShellViewModel) -> Vec<String> {
    let view = SidebarView::project(model);
    let rows = view.folder_rows.into_iter().filter(|row| row.active);
    let all = view.nav.shortcuts[0].1.then(|| "全部".to_string());
    all.into_iter().chain(rows.map(|row| row.path)).collect()
}

/// 任何时候只亮正看着的那一行：在文件夹里、在里面按条件找、换到整个资源库里找、离开文件页。
#[test]
fn only_the_folder_in_view_is_lit() {
    use crate::shell::conditions::fields;
    let mut model = scene("live-files-plain");
    model.reduce(sidebar(SidebarMessage::ToggleFolder("assets".into())));
    assert_eq!(lit(&model), ["全部"]);
    model.reduce(sidebar(SidebarMessage::OpenFolder("assets".into())));
    assert_eq!(lit(&model), ["assets"], "点了还没读回来也算");
    let find = |model: &mut ShellViewModel, folder: &str| {
        model.inspect.search_ui.filter.scope.path = folder.into();
        let rated = Condition::field(fields::RATING, "gte", 4.0);
        model.inspect.criteria.items = vec![rated];
        crate::shell::inspect::search::finder::rerun(model);
        assert!(model.sidebar.filter_view().is_some());
    };
    find(&mut model, "assets/covers");
    assert_eq!(lit(&model), ["assets/covers"], "限在哪个文件夹里找就亮哪个");
    find(&mut model, "");
    assert_eq!(lit(&model), ["全部"], "在整个资源库里找");
    model.workspace.panel = WorkspacePanel::Trash;
    assert_eq!(lit(&model), Vec::<String>::new(), "后面停着的目录不算");
}

/// 进设置页只改底部入口；展开目录只改文件夹树；换目录只改树行、新建文件夹的父目录和「全部」；
/// 目录树读回新的计数只改计数。
#[test]
fn each_message_changes_only_its_part() {
    let model = scene("live-files-plain");
    let before = SidebarView::project(&model);

    let mut settings = model.clone();
    settings.reduce(ShellMessage::OpenSettings);
    let after = SidebarView::project(&settings);
    assert!(after.footer.settings);
    assert_eq!(
        SidebarView {
            footer: before.footer,
            ..after
        },
        before,
        "进设置页只该改底部入口"
    );

    let mut expanded = model.clone();
    expanded.reduce(sidebar(SidebarMessage::ToggleFolder("assets".into())));
    let after = SidebarView::project(&expanded);
    let mut assets = folder("assets", "assets", 1, true);
    assets.expanded = true;
    assert_eq!(
        after.folder_rows,
        vec![assets, folder("assets/covers", "covers", 2, false)],
        "展开后子目录跟在后面"
    );
    assert_eq!(
        SidebarView {
            folder_rows: before.folder_rows.clone(),
            ..after
        },
        before,
        "展开目录只该改树行"
    );

    let mut opened = expanded.clone();
    let reference = SidebarView::project(&opened);
    opened.reduce(sidebar(SidebarMessage::OpenFolder("assets/covers".into())));
    let after = SidebarView::project(&opened);
    assert_eq!(after.folders.parent, "assets/covers");
    assert!(
        after.folder_rows[0].branch && !after.folder_rows[0].active,
        "父目录在当前这一支上"
    );
    assert!(after.folder_rows[1].active, "covers 是当前目录");
    assert!(!after.nav.shortcuts[0].1, "进了文件夹，「全部」就不亮了");
    let mut folders = after.folders.clone();
    folders.parent = reference.folders.parent.clone();
    let mut nav = after.nav.clone();
    nav.shortcuts[0].1 = true;
    assert_eq!(
        SidebarView {
            nav,
            folders,
            folder_rows: reference.folder_rows.clone(),
            ..after
        },
        reference,
        "换目录只该改树行、父目录和「全部」亮不亮"
    );

    let mut counted = expanded.clone();
    let reference = SidebarView::project(&counted);
    let message = tree_loaded(&counted, (3, 5));
    counted.reduce(message);
    let after = SidebarView::project(&counted);
    assert_eq!(
        after
            .folder_rows
            .iter()
            .map(|row| row.count)
            .collect::<Vec<_>>(),
        [3, 5]
    );
    let rows = after
        .folder_rows
        .iter()
        .map(|row| FolderRow {
            count: 0,
            ..row.clone()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        SidebarView {
            folder_rows: rows,
            ..after
        },
        reference,
        "计数变了只该改计数"
    );
}

/// 缩略图、播放音量和搜索词，一块都不改。
#[test]
fn unrelated_messages_leave_the_projection_alone() {
    let mut model = scene("search-results");
    let before = SidebarView::project(&model);
    let unrelated = [
        ShellMessage::ThumbnailPixels(vec![ThumbnailFrame {
            path: "cover.png".into(),
            natural_width: 2,
            natural_height: 2,
            width: 2,
            height: 2,
            rgba: vec![255; 16],
        }]),
        ShellMessage::Player(crate::shell::player::PlayerMessage::SetVolume(0.5)),
        ShellMessage::Inspect(crate::shell::InspectMessage::ToggleFacetValues(
            "封面".into(),
        )),
    ];
    for message in unrelated {
        model.reduce(message);
        assert_eq!(SidebarView::project(&model), before);
    }
}

/// 文件夹分组四种空态都不画树：无仓库、缺失、回收站禁用新建，空树仍可新建。
#[test]
fn folder_group_empty_states_name_why_the_tree_is_hidden() {
    let empty = SidebarView::project(&crate::shell::ShellViewModel::for_page(
        crate::shell::ShellPage::EmptyRepository,
    ));
    assert_eq!(
        empty.folders.hint.as_deref(),
        Some("先选择或添加一个资源库。")
    );
    assert!(!empty.folders.tree && empty.folders.create_disabled);

    let missing = SidebarView::project(&scene("missing"));
    assert_eq!(
        missing.folders.hint.as_deref(),
        Some("资源库文件夹丢失，请先在主视图修复。")
    );
    assert!(!missing.folders.tree && missing.folders.create_disabled);

    let trash = SidebarView::project(&scene("trash"));
    assert_eq!(
        trash.folders.hint.as_deref(),
        Some("回收站条目在主视图中管理。")
    );
    assert!(!trash.folders.tree && trash.folders.create_disabled);

    let bare = SidebarView::project(&scene("live-visual"));
    assert_eq!(
        bare.folders.hint.as_deref(),
        Some("当前仓库还没有子文件夹。")
    );
    assert!(!bare.folders.tree && !bare.folders.create_disabled);
}
