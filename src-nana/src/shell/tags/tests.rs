//! 标签页：打的字不丢也不写错对象、拖动、合并的卡片、正在跑和停下的分清楚、撤销以后重读该重读的。

use nana_ui::runtime::PointerDragPhase;

use super::super::acceptance_scene;
use super::super::files::{BatchChange, BatchMessage, FilesEffect, FilesMessage};
use super::super::sidebar::SidebarEffect;
use super::super::view_harness::ShellHarness;
use super::change::{ChangeMessage, Standing, change_message, standing};
use super::old_name::{OldNameMessage, answer_new, asset_draft, old_name_message, selection_draft};
use super::*;
use crate::backend::services::mutsuki_runner::PROTOCOL_TAG_CHANGE;
use crate::backend::services::repository::{TagChangeFailure, TaskProgressSnapshot};
use crate::dispatch::task_guard::tests::InlineHost;

const OTHER: &str = "另一个资源库";

fn plain() -> ShellViewModel {
    let mut model = acceptance_scene("tags-plain");
    model.tags.take_effects();
    model
}

fn send(model: &mut ShellViewModel, message: TagsMessage) {
    model.reduce(tags_message(message));
}

fn change(model: &mut ShellViewModel, message: ChangeMessage) {
    model.reduce(change_message(message));
}

fn ask(model: &mut ShellViewModel, from: &str, into: Option<&str>) {
    let (from, into) = (from.to_string(), into.map(str::to_string));
    change(model, ChangeMessage::Ask { from, into });
}

fn typed(model: &mut ShellViewModel, field: TagField, of: &str, text: &str) {
    send(model, TagsMessage::Edit(field, of.into()));
    send(model, TagsMessage::SetDraft(field, of.into(), text.into()));
}

/// 换到资源库 `repo_id`：上一个的内容收掉。
fn switch(model: &mut ShellViewModel, repo_id: &str) {
    model.workspace.active_repo_id = Some(repo_id.into());
    model.tags.clear();
}

fn repo(model: &ShellViewModel) -> String {
    model.workspace.active_repo_id.clone().expect("开着资源库")
}

fn runs(model: &mut ShellViewModel) -> Vec<TagChangeRequest> {
    let effects = model.tags.take_effects().into_iter();
    let runs = effects.filter_map(|effect| match effect {
        TagsEffect::Run(request) => Some(request),
        _ => None,
    });
    runs.collect()
}

fn names(request: &TagChangeRequest) -> (&str, Option<&str>) {
    (request.from[0].as_str(), request.into.as_deref())
}

/// 列表读回来，里面有一次没做完的。
fn unfinished(model: &mut ShellViewModel, failures: Vec<TagChangeFailure>) -> UnfinishedTagChange {
    let change = UnfinishedTagChange {
        change_id: "change-1".into(),
        operation_id: "op-1".into(),
        from: vec!["角色".into()],
        into: Some("人物".into()),
        failures,
    };
    let mut list = model.tags.list.clone().unwrap_or_default();
    list.unfinished = vec![change.clone()];
    let generation = model.tags.generation();
    let result = Ok(list);
    send(model, TagsMessage::Loaded { generation, result });
    change
}

fn done(request: &TagChangeRequest, change_id: Option<&str>) -> Changed {
    Ok(TagChangeResponse {
        repo_id: request.repo_id.clone(),
        operation_id: Some("op-1".into()),
        change_id: change_id.map(str::to_string),
        changed: 5,
        failures: Vec::new(),
    })
}

fn task(id: &str) -> TaskProgressSnapshot {
    TaskProgressSnapshot {
        task_id: id.into(),
        protocol_id: PROTOCOL_TAG_CHANGE.into(),
        status: "running".into(),
        phase: None,
        label: None,
        current: Some(26),
        total: Some(29),
        percent: None,
        error: None,
        updated_at: "2026-10-08T08:00:00Z".into(),
    }
}

fn says(harness: &ShellHarness, text: &str) -> bool {
    let mut nodes = harness.nodes().into_iter();
    nodes.any(|node| node.label.is_some_and(|label| label.contains(text)))
}

