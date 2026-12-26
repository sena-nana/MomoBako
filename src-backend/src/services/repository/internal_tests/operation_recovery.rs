//! 操作记录断电以后的测试：断在哪一步都能收拾好，还能照常撤销；旧整理计划升级以后仍能退回。

use super::grouping::open;
use super::operation::{undo_operation, Bench, ACTS};
use super::*;
use crate::services::repository::test_support::set_operation_crash;
use std::panic::{catch_unwind, AssertUnwindSafe};

/// 模拟进程死在里面。
fn crashes(act: impl FnOnce()) -> bool {
    let crashed = catch_unwind(AssertUnwindSafe(act)).is_err();
    set_operation_crash(None);
    crashed
}

/// 每一类事逐步断一次，记了没移、移了没记都试；重新打开以后做完，撤销回到原样。
#[test]
fn an_interrupted_operation_is_finished_and_can_be_undone() {
    let mut crashed = 0;
    for (summary, act) in ACTS {
        for (point, after) in [("recorded", 0), ("moved", 0), ("recorded", 1), ("moved", 1)] {
            for syncs in [false, true] {
                let case = format!("{summary} {point}-{after} 先同步：{syncs}");
                let whole = Bench::new("operation-whole");
                act(&whole);
                let bench = Bench::new("operation-crash");
                let before = bench.files();
                set_operation_crash(Some((point, after)));
                if !crashes(|| act(&bench)) {
                    continue;
                }
                crashed += 1;
                if syncs {
                    bench.assert_consistent(&case);
                }
                bench
                    .state
                    .recover_operations(&bench.repo_id)
                    .expect("recover");
                bench.assert_consistent(&case);
                let listed = bench.list();
                assert_eq!(listed.len(), 1, "{case}");
                assert_eq!(listed[0].state, OperationState::Done, "{case}");
                // 去掉一层文件夹断在半路时，文件夹自己留着，里面的已经上来了。
                if !summary.starts_with("去掉了文件夹") {
                    assert_eq!(bench.files(), whole.files(), "{case}");
                }
                let undone = undo_operation(&bench.state, &bench.repo_id, &listed[0].operation_id);
                assert_eq!(undone.failures, [], "{case}");
                assert_eq!(bench.files(), before, "{case}");
                bench.assert_consistent(&case);
            }
        }
    }
    assert!(crashed >= 20, "只断了 {crashed} 次");
}

/// 撤到一半断了，重新打开以后接着撤完。
#[test]
fn an_interrupted_undo_is_finished() {
    let mut crashed = 0;
    for (summary, act) in ACTS {
        for (point, after) in [("recorded", 0), ("moved", 0), ("recorded", 1), ("moved", 1)] {
            let case = format!("{summary} {point}-{after}");
            let bench = Bench::new("operation-undo-crash");
            let before = bench.files();
            act(&bench);
            set_operation_crash(Some((point, after)));
            if !crashes(|| drop(bench.undo())) {
                continue;
            }
            crashed += 1;
            bench
                .state
                .recover_operations(&bench.repo_id)
                .expect("recover");
            assert_eq!(bench.files(), before, "{case}");
            bench.assert_consistent(&case);
            assert!(bench.list().is_empty(), "{case}");
            assert_eq!(bench.redo().failures, [], "{case}");
        }
    }
    assert!(crashed >= 15, "只断了 {crashed} 次");
}

/// 收到一半断了：写完的留下并能撤，没写的划掉；断以前别的事照常，不会把它当成断掉的。
#[test]
fn an_interrupted_import_keeps_what_was_written() {
    let bench = Bench::new("operation-import-crash");
    let before = bench.files();
    let begin = || {
        let mut operation = Operation::begin(
            &bench.state,
            &bench.repo_id,
            Origin::extension(),
            OperationKind::Import,
            |count| format!("浏览器扩展收进来 {count} 项"),
        )
        .expect("begin");
        operation
            .expect(&[Expected::file("别处/一.png"), Expected::file("别处/二.png")])
            .expect("expect");
        fs::write(bench.folder.join("别处/一.png"), "一").expect("write");
        operation
    };
    let mut paused = begin();
    paused.pause();
    bench.rename("图/a.png", "新名.png").expect("rename");
    assert_eq!(bench.list().len(), 1, "正在做的不列");
    paused.resume().expect("resume");
    paused.settle().expect("settle");
    let paused = paused.finish(None).expect("finish").expect("recorded");
    assert_eq!(
        undo_operation(&bench.state, &bench.repo_id, &paused).changed,
        1
    );
    bench.undo();
    assert_eq!(bench.files(), before);

    assert!(crashes(|| {
        let _operation = begin();
        panic!("断电");
    }));
    bench
        .state
        .recover_operations(&bench.repo_id)
        .expect("recover");
    let listed = bench.list();
    assert_eq!(listed[0].total, 1);
    assert_eq!(listed[0].note.as_deref(), Some("中途断过，只做成了 1 项"));
    assert!(!listed[0].own && listed[0].can_undo);
    let undone = undo_operation(&bench.state, &bench.repo_id, &listed[0].operation_id);
    assert_eq!((undone.changed, undone.failures.len()), (1, 0));
    assert_eq!(bench.files(), before);
}

