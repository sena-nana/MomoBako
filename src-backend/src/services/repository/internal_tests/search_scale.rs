//! 十万件素材的假库：量改一个条件要多久。很慢，平时不跑：
//! `cargo test --release -p momobako-backend --lib search_scale -- --ignored --nocapture`。

use super::super::asset_store::{self, AssetRow};
use super::super::query::search_assets;
use super::*;
use crate::services::repository::test_support::install_library_kind_plugin;
use std::time::{Duration, Instant};

pub(super) const ASSETS: usize = 100_000;
/// 首屏取多少条内容。
const FIRST_SCREEN: usize = 100;
/// 改一个条件多久内首屏要出来。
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

const KINDS: [(&str, &str); 4] = [
    ("jpg", "image"),
    ("png", "image"),
    ("flac", "audio"),
    ("pdf", "book"),
];

/// 第几件放在哪。
pub(super) fn sample_path(index: usize) -> String {
    let (extension, _) = KINDS[index % 4];
    let filename = format!("素材 {index:06} {}.{extension}", TAGS[index * 7 % 12]);
    format!("项目{:03}/第{}批/{filename}", index % 200, index % 7)
}

/// 给第几件写上元数据和标签。
pub(super) fn describe(tx: &Connection, asset_id: &str, index: usize) {
    let now = "2026-12-01T00:00:00Z";
    let (_, kind) = KINDS[index % 4];
    let day = index % 28 + 1;
    let month = index / 28 % 12 + 1;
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
        asset_store::put_metadata(tx, asset_id, key, &value, now).expect("metadata");
    }
    if kind == "audio" {
        let track = index / 4;
        for (key, value) in [
            ("album", serde_json::json!(format!("专辑 {}", track / 12))),
            ("trackNumber", serde_json::json!(track % 12 + 1)),
        ] {
            asset_store::put_metadata(tx, asset_id, key, &value, now).expect("album");
        }
    }
    asset_store::replace_tags(tx, asset_id, &tags).expect("tags");
}

/// 造一个库。每件素材有尺寸、评分、色板、标签、说明等十来项元数据，和真实导入后的差不多；
/// 歌每十二首一张专辑，除了书都有缩略图，用的是同一张。
fn fill(connection: &mut Connection, repo_id: &LibraryKey, thumbnail: &str) {
    let tx = connection.transaction().expect("transaction");
    let now = "2026-12-01T00:00:00Z";
    for index in 0..ASSETS {
        let asset_id = format!("asset-{index:06}");
        let (extension, kind) = KINDS[index % 4];
        let path = sample_path(index);
        let filename = path.rsplit('/').next().unwrap_or(&path);
        let day = index % 28 + 1;
        let month = index / 28 % 12 + 1;
        asset_store::insert_asset(
            &tx,
            &AssetRow {
                asset_id: &asset_id,
                repo_id,
                path: &path,
                filename,
                extension,
                size_bytes: (index as i64 * 7919) % 50_000_000,
                modified_at: &format!("2026-{month:02}-{day:02}T08:00:00Z"),
                hash: None,
                status: "synced",
                thumbnail_path: (kind != "book").then_some(thumbnail),
                is_virtual: false,
                provider_id: None,
                provider_item_id: None,
                source_payload: None,
                local_absolute_path: None,
            },
            now,
        )
        .expect("asset");
        describe(&tx, &asset_id, index);
    }
    tx.commit().expect("commit");
}

/// 索引几张表一共占多少。
fn index_megabytes(connection: &Connection) -> i64 {
    connection
        .query_row(
            "SELECT COALESCE(SUM(pgsize), 0) / 1048576 FROM dbstat
             WHERE name IN ('asset_index', 'asset_terms', 'asset_numbers', 'asset_text', 'asset_rows')",
            [],
            |row| row.get(0),
        )
        .unwrap_or(-1)
}