#[test]
fn renaming_onto_an_existing_tag_asks_to_merge_and_can_be_turned_around() {
    let mut model = plain();
    send(&mut model, TagsMessage::Select("角色".into()));
    typed(&mut model, TagField::Name, "角色", " 人物 ");
    send(
        &mut model,
        TagsMessage::Commit(TagField::Name, "角色".into()),
    );
    let card = model.tags.change.card().expect("先问");
    assert_eq!(
        (card.from.as_str(), card.into.as_deref()),
        ("角色", Some("人物"))
    );
    assert!(runs(&mut model).is_empty(), "用户点了才动手");

    change(&mut model, ChangeMessage::Swap);
    let card = model.tags.change.card().expect("反过来接着问");
    assert_eq!(
        (card.from.as_str(), card.into.as_deref()),
        ("人物", Some("角色"))
    );
    assert!(card.preview.is_none(), "反过来要重新算");
    change(&mut model, ChangeMessage::Confirm);
    let runs = runs(&mut model);
    assert_eq!(
        runs.iter().map(names).collect::<Vec<_>>(),
        [("人物", Some("角色"))]
    );
}

/// 列表里多一个「Hero」。
fn with_hero(model: &mut ShellViewModel) {
    let mut list = model.tags.list.clone().unwrap_or_default();
    let mut hero = list.tags[0].clone();
    hero.name = "Hero".into();
    list.tags.push(hero);
    let generation = model.tags.generation();
    let result = Ok(list);
    send(model, TagsMessage::Loaded { generation, result });
}

fn commit_name(model: &mut ShellViewModel, of: &str, text: &str) {
    typed(model, TagField::Name, of, text);
    send(model, TagsMessage::Commit(TagField::Name, of.into()));
}

fn carded(model: &ShellViewModel) -> Option<(&str, Option<&str>)> {
    let card = model.tags.change.card()?;
    Some((card.from.as_str(), card.into.as_deref()))
}

/// 和已有的只差大小写也是同一个标签：先问，用已有的写法；只改自己的大小写仍是改名。
#[test]
fn a_name_that_differs_only_in_case_is_the_same_tag() {
    let mut model = plain();
    with_hero(&mut model);
    commit_name(&mut model, "角色", " hero ");
    assert_eq!(carded(&model), Some(("角色", Some("Hero"))));
    assert!(runs(&mut model).is_empty());

    change(&mut model, ChangeMessage::Dismiss);
    commit_name(&mut model, "Hero", "HERO");
    assert_eq!(carded(&model), None, "改的是它自己");
    answer_new(&mut model);
    let done = runs(&mut model);
    assert_eq!(
        done.iter().map(names).collect::<Vec<_>>(),
        [("Hero", Some("HERO"))]
    );
}

/// 打的是旧名字，它现在的名字按同一规则找；现在的名字就是它自己时没有要改的。
#[test]
fn the_present_name_of_an_old_one_is_found_whatever_its_case() {
    let answer = |model: &mut ShellViewModel, now: &str| {
        let ask = model.tags.old_name.ask_id();
        let result = Ok(ResolvedTag {
            name: "主人公".into(),
            merged_into: Some(now.into()),
        });
        model.reduce(old_name_message(OldNameMessage::Resolved { ask, result }));
        model.reduce(old_name_message(OldNameMessage::UseCurrent));
    };
    let mut model = plain();
    with_hero(&mut model);
    commit_name(&mut model, "角色", "主人公");
    answer(&mut model, "hero");
    assert_eq!(carded(&model), Some(("角色", Some("Hero"))));

    change(&mut model, ChangeMessage::Dismiss);
    model.tags.take_effects();
    commit_name(&mut model, "人物", "主人公");
    answer(&mut model, "人物");
    assert_eq!(carded(&model), None);
    assert!(runs(&mut model).is_empty(), "它本来就叫这个");
    assert!(model.tags.editing().is_none());
    assert_eq!(draft(&model, TagField::Name, "人物"), "人物");
}

/// 先前那次「会改掉什么」晚到，不能写进后来的卡片。
#[test]
fn a_late_preview_does_not_land_on_another_card() {
    let mut model = plain();
    ask(&mut model, "角色", Some("人物"));
    let late = model.tags.change.ask_id();
    ask(&mut model, "常用", None);
    let result = Err("晚到的".to_string());
    change(&mut model, ChangeMessage::Previewed { ask: late, result });
    assert!(model.tags.change.card().expect("第二张").preview.is_none());
}

