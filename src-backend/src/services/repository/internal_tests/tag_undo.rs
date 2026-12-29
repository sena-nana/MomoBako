//! 标签改动撤销和重做时，用户后来又动过、名字后来又改过的情况：该退的退干净，退不了的说出来，不多退也不漏退。

use super::operation::{apply, undo_operation};
use super::tag_change::{change, everything, request, run};
use super::tags::Desk;
use super::*;
use serde_json::json;
use std::cell::Cell;

const RENAMED: &str = "后来又改了名，先撤那一次";

fn undo(desk: &Desk, operation_id: &str) -> OperationOutcome {
    undo_operation(desk.state(), &desk.bench.repo_id, operation_id)
}

fn undone(desk: &Desk, operation_id: &str) {
    assert_eq!(undo(desk, operation_id).failures, []);
}

fn renamed(desk: &Desk, from: &str, into: &str) -> String {
    let done = change(desk, &[from], Some(into));
    done.operation_id.expect("operation")
}

fn groups(desk: &Desk) -> Vec<Vec<String>> {
    let list = desk.state().list_tags(&desk.repo_id()).expect("list");
    list.groups.into_iter().map(|group| group.tags).collect()
}

/// 改了两次名，先撤前一次：退不了就说退不了、还算做完的；后一次撤了，前一次还能再撤，一样不差。
#[test]
fn renames_undone_out_of_order_come_all_the_way_back() {
    let desk = Desk::new("tags-undo-order");
    desk.everywhere();
    let before = everything(&desk);
    let first = renamed(&desk, "角色", "甲");
    let middle = everything(&desk);
    let second = renamed(&desk, "甲", "乙");
    let after = everything(&desk);

    let outcome = undo(&desk, &first);
    assert_eq!(outcome.changed, 0);
    assert!(outcome
        .failures
        .iter()
        .any(|failure| failure.error == RENAMED));
    assert_eq!(
        outcome.operation.expect("operation").state,
        OperationState::Done
    );
    assert_eq!(everything(&desk), after, "什么都没动");
    undone(&desk, &second);
    assert_eq!(everything(&desk), middle);
    undone(&desk, &first);
    assert_eq!(everything(&desk), before);

    // 重做也一样：前一次没重做，后一次先重做就停下说清楚。
    let redo = |operation: &str| {
        let state = desk.state();
        let repo_id = &desk.bench.repo_id;
        apply(state, repo_id, OperationAction::Redo, Some(operation)).expect("redo")
    };
    assert_eq!(redo(&first).failures, []);
    assert_eq!(everything(&desk), middle);
    assert_eq!(redo(&second).failures, []);
    assert_eq!(everything(&desk), after);
}

/// 去掉组以后标签改了名：组先回来，改名撤了标签才回得去，组里不会留下撤掉的新名字。
#[test]
fn a_group_never_keeps_a_name_that_was_undone() {
    let desk = Desk::new("tags-undo-group");
    desk.group("题材", &["蓝", "街景"]);
    let deleted = desk.state().delete_tag_group(&desk.repo_id(), "题材");
    let deleted = deleted.expect("delete").operation_id.expect("operation");
    let rename = renamed(&desk, "蓝", "青");
    let outcome = undo(&desk, &deleted);
    assert_eq!(outcome.failures.len(), 1);
    assert_eq!(outcome.failures[0].error, RENAMED);
    assert_eq!(groups(&desk), [["街景"]]);
    undone(&desk, &rename);
    undone(&desk, &deleted);
    assert_eq!(groups(&desk), [["蓝", "街景"]]);
}

