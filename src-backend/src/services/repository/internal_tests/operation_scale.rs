//! 一件十万项的操作：打开「最近做过的事」和按 Ctrl+Z 之前的预看各要多久。很慢，平时不跑：
//! `cargo test -p momobako-backend --lib operation_scale -- --ignored --nocapture`。

use super::grouping::open;
use super::operation::Bench;
use super::*;
use std::time::{Duration, Instant};

const ITEMS: usize = 100_000;
/// 打开列表、预看多久内要有结果。
const TARGET: Duration = Duration::from_millis(200);

#[test]
#[ignore = "十万项很慢，只在需要时手动跑"]
fn operation_scale_lists_and_peeks_in_time() {
    for (name, after) in [
        ("移动", r#"{"path":{"path":"别处/%d.png"}}"#),
        (
            "回收站",
            r#"{"trash":{"path":"图/%d~0123456789abcdef.png","stamp":[8,"2026-12-01T00:00:00Z"]}}"#,
        ),
    ] {
        let bench = Bench::new("operation-scale");
        bench.rename("图/a.png", "一.png").expect("rename");
        let connection = open(&bench.state, &bench.repo_id);
        connection
            .execute_batch(&format!(
                "WITH RECURSIVE number(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM number WHERE n < {ITEMS})
                 INSERT INTO operation_items
                   (operation_id, position, what, target, before_json, after_json, state)
                 SELECT (SELECT operation_id FROM operations), n, 'file', 'asset-' || n,
                        printf('{{\"path\":{{\"path\":\"图/%d.png\"}}}}', n), printf('{after}', n), 'done'
                 FROM number;"
            ))
            .expect("fill");
        let mut slowest = [Duration::ZERO; 2];
        for _ in 0..3 {
            let started = Instant::now();
            let listed = bench.list();
            slowest[0] = slowest[0].max(started.elapsed());
            assert_eq!(listed[0].total, ITEMS + 1);
            let started = Instant::now();
            let next = bench
                .state
                .peek_operation(&bench.repo_id, OperationAction::Undo)
                .expect("peek");
            slowest[1] = slowest[1].max(started.elapsed());
            assert!(next.is_some());
        }
        println!(
            "{name} {ITEMS} 项：列表 {:?}，预看 {:?}",
            slowest[0], slowest[1]
        );
        assert!(slowest.iter().all(|time| *time < TARGET));
    }
}