#[test]
fn renaming_to_an_old_name_asks_which_one() {
    let mut model = acceptance_scene("tags-rename-old");
    assert!(model.tags.old_name.waiting().is_some());
    let mut keep = model.clone();
    model.reduce(old_name_message(OldNameMessage::UseCurrent));
    let card = model
        .tags
        .change
        .card()
        .expect("现在的名字已经有了，先看过再并");
    assert_eq!(
        (card.from.as_str(), card.into.as_deref()),
        ("人物", Some("海边"))
    );

    keep.reduce(old_name_message(OldNameMessage::KeepTyped));
    let asked = keep.tags.old_name.ask_id();
    let effects = keep.tags.take_effects();
    assert!(
        matches!(&effects[..], [TagsEffect::KeepTyped { name, .. }] if name == "海滩"),
        "先断开旧名字：{effects:?}"
    );
    let result = Ok(());
    keep.reduce(old_name_message(OldNameMessage::Kept {
        ask: asked,
        result,
    }));
    let runs = runs(&mut keep);
    assert_eq!(
        runs.iter().map(names).collect::<Vec<_>>(),
        [("人物", Some("海滩"))]
    );
}

/// 点了别处、选了别的标签、换了资源库，打到一半的都还在，而且只属于它自己那个标签。
#[test]
fn half_typed_names_stay_with_their_own_tag() {
    let mut model = plain();
    let home = repo(&model);
    send(&mut model, TagsMessage::Select("角色".into()));
    typed(&mut model, TagField::Name, "角色", "登场人");
    send(
        &mut model,
        TagsMessage::CloseEdit(TagField::Name, "角色".into()),
    );
    send(&mut model, TagsMessage::Select("常用".into()));
    assert_eq!(draft(&model, TagField::Name, "常用"), "常用");
    switch(&mut model, OTHER);
    assert_eq!(
        draft(&model, TagField::Name, "角色"),
        "角色",
        "别的资源库里没打过"
    );
    switch(&mut model, &home);
    assert_eq!(draft(&model, TagField::Name, "角色"), "登场人");
}

/// 后一处先打开、前一处才报收起：只收自己。
#[test]
fn closing_one_popover_does_not_close_the_next() {
    let mut model = plain();
    send(
        &mut model,
        TagsMessage::Edit(TagField::Group, "角色".into()),
    );
    send(
        &mut model,
        TagsMessage::CloseEdit(TagField::Name, "角色".into()),
    );
    let editing = model.tags.editing().expect("还开着");
    assert_eq!(editing.field, TagField::Group);
}

#[test]
fn a_change_in_progress_is_not_shown_as_stopped() {
    let mut model = plain();
    ask(&mut model, "角色", Some("人物"));
    change(&mut model, ChangeMessage::Confirm);
    let request = runs(&mut model).remove(0);
    model.reduce(ShellMessage::TaskProgressLoaded(vec![task("t1")]));
    let listed = unfinished(&mut model, Vec::new());
    assert_eq!(standing(&model, &listed), Standing::Running);
    assert!(change::stuck(&model).is_none());
    let progress = change::progress(&model).expect("正在改");
    assert!(progress.ends_with("写了 26 / 29"), "{progress}");
    ask(&mut model, "常用", Some("人物"));
    assert!(model.tags.change.card().is_none(), "一次只改一件");

    // 离开这一页再回来，仍接得上。
    model.reduce(ShellMessage::SetWorkspacePanel(WorkspacePanel::Files));
    model.reduce(ShellMessage::SetWorkspacePanel(WorkspacePanel::Tags));
    assert!(change::busy(&model));

    let result = done(&request, Some("change-1"));
    change(&mut model, ChangeMessage::Finished { request, result });
    assert_eq!(
        standing(&model, &listed),
        Standing::Stopped,
        "自己刚做完的还挂在任务列表上，不算别人在跑"
    );
    change(&mut model, ChangeMessage::Retry("change-1".into()));
    let runs = runs(&mut model);
    assert_eq!(runs[0].change_id.as_deref(), Some("change-1"));
}

