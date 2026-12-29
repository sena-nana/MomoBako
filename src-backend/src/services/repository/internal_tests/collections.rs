//! 合集和手动次序的测试：名单不动文件，每一次改动都能撤销、重做；头一次拖保持看到的次序，之后拖一件只写一行；
//! 删掉的素材回来时还在原处，彻底删掉的不留。

use super::grouping::open;
use super::operation::Bench;
use super::*;
use serde_json::json;

const FILES: [&str; 4] = ["图/a.png", "图/b.png", "图/内/c.png", "别处/d.png"];

pub(super) fn save(bench: &Bench, name: &str, parent: Option<&str>) -> Collection {
    let request = CollectionSaveRequest {
        repo_id: bench.repo_id.clone(),
        name: Some(name.to_string()),
        parent_id: parent.map(str::to_string),
        ..CollectionSaveRequest::default()
    };
    bench.state.save_collection(request).expect("save")
}

/// 改一个合集，`change` 只填要改的。
fn edit(
    bench: &Bench,
    id: &str,
    change: impl FnOnce(&mut CollectionSaveRequest),
) -> Result<Collection, String> {
    let mut request = CollectionSaveRequest {
        repo_id: bench.repo_id.clone(),
        collection_id: Some(id.to_string()),
        ..CollectionSaveRequest::default()
    };
    change(&mut request);
    bench.state.save_collection(request)
}

fn ids(bench: &Bench, paths: &[&str]) -> Vec<String> {
    paths
        .iter()
        .map(|path| bench.id(path).to_string())
        .collect()
}

pub(super) fn members(
    bench: &Bench,
    id: &str,
    add: &[&str],
    remove: &[&str],
) -> CollectionMembersResponse {
    bench
        .state
        .set_collection_members(CollectionMembersRequest {
            repo_id: bench.repo_id.clone(),
            collection_id: id.to_string(),
            add: ids(bench, add),
            remove: ids(bench, remove),
        })
        .expect("members")
}

fn list(bench: &Bench) -> Vec<Collection> {
    bench.state.list_collections(&bench.repo_id).expect("list")
}

/// 按次序的名字，里面的带上一级。
fn tree(bench: &Bench) -> Vec<String> {
    let all = list(bench);
    let name = |id: &str| {
        let mut found = all.iter();
        let found = found.find(|collection| collection.collection_id == id);
        found.expect("上级").name.clone()
    };
    all.iter()
        .map(|collection| match &collection.parent_id {
            Some(parent) => format!("{}/{}", name(parent), collection.name),
            None => collection.name.clone(),
        })
        .collect()
}

/// 一次列出来的素材，用最初的路径说。
pub(super) fn shown(bench: &Bench, query: EntryQuery) -> Vec<&'static str> {
    let list = bench.state.list_entries(&bench.repo_id, query, None);
    let rows = list.expect("list").list.rows;
    let original = |row: &EntryRow| {
        let mut files = FILES.into_iter();
        files.find(|path| bench.id(path) == row.asset_id)
    };
    rows.iter()
        .map(|row| original(row).expect("素材"))
        .collect()
}

pub(super) fn in_collection(bench: &Bench, id: &str) -> Vec<&'static str> {
    shown(
        bench,
        EntryQuery {
            collection_id: Some(id.to_string()),
            sort: vec![SearchSort::ascending("manual")],
            ..EntryQuery::default()
        },
    )
}

pub(super) fn by(field: &str) -> Vec<SearchSort> {
    vec![SearchSort::ascending(field)]
}

pub(super) fn arrange(
    bench: &Bench,
    container: &OrderContainer,
    moved: &[&str],
    before: Option<&str>,
    sort: Vec<SearchSort>,
) -> Result<(), String> {
    bench.state.arrange(ArrangeRequest {
        repo_id: bench.repo_id.clone(),
        container: container.clone(),
        move_ids: ids(bench, moved),
        before: before.map(|path| bench.id(path).to_string()),
        sort,
        seed: None,
    })
}

pub(super) fn placements(bench: &Bench) -> i64 {
    let connection = open(&bench.state, &bench.repo_id);
    let count = connection.query_row("SELECT COUNT(*) FROM placements", [], |row| row.get(0));
    count.expect("count")
}

