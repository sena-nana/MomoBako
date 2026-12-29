//! 改来源网址：打的字跟着它自己那几项，预览对得上眼前的字才让改，写的时候又改了字也不丢。

use super::super::super::acceptance_scene;
use super::super::super::view_harness::ShellHarness;
use super::super::super::{ShellMessage, ShellViewModel};
use super::super::batch::{BatchMessage, BatchOutcome};
use super::super::{FilesEffect, FilesMessage};
use super::*;

fn scene() -> ShellViewModel {
    let mut model = acceptance_scene("source-edit");
    model.files.take_effects();
    model
}

fn send(model: &mut ShellViewModel, message: SourceEditMessage) {
    model.reduce(ShellMessage::Files(FilesMessage::SourceEdit(message)));
}

fn id(model: &ShellViewModel) -> u64 {
    current(model).expect("开着").id
}

fn retype(model: &mut ShellViewModel, field: SourceField, text: &str) {
    let id = id(model);
    send(model, SourceEditMessage::Type(id, field, text.into()));
}

fn asked(model: &mut ShellViewModel) -> Vec<(u64, LinkChange)> {
    let effects = model.files.take_effects().into_iter();
    let asked = effects.filter_map(|effect| match effect {
        FilesEffect::PreviewSource { request, ask } => Some((ask, request.link)),
        _ => None,
    });
    asked.collect()
}

fn answer(model: &mut ShellViewModel, ask: u64, changed: usize) {
    let result = Ok(LinkChangePreview {
        changed,
        ..LinkChangePreview::default()
    });
    send(model, SourceEditMessage::Previewed { ask, result });
}

fn written(model: &mut ShellViewModel) -> Vec<(Vec<String>, BatchChange)> {
    let effects = model.files.take_effects().into_iter();
    let written = effects.filter_map(|effect| match effect {
        FilesEffect::BatchMetadata {
            asset_ids, change, ..
        } => Some((asset_ids, change)),
        _ => None,
    });
    written.collect()
}

/// 打得快时只问一次，回来了再照最后的字问；没对上以前不能改。
#[test]
fn only_a_preview_of_the_current_words_can_be_confirmed() {
    let mut model = scene();
    retype(&mut model, SourceField::To, "a.test");
    retype(&mut model, SourceField::To, "a.test/works");
    let first = asked(&mut model);
    assert_eq!(first.len(), 1, "一次只问一回：{first:?}");
    let id = id(&model);
    send(&mut model, SourceEditMessage::Confirm(id));
    assert!(written(&mut model).is_empty(), "预览还是旧的");
    answer(&mut model, first[0].0, 2);
    let second = asked(&mut model);
    let to = |to: &str| LinkChange::Replace {
        from: "old.example.com".into(),
        to: to.into(),
    };
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].1, to("a.test/works"));
    answer(&mut model, second[0].0, 2);
    send(&mut model, SourceEditMessage::Confirm(id));
    let written = written(&mut model);
    assert_eq!(written.len(), 1);
    assert!(matches!(&written[0].1, BatchChange::Link(link) if *link == to("a.test/works")));
    assert_eq!(written[0].0.len(), 4);
}

/// 换了选择这一栏收起，选回来字还在；晚到的字记给它自己。
#[test]
fn half_typed_words_wait_for_their_own_selection() {
    let mut model = scene();
    let id = id(&model);
    let mut back = model.clone();
    model.reduce(ShellMessage::Files(FilesMessage::ClearSelection));
    assert!(current(&model).is_none());
    let late = SourceEditMessage::Type(id, SourceField::To, "晚到".into());
    send(&mut model, late);
    send(&mut model, SourceEditMessage::Confirm(id));
    assert!(written(&mut model).is_empty(), "没选着它们，不能改");
    back.source_edits = model.source_edits.clone();
    assert_eq!(current(&back).expect("选回来还在").to, "晚到");

    back.workspace.active_repo_id = Some("另一个".into());
    assert!(current(&back).is_none(), "别的资源库里路径一样也不算");
}

/// 同样几项换个先后选出来还是它，不当成换了选择。
#[test]
fn the_same_items_in_another_order_are_the_same_selection() {
    let mut model = scene();
    let id = id(&model);
    let mut selected = model.files.selected_paths().to_vec();
    selected.reverse();
    model.files.set_selected_paths(selected.clone());
    assert_eq!(current(&model).map(|edit| edit.id), Some(id));
    selected.pop();
    model.files.set_selected_paths(selected);
    assert!(current(&model).is_none(), "少一项就不是它了");
}

fn confirm_now(model: &mut ShellViewModel) -> BatchChange {
    let id = id(model);
    send(model, SourceEditMessage::Confirm(id));
    written(model).remove(0).1
}

/// 后端答复了那一批。
fn finish(model: &mut ShellViewModel, result: Result<BatchOutcome, String>) {
    let repo_id = model.workspace.active_repo_id.clone().expect("开着资源库");
    let message = BatchMessage::Finished { repo_id, result };
    model.reduce(ShellMessage::Files(FilesMessage::Batch(message)));
}

fn all_written() -> Result<BatchOutcome, String> {
    Ok(BatchOutcome {
        operation_id: Some("op".into()),
        changed: vec!["a".into()],
        failures: Vec::new(),
    })
}

#[test]
fn it_closes_when_written_and_stays_when_not() {
    let mut model = scene();
    confirm_now(&mut model);
    let mut failed = model.clone();
    finish(&mut failed, Err("磁盘满了".into()));
    let edit = current(&failed).expect("没写成要留着");
    assert_eq!(edit.from, "old.example.com");
    assert!(edit.error.contains("磁盘满了"), "{}", edit.error);

    let mut typing = model.clone();
    finish(&mut model, all_written());
    assert!(current(&model).is_none());

    retype(&mut typing, SourceField::To, "又改了");
    finish(&mut typing, all_written());
    let edit = current(&typing).expect("写的时候又改了字");
    assert_eq!(edit.to, "又改了");
}

#[test]
fn the_action_opens_the_column_and_cancel_brings_the_actions_back() {
    let mut model = scene();
    let id = id(&model);
    send(&mut model, SourceEditMessage::Cancel(id));
    let mut harness = ShellHarness::mount_at(model, 1440.0, 900.0);
    // 这一行在右边那一列的下面，要滚才看得见；键盘走到它就能按。
    let action = harness.node("改来源网址");
    harness.focus(action);
    harness.press_key("Enter");
    harness.frame();
    assert!(current(&harness.model).is_some());
    assert!(harness.keyed("source-edit").is_some(), "右边换成改来源");
    harness.assert_same_as_fresh_mount();
    harness.click_label("取消");
    harness.frame();
    assert!(harness.find("改来源网址").is_some());
}