/// 用户已经把新名字去掉的，撤改名不会把旧名字加回来；重做也不会把新名字加上。
#[test]
fn a_tag_the_user_took_off_stays_off() {
    let desk = Desk::new("tags-undo-taken-off");
    let rename = renamed(&desk, "角色", "主角");
    desk.untag("图/a.png", &["主角"]);
    undone(&desk, &rename);
    assert_eq!(desk.tags("图/a.png"), ["蓝"]);
    assert_eq!(desk.tags("图/b.png"), ["人物", "角色"]);

    let desk = Desk::new("tags-redo-taken-off");
    let rename = renamed(&desk, "角色", "主角");
    undone(&desk, &rename);
    desk.untag("图/a.png", &["角色"]);
    let state = desk.state();
    apply(
        state,
        &desk.bench.repo_id,
        OperationAction::Redo,
        Some(&rename),
    )
    .expect("redo");
    assert_eq!(desk.tags("图/a.png"), ["蓝"]);
    assert_eq!(desk.tags("图/b.png"), ["人物", "主角"]);
}

/// 用户自己打的旧名字没有换，撤了就是撤了，重做还是它。
#[test]
fn an_old_name_the_user_typed_is_undone_as_typed() {
    let desk = Desk::new("tags-undo-typed");
    renamed(&desk, "角色", "人物");
    for path in ["图/a.png", "图/内/c.png"] {
        let before = desk.tags(path);
        let typed = desk.tag(path, &["角色"]);
        let after = desk.tags(path);
        assert!(after.contains(&"角色".to_string()));
        undone(&desk, &typed);
        assert_eq!(desk.tags(path), before, "{path}");
        desk.bench.redo();
        assert_eq!(desk.tags(path), after, "{path}");
    }
}

/// 并完以后用户又改了智能文件夹的条数、文件夹标签多加了一个、动作停用了：那些留着，标签照退。
#[test]
fn later_edits_beside_the_tag_stay_and_do_not_block() {
    let desk = Desk::new("tags-undo-beside");
    desk.everywhere();
    let merge = renamed(&desk, "角色", "人物");
    let connection = super::grouping::open(desk.state(), &desk.bench.repo_id);
    connection
        .execute(
            "UPDATE smart_folders SET query_json = json_set(query_json, '$.limit', 20)
             WHERE name = '高评分参考'",
            [],
        )
        .expect("limit");
    connection
        .execute("UPDATE repository_actions SET enabled = 0", [])
        .expect("off");
    connection
        .execute("UPDATE repository_action_steps SET label = '新说法'", [])
        .expect("label");
    desk.folder_tags("图", &["人物", "收来的", "后加的"]);
    let registry = open_registry_connection(&desk.state().registry_path).expect("registry");
    registry
        .execute(
            "UPDATE watch_rules SET tags_json = '[\"人物\",\"盯着的\"]'",
            [],
        )
        .expect("watch");

    undone(&desk, &merge);
    let rows = everything(&desk);
    let row = |start: &str| rows.iter().find(|row| row.starts_with(start)).expect("row");
    let smart = row("smart 高评分参考");
    assert!(smart.contains("角色") && smart.contains("20"), "{smart}");
    let folder = rows
        .iter()
        .find(|row| row.contains("后加的"))
        .expect("tags");
    assert!(folder.ends_with(&json!(["角色", "收来的", "后加的"]).to_string()));
    assert!(row("watch ").ends_with(&json!(["角色", "盯着的"]).to_string()));
    assert!(row("action 整理新图 0").contains("角色"));
    let step = row("step ");
    assert!(step.contains("角色") && step.contains("新说法"), "{step}");
}

