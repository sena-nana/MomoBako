//! 「继续」页的投影和界面。

use crate::shell::continue_list::{ContinueFilter, ContinueMessage};
use crate::shell::view_harness::ShellHarness;
use crate::shell::view_part_primary::RouteKey;
use crate::shell::view_part_sidebar::project::SidebarView;
use crate::shell::{ShellMessage, ShellViewModel};

use super::{AssetProgress, ContinueView, clock, stem};

fn scene(name: &str) -> ShellViewModel {
    crate::shell::acceptance_gap_models()
        .into_iter()
        .find(|(scene, _)| *scene == name)
        .map(|(_, model)| model)
        .unwrap_or_else(|| panic!("没有场景 {name}"))
}

#[test]
fn positions_and_names_read_like_the_player() {
    assert_eq!(clock(18 * 60_000 + 20_900), "18:20");
    assert_eq!(clock(4_328_000), "1:12:08");
    assert_eq!(clock(5_000), "0:05");
    assert_eq!(stem("城市漫游.mp4"), "城市漫游");
    assert_eq!(stem(".hidden"), ".hidden");
}

#[test]
fn rows_show_title_position_and_time() {
    let mut model = scene("continue-list");
    let view = ContinueView::project(&model);
    let line = |index: usize| {
        let row = &view.rows[index];
        (row.title.as_str(), row.position.as_str(), row.kind.action())
    };
    assert_eq!(line(0), ("海岸线 第 3 集", "18:20 / 44:05", "继续看"));
    assert_eq!(line(1), ("雨夜书店", "31:02 / 52:40", "继续听"));
    assert_eq!(line(2), ("植物志", "第 6 章", "继续读"));
    assert_eq!(line(3), ("城市漫游", "1:12:08 / 1:30:00", "继续看"));
    model.reduce(ShellMessage::Continue(ContinueMessage::SetFilter(
        ContinueFilter::Audio,
    )));
    let view = ContinueView::project(&model);
    assert_eq!(view.rows.len(), 1);
    assert!(view.status.empty.is_none());
}

#[test]
fn states_do_not_overlap() {
    let status = |name| ContinueView::project(&scene(name)).status;
    let empty = status("continue-empty");
    assert!(empty.empty.is_some() && !empty.loading && empty.error.is_empty());
    let loading = status("continue-loading");
    assert!(loading.loading && loading.empty.is_none());
    let failed = status("continue-failed");
    assert!(failed.empty.is_none() && !failed.loading && !failed.error.is_empty());
    let books = status("continue-books-empty");
    assert_eq!(books.empty.expect("空分段").0, "没有未完成的书");
}

/// 侧栏：有未完成的才写数字，进来以后是当前项，主区是自己的路由。
#[test]
fn the_sidebar_entry_counts_unfinished_entries() {
    let model = scene("continue-list");
    assert_eq!(SidebarView::project(&model).nav.shortcuts[4], (4, true));
    assert_eq!(RouteKey::of(&model), RouteKey::Continue);
    let mut harness = ShellHarness::mount(scene("continue-empty"));
    assert_eq!(sidebar_count(&harness), "", "没有未完成的不写 0");
    let generation = harness.model.continues.generation();
    harness.apply(ShellMessage::Continue(ContinueMessage::Loaded {
        generation,
        result: Ok(model.continues.entries().to_vec()),
    }));
    harness.flush();
    assert_eq!(sidebar_count(&harness), "4", "读回来以后当场写上");
}

/// 侧栏「继续」这一行里写着的计数。
fn sidebar_count(harness: &ShellHarness) -> String {
    let context = harness.document().context();
    let world = context.world();
    world
        .document_order(harness.document().document())
        .into_iter()
        .filter(|id| {
            context
                .assembly_path(*id)
                .is_some_and(|path| path.contains("/shortcut-continue/"))
        })
        .filter_map(|id| world.text(id).map(ToString::to_string))
        .filter(|word| word.chars().all(|letter| letter.is_ascii_digit()))
        .collect()
}

/// 进度变了只改那一行，行的节点不换。
#[test]
fn a_progress_update_keeps_the_row_nodes() {
    let mut harness = ShellHarness::mount(scene("continue-list"));
    let key = super::row_key("影片-海岸线-S01E03.mkv");
    let row = harness.keyed(&key).expect("行");
    let repo_id = harness
        .model
        .workspace
        .active_repo_id
        .clone()
        .expect("仓库");
    let mut progress = harness.model.continues.entries()[0].progress.clone();
    progress.position_ms = Some(20 * 60_000);
    harness.apply(ShellMessage::Continue(ContinueMessage::Recorded {
        repo_id,
        asset_id: "影片-海岸线-S01E03.mkv".into(),
        result: Ok(progress),
    }));
    harness.flush();
    assert_eq!(harness.keyed(&key).expect("行"), row);
    assert!(harness.find("20:00 / 44:05").is_some());
}

/// 在一行上按右键或菜单键出菜单；Escape 收起以后焦点回到那一行。
#[test]
fn the_row_menu_opens_from_mouse_and_keyboard_and_returns_the_focus() {
    let mut harness = ShellHarness::mount(scene("continue-list"));
    let key = super::row_key("影片-海岸线-S01E03.mkv");
    let row = harness.keyed(&key).expect("行");
    harness.right_click(row);
    assert!(harness.model.continues.menu.is_some());
    harness.press_escape();
    harness.finish_motion();
    harness.focus(row);
    harness.press_key("ContextMenu");
    assert!(harness.model.continues.menu.is_some());
    for label in ["标为已完成", "从头开始"] {
        assert!(harness.find(label).is_some(), "菜单缺少「{label}」");
    }
    assert!(harness.press_escape());
    harness.finish_motion();
    assert!(harness.model.continues.menu.is_none());
    assert_eq!(harness.focused(), harness.keyed(&key));
    harness.assert_same_as_fresh_mount();
}

/// 侧栏的计数真的画出来：框架不画直接挂在有文字的行下面的 `Text`，节点在、画面上没有。
#[test]
fn the_sidebar_count_is_painted() {
    let harness = ShellHarness::mount(scene("continue-list"));
    let context = harness.document().context();
    let painted = harness
        .document()
        .scene()
        .primitives()
        .filter(|primitive| {
            context
                .assembly_path(primitive.node)
                .is_some_and(|path| path.contains("/shortcut-continue/"))
        })
        .any(|primitive| format!("{:?}", primitive.kind).starts_with("Text { content: \"4\""));
    assert!(painted, "计数在画面上");
}

/// 文字书的位置是给机器接着读用的，写百分比；页码和时间照旧。
#[test]
fn a_machine_place_reads_as_a_percentage() {
    let progress = |label: &str| AssetProgress {
        status: "inProgress".into(),
        percent: 26.4,
        position_ms: None,
        duration_ms: None,
        position_label: Some(label.into()),
        last_opened_at: String::new(),
    };
    let place = crate::book_text::Place {
        section: 2,
        block: 11,
        char: 39,
    };
    assert_eq!(super::position_label(&progress(&place.label())), "26%");
    assert_eq!(super::position_label(&progress("第 48 页")), "第 48 页");
}
