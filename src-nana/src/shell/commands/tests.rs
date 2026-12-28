//! 快捷键和命令面板：挂完整壳层，从按键开始走，和生产 `input_event` 的先后一样。

use nana_ui::InputModifiers;

use super::super::ShellPage;
use super::super::view_harness::ShellHarness;
use super::*;

const PLAIN: InputModifiers = InputModifiers {
    alt: false,
    control: false,
    meta: false,
    shift: false,
};
const CONTROL: InputModifiers = InputModifiers {
    control: true,
    ..PLAIN
};
const SHIFT: InputModifiers = InputModifiers {
    shift: true,
    ..PLAIN
};

/// 列表模式的文件页：assets 文件夹、cover.png 和 notes/page.pdf，没有选择。
fn list_page() -> ShellHarness {
    let model = crate::shell::acceptance_scene("files-list-mode");
    ShellHarness::mount(model)
}

fn selected(harness: &ShellHarness) -> Vec<&str> {
    harness
        .model
        .files
        .selected_paths()
        .iter()
        .map(String::as_str)
        .collect()
}

/// 方向键一行一行移，Shift 扩成一段，Home / End 到头尾；焦点跟到选中的卡片上，Enter 打开它。
#[test]
fn arrow_keys_move_the_selection_and_enter_opens_it() {
    let mut harness = list_page();
    harness.shortcut("ArrowDown", PLAIN);
    assert_eq!(selected(&harness), ["assets"]);
    harness.shortcut("ArrowDown", PLAIN);
    assert_eq!(selected(&harness), ["cover.png"]);
    assert_eq!(harness.focused_label().as_deref(), Some("cover.png"));
    harness.shortcut("ArrowDown", SHIFT);
    assert_eq!(selected(&harness), ["cover.png", "notes/page.pdf"]);
    harness.shortcut("Home", PLAIN);
    assert_eq!(selected(&harness), ["assets"]);
    harness.shortcut("ArrowUp", PLAIN);
    assert_eq!(selected(&harness), ["assets"], "到头了不动");
    harness.shortcut("End", PLAIN);
    assert_eq!(selected(&harness), ["notes/page.pdf"]);

    harness.shortcut("ArrowUp", PLAIN);
    let opened = |harness: &ShellHarness| {
        let model = &harness.model;
        model
            .files
            .preview_open(model.inspect.target_path.as_deref())
    };
    assert!(!opened(&harness), "移到这一行只是选中");
    harness.shortcut("Enter", PLAIN);
    assert_eq!(
        harness.model.inspect.target_path.as_deref(),
        Some("cover.png")
    );
    assert!(opened(&harness), "Enter 打开预览，不只是选中");
}

/// 文件键：全选、重命名、切换展示方式和详情；预览页打开时文件键不再作用在看不见的列表上。
#[test]
fn file_shortcuts_follow_the_visible_list() {
    let mut harness = list_page();
    harness.shortcut("a", CONTROL);
    assert_eq!(selected(&harness).len(), 3);
    harness.shortcut("F2", PLAIN);
    assert_eq!(harness.model.files.dialog, FileDialog::RenameBatch);
    harness.shortcut("Escape", PLAIN);
    assert_eq!(harness.model.files.dialog, FileDialog::Closed);
    assert_eq!(selected(&harness).len(), 3, "先关对话框，选择留着");
    harness.shortcut("Escape", PLAIN);
    assert!(selected(&harness).is_empty(), "再按一次取消选择");
    harness.shortcut("Home", PLAIN);
    harness.shortcut("ArrowDown", PLAIN);
    harness.shortcut("3", CONTROL);
    assert_eq!(harness.model.files.display_mode, DisplayMode::Grid);
    harness.shortcut("i", CONTROL);
    assert!(harness.model.files.detail_hidden);
    harness.shortcut("F2", PLAIN);
    assert_eq!(harness.model.files.dialog, FileDialog::Rename);
    assert_eq!(harness.shortcut("Delete", PLAIN), 0, "对话框开着不触发");
    harness.press_escape();

    // 素材详情读回以后才换到预览页，夹具不读，直接换上。
    harness.shortcut("Enter", PLAIN);
    harness.model.page = ShellPage::SelectedFile;
    harness.sync();
    assert!(super::super::files_view::previewing(&harness.model));
    assert_eq!(harness.shortcut("Delete", PLAIN), 0, "预览页上不删列表里的");
}

/// 搜索框聚焦以后，编辑用的键归输入框，命令面板这类全局键照常。
#[test]
fn typing_keeps_the_editing_keys() {
    let mut harness = list_page();
    harness.shortcut("ArrowDown", PLAIN);
    harness.shortcut("f", CONTROL);
    let search = harness.input("全局搜索");
    assert_eq!(harness.focused(), Some(search));
    for (key, modifiers) in [
        ("Delete", PLAIN),
        ("Backspace", PLAIN),
        ("a", CONTROL),
        ("z", CONTROL),
        ("ArrowDown", PLAIN),
    ] {
        assert_eq!(harness.shortcut(key, modifiers), 0, "{key}");
    }
    assert_eq!(selected(&harness), ["assets"]);
    assert_eq!(harness.shortcut("k", CONTROL), 1);
    assert!(harness.model.commands.palette_open);
}