/// 改过的那一件途中又被加上旧名字，再改一次；用户同时加的别的标签，撤的时候留着。
#[test]
fn an_old_name_that_comes_back_meanwhile_is_changed_again() {
    let desk = Desk::new("tags-again");
    let rounds = Cell::new(0);
    let locked = |work: &mut dyn FnMut() -> Result<(), String>| {
        work()?;
        rounds.set(rounds.get() + 1);
        if rounds.get() <= 2 {
            desk.tag("图/a.png", &["角色", "途中加的"]);
        }
        Ok(())
    };
    let job = TagChange {
        state: desk.state(),
        cancellation: &NeverCancelled,
        report: &|_| {},
        locked: &locked,
    };
    let done = job.run(request(&desk, &["角色"], Some("人物")));
    let done = done.expect("change");
    assert_eq!((done.failures, done.change_id), (Vec::new(), None));
    let sorted = |path: &str| {
        let mut tags = desk.tags(path);
        tags.sort();
        tags
    };
    assert_eq!(sorted("图/a.png"), ["人物", "蓝", "途中加的"]);
    undone(&desk, &done.operation_id.expect("operation"));
    assert_eq!(sorted("图/a.png"), ["蓝", "角色", "途中加的"]);
}

/// 有东西一直在写旧名字：改几次就停，留着没做完，不会没完没了。
#[test]
fn a_name_that_keeps_coming_back_is_given_up_after_a_while() {
    let desk = Desk::new("tags-again-forever");
    let locked = |work: &mut dyn FnMut() -> Result<(), String>| {
        work()?;
        if !desk.tags("图/a.png").contains(&"角色".to_string()) {
            desk.tag("图/a.png", &["角色"]);
        }
        Ok(())
    };
    let job = TagChange {
        state: desk.state(),
        cancellation: &NeverCancelled,
        report: &|_| {},
        locked: &locked,
    };
    let done = job.run(request(&desk, &["角色"], Some("人物")));
    let done = done.expect("change");
    assert_eq!(done.failures.len(), 1);
    assert_eq!(done.failures[0].path, "图/a.png");
    let again = TagChangeRequest {
        change_id: done.change_id,
        ..request(&desk, &[], None)
    };
    let done = run(&desk, again, &NeverCancelled).expect("resume");
    assert_eq!((done.failures, done.change_id), (Vec::new(), None));
}

/// 批量写标签：用户在桌面上打的旧名字照写，别的来源写的换成新名字。
#[test]
fn a_batch_replaces_old_names_unless_the_user_typed_them() {
    let desk = Desk::new("tags-batch-source");
    renamed(&desk, "角色", "人物");
    for (source, expected) in [
        (None, "角色"),
        (Some("desktop.batch"), "角色"),
        (Some("plugin.tagger"), "人物"),
    ] {
        desk.untag("图/a.png", &["角色", "人物"]);
        let request = MetadataBatchRequest {
            repo_id: desk.repo_id(),
            asset_ids: vec![desk.bench.id("图/a.png").to_string()],
            rating: None,
            adopt_candidates: false,
            add_tags: vec!["角色".to_string()],
            remove_tags: Vec::new(),
            patches: Vec::new(),
            group: None,
            link: None,
            source: source.map(str::to_string),
        };
        desk.state().update_metadata_batch(request).expect("batch");
        assert_eq!(desk.tags("图/a.png"), ["蓝", expected], "{source:?}");
    }
}

/// 每个标签组现在的标签，按组的编号。
fn grouped(desk: &Desk) -> BTreeMap<String, Vec<String>> {
    let list = desk.state().list_tags(&desk.repo_id()).expect("list");
    let groups = list.groups.into_iter();
    groups.map(|group| (group.group_id, group.tags)).collect()
}

fn grouped_as(groups: [(&str, &[&str]); 2]) -> BTreeMap<String, Vec<String>> {
    let list = |tags: &[&str]| tags.iter().map(|tag| tag.to_string()).collect();
    let groups = groups.into_iter();
    groups
        .map(|(group, tags)| (group.to_string(), list(tags)))
        .collect()
}

