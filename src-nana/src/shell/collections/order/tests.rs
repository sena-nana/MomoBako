//! 手动次序的测试：选了照手动的看和选别的排序各发什么、后端答复以后才重读；拖动落在哪、挪了哪几件；筛选着、
//! 折成一组、还没读完时也对。

use super::*;
use crate::backend::services::repository::CANCELLED;
use crate::backend::services::repository::{AssetGroup, Collection};
use crate::shell::collections::CollectionEffect;
use crate::shell::collections::{CollectionMessage, Shelf, collection_message};
use crate::shell::files::FilesMessage;
use crate::shell::inspect::search::finder;
use crate::shell::status::{ORDERING, StatusLine};
use crate::shell::{ShellMessage, acceptance_scene};

mod held;

fn row(path: &str) -> FileRow {
    FileRow {
        path: path.into(),
        name: path.rsplit('/').next().unwrap_or(path).into(),
        kind: "image".into(),
        asset_id: Some(format!("id-{path}")),
        ..FileRow::default()
    }
}

/// 第 `position` 集，同一部番剧。
fn episode(path: &str, position: usize) -> FileRow {
    let group = AssetGroup {
        key: "番剧".into(),
        label: "番剧".into(),
        title: "番剧".into(),
        subtitle: None,
        count: 2,
        position,
        unit: None,
        noun: None,
        missing: Vec::new(),
    };
    FileRow {
        asset_group: Some(group),
        ..row(path)
    }
}

fn send(model: &mut ShellViewModel, message: CollectionMessage) {
    model.reduce(collection_message(message));
}

fn choose(model: &mut ShellViewModel, field: SortField) {
    let sort = FileSort {
        field,
        descending: false,
    };
    model.reduce(ShellMessage::Files(FilesMessage::SetSort(sort)));
}

/// 开着一个合集，里面有这几件。
fn collection(rows: Vec<FileRow>, manual_order: bool) -> ShellViewModel {
    let mut model = acceptance_scene("live-files-plain");
    send(&mut model, CollectionMessage::CloseMenu);
    let repo_id = model.collections.repo_id.clone().expect("场景有资源库");
    let shelf = Shelf {
        collections: vec![Collection {
            collection_id: "a".into(),
            name: "甲".into(),
            manual_order,
            ..Collection::default()
        }],
        ..Shelf::default()
    };
    model.collections.show(&repo_id, shelf);
    send(&mut model, CollectionMessage::Open("a".into()));
    model.files.set_virtual_rows(rows);
    model.collections.take_effects();
    model
}

/// 正看着的结果请求里写着按什么排。
fn asked(model: &ShellViewModel) -> Vec<String> {
    let view = model.sidebar.filter_view().expect("看着结果");
    let sort = view.request.query.sort.iter();
    sort.map(|sort| sort.field.clone()).collect()
}

/// 重新拖一次，停在那里会排到哪。
fn slot(
    model: &ShellViewModel,
    paths: &[String],
    target: Option<&str>,
    after: bool,
) -> Option<Slot> {
    DragCards::default().slot(model, paths, target, after)
}

/// 交给后端的那几次改次序，连着编号。选中的在哪几个合集里、清单重读这些不算。
fn orders(model: &mut ShellViewModel) -> Vec<(String, OrderChange)> {
    let effects = model.collections.take_effects().into_iter();
    let orders = effects.filter_map(|effect| match effect {
        CollectionEffect::Order { task_id, change } => Some((task_id, change)),
        _ => None,
    });
    orders.collect()
}

fn one_order(model: &mut ShellViewModel) -> (String, OrderChange) {
    let mut orders = orders(model);
    assert_eq!(orders.len(), 1, "一次只交一个：{orders:?}");
    orders.remove(0)
}

fn recorded(model: &mut ShellViewModel, task_id: String, result: Result<(), String>) {
    send(model, CollectionMessage::Ordered { task_id, result });
}

/// 后端记好了交出去的那一次，返回请求。
fn answer(model: &mut ShellViewModel) -> OrderChange {
    let (task_id, change) = one_order(model);
    recorded(model, task_id, Ok(()));
    change
}

fn arranged(change: OrderChange) -> (Vec<String>, Option<String>, String) {
    let OrderChange::Arrange(request) = change else {
        panic!("应当是排次序");
    };
    let sort = request.sort.first().map(|sort| sort.field.clone());
    (request.move_ids, request.before, sort.unwrap_or_default())
}

