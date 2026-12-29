//! 按键的写法、归属和换键：表对不对、改过的怎么存、冲突怎么说，和快捷键页上点一下按新的。

use std::collections::BTreeSet;

use nana_ui::InputModifiers;

use super::super::ShellPage;
use super::super::admin::AdminEffect;
use super::super::context_menu::MenuEntry;
use super::super::view_harness::ShellHarness;
use super::bindings::{Trouble, bindings, capturing, changed, clashes, command_for};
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

fn send(model: &mut ShellViewModel, message: CommandMessage) {
    model.reduce(ShellMessage::Command(message));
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
    // 高到全部按键都在屏幕里，点得到。
    ShellHarness::mount_at(model, 1440.0, 1200.0)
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

/// 单按字母不行，Esc 不换了，用键盘点的按钮也能收回车。别的条目的按钮不行，见下一条。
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
    let both = InputModifiers {
        shift: true,
        ..CONTROL
    };
    harness.shortcut("Enter", both);
    assert!(capturing(&harness.model).is_none());
    assert_eq!(
        key_text(&harness.model.settings, Command::CopyTo),
        "Ctrl+Shift+Enter"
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
    let left = &model.settings.shortcuts;
    assert_eq!(left.len(), 2, "不认识的编号和读不懂的写法留着");
    assert_eq!(left["file.copy-to"], ["Hyper+Q"]);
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

/// 「取消选择」和「打开」默认用 Esc 和回车：换掉以后按原来的键，单独就换得回来。
#[test]
fn escape_and_enter_can_be_given_back() {
    let mut harness = keys_page();
    for (command, key) in [
        (Command::ClearSelection, "Escape"),
        (Command::OpenSelected, "Enter"),
    ] {
        click_key(&mut harness, command);
        harness.shortcut("u", CONTROL);
        assert_eq!(key_text(&harness.model.settings, command), "Ctrl+U");
        click_key(&mut harness, command);
        harness.shortcut(key, PLAIN);
        assert!(capturing(&harness.model).is_none(), "{key} 收下了");
        assert!(harness.model.settings.shortcuts.is_empty(), "回到默认");
    }
}

/// 正在等一条时用 Tab 走到另一条按回车：换成等那一条，这一下回车不当成谁的新键。
#[test]
fn pressing_another_key_button_only_moves_the_wait() {
    let mut harness = keys_page();
    for key in ["Enter", " "] {
        click_key(&mut harness, Command::Undo);
        harness.shortcut("Tab", PLAIN);
        assert_eq!(harness.focused(), harness.keyed("keys-key-edit.redo"));
        harness.shortcut(key, PLAIN);
        let capture = capturing(&harness.model).expect("还在等");
        assert_eq!((capture.command, &capture.trouble), (Command::Redo, &None));
    }
    assert!(harness.model.settings.shortcuts.is_empty());
}

/// 写了却一个都读不懂的用默认的；换键和恢复原样时原文留着；两条写了同一个键找得出来。
#[test]
fn unreadable_keys_fall_back_and_stay_written() {
    let mut model = crate::shell::acceptance_scene("files-list-mode");
    let shortcuts = &mut model.settings.shortcuts;
    shortcuts.insert("file.rename".into(), vec!["Hyper+R".into()]);
    shortcuts.insert("view.detail".into(), Vec::new());
    shortcuts.insert("view.enlarge".into(), vec!["F5".into()]);
    shortcuts.insert("view.shrink".into(), vec!["F5".into()]);
    assert_eq!(key_text(&model.settings, Command::Rename), "F2");
    assert_eq!(key_text(&model.settings, Command::ToggleDetail), "");
    assert_eq!(changed(&model.settings), 3, "读不懂的不算改过");
    assert_eq!(
        clashes(&model.settings),
        [(
            combo("F5"),
            Command::EnlargeThumbnails,
            Command::ShrinkThumbnails
        )]
    );

    send(&mut model, CommandMessage::OpenKeys);
    for (key, written) in [
        ("Ctrl+R", vec!["Ctrl+R", "Hyper+R"]),
        ("F2", vec!["Hyper+R"]),
    ] {
        send(&mut model, CommandMessage::CaptureKey(Command::Rename));
        send(&mut model, CommandMessage::KeyPressed(combo(key)));
        assert_eq!(model.settings.shortcuts["file.rename"], written);
        assert_eq!(key_text(&model.settings, Command::Rename), key);
    }
    send(&mut model, CommandMessage::RestoreKeys);
    assert_eq!(model.settings.shortcuts.len(), 1);
    assert_eq!(changed(&model.settings), 0);
}

/// 记的是键不是打出来的字：Shift、Option 和别的文字的键盘布局不改变它。
#[test]
fn combos_name_the_key_not_the_character() {
    let shift = InputModifiers {
        shift: true,
        ..CONTROL
    };
    let option = InputModifiers { alt: true, ..PLAIN };
    for (physical, logical, modifiers, written) in [
        ("Digit1", "!", shift, "Ctrl+Shift+1"),
        ("Digit1", "&", CONTROL, "Ctrl+1"),
        ("Equal", "=", CONTROL, "Ctrl+="),
        ("Equal", "+", shift, "Ctrl+="),
        ("NumpadAdd", "+", CONTROL, "Ctrl+="),
        ("Minus", "_", shift, "Ctrl+Shift+-"),
        ("Comma", "<", shift, "Ctrl+Shift+,"),
        ("KeyQ", "a", CONTROL, "Ctrl+A"),
        ("KeyW", ",", CONTROL, "Ctrl+,"),
        ("KeyA", "ф", CONTROL, "Ctrl+A"),
        ("KeyA", "å", option, "Alt+A"),
        ("KeyE", "Dead", option, "Alt+E"),
        ("Digit2", "™", option, "Alt+2"),
        ("Space", "\u{a0}", option, "Alt+Space"),
        ("ArrowUp", "ArrowUp", option, "Alt+Up"),
        ("Unidentified", "!", shift, "Ctrl+Shift+!"),
    ] {
        let input = KeyInput {
            physical: nana_ui_platform::PhysicalKey(physical.into()),
            logical: nana_ui_platform::LogicalKey(logical.into()),
            state: KeyState::Pressed,
            repeat: false,
            modifiers,
        };
        let read = KeyCombo::of(&input).map(|combo| combo.to_string());
        assert_eq!(read.as_deref(), Some(written), "{physical} 打出 {logical}");
    }
}

/// 登记给系统的键按虚拟键码说；光按会抢走别的软件的键不收。
#[test]
fn global_keys_need_a_modifier_and_a_known_key() {
    let code = |text: &str| combo(text).system_key().map(|(_, code)| code);
    for (text, expected) in [
        ("Alt+Shift+S", 0x53),
        ("Ctrl+1", 0x31),
        ("Ctrl+F1", 0x70),
        ("Ctrl+F24", 0x87),
        ("Alt+PrintScreen", 0x2c),
        ("Ctrl+-", 0xbd),
    ] {
        assert_eq!(code(text), Some(expected), "{text}");
        assert_eq!(combo(text).global_refusal(), None, "{text}");
    }
    let (held, _) = combo("Alt+Shift+S").system_key().expect("held");
    assert_eq!((held.ctrl, held.alt, held.shift), (false, true, true));
    assert_eq!(combo("PrintScreen").global_refusal(), None);
    assert!(combo("F5").global_refusal().is_some(), "别的软件也用 F5");
    assert!(combo("Ctrl+ф").global_refusal().is_some());
}

/// 换全局键时光按 F5 不收；登记不上的原因写在那一行，换好了就没有。
#[test]
fn the_keys_page_tells_why_a_global_key_does_not_work() {
    let mut model = crate::shell::acceptance_scene("files-list-mode");
    send(&mut model, CommandMessage::OpenKeys);
    send(&mut model, CommandMessage::CaptureKey(Command::Shoot));
    send(&mut model, CommandMessage::KeyPressed(combo("F5")));
    let trouble = capturing(&model).and_then(|capture| capture.trouble.clone());
    assert!(matches!(trouble, Some(Trouble::Refused(_))), "{trouble:?}");
    send(&mut model, CommandMessage::KeyPressed(combo("Ctrl+Alt+S")));
    assert_eq!(key_text(&model.settings, Command::Shoot), "Ctrl+Alt+S");

    let told = |model: &ShellViewModel| bindings::global_trouble(model, Command::Shoot);
    if !crate::screenshot::SUPPORTED {
        assert_eq!(told(&model), crate::screenshot::UNSUPPORTED);
        assert!(global_keys_wanted(&model).is_empty());
        assert!(Command::Shoot.messages(&model).is_none(), "面板里不列");
        return;
    }
    assert_eq!(
        global_keys_wanted(&model),
        [(Command::Shoot, combo("Ctrl+Alt+S"))]
    );
    note_global_keys(&mut model, vec![(Command::Shoot, "被占着".into())]);
    assert_eq!(told(&model), "被占着");
    send(&mut model, CommandMessage::CaptureKey(Command::Shoot));
    assert!(global_keys_wanted(&model).is_empty(), "换键时先还给系统");
}