/// 插件在改时不给「再写一次」；它改完了重读。
#[test]
fn a_change_run_by_another_program_is_running_until_it_ends() {
    let mut model = plain();
    model.reduce(ShellMessage::TaskProgressLoaded(vec![task("plugin")]));
    let listed = unfinished(&mut model, Vec::new());
    assert_eq!(standing(&model, &listed), Standing::Running);
    model.tags.take_effects();
    model.reduce(ShellMessage::TaskProgressLoaded(Vec::new()));
    let effects = model.tags.take_effects();
    let read = |effect: &TagsEffect| matches!(effect, TagsEffect::List { .. });
    assert!(effects.iter().any(read), "改完了要重读：{effects:?}");
    assert_eq!(standing(&model, &listed), Standing::Stopped);
}

/// 跑着时换了资源库：结果不写进别的资源库，回去还知道它在跑。
#[test]
fn a_change_outlives_switching_libraries() {
    let mut model = plain();
    let home = repo(&model);
    ask(&mut model, "角色", Some("人物"));
    change(&mut model, ChangeMessage::Confirm);
    let request = runs(&mut model).remove(0);
    switch(&mut model, OTHER);
    assert!(!change::busy(&model), "那边在改，不挡这边");
    switch(&mut model, &home);
    assert!(change::busy(&model));
    switch(&mut model, OTHER);
    let result = done(&request, None);
    change(&mut model, ChangeMessage::Finished { request, result });
    assert!(model.tags.done().is_none(), "不是这个资源库的事");
    switch(&mut model, &home);
    assert!(!change::busy(&model));
}

/// 单件详情里打好了、还没问回来就点了别的素材：写给打字时的那个。
#[test]
fn a_tag_typed_on_one_asset_is_written_to_that_asset() {
    let mut model = acceptance_scene("files-selected-metadata");
    let asset_id = model.inspect.current_asset_id().expect("选着").to_string();
    model.reduce(ShellMessage::Files(FilesMessage::SetTagDraft(
        "海边".into(),
    )));
    model.reduce(ShellMessage::Files(FilesMessage::SubmitTagDraft(
        "海边".into(),
    )));
    model.reduce(ShellMessage::Files(FilesMessage::ActivateRow(
        "notes/page.pdf".into(),
    )));
    assert_ne!(model.inspect.current_asset_id(), Some(asset_id.as_str()));
    model.files.take_effects();
    answer_new(&mut model);
    let effects = model.files.take_effects();
    let batch = effects.iter().find_map(|effect| match effect {
        FilesEffect::BatchMetadata {
            asset_ids, change, ..
        } => Some((asset_ids, change)),
        _ => None,
    });
    let batch = batch.unwrap_or_else(|| panic!("要写给原来那个：{effects:?}"));
    assert_eq!(*batch.0, [asset_id]);
    assert!(matches!(batch.1, BatchChange::AddTag(tag) if tag == "海边"));
}

/// 打好以后换了选择：不写给新选的，字留着。
#[test]
fn a_tag_typed_for_a_selection_is_not_written_to_another() {
    let mut model = acceptance_scene("source-edit");
    let batch = |message| ShellMessage::Files(FilesMessage::Batch(message));
    model.reduce(batch(BatchMessage::SetTagDraft("海边".into())));
    model.reduce(batch(BatchMessage::SubmitTagDraft("海边".into())));
    let selected = model.files.selected_paths().to_vec();
    model.reduce(ShellMessage::Files(FilesMessage::ClearSelection));
    model.files.take_effects();
    answer_new(&mut model);
    let effects = model.files.take_effects();
    let wrote = |effect: &FilesEffect| matches!(effect, FilesEffect::BatchMetadata { .. });
    assert!(!effects.iter().any(wrote), "{effects:?}");
    assert_eq!(selection_draft(&model), "");
    model.files.set_selected_paths(selected);
    assert_eq!(selection_draft(&model), "海边");
}