/// 眼前从前到后。
fn seen(model: &ShellViewModel) -> Vec<String> {
    let rows = model.files.listed_rows(&FileContext::from_model(model));
    rows.iter().map(|row| row.path.clone()).collect()
}

/// 把 `path` 拖到 `target` 上松手。
fn drop_on(model: &mut ShellViewModel, path: &str, target: &str) {
    let paths = [path.to_string()];
    let slot = slot(model, &paths, Some(target), false).expect("能排");
    arrange(model, &paths, &slot);
    send(model, CollectionMessage::CloseMenu);
}

/// 条件的结果重查了几次。
fn queries(model: &mut ShellViewModel) -> usize {
    let effects = format!("{:?}", model.sidebar.take_effects());
    effects.matches("QueryFilter").count()
}

/// 连着拖两次，第一次还没回来：屏幕上两次都已经排好；第二次说自己是接着手动的排，等第一次记好才交出去，都记好才
/// 重读。
#[test]
fn a_second_drag_builds_on_the_first() {
    let mut model = collection(["a", "b", "c", "d"].map(row).to_vec(), false);
    model.sidebar.take_effects();
    drop_on(&mut model, "d", "a");
    assert_eq!(seen(&model), ["d", "a", "b", "c"], "松手就排好");
    assert_eq!(asked(&model), ["manual"]);
    let (first, change) = one_order(&mut model);
    assert_eq!(arranged(change).2, "path", "头一次照看见的次序补");

    drop_on(&mut model, "c", "a");
    assert_eq!(seen(&model), ["d", "c", "a", "b"]);
    assert!(orders(&mut model).is_empty(), "第一次还没回来");
    // 清单这时读回来，还不知道已经改成手动的了。
    let (repo_id, seq) = (model.collections.repo_id.clone(), model.collections.seq);
    let mut stale = model.collections.shelf.clone();
    stale.collections[0].manual_order = false;
    let loaded = CollectionMessage::Loaded {
        repo_id: repo_id.expect("有资源库"),
        seq,
        result: Ok(stale),
    };
    send(&mut model, loaded);
    model.sidebar.requery_quietly();
    assert_eq!(asked(&model), ["manual"]);
    assert_eq!(queries(&mut model), 0, "没记好以前不重读");

    recorded(&mut model, first, Ok(()));
    let (second, change) = one_order(&mut model);
    let (moved, before, sort) = arranged(change);
    assert_eq!(
        (moved, before),
        (vec!["id-c".to_string()], Some("id-a".into()))
    );
    assert_eq!(sort, "manual", "不会再照名称把头一次冲掉");
    assert_eq!(queries(&mut model), 0);
    recorded(&mut model, second, Ok(()));
    assert_eq!(queries(&mut model), 1, "都记好了读一次");
    assert_eq!(seen(&model), ["d", "c", "a", "b"]);
}

/// 连按两下就挪两格。
#[test]
fn two_quick_nudges_move_two_places() {
    let mut model = collection(["a", "b", "c", "d"].map(row).to_vec(), true);
    let path = Some("a".to_string());
    let paths = path.iter().cloned().collect();
    model.files.set_drag_selection(paths, path.clone(), path);
    for expected in [
        ["b", "a", "c", "d"],
        ["b", "c", "a", "d"],
        ["b", "c", "d", "a"],
    ] {
        send(&mut model, CollectionMessage::Nudge(true));
        assert_eq!(seen(&model), expected);
    }
    let sent = [(); 3].map(|()| arranged(answer(&mut model)).1);
    assert_eq!(sent, [Some("id-c".to_string()), Some("id-d".into()), None]);
}

/// 第一次没记成：后面接着它排的也不算，退回原来的看法、重读，告诉用户是哪里；取消的说法不一样。
#[test]
fn a_failed_order_goes_back_and_says_so() {
    for (error, says) in [
        ("磁盘满了", "「甲」的次序没记下"),
        (CANCELLED, "「甲」的次序没有记"),
    ] {
        let mut model = collection(["a", "b", "c"].map(row).to_vec(), false);
        model.sidebar.take_effects();
        let before = asked(&model);
        drop_on(&mut model, "c", "a");
        drop_on(&mut model, "b", "a");
        let (first, _) = one_order(&mut model);
        recorded(&mut model, first, Err(error.into()));
        assert!(orders(&mut model).is_empty(), "后一次没有依据了");
        assert_eq!(asked(&model), before);
        assert_eq!(queries(&mut model), 1, "重读真的次序");
        let failure = model.status.failure().expect("说一声");
        assert!(failure.message.starts_with(says), "{}", failure.message);
        assert_eq!(failure.warning, error == CANCELLED);
        assert!(!model.collections.queue.busy());
    }
}

