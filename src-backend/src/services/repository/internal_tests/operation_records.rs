//! 素材以外的记录进操作的测试：合集、名单和次序、文件夹说明都能撤销、重做，断电以后收得干净，
//! 别人后来改过的不动；第 6 版的库升级以后有这些表。

use super::grouping::open;
use super::operation::{apply, undo_operation, Bench};
use super::*;
use crate::services::repository::collections::{COLLECTION, PLACEMENT, PLACEMENT_ORDER};
use crate::services::repository::folder_info::FOLDER_INFO;
use crate::services::repository::operation::{RecordKind, Row};
use crate::services::repository::test_support::set_operation_crash;
use serde_json::{json, Value};
use std::panic::{catch_unwind, AssertUnwindSafe};

/// 一次改动里的一行：哪一类、编号、改成什么样（空的是删掉）。
type Change<'c> = (&'static RecordKind, String, Value);

fn row(value: &Value) -> Option<Row> {
    serde_json::from_value(value.clone()).expect("一行")
}

fn begin<'b>(bench: &'b Bench) -> Operation<'b> {
    let kind = OperationKind::Collection;
    let (state, repo_id) = (&bench.state, bench.repo_id.as_str());
    let describe = |count| format!("改了 {count} 项");
    Operation::begin(state, repo_id, state.desktop_origin(), kind, describe).expect("begin")
}

/// 在一个操作的一个事务里改这几行。
fn write(operation: &mut Operation<'_>, changes: &[Change<'_>]) {
    operation
        .change_records(|tx, touched| {
            let site = touched.site();
            for (kind, id, after) in changes {
                touched.touch(tx, kind, id)?;
                let before = (kind.read)(site, tx, id)?;
                (kind.write)(site, tx, id, before.as_ref(), row(after).as_ref())?;
            }
            Ok(())
        })
        .expect("write");
}

/// 改几行，做完。交回操作编号。
fn change(bench: &Bench, changes: &[Change<'_>]) -> Option<String> {
    let mut operation = begin(bench);
    write(&mut operation, changes);
    operation.finish(None).expect("finish")
}

fn collection(id: &str, name: &str) -> Change<'static> {
    let row = json!({"name": name, "manualOrder": false, "sortOrder": 0, "createdAt": "甲"});
    (&COLLECTION, id.to_string(), row)
}

fn member(bench: &Bench, id: &str, path: &str, rank: &str) -> Change<'static> {
    let row = json!({"rank": rank, "addedAt": "甲"});
    (
        &PLACEMENT,
        format!("collection/{id}/{}", bench.id(path)),
        row,
    )
}

/// 三张表里现在的内容，不看什么时候改的。
fn stored(bench: &Bench) -> Vec<String> {
    let connection = open(&bench.state, &bench.repo_id);
    let mut rows = Vec::new();
    for sql in [
        "SELECT 'collection ' || collection_id || ' ' || name || ' ' || COALESCE(note, '-') ||
                ' ' || COALESCE(parent_id, '-') FROM collections ORDER BY 1",
        "SELECT 'placement ' || container_kind || ' ' || container_id || ' ' || asset_id || ' ' ||
                COALESCE(rank, '-') FROM placements ORDER BY 1",
        "SELECT 'folder ' || folder_id || ' ' || COALESCE(note, '-') || ' ' ||
                COALESCE(source_note, '-') || ' ' || manual_order FROM folder_info ORDER BY 1",
    ] {
        let mut statement = connection.prepare(sql).expect("sql");
        let found = statement.query_map([], |row| row.get(0)).expect("rows");
        rows.extend(found.map(|row| row.expect("row")));
    }
    rows
}

