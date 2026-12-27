use super::*;
use crate::shell::ShellViewModel;

fn place() -> Place {
    Place {
        repo_id: "repo".into(),
        folder: "截图".into(),
    }
}

fn rule(id: &str, parent: &str) -> WatchRule {
    WatchRule {
        rule_id: id.into(),
        repo_id: "repo".into(),
        parent_path: parent.into(),
        source_path: "D:\\图片\\屏幕截图".into(),
        tags: vec!["截屏".into()],
        ..WatchRule::default()
    }
}

fn model() -> ShellViewModel {
    let mut model = ShellViewModel::default();
    model.watch.place = Some(place());
    reduce(
        &mut model,
        WatchMessage::Loaded {
            place: place(),
            result: Ok((vec![rule("甲", "截图"), rule("乙", "别处")], vec![])),
        },
    );
    model
}

fn saved(model: &mut ShellViewModel) -> WatchRuleRequest {
    match model.watch.take_effects().as_slice() {
        [WatchEffect::Save(request)] => request.clone(),
        effects => panic!("{effects:?}"),
    }
}

#[test]
fn only_this_folders_rules_are_told() {
    let model = model();
    let ids = model.watch.rules.iter().map(|rule| rule.rule_id.as_str());
    assert_eq!(ids.collect::<Vec<_>>(), ["甲"]);
}

#[test]
fn a_word_changes_one_thing_and_keeps_the_rest() {
    let mut model = model();
    reduce(&mut model, WatchMessage::Edit(Editing::Tags("甲".into())));
    assert_eq!(model.watch.draft, "截屏");
    reduce(&mut model, WatchMessage::SetText("截屏、 参考 ，".into()));
    reduce(&mut model, WatchMessage::CommitTags);
    let request = saved(&mut model);
    assert_eq!(request.tags, ["截屏", "参考"]);
    assert_eq!(request.source_path, "D:\\图片\\屏幕截图");
    assert_eq!(request.rule_id.as_deref(), Some("甲"));
    assert!(model.watch.editing.is_none());

    reduce(&mut model, WatchMessage::SetPaused("甲".into(), true));
    assert!(saved(&mut model).paused);
    reduce(&mut model, WatchMessage::SetMove("甲".into(), true));
    assert!(saved(&mut model).move_original);
}

#[test]
fn leaving_tags_alone_saves_nothing() {
    let mut model = model();
    reduce(&mut model, WatchMessage::Edit(Editing::Tags("甲".into())));
    reduce(&mut model, WatchMessage::CommitTags);
    reduce(&mut model, WatchMessage::Edit(Editing::FolderTags));
    reduce(&mut model, WatchMessage::CommitTags);
    assert!(model.watch.take_effects().is_empty());
}

#[test]
fn a_picked_folder_makes_or_moves_a_rule() {
    let mut model = model();
    model.watch.picking = Some(None);
    picked(&mut model, Some("E:\\下载".into()));
    let request = saved(&mut model);
    assert_eq!(
        (request.rule_id, request.parent_path.as_str()),
        (None, "截图")
    );
    model.watch.picking = Some(Some("甲".into()));
    picked(&mut model, Some("E:\\下载".into()));
    let request = saved(&mut model);
    assert_eq!(request.source_path, "E:\\下载");
    assert_eq!(request.tags, ["截屏"]);
    model.watch.picking = Some(None);
    picked(&mut model, None);
    picked(&mut model, Some("E:\\下载".into()));
    assert!(model.watch.take_effects().is_empty(), "取消以后不算数");
}
