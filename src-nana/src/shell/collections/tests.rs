//! 合集归约的测试：打开和离开、在里面按条件找、过期的清单不用；标题上没存的字不丢、也不写到别的地方。

use super::*;
use crate::backend::services::repository::Condition;
use crate::shell::acceptance_scene;
use crate::shell::conditions::fields;
use crate::shell::workspace::WorkspacePanel;

/// 「甲」里面有「乙」，外面还有「丙」。
fn shelf() -> Shelf {
    let one = |id: &str, name: &str, parent: Option<&str>| Collection {
        collection_id: id.into(),
        parent_id: parent.map(str::to_string),
        name: name.into(),
        count: 2,
        manual_order: true,
        ..Collection::default()
    };
    let folder = FolderInfo {
        note: Some("过稿都在这".into()),
        ..FolderInfo::default()
    };
    Shelf {
        collections: vec![
            one("a", "甲", None),
            one("b", "乙", Some("a")),
            one("c", "丙", None),
        ],
        folders: BTreeMap::from([("assets".to_string(), folder)]),
    }
}

fn model() -> ShellViewModel {
    let mut model = acceptance_scene("live-files-plain");
    // 先归约一次，让清单认下现在的资源库。
    send(&mut model, CollectionMessage::CloseMenu);
    let repo_id = model.collections.repo_id.clone().expect("场景有资源库");
    model.collections.show(&repo_id, shelf());
    model.collections.take_effects();
    model
}

fn send(model: &mut ShellViewModel, message: CollectionMessage) {
    model.reduce(collection_message(message));
}

fn open(model: &mut ShellViewModel, id: &str) {
    send(model, CollectionMessage::Open(id.into()));
    assert_eq!(shown(model), Some(id));
}

fn typed(model: &mut ShellViewModel, message: HeadingMessage) {
    send(model, CollectionMessage::Heading(message));
}

fn collection(id: &str) -> Place {
    Place::Collection(id.into())
}

/// 交给后端的保存：哪个合集，名字和说明。
fn saves(model: &mut ShellViewModel) -> Vec<(String, Option<String>, Option<String>)> {
    let effects = model.collections.take_effects().into_iter();
    effects
        .filter_map(|effect| match effect {
            CollectionEffect::Save(request, _) => Some((
                request.collection_id.unwrap_or_default(),
                request.name,
                request.note,
            )),
            CollectionEffect::SetFolder(request, _) => Some((request.path, None, request.note)),
            _ => None,
        })
        .collect()
}

fn loaded_as(model: &mut ShellViewModel, shelf: Shelf) {
    let (repo_id, seq) = (model.collections.repo_id.clone(), model.collections.seq);
    let repo_id = repo_id.expect("有资源库");
    let result = Ok(shelf);
    send(
        model,
        CollectionMessage::Loaded {
            repo_id,
            seq,
            result,
        },
    );
}

/// 在合集里加条件还是在这个合集里找，去掉条件回到合集；存不成智能文件夹，换一个合集时条件不带过去。
#[test]
fn conditions_stay_inside_the_open_collection() {
    let mut model = model();
    open(&mut model, "a");
    assert_eq!(model.workspace.panel, WorkspacePanel::SmartFolder);
    let rated = Condition::field(fields::RATING, "gte", 4.0);
    model.inspect.criteria.items = vec![rated];
    crate::shell::inspect::search::finder::rerun(&mut model);
    assert_eq!(shown(&model), Some("a"));
    let view = model.sidebar.filter_view().expect("看着结果");
    let conditions = format!("{:?}", view.request.query);
    assert!(conditions.contains(fields::RATING), "{conditions}");
    assert!(!model.inspect.can_save_search());

    model.inspect.criteria.items.clear();
    crate::shell::inspect::search::finder::rerun(&mut model);
    assert_eq!(shown(&model), Some("a"), "去掉条件还在合集里");

    model.inspect.criteria.items = vec![Condition::field(fields::RATING, "gte", 4.0)];
    crate::shell::inspect::search::finder::rerun(&mut model);
    open(&mut model, "c");
    assert!(model.inspect.criteria.is_empty());
}

