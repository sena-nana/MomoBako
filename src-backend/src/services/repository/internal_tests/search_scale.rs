//! 十万件素材的假库：量改一个条件要多久。很慢，平时不跑：
//! `cargo test --release -p momobako-backend --lib search_scale -- --ignored --nocapture`。

use super::super::asset_store::{self, AssetRow, OnExisting};
use super::super::query::search_assets;
use super::*;
use std::time::{Duration, Instant};

const ASSETS: usize = 100_000;
/// 改一个条件多久内要有结果。
const TARGET: Duration = Duration::from_millis(200);

const TAGS: [&str; 12] = [
    "海报",
    "夏日",
    "企划",
    "草稿",
    "定稿",
    "人物",
    "风景",
    "图标",
    "字体设计",
    "参考",
    "待整理",
    "客户甲",
];

/// 造一个库。每件素材有尺寸、评分、色板、标签、说明等十来项元数据，和真实导入后的差不多。
fn fill(connection: &mut Connection, repo_id: &str) {
    let tx = connection.transaction().expect("transaction");
    let now = "2026-12-01T00:00:00Z";
    for index in 0..ASSETS {
        let asset_id = format!("asset-{index:06}");
        let (extension, kind) = [
            ("jpg", "image"),
            ("png", "image"),
            ("flac", "audio"),
            ("pdf", "book"),
        ][index % 4];
        let filename = format!("素材 {index:06} {}.{extension}", TAGS[index * 7 % 12]);
        let path = format!("项目{:03}/第{}批/{filename}", index % 200, index % 7);
        let day = index % 28 + 1;
        let month = index / 28 % 12 + 1;
        asset_store::insert_asset(
            &tx,
            &AssetRow {
                asset_id: &asset_id,
                repo_id,
                path: &path,
                filename: &filename,
                extension,
                size_bytes: (index as i64 * 7919) % 50_000_000,
                modified_at: &format!("2026-{month:02}-{day:02}T08:00:00Z"),
                hash: None,
                status: "synced",
                thumbnail_path: None,
                is_virtual: false,
                provider_id: None,
                provider_item_id: None,
                source_payload: None,
                local_absolute_path: None,
            },
            now,
            OnExisting::Fail,
        )
        .expect("asset");
        let color = |seed: usize| format!("#{:06x}", seed * 2_654_435 % 0xff_ffff);
        let tags = [TAGS[index % 12], TAGS[index * 5 % 11]].map(str::to_string);
        for (key, value) in [
            ("width", serde_json::json!(600 + index % 4000)),
            ("height", serde_json::json!(600 + index * 3 % 3000)),
            ("rating", serde_json::json!(index % 6)),
            ("mediaType", serde_json::json!(kind)),
            ("color", serde_json::json!(color(index))),
            (
                "palette",
                serde_json::json!([
                    color(index + 1),
                    color(index + 2),
                    color(index + 3),
                    color(index + 4)
                ]),
            ),
            (
                "addedToLibraryAt",
                serde_json::json!(format!("2026-{month:02}-{day:02}T09:00:00Z")),
            ),
            (
                "note",
                serde_json::json!(format!("第 {index} 件，夏日企划用过的参考，来自客户甲")),
            ),
            ("artist", serde_json::json!(format!("作者{}", index % 500))),
            (
                "sourceUrl",
                serde_json::json!(format!("https://example.com/works/{index}")),
            ),
            ("tagGroups", serde_json::json!({ "tags": tags })),
        ] {
            asset_store::put_metadata(&tx, &asset_id, key, &value, now).expect("metadata");
        }
        asset_store::replace_tags(&tx, &asset_id, &tags).expect("tags");
    }
    tx.commit().expect("commit");
}

#[test]
#[ignore = "造十万件素材，很慢"]
fn changing_one_condition_answers_within_the_target() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("search-scale");
    let repo_id = create_repository_without_initial_sync(&state, &repo_root);
    let repo = state.load_repository_record(&repo_id).expect("repository");
    let mut connection = state
        .open_repository_connection(&repo_id, &repo.summary.path, &repo.backend_record)
        .expect("connection");
    let started = Instant::now();
    fill(&mut connection, &repo_id);
    println!("造库 {:?}", started.elapsed());
    // 各步单独要多久。
    let kinds = AssetKinds::load(&state);
    let step = |name: &str, run: &dyn Fn() -> usize| {
        let started = Instant::now();
        let count = run();
        println!("  {name}：{count}，{:?}", started.elapsed());
    };
    step("读全部素材", &|| {
        super::super::whole_folder::load_scope_assets(&connection, &repo_id, &kinds, "")
            .expect("assets")
            .len()
    });
    step("读全部元数据", &|| {
        super::super::read_model::load_repository_metadata(&connection, &repo_id, None)
            .expect("metadata")
            .len()
    });
    drop(connection);

    let field =
        |field: &str, op: &str, value: serde_json::Value| Condition::field(field, op, value);
    let cases = [
        (
            "名字里的词",
            field("asset.name", "contains", serde_json::json!("000123")),
        ),
        (
            "全文三个字",
            field("asset.text", "contains", serde_json::json!("第 777 件")),
        ),
        (
            "全文两个字",
            field("asset.text", "contains", serde_json::json!("草稿")),
        ),
        ("标签", field("tags", "is", serde_json::json!(["海报"]))),
        ("四星以上", field("rating", "gte", serde_json::json!(4))),
        (
            "大小一段",
            field(
                "asset.sizeBytes",
                "between",
                serde_json::json!([1_000_000, 1_500_000]),
            ),
        ),
        (
            "最近改过",
            field("asset.modifiedAt", "gte", serde_json::json!("2026-12-10")),
        ),
        (
            "横的",
            field("media.shape", "is", serde_json::json!(["landscape"])),
        ),
        (
            "接近一个颜色",
            field("media.color", "near", serde_json::json!(["#3366cc"])),
        ),
        (
            "一位作者",
            field("artist", "is", serde_json::json!(["作者42"])),
        ),
        ("没有说明", field("note", "empty", serde_json::Value::Null)),
        (
            "几个合在一起",
            field("tags", "is", serde_json::json!(["海报"]))
                .and(field("rating", "gte", serde_json::json!(4)))
                .and(field("asset.extension", "is", serde_json::json!(["jpg"]))),
        ),
    ];
    let mut slow = Vec::new();
    for (name, condition) in cases {
        let query = EntryQuery::of(condition.clone());
        let mut best = Duration::MAX;
        let mut count = 0;
        for _ in 0..3 {
            let started = Instant::now();
            count = search_assets(
                &state,
                SearchRequest {
                    repo_id: Some(repo_id.clone()),
                    query: query.clone(),
                },
            )
            .expect("search")
            .results
            .len();
            best = best.min(started.elapsed());
        }
        println!("{name}：{count} 件，{best:?}");
        if best > TARGET {
            slow.push(name);
        }
    }
    let started = Instant::now();
    let facets = state
        .load_facets(FacetRequest {
            scope: EntryScope {
                repo_id: repo_id.clone(),
                condition: Condition::default(),
            },
            fields: ["asset.kind", "tags", "rating", "artist"]
                .map(str::to_string)
                .to_vec(),
            limit: None,
        })
        .expect("facets");
    println!(
        "四个字段的数量：{} 组，{:?}",
        facets.facets.len(),
        started.elapsed()
    );
    fs::remove_dir_all(root).ok();
    assert!(slow.is_empty(), "超过 {TARGET:?}：{slow:?}");
}