/// 新建合集放进两件、补一遍次序、写文件夹说明，一步步撤回去再重做回来。
#[test]
fn records_are_undone_and_redone() {
    let bench = Bench::new("records-undo");
    let folder = folder_id_at(
        &open(&bench.state, &bench.repo_id),
        &bench
            .state
            .load_repository_record(&bench.repo_id)
            .expect("record")
            .library,
        "图",
    )
    .expect("folder id")
    .expect("编号");
    let (a, b) = (bench.id("图/a.png"), bench.id("图/b.png"));
    let mut seen = vec![stored(&bench)];
    let steps: [Vec<Change<'_>>; 4] = [
        vec![
            collection("c1", "海边"),
            member(&bench, "c1", "图/a.png", "b"),
            member(&bench, "c1", "图/b.png", "c"),
        ],
        vec![
            (
                &FOLDER_INFO,
                folder.clone(),
                json!({"note": "说明", "manualOrder": true}),
            ),
            (
                &PLACEMENT_ORDER,
                format!("folder/{folder}"),
                json!({a: "a", b: "b"}),
            ),
        ],
        vec![
            (
                &PLACEMENT,
                format!("folder/{folder}/{b}"),
                json!({"rank": "Z"}),
            ),
            (
                &COLLECTION,
                "c1".into(),
                json!({"name": "山里", "note": "记一句", "manualOrder": false, "sortOrder": 0, "createdAt": "甲"}),
            ),
        ],
        // 删掉的先报里面的，最后才报合集自己。
        vec![
            (&PLACEMENT, format!("collection/c1/{a}"), Value::Null),
            (&PLACEMENT, format!("collection/c1/{b}"), Value::Null),
            (&COLLECTION, "c1".into(), Value::Null),
        ],
    ];
    for step in &steps {
        assert!(change(&bench, step).is_some());
        seen.push(stored(&bench));
    }
    let listed = bench.list();
    assert_eq!(
        listed.iter().map(|entry| entry.total).collect::<Vec<_>>(),
        [2, 1, 2, 2],
        "放进、拿出的按素材数，别的按行数"
    );
    assert_eq!(listed[3].samples.len(), 2, "合集自己不是缩略图");
    assert_eq!(listed[1].samples.len(), 1, "只有挪了位置的那件");

    for step in (0..steps.len()).rev() {
        let undone = bench.undo();
        assert_eq!(undone.failures, [], "{step}");
        assert!(!undone.files_changed && undone.asset_ids.is_empty());
        assert_eq!(stored(&bench), seen[step], "撤到第 {step} 步");
    }
    for (step, seen) in seen.iter().enumerate().skip(1) {
        let redone = bench.redo();
        assert_eq!(redone.failures, [], "{step}");
        assert_eq!(&stored(&bench), seen, "重做第 {step} 步");
    }
    assert_eq!(bench.undo().record_kinds, ["collection", "placement"]);
}

/// 没有变的不登记，也不留记录。
#[test]
fn unchanged_records_leave_nothing() {
    let bench = Bench::new("records-same");
    change(&bench, &[collection("c1", "海边")]);
    assert_eq!(change(&bench, &[collection("c1", "海边")]), None);
    assert_eq!(bench.list().len(), 1);
}

