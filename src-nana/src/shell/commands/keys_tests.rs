//! 按键的写法、归属和换键：表对不对、改过的怎么存、冲突怎么说，和快捷键页上点一下按新的。

use std::collections::BTreeSet;

use nana_ui::InputModifiers;

use super::super::ShellPage;
use super::super::admin::AdminEffect;
use super::super::context_menu::MenuEntry;
use super::super::view_harness::ShellHarness;
use super::bindings::{Trouble, bindings, capturing, command_for};
use super::table::Command;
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

fn combo(text: &str) -> KeyCombo {
    KeyCombo::parse(text).unwrap_or_else(|| panic!("读不懂 {text}"))
}

/// 表里的枚举值有没有漏登记，编译器看不出来：最后一个枚举值的序号加一就是命令的个数。
#[test]
fn every_command_has_one_row() {
    let commands = TABLE
        .iter()
        .map(|entry| entry.command as usize)
        .collect::<BTreeSet<_>>();
    assert_eq!(commands.len(), TABLE.len());
    assert_eq!(commands.last(), Some(&(Command::Refresh as usize)));
    assert_eq!(commands.len(), Command::Refresh as usize + 1);
    let ids = TABLE.iter().map(|entry| entry.id).collect::<BTreeSet<_>>();
    assert_eq!(ids.len(), TABLE.len(), "编号不重复");
}

/// 默认按键写法规范、能当快捷键，一个键只归一条命令。
#[test]
fn default_keys_are_canonical_and_unique() {
    let mut seen = BTreeSet::new();
    for entry in &TABLE {
        for key in entry.keys {
            assert_eq!(combo(key).to_string(), *key);
            assert_eq!(combo(key).refusal(), None, "{key}");
            assert!(seen.insert(*key), "{key} 登记了两次");
        }
    }
}

#[test]
fn combos_read_and_write_one_spelling() {
    for (text, written) in [
        ("Ctrl+n", "Ctrl+N"),
        ("Shift+Ctrl+Escape", "Ctrl+Shift+Esc"),
        ("Ctrl+Shift+=", "Ctrl+="),
        ("Alt+ArrowUp", "Alt+Up"),
        ("Ctrl+-", "Ctrl+-"),
    ] {
        assert_eq!(combo(text).to_string(), written);
    }
    for text in ["", "Ctrl+", "Hyper+A"] {
        assert_eq!(KeyCombo::parse(text), None, "{text}");
    }
    for text in ["A", "Shift+A", "7", "Space", "Up", "Shift+Home"] {
        assert!(combo(text).refusal().is_some(), "{text} 不能单独当快捷键");
    }
    for text in ["Ctrl+A", "Alt+Up", "F8", "Insert", "Ctrl+Space"] {
        assert_eq!(combo(text).refusal(), None, "{text}");
    }
    assert!(combo("F2").safe_while_typing());
    assert!(!combo("Delete").safe_while_typing());
}

/// 快捷键页。
fn keys_page() -> ShellHarness {
    let mut model = crate::shell::acceptance_scene("files-list-mode");
    model.reduce(ShellMessage::Command(CommandMessage::OpenKeys));
    model.admin.take_effects();
    ShellHarness::mount(model)
}

fn click_key(harness: &mut ShellHarness, command: Command) {
    let key = format!("keys-key-{}", command.entry().id);
    let button = harness.keyed(&key).expect("按键");
    let (x, y) = harness.center(button);
    let messages = harness.click_messages(x, y);
    harness.settle(messages);
}

fn saves(harness: &mut ShellHarness) -> usize {
    let effects = harness.model.admin.take_effects();
    let save = |effect: &&AdminEffect| matches!(effect, AdminEffect::SaveSettings);
    effects.iter().filter(save).count()
}