/// 改名以后用户把新名字换了组、拿出了组，或者给没有组的放进了组：撤改名时旧名字接新名字现在的位置，
/// 重做反过来也一样；哪个组里都不留没有素材在用的名字。
#[test]
fn undoing_a_rename_keeps_the_group_the_user_chose_since() {
    let desk = |name: &str, first: &[&str]| {
        let desk = Desk::new(name);
        desk.group("甲组", first);
        desk.group("乙组", &["街景"]);
        desk
    };
    let put = |desk: &Desk, tag: &str, group: &str| {
        let request = TagSaveRequest {
            repo_id: desk.repo_id(),
            name: tag.to_string(),
            group_id: Some(group.to_string()),
            ..TagSaveRequest::default()
        };
        desk.state().save_tag(request).expect("group");
    };
    let redo = |desk: &Desk, operation: &str| {
        let (state, repo_id) = (desk.state(), &desk.bench.repo_id);
        let done = apply(state, repo_id, OperationAction::Redo, Some(operation));
        assert_eq!(done.expect("redo").failures, []);
    };

    // 换到乙组。
    let moved = desk("tags-undo-regrouped", &["角色", "蓝"]);
    let rename = renamed(&moved, "角色", "主角");
    put(&moved, "主角", "乙组");
    undone(&moved, &rename);
    let there = |tag: &str| grouped_as([("甲组", &["蓝"]), ("乙组", &["街景", tag])]);
    assert_eq!(grouped(&moved), there("角色"));
    redo(&moved, &rename);
    assert_eq!(grouped(&moved), there("主角"));
    undone(&moved, &rename);
    assert_eq!(grouped(&moved), there("角色"));
    // 撤完又换回当时的组，重做站回当时的位置。
    put(&moved, "角色", "甲组");
    redo(&moved, &rename);
    assert_eq!(
        grouped(&moved),
        grouped_as([("甲组", &["主角", "蓝"]), ("乙组", &["街景"])])
    );

    // 拿出组：不放回去。
    let taken = desk("tags-undo-ungrouped", &["角色", "蓝"]);
    let rename = renamed(&taken, "角色", "主角");
    put(&taken, "主角", "");
    let without = grouped_as([("甲组", &["蓝"]), ("乙组", &["街景"])]);
    undone(&taken, &rename);
    assert_eq!(grouped(&taken), without);
    redo(&taken, &rename);
    assert_eq!(grouped(&taken), without);

    // 本来没有组，改名以后才放进去。
    let added = desk("tags-undo-grouped-later", &["蓝"]);
    let rename = renamed(&added, "角色", "主角");
    put(&added, "主角", "乙组");
    undone(&added, &rename);
    assert_eq!(grouped(&added), there("角色"));
    redo(&added, &rename);
    assert_eq!(grouped(&added), there("主角"));

    // 改名以后另外给一件打了新名字：撤完它还有素材在用，留在用户放的组里。
    let used = desk("tags-undo-still-used", &["角色", "蓝"]);
    let rename = renamed(&used, "角色", "主角");
    put(&used, "主角", "乙组");
    used.tag("图/内/c.png", &["主角"]);
    undone(&used, &rename);
    let both = grouped(&used).remove("乙组").expect("group");
    assert_eq!(both.len(), 3, "{both:?}");
    assert!(both.contains(&"角色".to_string()) && both.contains(&"主角".to_string()));
}

/// 并到本来就有的标签里：撤的时候那个标签自己的组不动，旧名字回原来的组。
#[test]
fn undoing_a_merge_leaves_the_other_tag_where_the_user_put_it() {
    let desk = Desk::new("tags-undo-merge-regrouped");
    desk.group("甲组", &["角色", "人物"]);
    desk.group("乙组", &["街景"]);
    let merge = renamed(&desk, "角色", "人物");
    let request = TagSaveRequest {
        repo_id: desk.repo_id(),
        name: "人物".to_string(),
        group_id: Some("乙组".to_string()),
        ..TagSaveRequest::default()
    };
    desk.state().save_tag(request).expect("group");
    undone(&desk, &merge);
    assert_eq!(
        grouped(&desk),
        grouped_as([("甲组", &["角色"]), ("乙组", &["街景", "人物"])])
    );
}
