//! 选中的在哪几个合集里、放进和拿出、弹层里找和新建。

use super::*;
use crate::backend::services::repository::Collection;
use crate::shell::collections::{CollectionMessage, Done, Shelf, collection_message};
use crate::shell::files::FileRow;
use crate::shell::{ShellMessage, acceptance_scene};

fn send(model: &mut ShellViewModel, message: MembersMessage) {
    model.reduce(collection_message(CollectionMessage::Members(message)));
}

fn collection(id: &str, name: &str, parent: Option<&str>) -> Collection {
    Collection {
        collection_id: id.into(),
        parent_id: parent.map(str::to_string),
        name: name.into(),
        ..Collection::default()
    }
}

/// 开着合集「海报灵感」，里面有 a、b、c 和一个文件夹；「配色」在它里面，「投稿候选」在外面。
fn model() -> ShellViewModel {
    let mut model = acceptance_scene("live-files-plain");
    model.reduce(collection_message(CollectionMessage::CloseMenu));
    let repo_id = model.collections.repo_id.clone().expect("场景有资源库");
    let shelf = Shelf {
        collections: vec![
            collection("p", "海报灵感", None),
            collection("c", "配色", Some("p")),
            collection("t", "投稿候选", None),
        ],
        ..Shelf::default()
    };
    model.collections.show(&repo_id, shelf);
    model.reduce(collection_message(CollectionMessage::Open("p".into())));
    let row = |path: &str| FileRow {
        path: path.into(),
        name: path.into(),
        kind: "image".into(),
        asset_id: Some(format!("id-{path}")),
        ..FileRow::default()
    };
    model
        .files
        .set_virtual_rows(["a", "b", "c"].map(row).into());
    model.collections.take_effects();
    model
}

fn select(model: &mut ShellViewModel, paths: &[&str]) {
    let paths = paths
        .iter()
        .map(|path| path.to_string())
        .collect::<Vec<_>>();
    let last = paths.last().cloned();
    model.files.set_drag_selection(paths, last.clone(), last);
    model.reduce(collection_message(CollectionMessage::CloseMenu));
}

/// 问的是哪几件，和第几次。
fn asked(model: &mut ShellViewModel) -> Option<(Vec<String>, u64)> {
    let effects = model.collections.take_effects().into_iter();
    effects
        .filter_map(|effect| match effect {
            CollectionEffect::Held(request, seq) => Some((request.asset_ids, seq)),
            _ => None,
        })
        .next_back()
}

fn answer(model: &mut ShellViewModel, seq: u64, counts: &[(&str, usize)]) {
    let found = counts.iter().map(|(id, count)| AssetCollection {
        collection_id: id.to_string(),
        count: *count,
    });
    let repo_id = model.collections.repo_id.clone().expect("有资源库");
    let result = Ok(found.collect());
    send(
        model,
        MembersMessage::Held {
            repo_id,
            seq,
            result,
        },
    );
}

fn changes(model: &mut ShellViewModel) -> Vec<(String, Vec<String>, Vec<String>)> {
    let effects = model.collections.take_effects().into_iter();
    effects
        .filter_map(|effect| match effect {
            CollectionEffect::SetMembers(request) => {
                Some((request.collection_id, request.add, request.remove))
            }
            _ => None,
        })
        .collect()
}

/// 选中换了才问，过期的回答不用；清单重读过再问一次。
#[test]
fn the_selection_is_asked_once_and_old_answers_are_dropped() {
    let mut model = model();
    select(&mut model, &["a"]);
    let (assets, first) = asked(&mut model).expect("选中了就问");
    assert_eq!(assets, ["id-a"]);
    model.reduce(collection_message(CollectionMessage::CloseMenu));
    assert_eq!(asked(&mut model), None, "没换就不再问");
    select(&mut model, &["a", "b", "c"]);
    let (assets, second) = asked(&mut model).expect("换了再问");
    assert_eq!(assets, ["id-a", "id-b", "id-c"]);
    answer(&mut model, first, &[("p", 1)]);
    assert_eq!(model.collections.held.count("p"), 0, "先问的那次已经过期");
    answer(&mut model, second, &[("p", 3), ("c", 1)]);
    let held = &model.collections.held;
    assert!(held.whole("p"));
    assert!(!held.whole("c"));
    assert_eq!(held.count("c"), 1);
    model.collections.reload();
    model.reduce(collection_message(CollectionMessage::CloseMenu));
    assert!(asked(&mut model).is_some(), "别处改过以后要重问");
    select(&mut model, &[]);
    assert_eq!(asked(&mut model), None);
    assert!(model.collections.held.assets.is_empty());
}

/// 没全在里面的点了补进去，全在的点了拿出来；手上的数马上就改。
#[test]
fn a_row_puts_in_or_takes_out() {
    let mut model = model();
    select(&mut model, &["a", "b"]);
    let (_, seq) = asked(&mut model).expect("问一次");
    answer(&mut model, seq, &[("p", 2), ("c", 1)]);
    let both = vec!["id-a".to_string(), "id-b".to_string()];
    send(&mut model, MembersMessage::Toggle("c".into()));
    assert_eq!(changes(&mut model), [("c".into(), both.clone(), vec![])]);
    assert!(model.collections.held.whole("c"));
    send(&mut model, MembersMessage::Toggle("c".into()));
    assert_eq!(changes(&mut model), [("c".into(), vec![], both.clone())]);
    assert_eq!(model.collections.held.count("c"), 0);
    send(&mut model, MembersMessage::TakeOut("p".into()));
    assert_eq!(changes(&mut model), [("p".into(), vec![], both)]);
}