/// 点一下按键，按新的就换上、写进设置，页面、菜单和面板都写新的；换掉的旧键不再管用。
#[test]
fn a_new_key_replaces_the_old_one_everywhere() {
    let mut harness = keys_page();
    assert!(harness.find("全部恢复原样").is_none());
    click_key(&mut harness, Command::Rename);
    assert!(harness.find("按下新的键").is_some());
    harness.shortcut("r", CONTROL);
    assert!(capturing(&harness.model).is_none());
    assert_eq!(harness.model.settings.shortcuts["file.rename"], ["Ctrl+R"]);
    assert_eq!(saves(&mut harness), 1);
    assert!(harness.find("Ctrl+R").is_some());
    assert!(
        harness
            .find("点右边的键，按下新的就换。改过 1 处，")
            .is_some()
    );
    let settings = &harness.model.settings;
    assert_eq!(
        command_for(settings, &combo("Ctrl+R")),
        Some(Command::Rename)
    );
    assert_eq!(command_for(settings, &combo("F2")), None);
    assert_eq!(key_text(settings, Command::Rename), "Ctrl+R");

    harness.model.page = ShellPage::FileList;
    harness.sync();
    harness.shortcut("End", PLAIN);
    harness.shortcut("F2", PLAIN);
    assert_eq!(harness.model.files.dialog, FileDialog::Closed);
    harness.shortcut("r", CONTROL);
    assert_eq!(harness.model.files.dialog, FileDialog::Rename);
}

/// 键已经是别的命令的：先说是哪一条，另按一个就换成说那一个；同一个再按一次才换过来。
#[test]
fn a_taken_key_names_its_command_before_moving() {
    let mut harness = keys_page();
    click_key(&mut harness, Command::CopyTo);
    harness.shortcut("i", CONTROL);
    assert!(
        harness
            .find("Ctrl+I 是「显示或隐藏详情」，再按一次就换过来")
            .is_some()
    );
    harness.shortcut("b", CONTROL);
    assert_eq!(
        capturing(&harness.model).and_then(|capture| capture.trouble.clone()),
        Some(Trouble::Taken(combo("Ctrl+B"), Command::ToggleSidebar))
    );
    assert!(harness.model.settings.shortcuts.is_empty());
    harness.shortcut("b", CONTROL);
    let settings = &harness.model.settings;
    assert_eq!(settings.shortcuts.len(), 1, "只有换上的那一条写进设置");
    assert_eq!(key_text(settings, Command::CopyTo), "Ctrl+B");
    assert_eq!(key_text(settings, Command::ToggleSidebar), "");

    harness.click_label("全部恢复原样");
    let settings = &harness.model.settings;
    assert!(settings.shortcuts.is_empty());
    assert_eq!(key_text(settings, Command::ToggleSidebar), "Ctrl+B");
    assert_eq!(saves(&mut harness), 1, "第一次在写，后面的等它写完");
}

/// 单按字母不行，Esc 不换了，用键盘点的按钮也能收回车。
#[test]
fn typing_keys_are_refused_and_escape_gives_up() {
    let mut harness = keys_page();
    click_key(&mut harness, Command::CopyTo);
    harness.shortcut("a", PLAIN);
    assert!(
        harness
            .find("光按 A 和打字分不开，要配上 Ctrl 或 Alt")
            .is_some()
    );
    harness.shortcut("Shift", PLAIN);
    assert!(capturing(&harness.model).is_some(), "光按修饰键不算");
    assert!(harness.press_escape());
    assert!(capturing(&harness.model).is_none());
    assert!(harness.model.settings.shortcuts.is_empty());

    harness.shortcut("Enter", PLAIN);
    assert!(capturing(&harness.model).is_some(), "回车点开");
    harness.shortcut("Enter", CONTROL);
    assert!(capturing(&harness.model).is_none());
    assert_eq!(
        key_text(&harness.model.settings, Command::CopyTo),
        "Ctrl+Enter"
    );
}

/// 改回默认的键就不算改过，重做的别名一起回来；离开这一页就不再等。
#[test]
fn going_back_to_the_default_leaves_nothing_behind() {
    let mut harness = keys_page();
    let send = |harness: &mut ShellHarness, message| {
        harness.settle(vec![ShellMessage::Command(message)]);
    };
    for key in ["Ctrl+U", "Ctrl+Y"] {
        send(&mut harness, CommandMessage::CaptureKey(Command::Redo));
        send(&mut harness, CommandMessage::KeyPressed(combo(key)));
    }
    let settings = &harness.model.settings;
    assert!(settings.shortcuts.is_empty());
    assert_eq!(
        command_for(settings, &combo("Ctrl+Shift+Z")),
        Some(Command::Redo)
    );
    send(&mut harness, CommandMessage::CaptureKey(Command::Redo));
    harness.model.page = ShellPage::FileList;
    assert!(capturing(&harness.model).is_none());
}

