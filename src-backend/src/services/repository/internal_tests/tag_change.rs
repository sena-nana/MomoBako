//! 改名、合并、删除标签的测试：每一处都改到，整件撤得回去也重做得回来；取消、断电以后接着做还是同一件；
//! 程序写进来的旧名字自动换，用户打的不换。

use super::grouping::open;
use super::operation::{apply, undo_operation};
use super::tags::Desk;
use super::*;
use crate::services::repository::test_support::set_operation_crash;
use serde_json::json;
use std::cell::Cell;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// 问过几次以后就算取消了。
struct CancelAfter(AtomicUsize);

impl CancellationCheck for CancelAfter {
    fn is_cancelled(&self) -> bool {
        let next = |left: usize| left.checked_sub(1);
        self.0.fetch_update(Relaxed, Relaxed, next).is_err()
    }
}

pub(super) fn request(desk: &Desk, from: &[&str], into: Option<&str>) -> TagChangeRequest {
    TagChangeRequest {
        repo_id: desk.repo_id(),
        from: from.iter().map(|tag| tag.to_string()).collect(),
        into: into.map(str::to_string),
        merge: true,
        change_id: None,
    }
}

pub(super) fn run(
    desk: &Desk,
    request: TagChangeRequest,
    cancellation: &dyn CancellationCheck,
) -> Result<TagChangeResponse, String> {
    let locked = |work: &mut dyn FnMut() -> Result<(), String>| {
        cancellation.checkpoint()?;
        work()
    };
    let change = TagChange {
        state: desk.state(),
        cancellation,
        report: &|_| {},
        locked: &locked,
    };
    change.run(request)
}

pub(super) fn change(desk: &Desk, from: &[&str], into: Option<&str>) -> TagChangeResponse {
    let done = run(desk, request(desk, from, into), &NeverCancelled).expect("change");
    assert_eq!(done.failures, []);
    assert_eq!(done.change_id, None, "做完了");
    done
}

fn resume(desk: &Desk, change_id: &str) -> TagChangeRequest {
    TagChangeRequest {
        change_id: Some(change_id.to_string()),
        ..request(desk, &[], None)
    }
}

pub(super) fn unfinished(desk: &Desk) -> Vec<UnfinishedTagChange> {
    let list = desk.state().list_tags(&desk.repo_id()).expect("list");
    list.unfinished
}

/// 写着标签的每一处现在的内容，一行一条。步骤的编号和什么时候改的不看。
pub(super) fn everything(desk: &Desk) -> Vec<String> {
    let connection = open(desk.state(), &desk.bench.repo_id);
    let registry = open_registry_connection(&desk.state().registry_path).expect("registry");
    let mut rows = Vec::new();
    for (connection, sql) in [
        (&connection, "SELECT 'tag ' || a.path || ' ' || tag FROM tags t JOIN assets a USING (asset_id) ORDER BY 1"),
        (&connection, "SELECT 'metadata ' || a.path || ' ' || key || ' ' || value_json FROM metadata m JOIN assets a USING (asset_id) ORDER BY 1"),
        (&connection, "SELECT 'info ' || normalized || ' ' || name || ' ' || COALESCE(color, '-') || ' ' || COALESCE(merged_into, '-') FROM tag_info ORDER BY 1"),
        (&connection, "SELECT 'group ' || sort_order || ' ' || tag_group_id || ' ' || name FROM tag_groups ORDER BY 1"),
        (&connection, "SELECT 'member ' || tag_group_id || ' ' || sort_order || ' ' || tag || ' ' || normalized_tag FROM tag_group_members ORDER BY 1"),
        (&connection, "SELECT 'color ' || group_id || ' ' || color FROM tag_group_colors ORDER BY 1"),
        (&connection, "SELECT 'smart ' || name || ' ' || query_json FROM smart_folders ORDER BY 1"),
        (&connection, "SELECT 'folder ' || folder_id || ' ' || tags_json FROM folder_tag_rules ORDER BY 1"),
        (&connection, "SELECT 'action ' || name || ' ' || enabled || ' ' || raw_json FROM repository_actions ORDER BY 1"),
        (&connection, "SELECT 'step ' || action_id || ' ' || sort_order || ' ' || step_kind || ' ' || label || ' ' || status || ' ' || config_json || ' ' || raw_json FROM repository_action_steps ORDER BY 1"),
        (&registry, "SELECT 'watch ' || rule_id || ' ' || tags_json FROM watch_rules ORDER BY 1"),
    ] {
        let mut statement = connection.prepare(sql).expect("sql");
        let found = statement.query_map([], |row| row.get(0)).expect("rows");
        rows.extend(found.map(|row| row.expect("row")));
    }
    rows
}

