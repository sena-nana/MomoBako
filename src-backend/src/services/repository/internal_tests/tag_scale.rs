//! 十万件素材里合并一个五千件的标签：每次占写锁多久、取消要等多久。很慢，平时不跑：
//! `cargo test -p momobako-backend --lib tag_scale -- --ignored --nocapture`。

use super::grouping::open;
use super::operation::undo_operation;
use super::tag_change::{request, unfinished};
use super::tags::Desk;
use super::*;
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Instant;

const ASSETS: usize = 100_000;
/// 每二十件里一件有要并的标签。
const EVERY: usize = 20;
/// 一次最多占写锁多久，界面上别的改动等得起。
const HOLD: Duration = Duration::from_millis(500);

#[derive(Default)]
struct Button(AtomicBool);

impl CancellationCheck for Button {
    fn is_cancelled(&self) -> bool {
        self.0.load(Relaxed)
    }
}

fn fill(desk: &Desk) {
    let mut connection = open(desk.state(), &desk.bench.repo_id);
    let library = library_of(desk.state(), &desk.bench.repo_id);
    let tx = connection.transaction().expect("tx");
    for n in 0..ASSETS {
        let (id, path) = (format!("scale-{n}"), format!("图/{n}.png"));
        let row = asset_store::AssetRow {
            asset_id: &id,
            repo_id: &library,
            path: &path,
            filename: &path,
            extension: "png",
            size_bytes: 1,
            modified_at: "",
            hash: None,
            status: "synced",
            thumbnail_path: None,
            is_virtual: false,
            provider_id: None,
            provider_item_id: None,
            source_payload: None,
            local_absolute_path: None,
        };
        asset_store::insert_asset(&tx, &row, "").expect("asset");
        let mut tags = vec![format!("标签{}", n % 300), format!("别的{}", n % 7)];
        if n % EVERY == 0 {
            tags.push("要并的".to_string());
        }
        let value = serde_json::json!(tags);
        asset_store::put_metadata(&tx, &id, "tagGroups", &value, "").expect("metadata");
        asset_store::replace_tags(&tx, &id, &tags).expect("tags");
    }
    tx.commit().expect("commit");
}

#[test]
#[ignore = "十万件素材很慢，只在需要时手动跑"]
fn tag_scale_merges_five_thousand_in_a_hundred_thousand() {
    let desk = Desk::new("tag-scale");
    fill(&desk);
    let button = Button::default();
    let (longest, steps) = (Cell::new(Duration::ZERO), Cell::new(0));
    let pressed = Cell::new(None);
    let locked = |work: &mut dyn FnMut() -> Result<(), String>| {
        button.checkpoint()?;
        let started = Instant::now();
        let result = work();
        longest.set(longest.get().max(started.elapsed()));
        steps.set(steps.get() + 1);
        if steps.get() == 5 && pressed.get().is_none() {
            button.0.store(true, Relaxed);
            pressed.set(Some(Instant::now()));
        }
        result
    };
    let change = TagChange {
        state: desk.state(),
        cancellation: &button,
        report: &|_| {},
        locked: &locked,
    };
    let stopped = change.run(request(&desk, &["要并的"], Some("标签7")));
    assert_eq!(stopped, Err(CANCELLED.to_string()));
    let waited = pressed.get().expect("pressed").elapsed();
    let left = unfinished(&desk).remove(0);

    button.0.store(false, Relaxed);
    let started = Instant::now();
    let done = change.run(TagChangeRequest {
        change_id: Some(left.change_id),
        ..request(&desk, &[], None)
    });
    let done = done.expect("resume");
    println!(
        "取消等 {waited:?}，剩下 {} 件 {:?}，{} 段里最长占锁 {:?}",
        done.changed,
        started.elapsed(),
        steps.get(),
        longest.get()
    );
    assert!(waited < HOLD && longest.get() < HOLD);

    let started = Instant::now();
    let outcome = undo_operation(desk.state(), &desk.bench.repo_id, &left.operation_id);
    println!("撤销 {} 件 {:?}", outcome.changed, started.elapsed());
    assert_eq!(outcome.failures, []);
    let list = desk.state().list_tags(&desk.repo_id()).expect("list");
    let merged = list.tags.iter().find(|tag| tag.name == "要并的");
    assert_eq!(merged.map(|tag| tag.count), Some(ASSETS / EVERY));
}