/// 字记在选中的那几项上：改选别的后看不到，回车也写不过去；先后不同的同几项还是它。
#[test]
fn a_half_typed_tag_belongs_to_the_items_selected_then() {
    let mut model = acceptance_scene("source-edit");
    let batch = |message| ShellMessage::Files(FilesMessage::Batch(message));
    model.reduce(batch(BatchMessage::SetTagDraft("海边".into())));
    let mut selected = model.files.selected_paths().to_vec();
    model.files.set_selected_paths(selected[1..].to_vec());
    assert_eq!(selection_draft(&model), "", "少了一项就是另外的几项");
    model.reduce(batch(BatchMessage::SetTagDraft("街景".into())));
    selected.reverse();
    model.files.set_selected_paths(selected.clone());
    assert_eq!(selection_draft(&model), "海边");

    // 问的工夫里只是先后变了，照写。
    model.reduce(batch(BatchMessage::SubmitTagDraft("海边".into())));
    selected.reverse();
    model.files.set_selected_paths(selected.clone());
    model.files.take_effects();
    answer_new(&mut model);
    let effects = model.files.take_effects();
    let wrote = |effect: &FilesEffect| matches!(effect, FilesEffect::BatchMetadata { .. });
    assert!(effects.iter().any(wrote), "{effects:?}");
    assert_eq!(selection_draft(&model), "", "加好了才清掉");
    model.files.set_selected_paths(selected[1..].to_vec());
    assert_eq!(selection_draft(&model), "街景", "别的几项打的还在");
}

/// 问旧名字时又改了字：先前那次的答复不算数。
#[test]
fn typing_on_drops_the_pending_question() {
    let mut model = acceptance_scene("files-selected-metadata");
    model.reduce(ShellMessage::Files(FilesMessage::SetTagDraft(
        "角色".into(),
    )));
    model.reduce(ShellMessage::Files(FilesMessage::SubmitTagDraft(
        "角色".into(),
    )));
    let ask = model.tags.old_name.ask_id();
    model.reduce(ShellMessage::Files(FilesMessage::SetTagDraft(
        "角色设定".into(),
    )));
    let result = Ok(ResolvedTag {
        name: "人物".into(),
        merged_into: Some("人物".into()),
    });
    model.reduce(old_name_message(OldNameMessage::Resolved { ask, result }));
    assert!(model.tags.old_name.waiting().is_none());
    assert_eq!(asset_draft(&model), "角色设定");
}

/// 标签页改名也一样：答复还没到、正等着选、正在断开旧名字，三处又改了字都作废，后打的字还在。
#[test]
fn typing_on_while_renaming_drops_the_pending_question() {
    let old = |now: Option<&str>| {
        Ok(ResolvedTag {
            name: "主角".into(),
            merged_into: now.map(str::to_string),
        })
    };
    for step in 0..3 {
        let mut model = plain();
        commit_name(&mut model, "角色", "主角");
        let ask = model.tags.old_name.ask_id();
        let resolved = |result| old_name_message(OldNameMessage::Resolved { ask, result });
        if step > 0 {
            model.reduce(resolved(old(Some("人物"))));
            assert!(model.tags.old_name.waiting().is_some());
        }
        if step > 1 {
            model.reduce(old_name_message(OldNameMessage::KeepTyped));
        }
        let more = "主角们".to_string();
        send(
            &mut model,
            TagsMessage::SetDraft(TagField::Name, "角色".into(), more),
        );
        assert!(model.tags.old_name.waiting().is_none(), "第 {step} 种");
        model.reduce(match step {
            0 => resolved(old(None)),
            1 => old_name_message(OldNameMessage::UseCurrent),
            _ => old_name_message(OldNameMessage::Kept {
                ask,
                result: Ok(()),
            }),
        });
        assert!(runs(&mut model).is_empty(), "第 {step} 种：不按旧字改");
        assert_eq!(carded(&model), None);
        assert_eq!(draft(&model, TagField::Name, "角色"), "主角们");
    }
}

/// 在别处打字不算改了这一处。
#[test]
fn typing_elsewhere_keeps_the_pending_question() {
    let mut model = plain();
    commit_name(&mut model, "角色", "主角");
    let elsewhere = TagsMessage::SetDraft(TagField::Merge, "角色".into(), "人".into());
    send(&mut model, elsewhere);
    let other = TagsMessage::SetDraft(TagField::Name, "常用".into(), "常".into());
    send(&mut model, other);
    answer_new(&mut model);
    assert_eq!(names(&runs(&mut model)[0]), ("角色", Some("主角")));
}

