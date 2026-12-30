//! 批量编辑：范围、列表行当场换新值、失败说明、撤销，和换了选择以后不再给撤销。

use super::super::super::operations::tests::answer;
use super::super::super::view_harness::ShellHarness;
use super::super::super::{ShellMessage, ShellViewModel};
use super::super::{FilesEffect, FilesMessage};
use super::*;

/// 多选了几个文件的场景，选中的行按路径排出素材 id。
fn selected() -> (ShellViewModel, Vec<String>) {
    let mut model = crate::shell::acceptance_scene("files-multi-select");
    model.files.take_effects();
    let ids = model
        .files
        .batch_rows(&FileContext::from_model(&model))
        .iter()
        .filter_map(|row| row.asset_id.clone())
        .collect();
    (model, ids)
}

fn send(message: BatchMessage) -> ShellMessage {
    ShellMessage::Files(FilesMessage::Batch(message))
}

fn finished(model: &ShellViewModel, ids: &[String], failures: &[&str]) -> ShellMessage {
    send(BatchMessage::Finished {
        repo_id: model.workspace.active_repo_id.clone().expect("仓库"),
        result: Ok(BatchOutcome {
            operation_id: Some("op-1".into()),
            changed: ids.to_vec(),
            failures: failures.iter().map(|text| text.to_string()).collect(),
        }),
    })
}

fn tags(model: &ShellViewModel) -> Vec<(String, usize)> {
    tag_counts(&model.files.batch_rows(&FileContext::from_model(model)))
}

#[test]
fn a_batch_updates_the_rows_in_place_and_can_be_undone() {
    let (mut model, ids) = selected();
    assert!(ids.len() >= 2);
    model.reduce(send(BatchMessage::Apply(BatchChange::AddTag(
        " 新标签 ".into(),
    ))));
    // 在途时不再接第二次。
    model.reduce(send(BatchMessage::Apply(BatchChange::Rating(3))));
    let effects = model.files.take_effects();
    let [
        FilesEffect::BatchMetadata {
            asset_ids, change, ..
        },
    ] = effects.as_slice()
    else {
        panic!("应当只排一次批量编辑：{effects:?}");
    };
    assert_eq!(
        (asset_ids, change),
        (&ids, &BatchChange::AddTag("新标签".into()))
    );

    let done = finished(&model, &ids[1..], &["磁盘只读"]);
    model.reduce(done);
    assert!(tags(&model).contains(&("新标签".into(), ids.len() - 1)));
    let (note, can_undo) = model.files.batch_note();
    assert!(note.contains("1 个失败：磁盘只读") && can_undo, "{note}");

    model.reduce(send(BatchMessage::Undo));
    let changed = ids[1..].iter().map(String::as_str).collect::<Vec<_>>();
    assert_eq!(answer(&mut model, &changed, &[]), "op-1");
    let note = format!("已撤销 {} 个文件", ids.len() - 1);
    assert_eq!(model.files.batch_note(), (note.as_str(), false));
    let effects = model.files.take_effects();
    let read = |effect: &FilesEffect| matches!(effect, FilesEffect::Browse { .. });
    assert!(effects.iter().any(read), "旧的值要重读：{effects:?}");
}

#[test]
fn the_undo_stays_with_its_selection_and_folders_are_skipped() {
    let (mut model, ids) = selected();
    model.reduce(send(BatchMessage::Apply(BatchChange::Rating(4))));
    let done = finished(&model, &ids, &[]);
    model.reduce(done);
    let rows_rating = |model: &ShellViewModel| {
        common_rating(&model.files.batch_rows(&FileContext::from_model(model)))
    };
    assert_eq!(rows_rating(&model), Some(4));
    model.files.take_effects();
    // 再点同一颗星是清掉评分。
    model.reduce(send(BatchMessage::Apply(BatchChange::Rating(4))));
    assert!(matches!(
        model.files.take_effects().as_slice(),
        [FilesEffect::BatchMetadata {
            change: BatchChange::Rating(0),
            ..
        }]
    ));
    let done = finished(&model, &ids, &[]);
    model.reduce(done);
    let mut paths = model.files.selected_paths().to_vec();
    paths.push("assets".into());
    model.files.set_selected_paths(paths);
    assert_eq!(model.files.batch_note(), ("", false));
    assert_eq!(
        model
            .files
            .batch_rows(&FileContext::from_model(&model))
            .len(),
        ids.len(),
        "文件夹不算"
    );
}