/// 文件夹里也一样：当场排好，在途的和静默的读取都不冲掉它，记好以后读一次。
#[test]
fn a_folder_keeps_the_new_order_until_it_is_recorded() {
    let mut model = acceptance_scene("live-files-plain");
    send(&mut model, CollectionMessage::CloseMenu);
    model.files.rows = ["a", "b", "c"]
        .map(|name| {
            let folder = &model.files.current_path;
            row(format!("{folder}/{name}").trim_start_matches('/'))
        })
        .to_vec()
        .into();
    model.files.has_more = false;
    model.collections.take_effects();
    model.files.take_effects();
    let paths = seen(&model);
    drop_on(&mut model, &paths[2], &paths[0]);
    let moved = [&paths[2], &paths[0], &paths[1]].map(String::clone);
    assert_eq!(seen(&model), moved);
    let ctx = FileContext::from_model(&model);
    assert!(!model.files.reload_silent(&ctx));
    assert!(!format!("{:?}", model.files.take_effects()).contains("Browse"));
    answer(&mut model);
    assert_eq!(seen(&model), moved);
    let read = format!("{:?}", model.files.take_effects());
    assert_eq!(read.matches("Browse").count(), 1, "{read}");
}

/// 平常记得快，什么也不说；等过 0.3 秒状态区说正在记，记好就收起。
#[test]
fn a_slow_order_is_announced() {
    let mut model = collection(["a", "b", "c"].map(row).to_vec(), false);
    let ordering = StatusLine::Busy(ORDERING);
    drop_on(&mut model, "c", "a");
    assert_eq!(
        crate::window_host::next_timer_in_ms(&model).map(|due| due <= 300),
        Some(true)
    );
    crate::window_host::run_timers(&mut model, 299);
    assert_ne!(StatusLine::project(&model), ordering);
    model.surface_dirty = false;
    crate::window_host::run_timers(&mut model, 1);
    assert_eq!(StatusLine::project(&model), ordering);
    assert!(model.surface_dirty, "要重画");
    assert!(model.close_is_dirty(), "没记好就关要问一声");
    answer(&mut model);
    assert_ne!(StatusLine::project(&model), ordering);
    drop_on(&mut model, "b", "c");
    assert_ne!(StatusLine::project(&model), ordering, "重新计时");
}

/// 次序没记好时，从托盘退出和关窗口一样先问一句；答了不关就还能再问，记好以后直接退出。
#[test]
fn quitting_from_the_tray_asks_about_unrecorded_orders() {
    let mut model = collection(["a", "b", "c"].map(row).to_vec(), false);
    drop_on(&mut model, "c", "a");
    let mut app = crate::MomoBakoApplication {
        shell: model,
        ..Default::default()
    };
    for _ in 0..2 {
        assert!(!crate::window_host::may_quit(&mut app));
        assert!(app.shell.input.pending_close);
        assert!(app.shell.input.notice.contains("确认关闭"));
        app.shell.input.answer_close(false);
    }
    answer(&mut app.shell);
    assert!(crate::window_host::may_quit(&mut app));
}

/// 换到别的资源库以后，剩下的还接着交完，不动现在这个的清单。
#[test]
fn orders_left_behind_are_still_sent() {
    let mut model = collection(["a", "b", "c"].map(row).to_vec(), false);
    drop_on(&mut model, "c", "a");
    drop_on(&mut model, "b", "a");
    let (first, _) = one_order(&mut model);
    model.workspace.active_repo_id = Some("别的".into());
    send(&mut model, CollectionMessage::CloseMenu);
    recorded(&mut model, first, Ok(()));
    let (moved, _, _) = arranged(answer(&mut model));
    assert_eq!(moved, ["id-b"]);
}

/// 十万件的列表里当场挪一张，界面不能卡住。
#[test]
fn a_large_list_is_rearranged_at_once() {
    let rows = (0..100_000).map(|index| row(&format!("{index:06}")));
    let mut model = collection(rows.collect(), true);
    let ctx = FileContext::from_model(&model);
    let started = std::time::Instant::now();
    let moved = ["id-099999".to_string()];
    model
        .files
        .rearrange(&ctx, &moved, Some("id-000001"), |_| true);
    let took = started.elapsed();
    assert_eq!(seen(&model)[..3], ["000000", "099999", "000001"]);
    assert!(took.as_millis() < 500, "{took:?}");
}