/// 回收站里 Delete 第一下只等确认，选择没变再按才彻底删除；改了选择要重新确认。
#[test]
fn permanent_delete_needs_a_second_press() {
    let mut harness = list_page();
    harness.model.workspace.panel = WorkspacePanel::Trash;
    harness.sync();
    let deletes = |harness: &mut ShellHarness| {
        harness
            .model
            .files
            .take_effects()
            .into_iter()
            .filter(|effect| matches!(effect, super::super::files::FilesEffect::Delete { .. }))
            .count()
    };
    harness.shortcut("End", PLAIN);
    harness.shortcut("Delete", PLAIN);
    assert!(harness.model.files.delete_armed());
    assert!(harness.find("确认彻底删除？").is_some());
    harness.shortcut("ArrowUp", PLAIN);
    assert!(!harness.model.files.delete_armed());
    harness.shortcut("Delete", PLAIN);
    assert_eq!(deletes(&mut harness), 0);
    harness.shortcut("Delete", PLAIN);
    assert_eq!(deletes(&mut harness), 1);
}

/// 面板打字过滤、Enter 执行第一条，执行以前先关掉自己。
#[test]
fn the_palette_runs_the_matching_command() {
    let mut harness = list_page();
    harness.shortcut("k", CONTROL);
    assert!(harness.find("命令面板").is_some());
    harness.type_text("设置");
    let typed = harness.take_messages();
    harness.settle(typed);
    harness.press_key("Enter");
    assert!(!harness.model.commands.palette_open);
    assert_eq!(harness.model.page, ShellPage::Settings);
}

/// 用别的叫法也搜得到，面板上写的还是表里的名字。
#[test]
fn the_palette_finds_commands_by_their_other_names() {
    for (typed, dialog) in [("重命名", FileDialog::Rename), ("拷贝", FileDialog::Copy)] {
        let mut harness = list_page();
        harness.shortcut("End", PLAIN);
        harness.shortcut("k", CONTROL);
        assert!(harness.find("重命名").is_none());
        harness.type_text(typed);
        let messages = harness.take_messages();
        harness.settle(messages);
        harness.press_key("Enter");
        assert_eq!(harness.model.files.dialog, dialog, "{typed}");
    }
    let mut harness = list_page();
    harness.shortcut("k", CONTROL);
    harness.type_text("偏好设置");
    let messages = harness.take_messages();
    harness.settle(messages);
    harness.press_key("Enter");
    assert_eq!(harness.model.page, ShellPage::Settings);
}

/// Escape 关掉面板，焦点回到打开以前的卡片。
#[test]
fn closing_the_palette_returns_the_focus() {
    let mut harness = list_page();
    harness.shortcut("End", PLAIN);
    let card = harness.focused();
    harness.shortcut("k", CONTROL);
    assert_ne!(harness.focused(), card);
    assert!(harness.press_escape());
    harness.flush();
    assert!(!harness.model.commands.palette_open);
    assert_eq!(harness.focused(), card);
}

/// 面板只列现在能用的命令，编号不重复。
#[test]
fn listed_commands_are_available_and_unique() {
    let harness = list_page();
    let entries = super::super::command_palette::entries(&harness.model);
    assert!(entries.iter().all(|entry| !entry.messages.is_empty()));
    let ids = entries
        .iter()
        .map(|entry| entry.item.action.as_str().to_string())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(ids.len(), entries.len());
    let listed = |command: Command| {
        let id = command.entry().id;
        ids.iter()
            .any(|action| action.split(' ').next() == Some(id))
    };
    assert!(!listed(Command::Rename), "没有选择时不列改名");
    assert!(listed(Command::Undo), "有没有可撤的由操作记录说");
    assert!(listed(Command::SelectAll));
}

/// 拿出去的几条走同一份取用描述；没有选择时不触发，整库导出只在面板里。
#[test]
fn the_taking_shortcuts_follow_the_selection() {
    let mut harness = list_page();
    assert_eq!(harness.shortcut("c", CONTROL), 0, "没有选择");
    harness.shortcut("a", CONTROL);
    harness.model.take.take_effects();
    let copied = harness.shortcut("c", CONTROL);
    assert!(copied > 0 && !harness.model.take.take_effects().is_empty());
    harness.shortcut("e", CONTROL);
    assert!(harness.model.take.export.dialog.is_some());
    assert_eq!(harness.shortcut("c", CONTROL), 0, "对话框开着不触发");
    harness.shortcut("Escape", PLAIN);
    assert!(harness.model.take.export.dialog.is_none());
    let library = Command::ExportLibrary;
    assert!(library.entry().keys.is_empty() && library.messages(&harness.model).is_some());
}

/// Ctrl+O 选文件，Ctrl+V 收剪贴板；在输入框里 Ctrl+V 是粘贴字，回收站里两个都不收。
#[test]
fn collecting_keys_work_only_where_things_can_be_collected() {
    let model = list_page().model;
    assert!(Command::AddFiles.messages(&model).is_some());
    assert!(Command::Paste.messages(&model).is_some());
    let mut trash = list_page().model;
    trash.reduce(ShellMessage::SetWorkspacePanel(WorkspacePanel::Trash));
    assert!(Command::AddFiles.messages(&trash).is_none());
    assert!(Command::Paste.messages(&trash).is_none());
}
