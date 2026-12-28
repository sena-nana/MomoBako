//! 智能文件夹那段话：怎么写、点一个词在原地改、再加一条、换沿不沿用上一级。

use serde_json::json;

use crate::backend::services::repository::{Condition, EntryQuery};
use crate::shell::conditions::editor::{EditorMessage, Place};
use crate::shell::files::{FileSort, FilesMessage, SortField};
use crate::shell::sidebar::{SidebarEffect, SidebarSmartFolder};
use crate::shell::view_harness::ShellHarness;
use crate::shell::{ShellMessage, ShellViewModel, SidebarMessage, acceptance_scene};

fn folder(id: &str, items: Vec<Condition>) -> SidebarSmartFolder {
    SidebarSmartFolder {
        id: id.into(),
        parent_id: None,
        name: id.into(),
        query: EntryQuery::of(Condition::all(items)),
        inherits: true,
        detached_by_upgrade: false,
        children: Vec::new(),
    }
}

/// 打开「人物」，它在「参考」下面。
fn opened(detached: bool) -> ShellHarness {
    let tag = |name: &str| Condition::field("tags", "is", vec![name]);
    let mut child = folder(
        "人物",
        vec![
            Condition::field("asset.sizeBytes", "gte", json!(5 * 1024 * 1024)),
            Condition::field("media.shape", "is", vec!["portrait"]),
            Condition::none([tag("已用过")]),
        ],
    );
    child.parent_id = Some("参考".into());
    child.inherits = !detached;
    child.detached_by_upgrade = detached;
    let mut parent = folder("参考", vec![tag("参考")]);
    parent.children = vec![child];
    let mut model: ShellViewModel = acceptance_scene("live-files-plain");
    let repo_id = model.workspace.active_repo_id.clone().expect("资源库");
    model
        .sidebar
        .apply_smart_folders(&repo_id, Ok(vec![parent]));
    model.reduce(ShellMessage::Sidebar(SidebarMessage::OpenSmartFolder(
        "人物".into(),
    )));
    model.sidebar.take_effects();
    ShellHarness::mount(model)
}

fn settle(harness: &mut ShellHarness) {
    let messages = harness.take_messages();
    harness.settle(messages);
}

/// 存下来的最后一份条件。
fn saved(harness: &mut ShellHarness) -> Option<(EntryQuery, bool)> {
    let effects = harness.model.sidebar.take_effects().into_iter().rev();
    effects.into_iter().find_map(|effect| match effect {
        SidebarEffect::SaveSmartQuery(request) => Some((request.query, request.inherits)),
        _ => None,
    })
}

#[test]
fn a_word_is_edited_where_it_stands() {
    let mut harness = opened(false);
    let sentence = harness.keyed("smart-sentence").expect("那段话");
    for word in ["5 MB 以上", "竖图", "标了 已用过", "再加一条"] {
        assert!(harness.find(word).is_some(), "没有写「{word}」");
    }
    harness.assert_same_as_fresh_mount();
    let word = harness.node("改 竖图");
    harness.click_label("改 竖图");
    settle(&mut harness);
    let editing = harness.model.conditions.editing.as_ref().expect("正在改");
    assert_eq!(editing.place, Place::Smart("人物".into()));
    assert_eq!(editing.path, [1]);
    harness.apply(ShellMessage::Conditions(EditorMessage::Toggle(
        "landscape".into(),
    )));
    harness.flush();
    let (query, _) = saved(&mut harness).expect("马上存");
    assert!(format!("{query:?}").contains("landscape"));
    assert_eq!(harness.node("改 竖图 或 横图"), word, "改了值，词不重建");
    assert_eq!(harness.keyed("smart-sentence"), Some(sentence));
    assert!(harness.find("竖图 或 横图").is_some(), "字跟着变");
}

/// 上一级的条件算不算写在同一段话里，点了就换。
#[test]
fn inheriting_is_part_of_the_sentence() {
    let mut harness = opened(true);
    assert!(
        harness
            .find("升级时为了结果不变，上一级「参考」的条件已经写进这里，以后各改各的，")
            .is_some()
    );
    harness.click_label("改成也算");
    settle(&mut harness);
    assert_eq!(
        saved(&mut harness).map(|(_, inherits)| inherits),
        Some(true)
    );
    assert!(harness.find("上一级「参考」的条件也算，").is_some());
    harness.assert_same_as_fresh_mount();
}

/// 智能文件夹记着自己的顺序，页头照它写。
#[test]
fn the_order_belongs_to_the_folder() {
    let mut harness = opened(false);
    harness.apply(ShellMessage::Files(FilesMessage::SetSort(FileSort {
        field: SortField::Rating,
        descending: true,
    })));
    harness.flush();
    let (query, _) = saved(&mut harness).expect("存顺序");
    assert_eq!(query.sort[0].field, "rating");
    assert_eq!(query.sort[0].direction, "desc");
    assert!(harness.find("从高到低排成").is_some());
    assert_eq!(
        harness.model.files.sort,
        FileSort::default(),
        "目录的顺序不动"
    );
}