/// 撤销会连带退回条件、文件夹和动作，动了哪些就重读哪些。
#[test]
fn undoing_rereads_what_the_records_say() {
    let mut model = plain();
    let repo_id = repo(&model);
    model.sidebar.take_effects();
    reread_records(&mut model, &repo_id, Some(&["smartFolder".into()]));
    let smart = model.sidebar.take_effects();
    let read = |effect: &SidebarEffect| matches!(effect, SidebarEffect::LoadSmartFolders { .. });
    assert!(smart.iter().any(read), "{smart:?}");
    assert!(model.tags.take_effects().is_empty(), "标签没动，不重读");
    reread_records(&mut model, &repo_id, Some(&["tagGroupMember".into()]));
    let effects = model.tags.take_effects();
    assert!(
        matches!(&effects[..], [TagsEffect::List { .. }, ..]),
        "{effects:?}"
    );
}

#[test]
fn undoing_from_the_sentence_names_the_change() {
    let mut model = acceptance_scene("tags-page");
    model.files.take_effects();
    change(&mut model, ChangeMessage::UndoDone);
    let operation_id = super::super::operations::tests::answer(&mut model, &[], &[]);
    assert_eq!(operation_id, "op-merge");
    assert!(model.tags.done().is_none(), "撤完了那句话收掉");
}

/// 「去看」：别的条件都去掉，只照这个标签筛。
#[test]
fn looking_at_a_tag_filters_by_it() {
    let mut model = plain();
    send(&mut model, TagsMessage::Look("人物".into()));
    let items = &model.inspect.criteria.items;
    assert_eq!(items.len(), 1, "{items:?}");
    assert_ne!(
        model.workspace.panel,
        WorkspacePanel::Tags,
        "离开标签页去看结果"
    );
}

/// 从标签片拖到另一处，返回拖着时的样子和松手以后。
fn drag(harness: &mut ShellHarness, from: &str, to: &str) {
    let from = harness.keyed(from).expect("有标签片");
    let to = harness.keyed(to).expect("有放的地方");
    let (from, to) = (harness.center(from), harness.center(to));
    let messages = harness.drag_messages(from, to);
    // 每个采样后面跟一帧，和产品里一样。
    for message in messages {
        harness.apply(message);
        harness.frame();
    }
}

#[test]
fn dragging_a_tag_moves_it_or_asks_to_merge() {
    let mut harness = ShellHarness::mount_at(plain(), 1440.0, 900.0);
    let chip = |name: &str| {
        format!(
            "tags-tag-{}",
            super::super::files_view::style::key_part(name)
        )
    };
    let group = |id: &str| {
        let part = super::super::files_view::style::key_part(id);
        format!("tags-group-spot-{part}")
    };
    drag(&mut harness, &chip("角色"), &group("group-题材"));
    let effects = harness.model.tags.take_effects();
    let moved = effects.iter().any(|effect| {
        matches!(effect, TagsEffect::Edit { edit: TagEdit::Save(request), .. }
            if request.name == "角色" && request.group_id.as_deref() == Some("group-题材"))
    });
    assert!(moved, "拖到组名上换组：{effects:?}");

    drag(&mut harness, &chip("角色"), &chip("人物"));
    let card = harness.model.tags.change.card().expect("拖到标签上先问");
    assert_eq!(
        (card.from.as_str(), card.into.as_deref()),
        ("角色", Some("人物"))
    );
    assert!(says(&harness, "把「角色」并进「人物」？"));
    assert!(harness.model.tags.selected().is_none(), "拖动不算点它");
}