/// 正看着的合集没有了就回到文件；上一次的清单晚到时不用。
#[test]
fn a_missing_collection_is_left_and_late_lists_are_dropped() {
    let mut model = model();
    open(&mut model, "b");
    let repo_id = model.collections.repo_id.clone().expect("有资源库");
    let late = model.collections.seq;
    model.collections.reload();
    send(
        &mut model,
        CollectionMessage::Loaded {
            repo_id,
            seq: late,
            result: Ok(Shelf::default()),
        },
    );
    assert_eq!(shown(&model), Some("b"), "过期的一份不算数");
    let mut left = shelf();
    left.collections.retain(|item| item.collection_id != "b");
    loaded_as(&mut model, left);
    assert_eq!(shown(&model), None);
    assert_eq!(model.workspace.panel, WorkspacePanel::Files);
}

/// 改到一半去了别处：字存给原来的那个，新打开的不受影响；清空名字不算改名。
#[test]
fn words_are_saved_where_they_were_typed() {
    let mut model = model();
    open(&mut model, "a");
    typed(
        &mut model,
        HeadingMessage::SetName(collection("a"), "海报".into()),
    );
    typed(
        &mut model,
        HeadingMessage::SetNote(collection("a"), " 留白多 ".into()),
    );
    assert_eq!(saves(&mut model), [], "离开以前不存");
    open(&mut model, "c");
    let expected = ("a".into(), Some("海报".into()), Some("留白多".into()));
    assert_eq!(saves(&mut model), [expected]);
    assert_eq!(model.collections.name_text("c"), "丙");
    assert_eq!(
        model.collections.name_text("a"),
        "海报",
        "读回来以前也是新名字"
    );
    // 晚到的失焦什么也不做。
    typed(&mut model, HeadingMessage::Commit(collection("a")));
    assert_eq!(saves(&mut model), []);

    typed(
        &mut model,
        HeadingMessage::SetName(collection("c"), "  ".into()),
    );
    typed(&mut model, HeadingMessage::Commit(collection("c")));
    assert_eq!(saves(&mut model), []);
    assert_eq!(model.collections.name_text("c"), "丙");
}

/// 切到别的资源库：没存的字先按原来的库存掉，清单换成新库的。
#[test]
fn switching_libraries_keeps_unsaved_words() {
    let mut model = model();
    open(&mut model, "a");
    typed(
        &mut model,
        HeadingMessage::SetNote(collection("a"), "说明".into()),
    );
    let old = model.collections.repo_id.clone().expect("有资源库");
    model.workspace.active_repo_id = Some("别的".into());
    send(&mut model, CollectionMessage::CloseMenu);
    let effects = model.collections.take_effects();
    let saved = effects.iter().find_map(|effect| match effect {
        CollectionEffect::Save(request, _) => Some(request.repo_id.clone()),
        _ => None,
    });
    assert_eq!(saved, Some(old));
}

/// 没存上时字回到输入框，出错的话写在状态区。
#[test]
fn failed_words_come_back() {
    let mut model = model();
    open(&mut model, "a");
    typed(
        &mut model,
        HeadingMessage::SetNote(collection("a"), "说明".into()),
    );
    typed(&mut model, HeadingMessage::Commit(collection("a")));
    let effects = model.collections.take_effects();
    let Some(CollectionEffect::Save(request, done)) = effects.into_iter().next() else {
        panic!("应当存一次");
    };
    let result = Err("磁盘满了".to_string());
    let repo_id = request.repo_id;
    send(
        &mut model,
        CollectionMessage::Saved {
            repo_id,
            done,
            result,
        },
    );
    loaded_as(&mut model, shelf());
    assert_eq!(model.collections.note_text(&collection("a")), "说明");
    assert!(model.collections.heading.pending());
}

/// 交出去的那次保存没成。
fn fail_save(model: &mut ShellViewModel) {
    let effects = model.collections.take_effects().into_iter();
    let mut saves = effects.filter_map(|effect| match effect {
        CollectionEffect::Save(request, done) => Some((request.repo_id, done)),
        _ => None,
    });
    let (repo_id, done) = saves.next().expect("应当存一次");
    assert!(saves.next().is_none(), "只存一次");
    let result = Err("磁盘满了".to_string());
    let failed = CollectionMessage::Saved {
        repo_id,
        done,
        result,
    };
    send(model, failed);
}