/// 卡片上打分不占批量编辑的说明和撤销；连着给几张卡片打分，一个写完再写下一个。
#[test]
fn rating_a_card_keeps_the_batch_undo_and_waits_its_turn() {
    let (mut model, ids) = selected();
    let ctx = FileContext::from_model(&model);
    let others = model
        .files
        .listed_rows(&ctx)
        .into_iter()
        .filter(|row| row.kind == "file" && !row.is_virtual)
        .filter_map(|row| Some((row.path.clone(), row.asset_id.clone()?)))
        .collect::<Vec<_>>();
    let picked = |chosen: bool| {
        let found = others.iter().find(|(_, id)| ids.contains(id) == chosen);
        found.cloned().expect("选中的和没选中的都有")
    };
    let (other, inside) = (picked(false), picked(true));
    model.reduce(send(BatchMessage::Apply(BatchChange::AddTag("新".into()))));
    let rate = |path: &str, rating| {
        send(BatchMessage::RateRow {
            path: path.into(),
            rating,
        })
    };
    model.reduce(rate(&other.0, 2));
    model.reduce(rate(&other.0, 5));
    assert_eq!(model.files.take_effects().len(), 1, "标签还在写，评分等着");
    let done = finished(&model, &ids, &[]);
    model.reduce(done);
    let written = |model: &mut ShellViewModel| match model.files.take_effects().as_slice() {
        [
            FilesEffect::BatchMetadata {
                asset_ids,
                change: BatchChange::Rating(rating),
                ..
            },
        ] => (asset_ids.clone(), *rating),
        effects => panic!("{effects:?}"),
    };
    assert_eq!(
        written(&mut model),
        (vec![other.1.clone()], 5),
        "只写最后一次"
    );
    let done = finished(&model, std::slice::from_ref(&other.1), &[]);
    model.reduce(done);
    let (note, undo) = model.files.batch_note();
    assert!(note.contains(&ids.len().to_string()) && undo, "{note}");

    model.reduce(rate(&inside.0, 1));
    assert_eq!(written(&mut model), (vec![inside.1.clone()], 1));
    let done = finished(&model, std::slice::from_ref(&inside.1), &[]);
    model.reduce(done);
    assert_eq!(
        model.files.batch_note(),
        ("", false),
        "改过的撤不干净，收起来"
    );
}

/// 面板上点标签片给其余的也加上，点关闭钮从全部去掉，点星设评分。
#[test]
fn the_panel_sends_the_changes() {
    let (model, _) = selected();
    let mut harness = ShellHarness::mount_at(model, 1200.0, 1200.0);
    let changes = |harness: &mut ShellHarness, key: &str| {
        let id = harness.keyed(key).unwrap_or_else(|| panic!("没有 {key}"));
        let (x, y) = harness.center(id);
        let messages = harness.click_messages(x, y).into_iter();
        messages
            .filter_map(|message| match message {
                ShellMessage::Files(FilesMessage::Batch(BatchMessage::Apply(change))) => {
                    Some(change)
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        changes(&mut harness, "file-batch-rate-3"),
        [BatchChange::Rating(3)]
    );
    let first = tags(&harness.model)[0].0.clone();
    let key = format!(
        "file-batch-tag-{}",
        crate::shell::files_view::style::key_part(&first)
    );
    assert_eq!(changes(&mut harness, &key), [BatchChange::AddTag(first)]);
    // 「加标签」跟在标签片后面，点了才有输入框，焦点已经在里面。
    assert!(harness.keyed("file-batch-add-draft").is_none());
    let word = harness.keyed("file-batch-add-menu").expect("加标签");
    let (x, y) = harness.center(word);
    let messages = harness.click_messages(x, y);
    harness.settle(messages);
    harness.frame();
    assert!(harness.keyed("file-batch-add-draft").is_some());
    harness.type_text("批注");
    let messages = harness.take_messages();
    harness.settle(messages);
    assert_eq!(old_name::selection_draft(&harness.model), "批注");
}