/// 别人后来改过同一列的不动并说明；改的是别的列，或者来源换了它那一份，都不挡着。
#[test]
fn what_changed_since_stays() {
    let bench = Bench::new("records-since");
    let made = change(&bench, &[collection("c1", "海边")]).expect("made");
    let noted = |name: &str, note: &str| -> Change<'static> {
        (
            &COLLECTION,
            "c1".into(),
            json!({"name": name, "note": note, "manualOrder": false, "sortOrder": 0, "createdAt": "甲"}),
        )
    };
    let renamed = change(
        &bench,
        &[(
            &COLLECTION,
            "c1".into(),
            json!({"name": "山里", "manualOrder": false, "sortOrder": 0, "createdAt": "甲"}),
        )],
    )
    .expect("renamed");
    change(&bench, &[noted("山里", "一句")]).expect("noted");
    // 改了名、又写了说明：只退名字。
    let undone = undo_operation(&bench.state, &bench.repo_id, &renamed);
    assert_eq!(undone.failures, []);
    assert!(
        stored(&bench)[0].contains("海边 一句"),
        "{:?}",
        stored(&bench)
    );
    // 新建的那件要整个删掉，后来加的说明会没了，留着。
    let kept = undo_operation(&bench.state, &bench.repo_id, &made);
    assert_eq!(kept.changed, 0);
    assert_eq!(kept.failures[0].path, "合集「海边」");
    assert_eq!(kept.failures[0].error, "后来又改过，没有动它");

    // 里面后来放了东西的合集不删。
    let empty = change(&bench, &[collection("c2", "空的")]).expect("empty");
    change(&bench, &[member(&bench, "c2", "图/a.png", "b")]);
    let kept = undo_operation(&bench.state, &bench.repo_id, &empty);
    assert!(
        kept.failures[0].error.contains("又放了东西"),
        "{:?}",
        kept.failures
    );

    // 来源在这中间换了说明。
    let info = change(
        &bench,
        &[(&FOLDER_INFO, String::new(), json!({"note": "我的"}))],
    )
    .expect("info");
    open(&bench.state, &bench.repo_id)
        .execute("UPDATE folder_info SET source_note = '来源的'", [])
        .expect("source");
    let undone = undo_operation(&bench.state, &bench.repo_id, &info);
    assert_eq!(undone.failures, []);
    assert_eq!(stored(&bench).last().expect("folder"), "folder  - 来源的 0");
}

/// 合集不能绕成圈，上级没了的不会挂在半空。
#[test]
fn a_restored_collection_needs_its_parent() {
    let bench = Bench::new("records-parent");
    let child = |id: &str, parent: &str| -> Change<'static> {
        (
            &COLLECTION,
            id.into(),
            json!({"name": id, "parentId": parent, "manualOrder": false, "sortOrder": 0, "createdAt": "甲"}),
        )
    };
    change(&bench, &[collection("a", "a"), child("b", "a")]);
    let removed = change(&bench, &[(&COLLECTION, "b".into(), Value::Null)]).expect("removed");
    change(&bench, &[(&COLLECTION, "a".into(), Value::Null)]).expect("parent");
    let kept = undo_operation(&bench.state, &bench.repo_id, &removed);
    assert_eq!(kept.failures[0].error, "上级合集已经不在了");
    assert_eq!(bench.undo().failures, []);
    assert_eq!(
        undo_operation(&bench.state, &bench.repo_id, &removed).failures,
        []
    );

    // b 从 a 里拿出来，a 又放进 b：前一件退不回去，会绕成圈。
    let out = change(&bench, &[collection("b", "b")]).expect("out");
    change(&bench, &[child("a", "b")]);
    let kept = undo_operation(&bench.state, &bench.repo_id, &out);
    assert!(
        kept.failures[0].error.contains("自己里面"),
        "{:?}",
        kept.failures
    );
}

