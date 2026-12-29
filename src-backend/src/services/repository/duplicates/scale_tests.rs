//! 量速度，平时不跑：`cargo test -p momobako-backend --lib duplicates::scale -- --ignored --nocapture`。

use std::cell::Cell;
use std::time::Instant;

use super::super::asset_store::{self, AssetRow};
use super::analysis::{store, CONTENT_KEY};
use super::library_tests::Shelf;
use super::merge_tests::group;
use super::tests::library;
use super::*;

/// 记着写锁一次最久占了多长。
#[derive(Default)]
struct Watch {
    since: Cell<Option<Instant>>,
    longest: Cell<Duration>,
}

impl Watch {
    fn stop(&self) {
        let held = self.since.take().map(|since| since.elapsed());
        self.longest
            .set(self.longest.get().max(held.unwrap_or_default()));
    }
}

impl WriteHold for Watch {
    fn hold(&self, work: &mut dyn FnMut() -> Result<(), String>) -> Result<(), String> {
        self.since.set(Some(Instant::now()));
        let done = work();
        self.stop();
        done
    }

    fn outside(&self, work: &mut dyn FnMut()) -> Result<(), String> {
        self.stop();
        work();
        self.since.set(Some(Instant::now()));
        Ok(())
    }
}

/// 并三千组、撤、重做：各要多久，写锁一次最久占多长。
#[test]
#[ignore = "量速度用，要造六千个文件"]
fn three_thousand_groups_let_others_in() {
    let names: Vec<_> = (0..3_000)
        .map(|at| {
            (
                format!("一/{at}.txt"),
                format!("二/{at}.txt"),
                at.to_string(),
            )
        })
        .collect();
    let files: Vec<_> = names
        .iter()
        .flat_map(|(one, two, text)| [(one.as_str(), text.as_str()), (two, text)])
        .collect();
    let shelf = Shelf::new("duplicate-scale", &files);
    let groups = names.iter().map(|(one, two, _)| group(&shelf, one, &[two]));
    let request = DuplicateMergeRequest {
        repo_id: shelf.repo_id.clone(),
        groups: groups.collect(),
        even_if_needed: false,
    };
    let watch = Watch::default();
    let began = Instant::now();
    let merged = shelf
        .state
        .merge_duplicates(request, &watch, &NeverCancelled, &|_| {})
        .expect("合并");
    assert_eq!((merged.merged, merged.failures.len()), (3_000, 0));
    println!(
        "合并 {:?}，最久占 {:?}",
        began.elapsed(),
        watch.longest.get()
    );
    for action in [OperationAction::Undo, OperationAction::Redo] {
        let watch = Watch::default();
        let request = OperationRequest {
            repo_id: shelf.repo_id.clone(),
            action,
            operation_id: None,
        };
        let began = Instant::now();
        let outcome = shelf
            .state
            .apply_operation(request, &watch, &NeverCancelled, &mut |_| Ok(()))
            .expect("撤销、重做");
        assert_eq!(outcome.failures, []);
        println!(
            "{action:?} {:?}，最久占 {:?}",
            began.elapsed(),
            watch.longest.get()
        );
        assert!(watch.longest.get() < Duration::from_secs(2));
    }
}