/// 找得到的放进去，没有的名字新建一个再放，人留在原来的地方。
#[test]
fn typing_a_name_finds_or_creates() {
    let mut model = model();
    select(&mut model, &["a"]);
    asked(&mut model);
    send(&mut model, MembersMessage::OpenPicker(true));
    let depths = |model: &ShellViewModel| {
        let rows = listed(model).into_iter();
        rows.map(|row| (row.item.name.clone(), row.depth))
            .collect::<Vec<_>>()
    };
    let all = [("海报灵感", 1), ("配色", 2), ("投稿候选", 1)];
    assert_eq!(
        depths(&model),
        all.map(|(name, depth)| (name.into(), depth))
    );
    send(&mut model, MembersMessage::SetText("配".into()));
    assert_eq!(depths(&model), [("配色".to_string(), 1)]);
    assert_eq!(new_name(&model).as_deref(), Some("配"));
    send(&mut model, MembersMessage::Submit);
    assert_eq!(changes(&mut model).len(), 1);
    assert_eq!(model.collections.picker.text, "");

    send(&mut model, MembersMessage::SetText(" 年末展 ".into()));
    send(&mut model, MembersMessage::Submit);
    let mut effects = model.collections.take_effects().into_iter();
    let found = effects.find_map(|effect| match effect {
        CollectionEffect::Create(request, assets) => Some((request, assets)),
        _ => None,
    });
    let (request, assets) = found.expect("没有这个名字就新建");
    assert_eq!(request.name.as_deref(), Some("年末展"));
    let made = CollectionMessage::Created {
        repo_id: request.repo_id,
        assets,
        result: Ok(collection("n", "年末展", None)),
    };
    model.reduce(collection_message(made));
    let expected = ("n".to_string(), vec!["id-a".to_string()], vec![]);
    assert_eq!(changes(&mut model), [expected]);
    assert_eq!(
        crate::shell::collections::shown(&model),
        Some("p"),
        "不打开新的"
    );
    send(&mut model, MembersMessage::SetText("年末展".into()));
    assert_eq!(new_name(&model), None, "已经有了");
}

/// 选中换了，弹层收起来，写了一半的字也不留给别的素材。
#[test]
fn another_selection_closes_the_picker() {
    let mut model = model();
    select(&mut model, &["a"]);
    send(&mut model, MembersMessage::OpenPicker(true));
    send(&mut model, MembersMessage::SetText("年".into()));
    select(&mut model, &["b"]);
    assert!(!model.collections.picker.open);
    assert_eq!(model.collections.picker.text, "");
}

/// 正看着的合集拿出一件，列表要重读。
#[test]
fn taking_out_of_the_shown_collection_rereads_it() {
    let mut model = model();
    model.sidebar.smart_loading = false;
    model.sidebar.take_effects();
    let repo_id = model.collections.repo_id.clone().expect("有资源库");
    let saved = CollectionMessage::Saved {
        repo_id,
        done: Done::Changed,
        result: Ok(()),
    };
    model.reduce(collection_message(saved));
    model.reduce(ShellMessage::Collections(CollectionMessage::CloseMenu));
    assert!(model.sidebar.requery_due_in().is_some() || !model.sidebar.take_effects().is_empty());
}

/// 选的全是文件夹、认不出素材时，列表没换就不再从头找；行读到了再认。
#[test]
fn unknown_rows_are_looked_for_once_per_listing() {
    let mut model = model();
    select(&mut model, &["文件夹"]);
    let first = model.collections.held.rows.clone();
    assert!(first.is_some(), "认过这一版");
    assert_eq!(asked(&mut model), None);
    let rows = (0..100_000).map(|index| FileRow {
        path: index.to_string(),
        kind: "directory".into(),
        ..FileRow::default()
    });
    model.files.set_virtual_rows(rows.collect());
    let all = (0..100_000).map(|index| index.to_string());
    model.files.set_drag_selection(all.collect(), None, None);
    model.reduce(collection_message(CollectionMessage::CloseMenu));
    let started = std::time::Instant::now();
    for _ in 0..20 {
        settle(&mut model);
    }
    let took = started.elapsed();
    eprintln!("十万个文件夹选着，归约二十次：{took:?}");
    assert!(took < std::time::Duration::from_millis(400), "{took:?}");
    let known = FileRow {
        path: "0".into(),
        kind: "image".into(),
        asset_id: Some("id-0".into()),
        ..FileRow::default()
    };
    model.files.set_virtual_rows(vec![known]);
    model.reduce(collection_message(CollectionMessage::CloseMenu));
    let (assets, _) = asked(&mut model).expect("行来了就问");
    assert_eq!(assets, ["id-0"]);
}