/// 旧版本存的整理计划：做完的还能退回，断在半路的还能继续，撤过的不再出现在列表里。
#[test]
fn saved_organize_plans_survive_the_upgrade() {
    let bench = Bench::new("operation-upgrade");
    let before = bench.files();
    let id = bench.id("图/a.png").to_string();
    fs::create_dir_all(bench.folder.join("整理")).expect("folder");
    fs::rename(
        bench.folder.join("图/a.png"),
        bench.folder.join("整理/a.png"),
    )
    .expect("move");
    let connection = open(&bench.state, &bench.repo_id);
    connection
        .execute_batch(&format!(
            "DROP TABLE operation_items; DROP TABLE operations;
             CREATE TABLE organize_plans (
               plan_id TEXT PRIMARY KEY, repo_id TEXT NOT NULL, template TEXT NOT NULL,
               status TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
             CREATE TABLE organize_steps (
               plan_id TEXT NOT NULL, step_index INTEGER NOT NULL, asset_id TEXT NOT NULL,
               from_path TEXT NOT NULL, to_path TEXT NOT NULL, status TEXT NOT NULL, error TEXT,
               PRIMARY KEY(plan_id, step_index));
             CREATE TABLE revision_cursors (
               repo_id TEXT NOT NULL, asset_id TEXT NOT NULL, current_revision_id TEXT,
               redo_revision_id TEXT, PRIMARY KEY(repo_id, asset_id));
             INSERT INTO organize_plans VALUES
               ('gone', '{repo}', '旧/{{name}}', 'undone', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'),
               ('done', '{repo}', '整理/{{name}}', 'done', '2026-01-02T00:00:00Z', '2026-01-02T00:00:00Z'),
               ('half', '{repo}', '另放/{{name}}', 'running', '2026-01-03T00:00:00Z', '2026-01-03T00:00:00Z');
             INSERT INTO organize_steps VALUES
               ('gone', 0, '{id}', '图/a.png', '旧/a.png', 'undone', NULL),
               ('done', 0, '', '', '整理', 'done', NULL),
               ('done', 1, '{id}', '图/a.png', '整理/a.png', 'done', NULL),
               ('half', 0, '', '', '另放', 'pending', NULL),
               ('half', 1, '{b}', '图/b.png', '另放/b.png', 'pending', NULL);
             UPDATE assets SET path = '整理/a.png' WHERE asset_id = '{id}';
             UPDATE schema_version SET version = 5 WHERE component = 'repository';",
            repo = bench.repo_id,
            b = bench.id("图/b.png"),
        ))
        .expect("downgrade");
    drop(connection);

    let plans = bench
        .state
        .list_organize_plans(&bench.repo_id)
        .expect("plans");
    let found = plans
        .iter()
        .map(|plan| (plan.plan_id.as_str(), plan.status, plan.total, plan.moved))
        .collect::<Vec<_>>();
    assert_eq!(
        found,
        [
            ("half", OrganizePlanStatus::Running, 1, 0),
            ("done", OrganizePlanStatus::Done, 1, 1),
            ("gone", OrganizePlanStatus::Undone, 1, 0),
        ]
    );
    assert_eq!(plans[1].template, "整理/{name}");
    let listed = bench.list();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[1].summary, "按模板整理 1 项");
    let act = |plan_id: &str, action| {
        let request = OrganizePlanRequest {
            repo_id: bench.repo_id.clone(),
            plan_id: plan_id.to_string(),
            action,
        };
        bench
            .state
            .run_organize_plan(request, &NeverCancelled, &mut |_| Ok(()))
            .expect("plan")
    };
    let continued = act("half", OrganizePlanAction::Continue);
    assert_eq!((continued.moved.len(), continued.failures.len()), (1, 0));
    assert_eq!(bench.files()["另放/b.png"], "图/b.png");
    for plan in ["done", "half"] {
        let undone = act(plan, OrganizePlanAction::Undo);
        assert_eq!(undone.failures.len(), 0);
        assert_eq!(undone.status, OrganizePlanStatus::Undone);
    }
    assert_eq!(bench.files(), before);
    bench.assert_consistent("升级以后退回");
}