/// 松手那一帧就交给服务，不等下一条消息：换组和「会改掉什么」都一样。
#[test]
fn a_drop_is_handed_over_in_the_same_frame() {
    let part = super::super::files_view::style::key_part;
    for (to, sent) in [
        (format!("tags-group-spot-{}", part("group-题材")), "edited"),
        (format!("tags-tag-{}", part("人物")), "previewed"),
    ] {
        let mut harness = ShellHarness::mount_at(plain(), 1440.0, 900.0);
        let at = |harness: &ShellHarness, key: &str| {
            harness.center(harness.keyed(key).expect("在页面上"))
        };
        let from = at(&harness, &format!("tags-tag-{}", part("角色")));
        let to = at(&harness, &to);
        let mut messages = harness.drag_messages(from, to);
        let released = messages.pop().expect("松手");
        for message in messages {
            harness.apply(message);
            harness.frame();
        }
        harness.apply(released);
        let host = InlineHost::new();
        harness.prepare(|app| crate::dispatch::tags::effects(app, &host));
        // 服务没起来，照样当场交回：交回来了就是真的派出去过。
        let delivered = host.delivered.borrow();
        let answered = delivered.iter().any(|message| match message {
            ShellMessage::Tags(TagsMessage::Edited { result, .. }) => {
                sent == "edited" && result.is_err()
            }
            ShellMessage::Tags(TagsMessage::Change(ChangeMessage::Previewed {
                result, ..
            })) => sent == "previewed" && result.is_err(),
            _ => false,
        });
        assert!(answered, "{sent}：一共 {} 条", delivered.len());
    }
}

/// 节点现在画在窗口的哪儿，算上滚动。
fn shown_at(harness: &ShellHarness, key: &str) -> (f32, f32) {
    let node = harness.keyed(key).expect("在页面上");
    let (x, y) = harness.center(node);
    let world = harness.document().context().world();
    world.layout_pointer_position(node, x, y).expect("看得到")
}

/// 页面往下滚过以后，放下的地方照眼前看到的算，不照滚动以前的。
#[test]
fn a_drop_after_scrolling_lands_on_what_is_under_the_pointer() {
    let part = super::super::files_view::style::key_part;
    let mut harness = ShellHarness::mount_at(plain(), 1000.0, 420.0);
    let chip = |name: &str| format!("tags-tag-{}", part(name));
    let (x, before) = shown_at(&harness, &chip("人物"));
    harness.wheel(x, before, -160.0);
    harness.frame();
    let after = shown_at(&harness, &chip("人物")).1;
    assert!(after < before - 40.0, "滚动了：{before} -> {after}");

    // 露在眼前的每个组名都试一遍，拖过去就是它。
    let visible = |y: f32| (150.0..400.0).contains(&y);
    let list = harness.model.tags.list().expect("读好了").clone();
    let mut tried = 0;
    for group in &list.groups {
        let spot = format!("tags-group-spot-{}", part(&group.group_id));
        let to = shown_at(&harness, &spot);
        let mut names = list.tags.iter().map(|tag| &tag.name);
        let from = names.find(|name| {
            let y = shown_at(&harness, &chip(name)).1;
            !group.tags.contains(name) && visible(y)
        });
        let Some(name) = from.filter(|_| visible(to.1)) else {
            continue;
        };
        let from = shown_at(&harness, &chip(name));
        harness.model.tags.take_effects();
        for message in harness.drag_messages(from, to) {
            harness.apply(message);
            harness.frame();
        }
        let effects = harness.model.tags.take_effects();
        let moved = effects.iter().any(|effect| {
            matches!(effect, TagsEffect::Edit { edit: TagEdit::Save(request), .. }
                if request.name == *name && request.group_id.as_ref() == Some(&group.group_id))
        });
        assert!(moved, "「{name}」拖到「{}」：{effects:?}", group.name);
        tried += 1;
    }
    assert!(tried > 0, "滚过以后还有组名露着");
}

/// 拖动取消时什么也不改。
#[test]
fn a_cancelled_drag_changes_nothing() {
    let mut harness = ShellHarness::mount_at(plain(), 1440.0, 900.0);
    let key = super::super::files_view::style::key_part("人物");
    let target = harness.keyed(&format!("tags-tag-{key}")).expect("有标签片");
    let (x, y) = harness.center(target);
    for phase in [PointerDragPhase::Moved, PointerDragPhase::Cancelled] {
        let tag = "角色".to_string();
        let travel = 80.0;
        harness.apply(tags_message(TagsMessage::Drag(drag::DragSample {
            tag,
            phase,
            x,
            y,
            travel,
        })));
        harness.frame();
    }
    assert!(harness.model.tags.change.card().is_none());
    assert!(harness.model.tags.drag.dragged().is_none());
}

