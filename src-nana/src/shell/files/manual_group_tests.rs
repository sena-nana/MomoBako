//! 合成一组：给什么动作、新组的名字、改名草稿、说明和撤销。

use serde_json::json;

use super::super::super::{ShellMessage, ShellViewModel};
use super::super::{BatchOutcome, FilesEffect, FilesMessage};
use super::*;

fn scene(name: &str) -> ShellViewModel {
    let mut model = crate::shell::acceptance_gap_models()
        .into_iter()
        .find(|(scene, _)| *scene == name)
        .map(|(_, model)| model)
        .expect("场景");
    model.files.take_effects();
    model
}

fn send(model: &mut ShellViewModel, message: BatchMessage) {
    model.reduce(ShellMessage::Files(FilesMessage::Batch(message)));
}

/// 送出去的那一次改组。
fn change(model: &mut ShellViewModel) -> Option<(usize, Option<String>, Option<String>)> {
    model
        .files
        .take_effects()
        .into_iter()
        .find_map(|effect| match effect {
            FilesEffect::BatchMetadata {
                asset_ids,
                change: BatchChange::Group { id, title },
                ..
            } => Some((asset_ids.len(), id, title)),
            _ => None,
        })
}

fn offer(model: &ShellViewModel) -> Option<GroupOffer> {
    model.files.group_offer(&FileContext::from_model(model))
}

#[test]
fn mixed_files_become_one_group_and_can_be_undone() {
    let mut model = scene("files-multi-select");
    assert_eq!(offer(&model), Some(GroupOffer::Combine));
    send(&mut model, BatchMessage::ToggleGroup);
    let (count, id, title) = change(&mut model).expect("合成一组");
    assert!(count > 1 && id.is_none());
    let title = title.expect("组名");
    let rows = model
        .files
        .batch_rows(&FileContext::from_model(&model))
        .iter()
        .filter_map(|row| row.asset_id.clone())
        .map(|id| (id.clone(), format!("rev-{id}")))
        .collect::<Vec<_>>();
    let repo_id = model.workspace.active_repo_id.clone().expect("仓库");
    send(
        &mut model,
        BatchMessage::Finished {
            repo_id,
            undo: false,
            result: Ok(BatchOutcome {
                changes: rows,
                failures: Vec::new(),
            }),
        },
    );
    let note = format!("{count} 个文件合成了「{title}」");
    assert_eq!(model.files.batch_note(), (note.as_str(), true));
    let effects = model.files.take_effects();
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, FilesEffect::Browse { .. })),
        "重读目录才会折起来"
    );
}

#[test]
fn a_whole_group_comes_apart_and_is_renamed_as_one() {
    let mut model = scene("files-manual-group");
    assert_eq!(offer(&model), Some(GroupOffer::Apart));
    send(
        &mut model,
        BatchMessage::SetGroupTitle("g1".into(), " 盛夏 ".into()),
    );
    send(&mut model, BatchMessage::RenameGroup);
    let (_, id, title) = change(&mut model).expect("改名");
    assert_eq!((id, title), (Some("g1".into()), Some("盛夏".into())));

    let mut model = scene("files-manual-group");
    send(
        &mut model,
        BatchMessage::SetGroupTitle("别的组".into(), "盛夏".into()),
    );
    send(&mut model, BatchMessage::RenameGroup);
    assert_eq!(change(&mut model), None, "草稿不是这一组的");
    send(&mut model, BatchMessage::ToggleGroup);
    let (_, id, title) = change(&mut model).expect("拆开");
    assert_eq!((id, title), (Some("g1".into()), None));
}

/// 选中的只是手动组里的一部分时是拿出来；正好是一整张专辑时不给动作。
#[test]
fn a_part_leaves_and_an_album_is_left_alone() {
    let mut model = scene("files-manual-group");
    let mut grow = |manual: bool| {
        for row in &mut model.files.rows {
            if let Some(group) = &mut row.asset_group {
                group.count += usize::from(manual);
            }
            if !manual {
                row.metadata.remove(FIELD);
            }
        }
        offer(&model)
    };
    assert_eq!(grow(true), Some(GroupOffer::Leave));
    assert_eq!(grow(false), Some(GroupOffer::Combine), "专辑只选了一部分");
    for row in &mut model.files.rows {
        if let Some(group) = &mut row.asset_group {
            group.count -= 1;
        }
    }
    assert_eq!(offer(&model), None);
}

#[test]
fn the_new_group_is_named_after_what_the_files_share() {
    let named = |names: &[&str]| {
        let rows = names
            .iter()
            .map(|name| super::super::tests::row(name, name, "file"))
            .collect::<Vec<_>>();
        suggested_title(&rows.iter().collect::<Vec<_>>())
    };
    assert_eq!(named(&["雨夜 01", "雨夜 02", "雨夜 10"]), "雨夜");
    assert_eq!(named(&["晨雾山谷", "植物速写"]), "晨雾山谷");
    assert_eq!(named(&["雨夜", "雨夜书店"]), "雨夜");
    let mut rows = ["甲", "乙"].map(|name| super::super::tests::row(name, name, "file"));
    let group = json!({ "id": "g1", "title": "夏日" });
    rows[1].metadata.insert(FIELD.into(), group);
    assert_eq!(suggested_title(&rows.iter().collect::<Vec<_>>()), "夏日");
}
