//! 合成一组：给什么动作、新组的名字、改名草稿、说明和撤销。

use serde_json::json;

use super::super::super::sidebar::SmartFolderResult;
use super::super::super::{ShellMessage, ShellViewModel, SidebarMessage};
use super::super::batch::BatchMessage;
use super::super::{BatchOutcome, FilesEffect, FilesMessage, VirtualQuery};
use super::*;

fn scene(name: &str) -> ShellViewModel {
    let mut model = crate::shell::acceptance_scene(name);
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
        .collect::<Vec<_>>();
    let repo_id = model.workspace.active_repo_id.clone().expect("仓库");
    send(
        &mut model,
        BatchMessage::Finished {
            repo_id,
            result: Ok(BatchOutcome {
                operation_id: Some("op-1".into()),
                changed: rows,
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
fn the_note_counts_what_was_chosen() {
    assert_eq!(
        done_note(None, Some("新组"), 2, 2),
        "2 个文件合成了「新组」"
    );
    assert_eq!(
        done_note(None, None, 2, 1),
        "1 个文件离开了这一组，只剩一个文件的组也散了"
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
    let kept = model.files.batch.group_draft.clone();
    finish(&mut model, &[]);
    assert_eq!(model.files.batch.group_draft, kept, "没写成就留着草稿");
    assert_eq!((id, title), (Some("g1".into()), Some("盛夏".into())));

    let mut model = scene("files-manual-group");
    send(
        &mut model,
        BatchMessage::SetGroupTitle("g1".into(), "  ".into()),
    );
    send(&mut model, BatchMessage::RenameGroup);
    assert_eq!(change(&mut model), None, "空着就不改");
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

fn finish(model: &mut ShellViewModel, asset_ids: &[&str]) {
    let repo_id = model.workspace.active_repo_id.clone().expect("仓库");
    let result = Ok(BatchOutcome {
        operation_id: Some("op-1".into()),
        changed: asset_ids.iter().map(|id| id.to_string()).collect(),
        failures: Vec::new(),
    });
    send(model, BatchMessage::Finished { repo_id, result });
}

/// 别的写入还没回来时改的组名等着写，草稿不丢；改名在写时点拆开，也排在后面。
#[test]
fn group_changes_wait_for_the_write_in_flight() {
    let mut model = scene("files-manual-group");
    send(&mut model, BatchMessage::Apply(BatchChange::Rating(3)));
    model.files.take_effects();
    let typed = BatchMessage::SetGroupTitle("g1".into(), "盛夏".into());
    send(&mut model, typed);
    send(&mut model, BatchMessage::RenameGroup);
    assert_eq!(change(&mut model), None);
    let ctx = FileContext::from_model(&model);
    assert!(model.files.batch.group_draft.is_some());
    finish(&mut model, &["人物参考.png"]);
    let renamed = Some((0, Some("g1".into()), Some("盛夏".into())));
    assert_eq!(change(&mut model), renamed);

    // 回车以后离开输入框又来一次，不重复写。
    send(&mut model, BatchMessage::RenameGroup);
    finish(
        &mut model,
        &["人物参考.png", "植物速写.png", "采访笔记.txt"],
    );
    assert_eq!(change(&mut model), None);
    let (_, title) = model.files.group_title(&ctx).expect("组名");
    assert_eq!(title, "盛夏", "不等重读就是新名字");
    assert!(model.files.batch.group_draft.is_none());

    let typed = BatchMessage::SetGroupTitle("g1".into(), "初秋".into());
    send(&mut model, typed);
    send(&mut model, BatchMessage::RenameGroup);
    assert!(change(&mut model).is_some());
    send(&mut model, BatchMessage::ToggleGroup);
    finish(&mut model, &["人物参考.png"]);
    assert_eq!(change(&mut model), Some((0, Some("g1".into()), None)));
}

/// 单个文件只能从手动组里拿出来；分类视图看不出在哪一组，什么都不给。
#[test]
fn a_single_file_can_leave_its_group() {
    let mut model = scene("files-manual-group");
    model.files.selected = vec!["植物速写.png".into()];
    assert_eq!(offer(&model), Some(GroupOffer::Leave));
    send(&mut model, BatchMessage::ToggleGroup);
    assert_eq!(change(&mut model), Some((1, None, None)));
    finish(&mut model, &["植物速写.png"]);
    assert!(
        model.files.can_undo_fields("植物速写.png"),
        "写在它的详情里"
    );

    model.files.selected = vec!["cover.png".into()];
    assert_eq!(offer(&model), None);

    let mut model = scene("files-multi-select");
    let mut ctx = FileContext::from_model(&model);
    ctx.category_virtual = true;
    model.files.category_rows = model.files.rows.to_vec().into();
    assert_eq!(model.files.group_offer(&ctx), None);
}

/// 智能文件夹里合成以后要重查，摘要重读不会带回新的组；重查时列表、选择和撤销都留着。
#[test]
fn a_smart_folder_is_queried_again() {
    let rows = scene("files-multi-select").files.rows.to_vec();
    let mut model = scene("smart-folder");
    model.files.virtual_rows = rows.clone().into();
    model.sidebar.active_smart_folder_id = Some("参考".into());
    model.sidebar.take_effects();
    let paths = model
        .files
        .listed_rows(&FileContext::from_model(&model))
        .iter()
        .filter(|row| row.kind == "file" && row.asset_id.is_some())
        .map(|row| (row.path.clone(), row.asset_id.clone().expect("素材")))
        .collect::<Vec<_>>();
    model.files.selected = paths.iter().map(|(path, _)| path.clone()).collect();
    send(
        &mut model,
        BatchMessage::Apply(BatchChange::Group {
            id: None,
            title: Some("组".into()),
        }),
    );
    finish(&mut model, &[&paths[0].1]);
    let effects = model.sidebar.take_effects();
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, crate::shell::SidebarEffect::QuerySmartFolder { .. }))
    );
    assert!(!model.sidebar.smart_loading);
    let ctx = FileContext::from_model(&model);

    let selected = model.files.selected.clone();
    // 又改了一次，前一次的结果不用，回来再查一次；两次都不动选择和撤销。
    model.sidebar.requery_quietly();
    assert!(model.sidebar.take_effects().is_empty(), "同时只查一次");
    answer(&mut model, Ok(Vec::new()));
    assert_eq!(model.files.listed_rows(&ctx).len(), rows.len());
    assert!(model.sidebar.take_effects().is_empty(), "刚查过");
    model.sidebar.tick_requery(1_000);
    assert_eq!(model.sidebar.take_effects().len(), 1);
    answer(&mut model, Ok(rows.clone()));
    assert_eq!(model.files.selected, selected);
    assert!(model.files.batch_note().1);

    model.sidebar.requery_quietly();
    model.sidebar.tick_requery(1_000);
    answer(&mut model, Err("断了".into()));
    assert_eq!(
        model.files.listed_rows(&ctx).len(),
        rows.len(),
        "没查到留着原来的"
    );
    assert_eq!(model.files.selected, selected);

    model.sidebar.query_active_smart_folder();
    answer(&mut model, Ok(rows));
    assert!(model.files.selected.is_empty(), "平常的查询照旧清掉选择");
}

/// 交回智能文件夹「参考」的查询结果。
fn answer(model: &mut ShellViewModel, rows: Result<Vec<FileRow>, String>) {
    let repo_id = model.workspace.active_repo_id.clone().expect("仓库");
    let result = rows.map(|rows| SmartFolderResult {
        name: "参考".into(),
        query: Default::default(),
        unread: Vec::new(),
        found: VirtualQuery {
            count: rows.len(),
            rows,
            ..VirtualQuery::default()
        },
    });
    model.reduce(ShellMessage::Sidebar(
        SidebarMessage::SidebarSmartFolderQueried {
            repo_id,
            smart_folder_id: "参考".into(),
            seq: model.sidebar.query_seq(),
            result,
        },
    ));
}
