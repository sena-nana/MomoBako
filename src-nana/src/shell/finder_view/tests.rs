//! 标题栏搜索框的测试：真的点进去、打字、用键盘选、点叉去掉，每一步都和新挂的文档一样。

use nana_ui::InputModifiers;

use super::KEY;
use crate::shell::view_harness::ShellHarness;
use crate::shell::{ShellViewModel, WorkspacePanel, acceptance_gap_models};

fn scene(name: &str) -> ShellViewModel {
    acceptance_gap_models()
        .into_iter()
        .find(|(scene, _)| *scene == name)
        .unwrap_or_else(|| panic!("没有场景 {name}"))
        .1
}

/// 把视图发出来的消息归约完。
fn drain(harness: &mut ShellHarness) {
    for _ in 0..4 {
        let messages = harness.take_messages();
        if messages.is_empty() {
            break;
        }
        for message in messages {
            harness.apply(message);
        }
        harness.flush();
    }
}

fn click(harness: &mut ShellHarness, id: nana_ui::runtime::StableNodeId) {
    harness.finish_motion();
    let (x, y) = harness.center(id);
    let messages = harness.click_messages(x, y);
    for message in messages {
        harness.apply(message);
    }
    harness.flush();
    drain(harness);
}

/// 点输入框打开面板，打字时输入框一直是同一个节点，焦点不丢；下移一条回车就选中它并收起。
#[test]
fn typing_and_enter_pick_a_suggestion() {
    let mut harness = ShellHarness::mount(scene("live-files-plain"));
    let input = harness.input("全局搜索");
    click(&mut harness, input);
    assert_eq!(harness.focused(), Some(input));
    assert!(harness.model.inspect.search_ui.finder.open);
    harness.type_text("红");
    drain(&mut harness);
    assert_eq!(harness.focused(), Some(input));
    assert_eq!(harness.input("全局搜索"), input);
    assert_eq!(harness.value(input), "红");
    assert!(harness.find("颜色 红色").is_some());
    harness.assert_same_as_fresh_mount();
    harness.press_key("Enter");
    drain(&mut harness);
    assert_eq!(harness.model.inspect.filters.colors, ["红色"]);
    assert_eq!(harness.model.workspace.panel, WorkspacePanel::SmartFolder);
    assert!(!harness.model.inspect.search_ui.finder.open);
    assert_eq!(harness.value(input), "");
    assert!(harness.find("去掉 红色").is_some());
}

/// 色点点了不收面板；框里的叉去掉那一条；点外面收起。
#[test]
fn dots_and_pills_work_inside_the_field() {
    let mut harness = ShellHarness::mount(scene("live-files-plain"));
    let input = harness.input("全局搜索");
    click(&mut harness, input);
    let dot = harness.node("蓝色");
    click(&mut harness, dot);
    assert_eq!(harness.model.inspect.filters.colors, ["蓝色"]);
    assert!(harness.model.inspect.search_ui.finder.open, "还能接着点");
    let remove = harness.node("去掉 蓝色");
    click(&mut harness, remove);
    assert!(harness.model.inspect.filters.colors.is_empty());
    harness.finish_motion();
    let messages = harness.click_messages(1000.0, 700.0);
    for message in messages {
        harness.apply(message);
    }
    harness.flush();
    drain(&mut harness);
    assert!(!harness.model.inspect.search_ui.finder.open);
    harness.assert_same_as_fresh_mount();
}

/// 面板开着时点放大镜旁边的空处：面板还在，刚打的字也在。
#[test]
fn clicking_the_field_keeps_the_draft() {
    let mut harness = ShellHarness::mount(scene("live-files-plain"));
    let input = harness.input("全局搜索");
    click(&mut harness, input);
    harness.type_text("红");
    drain(&mut harness);
    harness.finish_motion();
    let field = harness.keyed(KEY).expect("搜索框");
    let bounds = harness.document().context().world().layout_box(field);
    let bounds = bounds.expect("搜索框排好了");
    let messages = harness.click_messages(bounds.x + 14.0, bounds.y + bounds.height / 2.0);
    assert!(!messages.is_empty(), "点到了框");
    for message in messages {
        harness.apply(message);
    }
    harness.flush();
    drain(&mut harness);
    let finder = &harness.model.inspect.search_ui.finder;
    assert!(finder.open);
    assert_eq!(finder.text, "红");
    assert_eq!(harness.value(input), "红");
    harness.assert_same_as_fresh_mount();
}

/// 上下键走高亮，空着按退格去掉最后一条，删最后一个字的那一下不连着去掉。
#[test]
fn keys_walk_the_list_and_backspace_drops_a_condition() {
    let mut harness = ShellHarness::mount(scene("search-suggest"));
    let input = harness.input("全局搜索");
    harness.focus(input);
    drain(&mut harness);
    harness.shortcut("ArrowDown", InputModifiers::default());
    drain(&mut harness);
    assert_eq!(harness.model.inspect.search_ui.finder.highlighted, Some(1));
    harness.shortcut("Backspace", InputModifiers::default());
    drain(&mut harness);
    assert_eq!(harness.model.inspect.search_ui.finder.text, "");
    assert_eq!(harness.model.inspect.filters.colors, ["红色"]);
    harness.shortcut("Backspace", InputModifiers::default());
    drain(&mut harness);
    assert!(harness.model.inspect.filters.colors.is_empty());
}

/// Escape 收起面板，没提交的字不留，焦点离开输入框。
#[test]
fn escape_closes_the_panel_and_clears_the_draft() {
    let mut harness = ShellHarness::mount(scene("search-suggest"));
    let input = harness.input("全局搜索");
    harness.focus(input);
    drain(&mut harness);
    harness.press_escape();
    drain(&mut harness);
    assert!(!harness.model.inspect.search_ui.finder.open);
    assert_eq!(harness.value(input), "");
    assert_ne!(harness.focused(), Some(input));
    assert_eq!(harness.model.inspect.filters.colors, ["红色"], "条件还在");
}