/// 最近一次操作记了哪几类，各几项。
pub(super) fn recorded(bench: &Bench) -> BTreeMap<String, usize> {
    let connection = open(&bench.state, &bench.repo_id);
    let mut statement = connection
        .prepare(
            "SELECT target FROM operation_items WHERE operation_id = (
               SELECT operation_id FROM operations ORDER BY rowid DESC LIMIT 1)",
        )
        .expect("sql");
    let targets = statement.query_map([], |row| row.get::<_, String>(0));
    let mut found = BTreeMap::new();
    for target in targets.expect("rows") {
        let target = target.expect("row");
        let kind = target.split('/').next().unwrap_or_default().to_string();
        *found.entry(kind).or_default() += 1;
    }
    found
}

/// 新建、改、挪、删，一层套一层；每一步都能退回去再来一遍。
#[test]
fn collections_nest_and_every_change_can_be_undone() {
    let bench = Bench::new("collections-nest");
    let mut seen = vec![tree(&bench)];
    let mut step = |bench: &Bench, expected: &[&str]| {
        let now = tree(bench);
        assert_eq!(now, expected);
        seen.push(now);
    };
    let night = save(&bench, "夜", None).collection_id;
    step(&bench, &["夜"]);
    let post = save(&bench, "投稿", None).collection_id;
    step(&bench, &["夜", "投稿"]);
    let first = save(&bench, "备选", Some(&post)).collection_id;
    step(&bench, &["夜", "投稿", "投稿/备选"]);
    // 同名的可以。
    save(&bench, "备选", Some(&post));
    step(&bench, &["夜", "投稿", "投稿/备选", "投稿/备选"]);
    edit(&bench, &post, |request| request.position = Some(0)).expect("排前面");
    step(&bench, &["投稿", "投稿/备选", "投稿/备选", "夜"]);
    edit(&bench, &night, |request| {
        request.parent_id = Some(post.clone());
        request.position = Some(1);
    })
    .expect("放进去");
    step(&bench, &["投稿", "投稿/备选", "投稿/夜", "投稿/备选"]);
    edit(&bench, &night, |request| {
        request.parent_id = Some(String::new());
        request.name = Some(" 夜景 ".to_string());
    })
    .expect("拿出来");
    step(&bench, &["投稿", "投稿/备选", "投稿/备选", "夜景"]);

    let loop_error = edit(&bench, &post, |request| {
        request.parent_id = Some(first.clone())
    });
    assert!(loop_error.unwrap_err().contains("自己"));
    let itself = edit(&bench, &post, |request| {
        request.parent_id = Some(post.clone())
    });
    assert!(itself.is_err());
    assert!(edit(&bench, &post, |request| request.name = Some("  ".into())).is_err());
    assert!(edit(&bench, "没有", |request| request.name = Some("甲".into())).is_err());

    // 删的时候里面的合集和名单一起走，素材不动。
    members(&bench, &first, &["图/a.png", "别处/d.png"], &[]);
    seen.push(tree(&bench));
    let files = bench.files();
    bench
        .state
        .delete_collection(&bench.repo_id, &post)
        .expect("删");
    assert_eq!(tree(&bench), ["夜景"]);
    assert_eq!(placements(&bench), 0);
    assert_eq!(bench.files(), files);
    seen.push(tree(&bench));
    for expected in seen.iter().rev().skip(1) {
        let undone = bench.undo();
        assert!(undone.failures.is_empty(), "{:?}", undone.failures);
        assert_eq!(&tree(&bench), expected);
    }
    for expected in &seen[1..] {
        let redone = bench.redo();
        assert!(redone.failures.is_empty(), "{:?}", redone.failures);
        assert_eq!(&tree(&bench), expected);
    }
}

/// 图标、颜色、说明只改给了的，空文本是去掉；没变化不留记录。
#[test]
fn only_the_given_fields_change() {
    let bench = Bench::new("collections-fields");
    let id = save(&bench, "夜", None).collection_id;
    let changed = edit(&bench, &id, |request| {
        request.icon = Some("star".into());
        request.color = Some("red".into());
        request.note = Some("给投稿用的".into());
    })
    .expect("改");
    assert_eq!(changed.note.as_deref(), Some("给投稿用的"));
    let changed = edit(&bench, &id, |request| request.icon = Some(String::new())).expect("去掉");
    assert_eq!(
        (changed.icon, changed.color.as_deref()),
        (None, Some("red"))
    );
    let operations = bench.list().len();
    edit(&bench, &id, |request| request.color = Some("red".into())).expect("一样的");
    assert_eq!(bench.list().len(), operations);
    // 之后又改了颜色，前面那一步的图标照样能退：两次改的不是同一项。
    edit(&bench, &id, |request| request.color = Some("blue".into())).expect("改颜色");
    bench.undo();
    bench.undo();
    assert_eq!(list(&bench)[0].icon.as_deref(), Some("star"));
}