/// 手改的设置：改过的先占，默认的让开；读不懂的键和不认识的编号不用，恢复原样时不认识的留着。
#[test]
fn hand_written_settings_never_give_one_key_to_two_commands() {
    let mut model = crate::shell::acceptance_scene("files-list-mode");
    let written = [
        ("file.copy-to", vec!["F5", "Hyper+Q"]),
        ("view.enlarge", vec!["F5"]),
        ("future.command", vec!["Ctrl+9"]),
    ];
    model.settings.shortcuts = written
        .into_iter()
        .map(|(id, keys)| (id.into(), keys.into_iter().map(String::from).collect()))
        .collect();
    let mut seen = Vec::new();
    for (_, keys) in bindings(&model.settings) {
        for key in keys {
            assert!(!seen.contains(&key), "{key} 归了两条命令");
            seen.push(key);
        }
    }
    let holder = command_for(&model.settings, &combo("F5"));
    assert_eq!(holder, Some(Command::CopyTo));
    assert_eq!(command_for(&model.settings, &combo("Ctrl+9")), None);
    model.reduce(ShellMessage::Command(CommandMessage::RestoreKeys));
    assert_eq!(model.settings.shortcuts.len(), 1);
}

/// 输入框里：能用的那几条换成会改字的键以后，在输入框里不触发。
#[test]
fn a_rebound_key_does_not_steal_typing() {
    let mut harness = keys_page();
    let shortcuts = &mut harness.model.settings.shortcuts;
    shortcuts.insert("go.palette".into(), vec!["Insert".into()]);
    harness.model.page = ShellPage::FileList;
    harness.sync();
    harness.shortcut("f", CONTROL);
    harness.shortcut("Insert", PLAIN);
    assert!(!harness.model.commands.palette_open, "焦点在搜索框里");
}

/// 从设置页的那个词进快捷键页；右键菜单写的是改过以后的按键。
#[test]
fn the_settings_page_leads_here_and_menus_show_the_new_key() {
    let mut harness = ShellHarness::mount(ShellViewModel::for_page(ShellPage::Settings));
    harness.click_label("快捷键");
    assert_eq!(harness.model.page, ShellPage::Keys);

    let mut model = crate::shell::acceptance_scene("files-list-mode");
    let shortcuts = &mut model.settings.shortcuts;
    shortcuts.insert("file.rename".into(), vec!["Ctrl+R".into()]);
    let entry = MenuEntry::command("rename", Command::Rename, &model, None);
    assert_eq!(
        (entry.label.as_str(), entry.key.as_str()),
        ("改名", "Ctrl+R")
    );
    model.workspace.panel = WorkspacePanel::Trash;
    assert_eq!(Command::Delete.label(&model), "彻底删除");
}

/// 三列等宽排开，按键贴着自己那一列的右边，不压到下一列；窄了排成一列。
#[test]
fn columns_never_overlap() {
    let right = |harness: &ShellHarness, command: Command| {
        let key = format!("keys-key-{}", command.entry().id);
        let node = harness.keyed(&key).expect("按键");
        let bounds = harness.document().context().world().layout_box(node);
        let bounds = bounds.expect("布局盒");
        bounds.x + bounds.width
    };
    for (width, columns) in [(1440.0, 3), (900.0, 1)] {
        let mut model = crate::shell::acceptance_scene("files-list-mode");
        model.reduce(ShellMessage::Command(CommandMessage::OpenKeys));
        let harness = ShellHarness::mount_at(model, width, 900.0);
        let mut edges = [Command::CreateFolder, Command::Filter, Command::Refresh]
            .map(|command| right(&harness, command).round() as i32)
            .to_vec();
        edges.dedup();
        assert_eq!(edges.len(), columns, "{width}：{edges:?}");
        assert!(edges.iter().all(|edge| *edge as f32 <= width));
        if columns == 3 {
            let step = edges[1] - edges[0];
            assert!(
                (edges[2] - edges[1] - step).abs() <= 1,
                "三列等宽：{edges:?}"
            );
        }
    }
}