fn undone(desk: &Desk, operation_id: &str) {
    let outcome = undo_operation(desk.state(), &desk.bench.repo_id, operation_id);
    assert_eq!(outcome.failures, []);
}

fn has(rows: &[String], row: &str) -> bool {
    rows.iter().any(|known| known == row)
}

/// 合并、改名、删除：每一处都变，撤销以后一样不差，重做又是做完的样子。
#[test]
fn a_change_reaches_every_place_and_is_undone_whole() {
    for into in [Some("人物"), Some("新名字"), None] {
        let desk = Desk::new("tags-change");
        desk.everywhere();
        desk.color("角色", "#ff0000");
        let before = everything(&desk);
        let done = change(&desk, &["角色"], into);
        assert_eq!(done.changed, 3, "回收站里的也改");
        let after = everything(&desk);
        let left = after.iter().filter(|row| row.contains("角色"));
        let left = left.map(String::as_str).collect::<Vec<_>>();
        match into {
            Some(into) => {
                assert_eq!(left, [format!("info 角色 角色 - {into}")]);
                assert!(has(&after, &format!("info {into} {into} #ff0000 -")));
                let resolved = desk.state().resolve_tag(&desk.repo_id(), " 角色 ");
                assert_eq!(
                    resolved.expect("resolve").merged_into.as_deref(),
                    Some(into)
                );
                let found = desk.state().describe_tag(&desk.repo_id(), into);
                assert_eq!(found.expect("describe").old_names, ["角色"]);
            }
            None => {
                assert_eq!(left.len(), 1, "{left:?}");
                assert!(left[0].starts_with("smart 高评分参考"), "条件留着原名");
                assert!(has(&after, r#"action 整理新图 0 {"steps":[]}"#));
                assert!(!after.iter().any(|row| row.starts_with("step ")));
            }
        }
        let operation = done.operation_id.expect("operation");
        undone(&desk, &operation);
        assert_eq!(everything(&desk), before, "撤完和以前一样");
        desk.bench.redo();
        assert_eq!(everything(&desk), after, "重做完和做完时一样");
        undone(&desk, &operation);
        assert_eq!(everything(&desk), before);
    }
}

/// 分组：新名字站到旧名字的位置；已经在别的组里的，旧名字让开。
#[test]
fn the_new_name_takes_one_place_in_the_groups() {
    let desk = Desk::new("tags-change-groups");
    desk.everywhere();
    let groups = |desk: &Desk| {
        let list = desk.state().list_tags(&desk.repo_id()).expect("list");
        let groups = list.groups.into_iter().map(|group| group.tags);
        groups.collect::<Vec<_>>()
    };
    change(&desk, &["角色"], Some("主角"));
    assert_eq!(groups(&desk), [vec!["人物", "街景"], vec!["主角", "空的"]]);
    change(&desk, &["主角"], Some("人物"));
    assert_eq!(groups(&desk), [vec!["人物", "街景"], vec!["空的"]]);
}

/// 只差大小写：换写法，不留指向，再撤回来。
#[test]
fn a_change_of_case_only_rewrites_the_spelling() {
    let desk = Desk::new("tags-change-case");
    desk.tag("图/a.png", &["hero"]);
    desk.tag("图/b.png", &["Hero"]);
    desk.group("题材", &["hero"]);
    desk.color("hero", "#123456");
    let before = everything(&desk);
    let done = change(&desk, &["hero"], Some("Hero"));
    assert_eq!(done.changed, 1, "已经是新写法的不动");
    let after = everything(&desk);
    assert!(!after.iter().any(|row| row.contains("\"hero\"")));
    assert!(has(&after, "member 题材 0 Hero hero"));
    assert!(has(&after, "info hero Hero #123456 -"));
    undone(&desk, &done.operation_id.expect("operation"));
    assert_eq!(everything(&desk), before);
}

/// 新名字和别的标签只差大小写：是合并，没说清楚就不动手；说清楚了用已经有的写法，哪里都只有一种。
#[test]
fn a_name_that_differs_only_in_case_is_the_same_tag() {
    let desk = Desk::new("tags-case-merge");
    desk.tag("图/内/c.png", &["Hero"]);
    desk.group("题材", &["角色", "蓝"]);
    let before = everything(&desk);
    let asked = request(&desk, &["角色"], Some("hero"));
    let unasked = TagChangeRequest {
        merge: false,
        ..asked.clone()
    };
    let refused = run(&desk, unasked, &NeverCancelled).expect_err("没问过就并了");
    assert!(refused.contains("Hero"), "{refused}");
    assert_eq!(everything(&desk), before);

    let done = run(&desk, asked, &NeverCancelled).expect("merge");
    assert_eq!(done.failures, []);
    let after = everything(&desk);
    let mixed = |row: &&String| row.replace("info hero", "").contains("hero ");
    assert!(has(&after, "member 题材 0 Hero hero"));
    assert!(has(&after, "info 角色 角色 - Hero"));
    assert_eq!(desk.tags("图/a.png"), ["Hero", "蓝"]);
    let odd = after
        .iter()
        .filter(mixed)
        .filter(|row| !row.starts_with("member"));
    assert_eq!(odd.count(), 0, "{after:?}");
    let list = desk.state().list_tags(&desk.repo_id()).expect("list");
    assert_eq!(list.tags.iter().filter(|tag| tag.name == "Hero").count(), 1);
    assert!(!list.tags.iter().any(|tag| tag.name == "hero"));
    undone(&desk, &done.operation_id.expect("operation"));
    assert_eq!(everything(&desk), before);

    // 换组也照已经有的写法。
    let request = TagSaveRequest {
        repo_id: desk.repo_id(),
        name: "HERO".to_string(),
        group_id: Some("题材".to_string()),
        ..TagSaveRequest::default()
    };
    desk.state().save_tag(request).expect("group");
    assert!(has(&everything(&desk), "member 题材 2 Hero hero"));
    // 改成没有的名字不用说。
    let rename = TagChangeRequest {
        merge: false,
        ..self::request(&desk, &["Hero"], Some("HERO"))
    };
    run(&desk, rename, &NeverCancelled).expect("rename");
    assert!(has(&everything(&desk), "member 题材 2 HERO hero"));
}

/// 指向永远一步：指着旧名字的跟着走；改回旧名字时它自己的指向去掉；删掉以后指着它的都没了。
#[test]
fn a_pointer_is_always_one_step() {
    let desk = Desk::new("tags-pointers");
    let info = |desk: &Desk| {
        let rows = everything(desk).into_iter();
        rows.filter(|row| row.starts_with("info "))
            .collect::<Vec<_>>()
    };
    change(&desk, &["角色"], Some("主角"));
    change(&desk, &["主角"], Some("人物"));
    assert_eq!(
        info(&desk),
        ["info 主角 主角 - 人物", "info 角色 角色 - 人物"]
    );
    change(&desk, &["人物"], Some("角色"));
    assert_eq!(
        info(&desk),
        ["info 主角 主角 - 角色", "info 人物 人物 - 角色"]
    );
    let kept = desk
        .state()
        .keep_tag(&desk.repo_id(), "人物")
        .expect("keep");
    assert_eq!(info(&desk), ["info 主角 主角 - 角色"]);
    undone(&desk, &kept.operation_id.expect("operation"));
    assert_eq!(info(&desk).len(), 2);
    let deleted = change(&desk, &["角色"], None);
    assert!(info(&desk).is_empty());
    undone(&desk, &deleted.operation_id.expect("operation"));
    assert_eq!(info(&desk).len(), 2);
}

/// 取消以后：改了的留着，名字别处动不得；带编号再跑接着写同一件，一次全撤掉。
#[test]
fn a_cancelled_change_goes_on_as_the_same_operation() {
    let desk = Desk::new("tags-cancel");
    desk.everywhere();
    let before = everything(&desk);
    // 锁一次、第一件之后一次。
    let cancelled = run(
        &desk,
        request(&desk, &["角色"], Some("人物")),
        &CancelAfter(AtomicUsize::new(1)),
    );
    assert_eq!(cancelled, Err(CANCELLED.to_string()));
    let left = unfinished(&desk);
    assert_eq!(left.len(), 1);
    assert_eq!(
        (left[0].from.as_slice(), left[0].into.as_deref()),
        (&["角色".to_string()][..], Some("人物"))
    );
    let half = everything(&desk);
    assert!(half != before);
    assert!(
        half.iter()
            .any(|row| row.starts_with("smart") && row.contains("角色")),
        "条件最后才改"
    );

    let refused = run(
        &desk,
        request(&desk, &["人物"], Some("别的")),
        &NeverCancelled,
    );
    assert!(refused.expect_err("refused").contains("还没改完"));
    let refused = desk.state().save_tag(TagSaveRequest {
        repo_id: desk.repo_id(),
        name: "角色".to_string(),
        color: Some("#fff".to_string()),
        group_id: None,
    });
    assert!(refused.is_err());
    // 不相干的照样改。
    change(&desk, &["蓝"], Some("青"));

    let done = run(&desk, resume(&desk, &left[0].change_id), &NeverCancelled).expect("resume");
    assert_eq!(
        done.operation_id.as_deref(),
        Some(left[0].operation_id.as_str())
    );
    assert_eq!((done.changed, done.change_id), (2, None));
    assert!(unfinished(&desk).is_empty());
    let after = everything(&desk);
    assert!(
        run(&desk, resume(&desk, &left[0].change_id), &NeverCancelled).is_err(),
        "做完了的接不了"
    );

    undone(&desk, &left[0].operation_id);
    let blue = |rows: Vec<String>| {
        rows.into_iter()
            .filter(|row| !row.contains('青') && !row.contains('蓝'))
            .collect::<Vec<_>>()
    };
    assert_eq!(blue(everything(&desk)), blue(before));
    let redone = apply(
        desk.state(),
        &desk.bench.repo_id,
        OperationAction::Redo,
        Some(&left[0].operation_id),
    );
    assert_eq!(redone.expect("redo").failures, []);
    assert_eq!(everything(&desk), after);
}

/// 改到一半就撤：回到以前，不再列着没做完，也不能重做出半个来。
#[test]
fn undoing_half_a_change_drops_the_rest() {
    let desk = Desk::new("tags-undo-half");
    desk.everywhere();
    let before = everything(&desk);
    let half = run(
        &desk,
        request(&desk, &["角色"], None),
        &CancelAfter(AtomicUsize::new(1)),
    );
    assert!(half.is_err());
    let left = unfinished(&desk).remove(0);
    undone(&desk, &left.operation_id);
    assert_eq!(everything(&desk), before);
    assert!(unfinished(&desk).is_empty());
    let redo = apply(
        desk.state(),
        &desk.bench.repo_id,
        OperationAction::Redo,
        None,
    );
    assert!(redo.map_or(true, |outcome| outcome.changed == 0));
    assert_eq!(everything(&desk), before);
    let gone = run(&desk, resume(&desk, &left.change_id), &NeverCancelled);
    assert!(gone.expect_err("gone").contains("撤销"));
    change(&desk, &["角色"], None);
}

/// 断在哪里都接得上：改监视规则的前后，两个数据库差着一步的时候。
#[test]
fn a_crash_between_the_two_databases_is_finished_or_undone() {
    for point in ["recorded", "written", "restored"] {
        for go_on in [true, false] {
            let desk = Desk::new("tags-crash");
            desk.everywhere();
            let before = everything(&desk);
            let reference = {
                let other = Desk::new("tags-crash-reference");
                other.everywhere();
                change(&other, &["角色"], Some("人物"));
                everything(&other).len()
            };
            set_operation_crash(Some((point, 0)));
            let crashed = catch_unwind(AssertUnwindSafe(|| {
                run(
                    &desk,
                    request(&desk, &["角色"], Some("人物")),
                    &NeverCancelled,
                )
            }));
            assert!(crashed.is_err(), "{point} 没有走到");
            let left = unfinished(&desk).remove(0);
            if go_on {
                let done = run(&desk, resume(&desk, &left.change_id), &NeverCancelled);
                let done = done.expect("resume");
                assert_eq!((done.failures, done.change_id), (Vec::new(), None));
                let after = everything(&desk);
                assert_eq!(after.len(), reference);
                let rule = |row: &&String| row.starts_with("watch ");
                assert!(after.iter().find(rule).expect("rule").contains("人物"));
            }
            undone(&desk, &left.operation_id);
            assert_eq!(everything(&desk), before, "{point} {go_on}");
            assert!(unfinished(&desk).is_empty());
        }
    }
}

/// 撤销时断在监视规则上，再来一次就撤完了。
#[test]
fn an_undo_that_stops_at_a_watch_rule_is_carried_on() {
    for point in ["recorded", "written", "restored"] {
        let desk = Desk::new("tags-crash-undo");
        desk.everywhere();
        let before = everything(&desk);
        let done = change(&desk, &["角色"], Some("人物"));
        set_operation_crash(Some((point, 0)));
        let crashed = catch_unwind(AssertUnwindSafe(|| desk.bench.undo()));
        assert!(crashed.is_err(), "{point} 没有走到");
        let _ = apply(
            desk.state(),
            &desk.bench.repo_id,
            OperationAction::Undo,
            done.operation_id.as_deref(),
        );
        assert_eq!(everything(&desk), before, "{point}");
    }
}

/// 监视规则后来不在这台电脑上了，不算没做成；后来自己换掉标签的不动，旧名字也不加回来。
#[test]
fn a_watch_rule_that_changed_since_is_left_alone() {
    let desk = Desk::new("tags-watch");
    let rule = desk.watch("别处", &["角色"]);
    let done = change(&desk, &["角色"], Some("人物"));
    let registry = open_registry_connection(&desk.state().registry_path).expect("registry");
    registry
        .execute("UPDATE watch_rules SET tags_json = '[\"新的\"]'", [])
        .expect("edit");
    let operation = done.operation_id.expect("operation");
    let outcome = undo_operation(desk.state(), &desk.bench.repo_id, &operation);
    assert_eq!(outcome.failures, []);
    assert!(everything(&desk).contains(&format!("watch {rule} [\"新的\"]")));

    let desk = Desk::new("tags-watch-gone");
    desk.watch("别处", &["角色"]);
    let done = change(&desk, &["角色"], Some("人物"));
    let registry = open_registry_connection(&desk.state().registry_path).expect("registry");
    registry
        .execute("DELETE FROM watch_rules", [])
        .expect("delete");
    undone(&desk, &done.operation_id.expect("operation"));
}

/// 改的时候别处又写进来旧名字，也一起改掉。
#[test]
fn tags_written_meanwhile_are_changed_too() {
    let desk = Desk::new("tags-meanwhile");
    let written = Cell::new(false);
    let locked = |work: &mut dyn FnMut() -> Result<(), String>| {
        work()?;
        if !written.replace(true) {
            desk.tag("图/内/c.png", &["角色"]);
        }
        Ok(())
    };
    let change = TagChange {
        state: desk.state(),
        cancellation: &NeverCancelled,
        report: &|_| {},
        locked: &locked,
    };
    let done = change
        .run(request(&desk, &["角色"], Some("人物")))
        .expect("change");
    assert_eq!(done.changed, 4);
    assert_eq!(desk.tags("图/内/c.png"), ["人物"]);
}

/// 撤合并以前的标签改动、恢复合并以前的修订：旧名字不会跟着回来。
#[test]
fn history_from_before_the_change_uses_the_new_name() {
    let desk = Desk::new("tags-history");
    let removed = desk.untag("图/a.png", &["角色"]);
    let connection = open(desk.state(), &desk.bench.repo_id);
    let revision: String = connection
        .query_row(
            "SELECT revision_id FROM revisions WHERE asset_id = ?1
               AND json_extract(after_json, '$.tagGroups') LIKE '%角色%' ORDER BY rowid DESC",
            [desk.bench.id("图/a.png")],
            |row| row.get(0),
        )
        .expect("revision");
    change(&desk, &["角色"], Some("人物"));
    assert_eq!(desk.tags("图/a.png"), ["蓝"]);
    undone(&desk, &removed);
    assert_eq!(desk.tags("图/a.png"), ["人物", "蓝"]);
    desk.untag("图/a.png", &["人物"]);
    desk.state()
        .restore_revision(RevisionRestoreRequest {
            repo_id: desk.repo_id(),
            asset_id: desk.bench.id("图/a.png").to_string(),
            revision_id: revision,
        })
        .expect("restore");
    assert_eq!(desk.tags("图/a.png"), ["人物", "蓝"]);
}

/// 程序写进来的旧名字换掉，用户自己打的不换。
#[test]
fn programs_get_the_new_name_and_the_user_keeps_what_was_typed() {
    let desk = Desk::new("tags-programs");
    change(&desk, &["角色"], Some("人物"));
    let step = |kind: &str, config: serde_json::Value| RepositoryActionStep {
        step_id: "s".to_string(),
        action_id: "a".to_string(),
        repo_id: desk.repo_id(),
        step_kind: kind.to_string(),
        label: String::new(),
        status: "ready".to_string(),
        config,
        raw: json!({}),
        unsupported_reason: None,
        sort_order: 0,
    };
    let library = library_of(desk.state(), &desk.bench.repo_id);
    for (kind, config) in [
        ("tagGroups.set", json!({ "tags": ["角色", "乙"] })),
        (
            "metadata.update",
            json!({ "metadata": { "tagGroups": ["角色", "乙"] } }),
        ),
    ] {
        desk.untag("图/a.png", &["人物"]);
        let mut connection = open(desk.state(), &desk.bench.repo_id);
        let tx = connection.transaction().expect("tx");
        let targets = [desk.bench.id("图/a.png").to_string()];
        apply_repository_action_step(&tx, &library, &targets, &step(kind, config), "action")
            .expect("step");
        tx.commit().expect("commit");
        assert_eq!(desk.tags("图/a.png"), ["人物", "乙"], "{kind}");
    }
    desk.tag("图/b.png", &["角色"]);
    assert_eq!(desk.tags("图/b.png"), ["人物", "角色"]);
}

/// 颜色和分组：改了能撤；组没了标签还在；次序照要的排。
#[test]
fn colours_and_groups_are_saved_and_undone() {
    let desk = Desk::new("tags-groups");
    let state = desk.state();
    let before = everything(&desk);
    let group = |group_id: Option<&str>, name: Option<&str>, color: Option<&str>, position| {
        state.save_tag_group(TagGroupSaveRequest {
            repo_id: desk.repo_id(),
            group_id: group_id.map(str::to_string),
            name: name.map(str::to_string),
            color: color.map(str::to_string),
            position,
        })
    };
    let first = group(None, Some("题材"), Some("#111"), None).expect("group");
    let first = first.group_id.expect("id");
    let second = group(None, Some("颜色"), None, Some(0)).expect("group");
    let second = second.group_id.expect("id");
    assert!(group(None, Some("题材"), None, None).is_err(), "重名");
    assert!(group(None, None, None, None).is_err(), "没有名字");
    let save = |name: &str, color: Option<&str>, to: Option<&str>| {
        state.save_tag(TagSaveRequest {
            repo_id: desk.repo_id(),
            name: name.to_string(),
            color: color.map(str::to_string),
            group_id: to.map(str::to_string),
        })
    };
    save("人物", None, Some(&first)).expect("member");
    save("蓝", Some("#00f"), Some(&second)).expect("member");
    save("蓝", None, Some(&first)).expect("move");
    let list = state.list_tags(&desk.repo_id()).expect("list");
    let shown = list
        .groups
        .iter()
        .map(|group| (group.name.as_str(), group.tags.join(",")));
    assert_eq!(
        shown.collect::<Vec<_>>(),
        [("颜色", String::new()), ("题材", "人物,蓝".to_string())]
    );
    let color = |name: &str| {
        let mut tags = list.tags.iter();
        tags.find(|tag| tag.name == name)
            .and_then(|tag| tag.color.clone())
    };
    assert_eq!(color("人物").as_deref(), Some("#111"), "没有自己的用组的");
    assert_eq!(color("蓝").as_deref(), Some("#00f"));

    let full = everything(&desk);
    let deleted = state
        .delete_tag_group(&desk.repo_id(), &first)
        .expect("delete");
    assert!(!everything(&desk)
        .iter()
        .any(|row| row.starts_with("member ")));
    assert_eq!(desk.tags("图/a.png"), ["角色", "蓝"]);
    undone(&desk, &deleted.operation_id.expect("operation"));
    assert_eq!(everything(&desk), full);
    for _ in 0..5 {
        desk.bench.undo();
    }
    assert_eq!(everything(&desk), before);
}

/// 导入 Eagle 资源库时，标签组、智能文件夹和动作里的旧名字也换掉。
#[test]
fn an_imported_library_uses_the_present_names() {
    let desk = Desk::new("tags-import");
    desk.group("原来的", &["Doc", "Reviewed"]);
    change(&desk, &["Doc"], Some("文档"));
    change(&desk, &["Reviewed"], Some("看过"));
    let sample =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../External/EagleLibraryRichSample.library");
    let copy = desk.bench.root.join("样例.library");
    copy_folder(&sample, &copy);
    // 样例里的动作是认不出的步骤，换成写标签的。
    let step = json!({ "id": 1, "type": "setTags", "tags": ["reviewed", "别的"] });
    let actions = json!([{ "id": "a", "name": "看过了", "steps": [step] }]);
    fs::write(copy.join("actions.json"), actions.to_string()).expect("actions");
    import_eagle_library(
        &test_support::gather_on(desk.state()),
        EagleLibraryImportRequest {
            repo_id: desk.repo_id(),
            parent_path: None,
            library_path: copy.to_string_lossy().into_owned(),
            mode: "copy".to_string(),
        },
    )
    .expect("import");
    let rows = everything(&desk);
    let old = ["doc", "reviewed"].map(|tag| format!("\"{tag}\""));
    // 条件里的「包含」留着旧名字，旁边加上新的。
    let kinds = ["tag", "member", "action", "step"];
    for row in &rows {
        let kind = row.split(' ').next().expect("kind");
        let named = old.iter().any(|tag| row.contains(tag.as_str()));
        let member = row.ends_with(" doc") || row.ends_with(" reviewed");
        assert!(!(kinds.contains(&kind) && (named || member)), "{row}");
    }
    let found = desk.state().describe_tag(&desk.repo_id(), "看过");
    assert_eq!(found.expect("describe").used.actions.len(), 1);
    let found = desk.state().describe_tag(&desk.repo_id(), "文档");
    assert_eq!(found.expect("describe").used.smart_folders.len(), 1);
}

fn copy_folder(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("folder");
    for entry in fs::read_dir(from).expect("sample").flatten() {
        let target = to.join(entry.file_name());
        match entry.path().is_dir() {
            true => copy_folder(&entry.path(), &target),
            false => drop(fs::copy(entry.path(), target).expect("copy")),
        }
    }
}