/// 一件素材在几个合集里：放进、拿出只算真的变了的，件数不算回收站里的，文件一份也不多。
#[test]
fn members_are_a_list_and_never_touch_files() {
    let bench = Bench::new("collections-members");
    let files = bench.files();
    let sets = ["甲", "乙", "丙"].map(|name| save(&bench, name, None).collection_id);
    for id in &sets {
        let added = members(&bench, id, &["图/b.png", "图/a.png", "图/b.png"], &[]);
        assert_eq!((added.added, added.removed), (2, 0));
        assert_eq!(in_collection(&bench, id), ["图/b.png", "图/a.png"]);
    }
    assert_eq!(bench.files(), files, "同一件在三个合集里，磁盘上只有一份");
    let again = members(
        &bench,
        &sets[0],
        &["图/a.png", "图/内/c.png"],
        &["别处/d.png"],
    );
    assert_eq!((again.added, again.removed), (1, 0));
    assert_eq!(
        in_collection(&bench, &sets[0]),
        ["图/b.png", "图/a.png", "图/内/c.png"]
    );

    let asked = AssetCollectionsRequest {
        repo_id: bench.repo_id.clone(),
        asset_ids: ids(&bench, &["图/a.png", "图/内/c.png", "别处/d.png"]),
    };
    let mut counts = bench.state.asset_collections(asked).expect("counts");
    counts.sort_by_key(|found| std::cmp::Reverse(found.count));
    let counts = counts.iter().map(|found| found.count).collect::<Vec<_>>();
    assert_eq!(counts, [2, 1, 1]);

    let taken = members(&bench, &sets[0], &[], &["图/b.png"]);
    assert_eq!((taken.added, taken.removed), (0, 1));
    bench.undo();
    assert_eq!(
        in_collection(&bench, &sets[0]),
        ["图/b.png", "图/a.png", "图/内/c.png"]
    );
    // 不在资源库里的编号不放进去。
    let unknown = bench
        .state
        .set_collection_members(CollectionMembersRequest {
            repo_id: bench.repo_id.clone(),
            collection_id: sets[0].clone(),
            add: vec!["没有这一件".to_string()],
            remove: Vec::new(),
        });
    assert_eq!(unknown.expect("跳过").added, 0);
}

/// 改名、移动以后还在；删到回收站里不算件数，放回来还在原处；彻底删掉的不留。
#[test]
fn members_follow_the_asset_until_it_is_gone_for_good() {
    let bench = Bench::new("collections-follow");
    let id = save(&bench, "甲", None).collection_id;
    members(&bench, &id, &["图/a.png", "图/b.png", "图/内/c.png"], &[]);
    bench.rename("图/a.png", "z.png").expect("rename");
    bench.relocate(&["图/z.png"], "别处").expect("move");
    assert_eq!(
        in_collection(&bench, &id),
        ["图/a.png", "图/b.png", "图/内/c.png"]
    );

    bench
        .delete(&["别处/z.png", "图/b.png"], None)
        .expect("delete");
    assert_eq!(list(&bench)[0].count, 1);
    assert_eq!(in_collection(&bench, &id), ["图/内/c.png"]);
    let trash = |action: &str| bench.trash(action, None).expect("trash");
    trash("restoreAll");
    assert_eq!(list(&bench)[0].count, 3);
    assert_eq!(
        in_collection(&bench, &id),
        ["图/a.png", "图/b.png", "图/内/c.png"]
    );

    bench.delete(&["图/b.png"], None).expect("delete");
    trash("empty");
    assert_eq!(placements(&bench), 2);
    // 程序外面不见的还可能回来，留着。
    fs::remove_file(bench.folder.join("图/内/c.png")).expect("gone");
    let request = SyncRequest {
        repo_id: bench.repo_id.clone(),
    };
    bench.state.sync_repository(request).expect("sync");
    bench.delete(&["别处/z.png"], None).expect("delete");
    trash("empty");
    assert_eq!(placements(&bench), 1);
}