/// 改完还没收尾就断了，下次收成做完的，照样能撤；撤到一半断了接着撤完，重做也一样。
#[test]
fn interrupted_records_are_settled() {
    let crashes = |act: &mut dyn FnMut()| {
        let crashed = catch_unwind(AssertUnwindSafe(act)).is_err();
        set_operation_crash(None);
        crashed
    };
    let bench = Bench::new("records-crash");
    let before = stored(&bench);
    let changes = [
        collection("c1", "海边"),
        member(&bench, "c1", "图/a.png", "b"),
        member(&bench, "c1", "图/b.png", "c"),
    ];
    assert!(crashes(&mut || {
        let mut operation = begin(&bench);
        write(&mut operation, &changes);
        panic!("断电");
    }));
    bench
        .state
        .recover_operations(&bench.repo_id, &Alone)
        .expect("recover");
    let made = stored(&bench);
    assert_eq!(made.len(), 3);
    assert_eq!(bench.list()[0].state, OperationState::Done);

    for after in 0..3 {
        set_operation_crash(Some(("restored", after)));
        assert!(crashes(&mut || drop(bench.undo())), "撤 {after}");
        bench
            .state
            .recover_operations(&bench.repo_id, &Alone)
            .expect("recover");
        assert_eq!(stored(&bench), before, "撤 {after}");
        assert!(bench.list().is_empty());

        set_operation_crash(Some(("restored", after)));
        assert!(crashes(&mut || drop(bench.redo())), "重做 {after}");
        bench
            .state
            .recover_operations(&bench.repo_id, &Alone)
            .expect("recover");
        assert_eq!(stored(&bench), made, "重做 {after}");
    }
    // 没有能重做的了。
    let none = apply(&bench.state, &bench.repo_id, OperationAction::Redo, None).expect("redo");
    assert_eq!(none.operation, None);
}

/// 第 6 版的库升级：先备份，加上新表，原来的东西不动，新表马上能用。
#[test]
fn schema_6_gains_the_new_tables() {
    let bench = Bench::new("records-upgrade");
    let tables = [
        "collections",
        "placements",
        "folder_info",
        "tag_info",
        "tag_group_colors",
        "tag_changes",
        "duplicate_dismissed",
        "analysis",
        "purged_folders",
        "eagle_items",
        "trash_purges",
        "operation_groups",
    ];
    let connection = open(&bench.state, &bench.repo_id);
    let database = PathBuf::from(connection.path().expect("database path"));
    for table in tables {
        connection
            .execute(&format!("DROP TABLE {table}"), [])
            .expect("drop");
    }
    connection
        .execute(
            "UPDATE schema_version SET version = 6 WHERE component = 'repository'",
            [],
        )
        .expect("downgrade");
    // 旧版本登记着等用户确认的硬链接，升级时清掉；已经建好的硬链接留着。
    connection
        .execute_batch(
            "CREATE TABLE hardlink_candidates (candidate_id TEXT PRIMARY KEY, repo_id TEXT NOT NULL);
             INSERT INTO hardlink_candidates VALUES ('c', 'r');",
        )
        .expect("old candidates");
    let linked = |connection: &Connection| {
        let sql = "SELECT COUNT(*) FROM hardlink_members";
        let count = connection.query_row(sql, [], |row| row.get::<_, i64>(0));
        count.expect("hardlinks")
    };
    let kept = linked(&connection);
    drop(connection);

    let detail = bench
        .state
        .load_asset_detail(&bench.repo_id, bench.id("图/a.png"))
        .expect("detail");
    assert_eq!(detail.summary.path, "图/a.png");
    let connection = open(&bench.state, &bench.repo_id);
    let version = connection
        .query_row(
            "SELECT version FROM schema_version WHERE component = 'repository'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .expect("version");
    assert_eq!(version, REPO_SCHEMA_VERSION);
    let candidates =
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name = 'hardlink_candidates')";
    let left = connection.query_row(candidates, [], |row| row.get::<_, bool>(0));
    assert!(!left.expect("candidates"));
    assert_eq!(linked(&connection), kept);
    for table in tables {
        let count = connection
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get::<_, i64>(0)
            })
            .expect(table);
        assert_eq!(count, 0, "{table}");
    }
    // 开发中先后加的几列也在。
    for (table, column) in [
        ("folder_info", "source_folder_id"),
        ("operation_items", "group_number"),
    ] {
        let sql = "SELECT EXISTS (SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)";
        let there = connection.query_row(sql, [table, column], |row| row.get::<_, bool>(0));
        assert!(there.expect("columns"), "{table}.{column}");
    }
    drop(connection);
    assert!(database
        .with_file_name("backups")
        .join("metadata-v6.db")
        .is_file());
    assert!(change(&bench, &[collection("c1", "海边")]).is_some());
}