/// 离开以后才知道没存上：说清是哪个合集的说明，字留在那里，不反复重试；回去还在，再离开输入框才又存。
#[test]
fn words_that_failed_after_leaving_wait_where_they_were() {
    let mut model = model();
    open(&mut model, "a");
    let note = HeadingMessage::SetNote(collection("a"), "留白多".into());
    typed(&mut model, note);
    open(&mut model, "c");
    fail_save(&mut model);
    let failure = model.status.failure().expect("说一声");
    assert_eq!(
        failure.message,
        "「甲」的说明没存上，字还留在那里：磁盘满了"
    );
    loaded_as(&mut model, shelf());
    send(&mut model, CollectionMessage::CloseMenu);
    assert_eq!(saves(&mut model), [], "不自己重试");
    assert!(model.close_is_dirty(), "这时关窗口要问");
    // 去别的资源库转一圈也还在。
    let old = model.workspace.active_repo_id.replace("别的".into());
    send(&mut model, CollectionMessage::CloseMenu);
    assert!(model.collections.heading.pending());
    model.workspace.active_repo_id = old.clone();
    send(&mut model, CollectionMessage::CloseMenu);
    model.collections.show(&old.expect("有资源库"), shelf());
    model.collections.take_effects();

    open(&mut model, "a");
    assert_eq!(model.collections.note_text(&collection("a")), "留白多");
    typed(&mut model, HeadingMessage::Commit(collection("a")));
    let expected = ("a".into(), None, Some("留白多".into()));
    assert_eq!(saves(&mut model), [expected], "清单和后端说不准，照样存");
}

/// 正在写的时候关窗口：还没离开输入框的、在路上还没回来的都交出来当场写；上次没存上的不再试。
#[test]
fn closing_takes_every_unsaved_word() {
    let mut model = model();
    open(&mut model, "a");
    let name = HeadingMessage::SetName(collection("a"), "海报".into());
    typed(&mut model, name);
    open(&mut model, "b");
    assert_eq!(saves(&mut model).len(), 1, "在路上");
    let note = HeadingMessage::SetNote(collection("b"), "写到一半".into());
    typed(&mut model, note);
    let words = |effects: Vec<CollectionEffect>| {
        let words = effects.into_iter().map(|effect| match effect {
            CollectionEffect::Save(request, done) => {
                (request.repo_id, request.name, request.note, done)
            }
            other => panic!("不是保存：{other:?}"),
        });
        words.collect::<Vec<_>>()
    };
    let now = words(model.collections.words_to_save());
    let texts = now
        .iter()
        .map(|(_, name, note, _)| (name.as_deref(), note.as_deref()));
    let texts = texts.collect::<Vec<_>>();
    assert_eq!(texts, [(Some("海报"), None), (None, Some("写到一半"))]);
    for (repo_id, _, _, done) in now {
        let result = Err("磁盘满了".to_string());
        let failed = CollectionMessage::Saved {
            repo_id,
            done,
            result,
        };
        send(&mut model, failed);
    }
    assert!(model.close_is_dirty(), "没写成就问");
    assert!(
        words(model.collections.words_to_save()).is_empty(),
        "再关就关掉"
    );
}

/// 建好以后打开它，请视图聚焦名字；名字不和旁边的重。
#[test]
fn a_new_collection_opens_for_naming() {
    let mut model = model();
    let count = model.collections.heading.name_focus;
    send(&mut model, CollectionMessage::Create(Some("a".into())));
    let effects = model.collections.take_effects();
    let Some(CollectionEffect::Create(request, _)) = effects.into_iter().next() else {
        panic!("应当新建一次");
    };
    assert_eq!(request.parent_id.as_deref(), Some("a"));
    let made = Collection {
        collection_id: "n".into(),
        parent_id: request.parent_id,
        name: request.name.expect("先起个名字"),
        ..Collection::default()
    };
    send(
        &mut model,
        CollectionMessage::Created {
            repo_id: request.repo_id,
            assets: Vec::new(),
            result: Ok(made),
        },
    );
    assert_eq!(shown(&model), Some("n"));
    assert_eq!(model.collections.heading.name_focus, count + 1);
    let rows = model.collections.rows();
    let depth = rows.iter().find(|row| row.item.collection_id == "n");
    assert_eq!(depth.map(|row| row.depth), Some(2));
}

/// 撤销动了合集或次序的都要重读，只改了文件的不用。
#[test]
fn undo_reloads_only_what_it_touched() {
    let kinds = |names: &[&str]| {
        names
            .iter()
            .map(|name| name.to_string())
            .collect::<Vec<_>>()
    };
    assert!(follows(&kinds(&["placementOrder"])));
    assert!(follows(&kinds(&["tagInfo", "collection"])));
    assert!(!follows(&kinds(&["tagInfo"])));
    assert!(!follows(&[]));
}