/// 合集自己记着照不照手动的看，条件跟着它走；选别的排序以后离开手动的，去整个资源库也不带着。
#[test]
fn a_collection_is_read_in_its_own_order() {
    let mut model = collection(vec![row("图/a.png")], true);
    assert_eq!(asked(&model), ["manual"]);
    choose(&mut model, SortField::AddedAt);
    assert_eq!(asked(&model), ["asset.addedAt"], "当场换");
    let OrderChange::SetManual(request) = answer(&mut model) else {
        panic!("应当关掉手动次序");
    };
    assert!(!request.on);
    assert_eq!(request.container, OrderContainer::Collection("a".into()));
    assert_eq!(asked(&model), ["asset.addedAt"]);
    choose(&mut model, SortField::Manual);
    let OrderChange::SetManual(request) = answer(&mut model) else {
        panic!("应当打开手动次序");
    };
    assert!(request.on);
    assert_eq!(
        request.sort[0].field, "asset.addedAt",
        "没排过的照现在看到的补"
    );
    assert_eq!(asked(&model), ["manual"]);
    choose(&mut model, SortField::Manual);
    assert!(orders(&mut model).is_empty(), "已经是了");

    model.inspect.leave_collection();
    finder::rerun(&mut model);
    let sort = &model.inspect.criteria.sort;
    assert!(sort.iter().all(|sort| sort.field != "manual"), "{sort:?}");
}

/// 文件夹各有各的次序：只有照手动看的那个按手动的读，别的还按大家共用的。
#[test]
fn folders_are_read_by_their_own_order() {
    let mut model = acceptance_scene("live-files-plain");
    send(&mut model, CollectionMessage::CloseMenu);
    model.collections.take_effects();
    let here = model.files.current_path.clone();
    assert_eq!(container(&model), Some(Place::Folder(here.clone())));
    choose(&mut model, SortField::Manual);
    model.files.take_effects();
    let OrderChange::SetManual(request) = answer(&mut model) else {
        panic!("应当打开手动次序");
    };
    assert_eq!(request.container, OrderContainer::Folder(here.clone()));
    let field = |sort: Option<SearchSort>| sort.map(|sort| sort.field);
    assert_eq!(
        field(model.browse_sort(&here, false)),
        Some("manual".into())
    );
    assert_eq!(field(model.browse_sort("别处", false)), None);
    assert_eq!(field(model.browse_sort(&here, true)), None, "回收站没有");
    let read = format!("{:?}", model.files.take_effects());
    assert!(read.contains("Browse"), "照新的重读：{read}");

    choose(&mut model, SortField::SizeBytes);
    assert_eq!(
        field(model.browse_sort(&here, false)),
        Some("sizeBytes".into())
    );
}

/// 拖到一张上是排到它前面；停在自己上不算；最后一张的后半边是最后。
#[test]
fn a_drop_lands_before_the_card_under_it() {
    let paths = ["图/a.png", "图/b.png", "别处/c.png"];
    let mut model = collection(paths.map(row).to_vec(), false);
    let dragged = ["图/b.png".to_string()];
    let before = |path: &str, title: &str| {
        Some(Slot::Before {
            path: path.into(),
            title: title.into(),
        })
    };
    let last = || {
        Some(Slot::Last {
            after: "别处/c.png".into(),
        })
    };
    let at = |model: &ShellViewModel, target, after| slot(model, &dragged, target, after);
    assert_eq!(
        at(&model, Some("图/a.png"), true),
        before("图/a.png", "a.png")
    );
    assert_eq!(at(&model, Some("图/b.png"), false), None);
    assert_eq!(
        at(&model, Some("别处/c.png"), false),
        before("别处/c.png", "c.png")
    );
    assert_eq!(at(&model, Some("别处/c.png"), true), last());
    assert_eq!(at(&model, None, false), last());
    let slot = before("图/a.png", "a.png").expect("前面");
    assert_eq!(words(&model, &slot), "排到「a.png」前面，以后按你排的顺序");
    arrange(&mut model, &dragged, &slot);
    let sent = arranged(answer(&mut model));
    let expected = (
        vec!["id-图/b.png".to_string()],
        Some("id-图/a.png".to_string()),
        "path".to_string(),
    );
    assert_eq!(sent, expected);
    assert_eq!(asked(&model), ["manual"], "从此照自己排的看");
    model.files.set_virtual_rows(paths.map(row).to_vec());
    assert_eq!(words(&model, &slot), "排到「a.png」前面");
}