/// 选着「人物」改名：点开就能打字，点别处收起再点开字还在，回车才改。
#[test]
fn the_name_is_edited_in_place_and_survives_closing() {
    let mut harness = ShellHarness::mount_at(acceptance_scene("tags-page"), 1440.0, 900.0);
    harness.click_label("改名");
    harness.frame();
    let input = harness.keyed("tags-typing").expect("打开了输入框");
    assert_eq!(harness.focused(), Some(input), "打开就能打字");
    harness.type_text("登场人");
    let messages = harness.take_messages();
    harness.settle(messages);
    assert!(harness.press_escape());
    harness.frame();
    assert!(harness.model.tags.editing().is_none());
    harness.click_label("改名");
    harness.frame();
    let input = harness.keyed("tags-typing").expect("又打开了");
    let kept = harness.value(input);
    assert!(kept.contains("登场人"), "{kept}");
    harness.model.tags.take_effects();
    harness.press_key("Enter");
    let effects = harness.model.tags.take_effects();
    assert!(
        matches!(&effects[..], [TagsEffect::Resolve { name, .. }] if *name == kept),
        "先问是不是旧名字：{effects:?}"
    );
}

/// 每一种样子在原地换出来，和重新装配的一样。
#[test]
fn every_state_syncs_like_a_fresh_mount() {
    for name in [
        "tags-page",
        "tags-merge",
        "tags-stuck",
        "tags-running",
        "tags-rename-old",
    ] {
        let mut harness = ShellHarness::mount_at(plain(), 1440.0, 900.0);
        harness.model = acceptance_scene(name);
        harness.sync();
        harness.frame();
        harness.assert_same_as_fresh_mount();
    }
}

/// 停下了说清楚是哪一样没写成：不是素材的不说成素材，不是 Eagle 的不说 Eagle。
#[test]
fn a_stopped_change_says_what_was_not_written() {
    let failure = |asset_id: &str, path: &str| TagChangeFailure {
        asset_id: asset_id.into(),
        path: path.into(),
        error: "写不进去".into(),
    };
    let shown = |scene: &str, failures: Vec<TagChangeFailure>| {
        let mut model = acceptance_scene(scene);
        unfinished(&mut model, failures);
        ShellHarness::mount_at(model, 1440.0, 900.0)
    };
    let records = || vec![failure("", "")];
    let eagle = shown("tags-stuck", records());
    assert!(says(&eagle, "条件和标签组没写回 Eagle"));
    assert!(says(&eagle, "素材都已经改好了"));
    assert!(says(&eagle, "还差条件和标签组"));
    assert!(!says(&eagle, "1 项"), "没有哪一项素材没写成");

    let plain = shown("tags-plain", records());
    assert!(says(&plain, "条件和标签组没改好"));
    assert!(!says(&plain, "Eagle") && !says(&plain, "写回去了"));

    let rule = shown("tags-stuck", vec![failure("", "/家/下载")]);
    assert!(says(&rule, "1 条监视规则没改好"));
    assert!(says(&rule, "还差 1 条监视规则"));
    assert!(!says(&rule, "没写回 Eagle"), "规则在这台电脑上");

    let asset = shown("tags-plain", vec![failure("a", "a.png")]);
    assert!(says(&asset, "1 项没改好"));
    assert!(says(&asset, "其余的已经改好了"));
    assert!(!says(&asset, "Eagle") && !says(&asset, "写回去了"));
}

#[test]
fn a_stopped_change_offers_both_ways_out() {
    let mut harness = ShellHarness::mount_at(acceptance_scene("tags-stuck"), 1440.0, 900.0);
    assert!(says(&harness, "3 项没写回 Eagle"));
    assert!(says(&harness, "只读，改不了"));
    harness.click_label("整个撤掉");
    let mut undone = harness.model.files.take_effects().into_iter();
    assert!(undone.any(|effect| matches!(effect, FilesEffect::ApplyOperation { .. })));
}