#[test]
#[ignore = "造十万件素材，很慢"]
fn changing_one_condition_answers_within_the_target() {
    let (state, root, repo_root, _) = create_test_state("search-scale");
    let repo_id = create_repository_without_initial_sync(&state, &repo_root);
    install_library_kind_plugin(
        &state,
        "user.kind-audio",
        serde_json::json!({
            "id": "audio", "match": [{ "extensions": ["flac"] }],
            "group": { "label": "专辑", "by": ["album"], "title": "album",
                       "order": ["trackNumber"], "unit": "首" }
        }),
    );
    let repo = state.load_repository_record(&repo_id).expect("repository");
    let thumbnail = state
        .repository_thumbnail_root(&repo)
        .expect("thumbnail root")
        .join("cover.png");
    fs::create_dir_all(thumbnail.parent().expect("folder")).expect("thumbnail folder");
    image::RgbImage::new(30, 20)
        .save(&thumbnail)
        .expect("thumbnail");
    let mut connection = state.open_repository_connection(&repo).expect("connection");
    let started = Instant::now();
    fill(
        &mut connection,
        &library_of(&state, &repo_id),
        &thumbnail.to_string_lossy(),
    );
    println!("造库 {:?}", started.elapsed());
    // 各步单独要多久。
    let kinds = AssetKinds::load(&state);
    let step = |name: &str, run: &dyn Fn() -> usize| {
        let started = Instant::now();
        let count = run();
        println!("  {name}：{count}，{:?}", started.elapsed());
    };
    step("读全部素材", &|| {
        super::super::whole_folder::marked_assets(
            &connection,
            &library_of(&state, &repo_id),
            &kinds,
        )
        .expect("assets")
        .len()
    });
    step("读全部元数据", &|| {
        super::super::read_model::load_repository_metadata(
            &connection,
            &library_of(&state, &repo_id),
            None,
            None,
        )
        .expect("metadata")
        .len()
    });
    let search = |condition: &Condition| {
        search_assets(
            &state,
            SearchRequest {
                repo_id: Some(repo_id.clone()),
                query: EntryQuery::of(condition.clone()),
                ..SearchRequest::default()
            },
        )
        .expect("search")
        .results
        .len()
    };
    // 第一次查询开始建索引，建好以前照常有结果。
    let started = Instant::now();
    let first = search(&Condition::field("rating", "is", serde_json::json!(5)));
    println!("还没有索引时：{first} 件，{:?}", started.elapsed());
    let waiting = || {
        connection
            .query_row("SELECT COUNT(*) FROM asset_index_queue", [], |row| {
                row.get::<_, i64>(0)
            })
            .expect("queue")
    };
    while waiting() > 0 {
        std::thread::sleep(Duration::from_millis(50));
    }
    println!("建完索引 {:?}", started.elapsed());
    println!("索引占 {} MB", index_megabytes(&connection));
    // 改一件，到下一次查询补好索引。
    let started = Instant::now();
    for index in 0..200 {
        let id = format!("asset-{index:06}");
        let artist = serde_json::json!(format!("作者{}", index % 500));
        asset_store::put_metadata(&connection, &id, "artist", &artist, "2026-12-02T00:00:00Z")
            .expect("artist");
        super::super::search_index::catch_up(&connection, &repo.library, &kinds).expect("catch up");
    }
    println!("改一件并补上索引 {:?}", started.elapsed() / 200);
    // 命中很多时，时间花在查索引还是花在读命中的内容。
    let landscape = Condition::field("media.shape", "is", serde_json::json!(["landscape"]));
    let found = std::cell::RefCell::new(Vec::new());
    step("横的：查索引", &|| {
        let ids = super::super::search_index::candidates(&connection, &repo, &kinds, &landscape)
            .expect("narrowed");
        *found.borrow_mut() = ids;
        found.borrow().len()
    });
    step("横的：读素材", &|| {
        super::super::read_model::load_assets(
            &connection,
            &library_of(&state, &repo_id),
            Some(&found.borrow()),
        )
        .expect("assets")
        .len()
    });
    step("横的：读元数据", &|| {
        let only = found.borrow();
        super::super::read_model::load_repository_metadata(
            &connection,
            &library_of(&state, &repo_id),
            None,
            Some(&only),
        )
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
    let sorted = |field: &str| {
        let sort = SearchSort {
            field: field.to_string(),
            direction: "desc".to_string(),
        };
        EntryQuery {
            sort: vec![sort],
            ..EntryQuery::default()
        }
    };
    let within = |field: &str, value: serde_json::Value, sort: &str| EntryQuery {
        sort: sorted(sort).sort,
        ..EntryQuery::of(Condition::field(field, "is", value))
    };
    let queries = cases
        .into_iter()
        .map(|(name, condition)| (name, EntryQuery::of(condition)))
        .chain([
            ("整个库", EntryQuery::default()),
            ("整个库按修改时间", sorted("modifiedAt")),
            ("整个库按评分", sorted("rating")),
            ("整个库按收集时间", sorted("asset.addedAt")),
            ("整个库按作者", sorted("metadata.artist")),
            (
                "一位作者再按收集时间",
                within("artist", serde_json::json!(["作者42"]), "asset.addedAt"),
            ),
            (
                "一位作者再按来源",
                within(
                    "artist",
                    serde_json::json!(["作者42"]),
                    "metadata.sourceUrl",
                ),
            ),
            (
                "四星以上再按修改时间",
                EntryQuery {
                    sort: sorted("modifiedAt").sort,
                    ..EntryQuery::of(Condition::field("rating", "gte", serde_json::json!(4)))
                },
            ),
            (
                "海报再按作者",
                within("tags", serde_json::json!(["海报"]), "metadata.artist"),
            ),
        ]);
    let mut slow = Vec::new();
    for (name, query) in queries {
        let timed = |run: &dyn Fn() -> EntryList| {
            (0..3)
                .map(|_| {
                    let started = Instant::now();
                    // 清单交给界面以后还留着，放掉它的时间不算。
                    let list = run();
                    (list.total, started.elapsed())
                })
                .min_by_key(|(_, elapsed)| *elapsed)
                .expect("three runs")
        };
        let list = || {
            state
                .list_entries(&repo_id, query.clone(), None)
                .expect("list")
                .list
        };
        let first_screen = |list: &EntryList| EntryPageRequest {
            repo_id: repo_id.clone(),
            folder: list.folder.clone(),
            collection_id: None,
            asset_ids: list
                .rows
                .iter()
                .take(FIRST_SCREEN)
                .map(|row| row.asset_id.clone())
                .collect(),
        };
        let (count, listed) = timed(&list);
        let (_, shown) = timed(&|| {
            let list = list();
            let page = state.load_entries(first_screen(&list)).expect("page");
            assert_eq!(page.entries.len(), list.total.min(FIRST_SCREEN));
            list
        });
        // 整行的旧查法太慢，只跑一次。
        let started = Instant::now();
        let old = whole_rows(&state, &repo_id, &query);
        let whole = started.elapsed();
        println!("{name}：{count} 件，清单 {listed:?}，到首屏 {shown:?}，整行 {whole:?}");
        let list = list();
        assert_eq!(list.total, old.len(), "{name}");
        for (row, entry) in list.rows.iter().zip(&old) {
            assert_eq!(Some(&row.asset_id), entry.asset_id.as_ref(), "{name}");
            let group = row
                .group
                .map(|at| (&list.groups[at.index], at.position))
                .map(|(group, at)| (&group.key, group.count, at, &group.missing));
            let expected = entry
                .asset_group
                .as_ref()
                .map(|group| (&group.key, group.count, group.position, &group.missing));
            assert_eq!(group, expected, "{name}");
        }
        // 按文字的元数据排还比目标多一点，只量不拦。
        let text = query
            .sort
            .iter()
            .any(|sort| sort.field == "metadata.artist");
        if !text && shown > TARGET {
            slow.push(name);
        }
    }
    let started = Instant::now();
    let facets = state
        .load_facets(FacetRequest {
            scope: EntryScope {
                repo_id: repo_id.clone(),
                condition: Condition::default(),
                ..EntryScope::default()
            },
            fields: ["asset.kind", "tags", "rating", "artist"]
                .map(str::to_string)
                .to_vec(),
            limit: None,
        })
        .expect("facets");
    println!(
        "整个库四个字段的数量：{} 组，{:?}",
        facets.facets.len(),
        started.elapsed()
    );
    // 取用整组以前先找成员：两百件里挑，不读整个库。
    let started = Instant::now();
    let chosen = state
        .summarize_groups(GroupsSummaryRequest {
            repo_id: repo_id.clone(),
            groups: ChosenGroups {
                group_by: vec!["artist".into()],
                group_ids: vec![r#"["作者42"]"#.into()],
                sort: vec![SearchSort {
                    field: "metadata.rating".into(),
                    direction: "asc".into(),
                }],
                ..ChosenGroups::default()
            },
            ..GroupsSummaryRequest::default()
        })
        .expect("members");
    println!("一组的成员：{} 件，{:?}", chosen.files, started.elapsed());
    if started.elapsed() > TARGET {
        slow.push("一组的成员");
    }
    fs::remove_dir_all(root).ok();
    assert!(slow.is_empty(), "超过 {TARGET:?}：{slow:?}");
}