/// 折成一张卡片的整组一起挪，按组里的先后；几件一起拖时照屏幕上的先后。
#[test]
fn groups_and_selections_move_together() {
    let rows = vec![
        episode("番/2.mkv", 2),
        row("图/a.png"),
        episode("番/1.mkv", 1),
        row("图/b.png"),
    ];
    let mut model = collection(rows, true);
    assert!(model.files.folds_groups());
    let dragged = ["图/b.png".to_string(), "番/1.mkv".to_string()];
    let slot = slot(&model, &dragged, Some("图/a.png"), false).expect("能排");
    arrange(&mut model, &dragged, &slot);
    let (moved, before, sort) = arranged(answer(&mut model));
    assert_eq!(moved, ["id-番/1.mkv", "id-番/2.mkv", "id-图/b.png"]);
    assert_eq!(
        (before.as_deref(), sort.as_str()),
        (Some("id-图/a.png"), "manual")
    );
}

/// 筛选着只看得到一部分时，照看得到的下一张定位置：中间没显示的留在原来的先后里，不会被一起交出去。
#[test]
fn a_filtered_list_places_by_what_is_shown() {
    let mut model = collection(["a.png", "d.png", "f.png"].map(row).to_vec(), true);
    let dragged = ["f.png".to_string()];
    let slot = slot(&model, &dragged, Some("d.png"), true).expect("能排");
    arrange(&mut model, &dragged, &slot);
    let (moved, before, _) = arranged(answer(&mut model));
    assert_eq!(moved, ["id-f.png"], "只交拖着的");
    assert_eq!(before.as_deref(), Some("id-d.png"));
}

/// 文件夹的内容按页取：没读完时不知道哪张是最后，不给「排到最后」；排到读出来的某一张前面照常。
#[test]
fn an_unfinished_folder_has_no_last_place() {
    let mut model = acceptance_scene("coll-many");
    let ctx = FileContext::from_model(&model);
    let place = container(&model).expect("在文件夹里");
    let paths = {
        let cards = cards(&model, &place);
        let paths = cards.iter().map(|card| card.lead.path.clone());
        paths.collect::<Vec<_>>()
    };
    assert!(!ctx.is_virtual() && paths.len() > 1, "{paths:?}");
    let (first, last) = (&paths[..1], paths.last().expect("有文件").as_str());
    model.files.has_more = false;
    let end = Some(Slot::Last { after: last.into() });
    assert_eq!(slot(&model, first, None, false), end);
    assert_eq!(slot(&model, first, Some(last), true), end);
    model.files.has_more = true;
    assert_eq!(slot(&model, first, None, false), None);
    let onto = slot(&model, first, Some(last), true);
    assert!(
        matches!(&onto, Some(Slot::Before { path, .. }) if path == last),
        "{onto:?}"
    );
}

/// 在文件夹里带着条件找：更深的文件不排，也不能排到它前面。
#[test]
fn only_direct_files_are_ordered_in_a_folder() {
    let place = Place::Folder("图".into());
    assert!(ordered_here(&place, &row("图/a.png")));
    assert!(!ordered_here(&place, &row("图/内/a.png")));
    assert!(!ordered_here(&place, &row("a.png")));
    let bare = FileRow {
        asset_id: None,
        ..row("图/a.png")
    };
    assert!(!ordered_here(&place, &bare), "还没登记的没有次序");
    assert!(ordered_here(&Place::Folder(String::new()), &row("a.png")));
}

/// 按键挪一张：到头停下；越过后面那张。
#[test]
fn keys_move_one_card_at_a_time() {
    let mut model = collection(["a.png", "b.png", "c.png"].map(row).to_vec(), true);
    let pick = |model: &mut ShellViewModel, path: &str| {
        let path = Some(path.to_string());
        let paths = path.iter().cloned().collect();
        model.files.set_drag_selection(paths, path.clone(), path);
    };
    pick(&mut model, "a.png");
    assert_eq!(step(&model, false), None);
    let slot = step(&model, true).expect("往后");
    assert!(
        matches!(&slot, Slot::Before { path, .. } if path == "c.png"),
        "{slot:?}"
    );
    pick(&mut model, "b.png");
    assert!(matches!(step(&model, true), Some(Slot::Last { after }) if after == "c.png"));
    send(&mut model, CollectionMessage::Nudge(false));
    let (moved, before, _) = arranged(answer(&mut model));
    assert_eq!(moved, ["id-b.png"]);
    assert_eq!(before.as_deref(), Some("id-a.png"));
    pick(&mut model, "c.png");
    assert_eq!(step(&model, true), None);
}