/// 头一次拖保持看到的次序，整批记一项；之后拖一件只写一行；开着手动时放进来的接在最后。
#[test]
fn the_first_drag_keeps_what_was_seen() {
    let bench = Bench::new("collections-arrange");
    let id = save(&bench, "甲", None).collection_id;
    let place = OrderContainer::Collection(id.clone());
    members(&bench, &id, &["图/内/c.png", "图/b.png", "图/a.png"], &[]);
    assert!(list(&bench)[0].manual_order, "新建的先照放进来的先后");
    bench
        .state
        .set_manual_order(ManualOrderRequest {
            repo_id: bench.repo_id.clone(),
            container: place.clone(),
            on: false,
            sort: by("name"),
            seed: None,
        })
        .expect("改按名字");
    // 屏幕上按名字排：a b c，把 c 拖到 b 前面。
    arrange(
        &bench,
        &place,
        &["图/内/c.png"],
        Some("图/b.png"),
        by("name"),
    )
    .expect("拖");
    assert_eq!(
        in_collection(&bench, &id),
        ["图/a.png", "图/内/c.png", "图/b.png"]
    );
    assert!(list(&bench)[0].manual_order);
    let first = BTreeMap::from([
        ("collection".to_string(), 1),
        ("placementOrder".to_string(), 1),
    ]);
    assert_eq!(recorded(&bench), first);

    // 已经在按手动的看：只写挪的那一行。
    arrange(
        &bench,
        &place,
        &["图/b.png"],
        Some("图/a.png"),
        by("manual"),
    )
    .expect("再拖");
    assert_eq!(
        in_collection(&bench, &id),
        ["图/b.png", "图/a.png", "图/内/c.png"]
    );
    assert_eq!(
        recorded(&bench),
        BTreeMap::from([("placement".to_string(), 1)])
    );
    // 几件一起挪，挨着放，照给的先后；落点自己也在里面时放在下一件前面。
    let moved = ["图/内/c.png", "图/b.png"];
    arrange(&bench, &place, &moved, Some("图/b.png"), Vec::new()).expect("一组");
    assert_eq!(
        in_collection(&bench, &id),
        ["图/内/c.png", "图/b.png", "图/a.png"]
    );
    // 放回原处不算一件事。
    let operations = bench.list().len();
    arrange(&bench, &place, &["图/b.png"], Some("图/a.png"), Vec::new()).expect("原处");
    assert_eq!(bench.list().len(), operations);
    members(&bench, &id, &["别处/d.png"], &[]);
    let four = ["图/内/c.png", "图/b.png", "图/a.png", "别处/d.png"];
    assert_eq!(in_collection(&bench, &id), four);

    for expected in [
        vec!["图/内/c.png", "图/b.png", "图/a.png"],
        vec!["图/b.png", "图/a.png", "图/内/c.png"],
        vec!["图/a.png", "图/内/c.png", "图/b.png"],
        vec!["图/内/c.png", "图/b.png", "图/a.png"],
    ] {
        assert!(bench.undo().failures.is_empty());
        assert_eq!(in_collection(&bench, &id), expected);
    }
    assert!(!list(&bench)[0].manual_order);
    for _ in 0..4 {
        assert!(bench.redo().failures.is_empty());
    }
    assert_eq!(in_collection(&bench, &id), four);

    assert!(arrange(&bench, &place, &["没有吗"][..0], None, Vec::new()).is_err());
    let elsewhere = OrderContainer::Collection("没有".to_string());
    assert!(arrange(&bench, &elsewhere, &["图/b.png"], None, Vec::new()).is_err());
}

/// 整批排过以后有一件离开了合集，撤销时跳过它，别的照退。
#[test]
fn undoing_the_first_ordering_skips_what_left() {
    let bench = Bench::new("collections-left");
    let id = save(&bench, "甲", None).collection_id;
    let place = OrderContainer::Collection(id.clone());
    members(&bench, &id, &["图/内/c.png", "图/b.png", "图/a.png"], &[]);
    arrange(
        &bench,
        &place,
        &["图/内/c.png"],
        Some("图/b.png"),
        by("name"),
    )
    .expect("拖");
    let operation = bench.list()[0].operation_id.clone();
    members(&bench, &id, &[], &["图/内/c.png"]);
    let undone = super::operation::undo_operation(&bench.state, &bench.repo_id, &operation);
    assert!(undone.failures.is_empty(), "{:?}", undone.failures);
    assert_eq!(in_collection(&bench, &id), ["图/b.png", "图/a.png"]);
}

