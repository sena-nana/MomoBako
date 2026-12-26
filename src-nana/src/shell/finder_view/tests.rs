//! 标题栏搜索框的测试：真的点进去、打字、用键盘选、点叉去掉，每一步都和新挂的文档一样。

use nana_ui::InputModifiers;

use super::KEY;
use crate::backend::services::repository::{FacetValue, FieldProfile, NumberSpread};
use crate::shell::conditions::editor::{EditorMessage, Place};
use crate::shell::conditions::fields::{COLOR, EXTENSION};
use crate::shell::view_harness::ShellHarness;
use crate::shell::{
    InspectEffect, InspectMessage, ShellMessage, ShellViewModel, WorkspacePanel, acceptance_scene,
};

fn scene(name: &str) -> ShellViewModel {
    acceptance_scene(name)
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
    assert_eq!(harness.model.inspect.criteria.chosen(COLOR), ["红色"]);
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
    assert_eq!(harness.model.inspect.criteria.chosen(COLOR), ["蓝色"]);
    assert!(harness.model.inspect.search_ui.finder.open, "还能接着点");
    let remove = harness.node("去掉 蓝色");
    click(&mut harness, remove);
    assert!(harness.model.inspect.criteria.chosen(COLOR).is_empty());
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
    assert_eq!(harness.model.inspect.criteria.chosen(COLOR), ["红色"]);
    harness.shortcut("Backspace", InputModifiers::default());
    drain(&mut harness);
    assert!(harness.model.inspect.criteria.chosen(COLOR).is_empty());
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
    assert_eq!(
        harness.model.inspect.criteria.chosen(COLOR),
        ["红色"],
        "条件还在"
    );
}

/// 在条件里点开的那一枚；交回取值，再归约完。
fn answer_values(harness: &mut ShellHarness, profile: FieldProfile) {
    let effects = harness.model.inspect.take_effects().into_iter().rev();
    let generation = effects.into_iter().find_map(|effect| match effect {
        InspectEffect::LoadFieldProfile { generation, .. } => Some(generation),
        _ => None,
    });
    harness.apply(ShellMessage::Conditions(EditorMessage::Loaded {
        generation: generation.expect("问取值"),
        result: Ok(profile),
    }));
    harness.flush();
    drain(harness);
}

fn profile(field: &str, values: &[&str]) -> FieldProfile {
    FieldProfile {
        repo_id: "acceptance-repo".into(),
        field: field.into(),
        total: 12,
        values: values
            .iter()
            .map(|value| FacetValue {
                value: value.to_string(),
                count: 3,
            })
            .collect(),
        distinct: values.len(),
        missing: 0,
        spread: None,
    }
}

/// 点小片在它下面改：挑一个取值马上生效，浮层和小片都还是原来的节点；Escape 收起，条件留着。
#[test]
fn a_pill_opens_its_editor_and_changes_apply_at_once() {
    let mut model = scene("live-files-plain");
    for (field, value) in [(EXTENSION, "png"), (COLOR, "红色")] {
        model.reduce(ShellMessage::Inspect(InspectMessage::ToggleValue {
            field: field.into(),
            value: value.into(),
        }));
    }
    let mut harness = ShellHarness::mount(model);
    let pill = harness.node("改 png");
    click(&mut harness, pill);
    answer_values(&mut harness, profile(EXTENSION, &["png", "psd"]));
    harness.assert_same_as_fresh_mount();
    let psd = harness.keyed("condition-value-psd").expect("psd 一行");
    click(&mut harness, psd);
    assert_eq!(
        harness.model.inspect.criteria.chosen(EXTENSION),
        ["png", "psd"]
    );
    assert_eq!(harness.keyed("condition-value-psd"), Some(psd));
    assert_eq!(harness.node("改 png 或 psd"), pill, "字变了，小片不重建");
    harness.assert_same_as_fresh_mount();

    // 点浮层外面先收起，再点另一枚换过去。
    let red = harness.node("改 红色");
    click(&mut harness, red);
    assert!(harness.model.conditions.editing.is_none());
    click(&mut harness, red);
    let editing = harness.model.conditions.editing.as_ref().expect("换到颜色");
    assert_eq!(editing.path, [1]);
    answer_values(&mut harness, profile(COLOR, &["红色", "蓝色"]));
    harness.assert_same_as_fresh_mount();
    harness.press_escape();
    drain(&mut harness);
    assert!(harness.model.conditions.editing.is_none());
    assert_eq!(harness.model.inspect.criteria.chosen(COLOR), ["红色"]);
    harness.assert_same_as_fresh_mount();
}

/// 数值用两头的滑块和输入框：打一个数按回车就算，拖着的时候节点不换。
#[test]
fn a_number_is_changed_by_typing_or_a_preset() {
    let mut harness = ShellHarness::mount(scene("live-files-plain"));
    harness.apply(ShellMessage::Conditions(EditorMessage::Add {
        place: Place::Search,
        field: "asset.sizeBytes".into(),
    }));
    harness.flush();
    let spread = NumberSpread {
        one_by_one: false,
        bounds: vec![0.0, 1_048_576.0, 10_485_760.0, 104_857_600.0],
        counts: vec![4, 6, 2],
        min: 0.0,
        max: 104_857_600.0,
    };
    let sizes = FieldProfile {
        spread: Some(spread),
        ..profile("asset.sizeBytes", &[])
    };
    answer_values(&mut harness, sizes);
    harness.assert_same_as_fresh_mount();
    let slider = harness.keyed("condition-slider").expect("滑块");
    let from = harness.input("最小");
    harness.focus(from);
    harness.type_text("5");
    drain(&mut harness);
    assert!(harness.model.inspect.criteria.is_empty(), "还没打完");
    harness.press_key("Enter");
    drain(&mut harness);
    let leaf = harness.model.inspect.criteria.leaf("asset.sizeBytes");
    assert_eq!(leaf.and_then(|leaf| leaf.value.as_f64()), Some(5_242_880.0));
    assert_eq!(harness.keyed("condition-slider"), Some(slider));
    assert_eq!(harness.input("最小"), from);
    harness.assert_same_as_fresh_mount();
}