/// 十万张、三千组一样的：列一次多久。看着像的几组在后台数，不拖慢它。
#[test]
#[ignore = "量速度用，造十万件素材"]
fn listing_does_not_wait_for_the_similar_ones() {
    const COUNT: usize = 100_000;
    const PAGES: usize = 10_000;
    let shelf = Shelf::new("duplicate-list-scale", &[]);
    let mut connection = shelf.open();
    let repo = shelf.state.load_repository_record(&shelf.repo_id);
    let repo = repo.expect("资源库");
    let tx = connection.transaction().expect("事务");
    for (at, print) in library(COUNT, 0).iter().enumerate() {
        let (id, path) = (format!("asset-{at:06}"), format!("图{}/{at}.png", at / 500));
        // 头三千张的内容再出现一次。
        let hash = format!("sha256:{:064x}", if at < 6_000 { at / 2 } else { at });
        let row = AssetRow {
            asset_id: &id,
            repo_id: &repo.library,
            path: &path,
            filename: path.rsplit('/').next().unwrap_or(&path),
            extension: "png",
            size_bytes: 1_000,
            modified_at: "2026-12-01T00:00:00Z",
            hash: Some(&hash),
            status: "synced",
            thumbnail_path: None,
            is_virtual: false,
            provider_id: None,
            provider_item_id: None,
            source_payload: None,
            local_absolute_path: None,
        };
        asset_store::insert_asset(&tx, &row, "2026-12-01T00:00:00Z").expect("素材");
        let sql = format!("SELECT {CONTENT_KEY} FROM assets WHERE asset_id = ?1");
        let content: String = tx.query_row(&sql, [&id], |row| row.get(0)).expect("内容");
        store(&tx, &repo, (&id, &content), &hex::encode(print.to_bytes())).expect("看过");
    }
    // 一万个网页和笔记，每个写着五张图，散在各个文件夹里。
    for at in 0..PAGES {
        let (id, folder) = (format!("page-{at:06}"), at % 200);
        let path = format!(
            "图{folder}/页{at}.{}",
            if at % 2 == 0 { "html" } else { "md" }
        );
        let links = (0..5).map(|link| {
            let picture = folder * 500 + (at * 7 + link) % 500;
            format!("<img src=\"{picture}.png\" class=\"wide\">\n[远](../图9/{link}.png)\n")
        });
        let file = shelf.repo_root.join(&path);
        fs::create_dir_all(file.parent().expect("上一层")).expect("建文件夹");
        fs::write(&file, links.collect::<String>()).expect("写网页");
        let hash = format!("sha256:page{at:060x}");
        let row = AssetRow {
            asset_id: &id,
            repo_id: &repo.library,
            path: &path,
            filename: path.rsplit('/').next().unwrap_or(&path),
            extension: path.rsplit('.').next().unwrap_or(&path),
            size_bytes: 1_000,
            modified_at: "2026-12-01T00:00:00Z",
            hash: Some(&hash),
            status: "synced",
            thumbnail_path: None,
            is_virtual: false,
            provider_id: None,
            provider_item_id: None,
            source_payload: None,
            local_absolute_path: None,
        };
        asset_store::insert_asset(&tx, &row, "2026-12-01T00:00:00Z").expect("素材");
    }
    tx.commit().expect("提交");
    loop {
        let began = Instant::now();
        let same = shelf.state.list_same(&shelf.repo_id).expect("一样的");
        println!(
            "列出来 {:?}，看着像的 {:?} 组",
            began.elapsed(),
            same.similar_count
        );
        assert_eq!((same.groups.len(), same.similar_pending), (3_000, 0));
        if same.similar_count.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    for turn in ["再列一次", "又列一次"] {
        let began = Instant::now();
        let same = shelf.state.list_same(&shelf.repo_id).expect("一样的");
        println!("{turn} {:?}，还在读引用：{}", began.elapsed(), same.reading);
    }
    println!(
        "记着的引用占 {} 字节",
        references::kept_bytes(&shelf.repo_id)
    );
    for turn in 0..4 {
        let began = Instant::now();
        let request = SimilarRequest {
            repo_id: shelf.repo_id.clone(),
            closeness: Closeness::Very,
        };
        let near = shelf.state.list_similar(request).expect("看着像的");
        println!(
            "看着像的第 {turn} 次 {:?}，{} 组，还在读引用：{}",
            began.elapsed(),
            near.groups.len(),
            near.reading
        );
        let pictures = near.groups.iter().flat_map(|group| &group.members);
        let paths: Vec<_> = pictures.map(|picture| picture.path.as_str()).collect();
        let kinds = AssetKinds::load(&shelf.state);
        let began = Instant::now();
        part_of::Sets::load(&shelf.state, &repo, &connection, &kinds, &paths).expect("在哪一套里");
        println!("其中看在哪一套里、被谁用着 {:?}", began.elapsed());
    }
    // 两页来回切，记得下和记不下时各切几回。
    let turns = |label: &str| {
        let bytes = || references::kept_bytes(&shelf.repo_id);
        let mut rounds = 0;
        for turn in 0..4 {
            loop {
                rounds += 1;
                let began = Instant::now();
                let same = shelf.state.list_same(&shelf.repo_id).expect("一样的");
                let first = began.elapsed();
                let began = Instant::now();
                let request = SimilarRequest {
                    repo_id: shelf.repo_id.clone(),
                    closeness: Closeness::Very,
                };
                let near = shelf.state.list_similar(request).expect("看着像的");
                println!(
                    "{label}第 {turn} 回：一样的 {first:?}（还在读：{}），看着像的 {:?}（还在读：{}），占 {} 字节",
                    same.reading,
                    began.elapsed(),
                    near.reading,
                    bytes()
                );
                if !same.reading && !near.reading {
                    break;
                }
                assert!(rounds < 50, "一直读不完");
            }
        }
    };
    turns("记得下");
    references::forget(&shelf.repo_id);
    references::limit(&shelf.repo_id, 1 << 20);
    turns("记不下");
}