/// 文件夹里的次序：只管直接在里面的，搬走的不算；关掉再打开还是原来的次序。
#[test]
fn a_folder_has_its_own_order() {
    let bench = Bench::new("collections-folder");
    let place = OrderContainer::Folder("图".to_string());
    let folder = || {
        let query = EntryQuery {
            sort: by("manual"),
            ..EntryQuery::of(Condition::field("asset.folder", "within", json!("图")))
        };
        shown(&bench, query)
    };
    let manual = || {
        let infos = bench.state.list_folder_info(&bench.repo_id).expect("infos");
        infos.get("图").is_some_and(|info| info.manual_order)
    };
    let turn = |on: bool| {
        bench.state.set_manual_order(ManualOrderRequest {
            repo_id: bench.repo_id.clone(),
            container: place.clone(),
            on,
            sort: vec![SearchSort {
                field: "name".to_string(),
                direction: "desc".to_string(),
            }],
            seed: None,
        })
    };
    turn(true).expect("开");
    assert!(manual());
    assert_eq!(folder(), ["图/b.png", "图/a.png", "图/内/c.png"]);
    assert_eq!(placements(&bench), 2, "下一层的不归这里管");
    arrange(
        &bench,
        &place,
        &["图/a.png"],
        Some("图/b.png"),
        by("manual"),
    )
    .expect("拖");
    assert_eq!(folder(), ["图/a.png", "图/b.png", "图/内/c.png"]);
    turn(false).expect("关");
    assert!(!manual());
    turn(true).expect("再开");
    assert_eq!(folder(), ["图/a.png", "图/b.png", "图/内/c.png"]);
    assert!(arrange(&bench, &place, &["图/内/c.png"], None, by("manual")).is_err());

    // 目录列表排得一样，文件夹在前。
    let browser = |sort: &str| {
        let request = FileBrowserRequest {
            repo_id: bench.repo_id.clone(),
            directory_path: Some("图".to_string()),
            include_tree: Some(false),
            offset: None,
            limit: None,
            sort: Some(SearchSort::ascending(sort)),
            special_location: None,
        };
        let snapshot = bench.state.load_file_browser(request).expect("browser");
        let entries = snapshot.entries.into_iter();
        entries.map(|entry| entry.name).collect::<Vec<_>>()
    };
    arrange(
        &bench,
        &place,
        &["图/b.png"],
        Some("图/a.png"),
        by("manual"),
    )
    .expect("拖");
    assert_eq!(browser("manual"), ["内", "b.png", "a.png"]);

    // 搬出去的那一行，下次整个重新排的时候去掉；改名跟着走。
    bench.relocate(&["图/内/c.png"], "图").expect("搬进来");
    bench.rename("图", "画").expect("改名");
    let place = OrderContainer::Folder("画".to_string());
    arrange(
        &bench,
        &place,
        &["图/内/c.png"],
        Some("图/b.png"),
        by("manual"),
    )
    .expect("排新来的");
    assert_eq!(placements(&bench), 3);
    bench.relocate(&["画/b.png"], "别处").expect("搬走");
    arrange(
        &bench,
        &place,
        &["图/a.png"],
        Some("图/内/c.png"),
        by("name"),
    )
    .expect("拖");
    assert_eq!(placements(&bench), 2);
    assert!(bench.undo().failures.is_empty());
    assert_eq!(placements(&bench), 3);
}

/// 在合集里数取值：只数名单里的，和条件一起用；别处的同名取值不混进来。
#[test]
fn facets_count_inside_a_collection() {
    let bench = Bench::new("collections-facets");
    let id = save(&bench, "甲", None).collection_id;
    let empty = save(&bench, "空的", None).collection_id;
    members(&bench, &id, &["图/a.png", "别处/d.png"], &[]);
    let total = |collection_id: Option<&str>, folder: &str| {
        let condition = Condition::field("asset.folder", "within", folder);
        let scope = EntryScope {
            repo_id: bench.repo_id.clone(),
            condition,
            collection_id: collection_id.map(str::to_string),
        };
        let request = FacetRequest {
            scope,
            fields: vec!["extension".into()],
            limit: None,
        };
        bench.state.load_facets(request).map(|facets| {
            let counted = facets.facets[0].values.iter().map(|value| value.count);
            (facets.total, counted.sum::<usize>())
        })
    };
    assert_eq!(total(None, "").expect("整个库").0, FILES.len());
    assert_eq!(total(Some(&id), ""), Ok((2, 2)));
    assert_eq!(total(Some(&id), "图"), Ok((1, 1)), "合集和条件都要满足");
    assert_eq!(total(Some(&empty), ""), Ok((0, 0)));
    let missing = total(Some("没有"), "");
    assert!(missing.is_err() || missing == Ok((0, 0)));
}
