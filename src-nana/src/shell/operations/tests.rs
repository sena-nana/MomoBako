//! 撤销和重做：先问再撤、锁住和放开、换了位置的跟到新路径、没退回的说清楚；「最近做过的事」的读取和显示。

use super::super::FilesEffect;
use super::super::acceptance_scene;
use super::super::player_view::key_part;
use super::super::view_harness::ShellHarness;
use super::*;
use crate::backend::services::repository::{FileRenamed, OperationState};

/// 一件撤完了的事。
fn summary(operation_id: &str, kind: OperationKind) -> OperationSummary {
    OperationSummary {
        repo_id: String::new(),
        operation_id: operation_id.into(),
        kind,
        actor: "ui".into(),
        own: true,
        summary: "把 2 项移到「角色」".into(),
        note: None,
        state: OperationState::Undone,
        can_undo: false,
        total: 2,
        samples: Vec::new(),
        created_at: "2026-12-26T09:00:00Z".into(),
    }
}

/// 取走交出去的撤销或重做。
fn request(model: &mut ShellViewModel) -> OperationRequest {
    let effects = model.files.take_effects();
    let mut requests = effects.iter().filter_map(|effect| match effect {
        FilesEffect::ApplyOperation { request, .. } => Some(request.clone()),
        _ => None,
    });
    let request = requests
        .next()
        .unwrap_or_else(|| panic!("应当交出一次撤销：{effects:?}"));
    assert!(requests.next().is_none(), "只交一次");
    request
}

/// 后端撤完了交出去的那一件，返回它的编号。`failures` 是没退回的路径和原因。
pub(in crate::shell) fn answer(
    model: &mut ShellViewModel,
    asset_ids: &[&str],
    failures: &[(&str, &str)],
) -> String {
    let ids = asset_ids.iter().map(|id| id.to_string()).collect();
    finish(model, OperationKind::Metadata, ids, &[], failures)
}

/// 后端把交出去的那一件里的文件都搬回去了，返回它的编号。`moved` 是旧路径和新路径。
pub(in crate::shell) fn answer_moved(model: &mut ShellViewModel, moved: &[(&str, &str)]) -> String {
    finish(model, OperationKind::Rename, Vec::new(), moved, &[])
}

fn finish(
    model: &mut ShellViewModel,
    kind: OperationKind,
    asset_ids: Vec<String>,
    moved: &[(&str, &str)],
    failures: &[(&str, &str)],
) -> String {
    let request = request(model);
    let operation_id = request.operation_id.clone().expect("说明是哪一件");
    let outcome = OperationOutcome {
        repo_id: request.repo_id.clone(),
        operation: Some(OperationSummary {
            can_undo: !failures.is_empty(),
            ..summary(&operation_id, kind)
        }),
        changed: asset_ids.len() + moved.len(),
        asset_ids,
        moved: moved
            .iter()
            .map(|(path, new_path)| FileRenamed {
                path: path.to_string(),
                new_path: new_path.to_string(),
            })
            .collect(),
        files_changed: !moved.is_empty(),
        record_kinds: Vec::new(),
        failures: failures
            .iter()
            .map(|(path, error)| OperationFailure {
                path: path.to_string(),
                error: error.to_string(),
            })
            .collect(),
    };
    let result = Ok(outcome);
    send(model, OperationMessage::Applied { request, result });
    operation_id
}

fn send(model: &mut ShellViewModel, message: OperationMessage) {
    model.reduce(operation_message(message));
}

fn repo(model: &ShellViewModel) -> String {
    model.workspace.active_repo_id.clone().expect("资源库")
}

/// 停在文件列表，选着几个文件。
fn listed() -> ShellViewModel {
    let mut model = acceptance_scene("files-multi-select");
    model.files.take_effects();
    model.inspect.take_effects();
    model
}

/// 问出来的是这一件。
fn answer_find(model: &mut ShellViewModel, operation: Option<OperationSummary>) {
    let effects = model.operations.take_effects();
    let [OperationEffect::Find { repo_id, action }] = effects.as_slice() else {
        panic!("先问一次：{effects:?}");
    };
    let found = OperationMessage::Found {
        repo_id: repo_id.clone(),
        action: *action,
        result: Ok(operation),
    };
    send(model, found);
}

#[test]
fn undo_asks_first_then_follows_the_moved_files() {
    let mut model = listed();
    let path = model.files.selected_paths()[0].clone();
    send(&mut model, OperationMessage::Undo);
    send(&mut model, OperationMessage::Undo);
    assert!(model.files.take_effects().is_empty(), "先问是哪一件");
    answer_find(&mut model, Some(summary("op-7", OperationKind::Move)));
    assert!(model.files.mutating, "撤完以前不能改别的文件");
    send(&mut model, OperationMessage::Undo);
    assert!(model.operations.take_effects().is_empty(), "一次只撤一件");

    assert_eq!(answer_moved(&mut model, &[(&path, "旧处/图.png")]), "op-7");
    assert!(!model.files.mutating && model.operations.idle());
    assert!(model.files.selected_paths().contains(&"旧处/图.png".into()));
    let effects = model.files.take_effects();
    let read = |effect: &FilesEffect| matches!(effect, FilesEffect::Browse { .. });
    assert!(effects.iter().any(read), "目录要重读：{effects:?}");
    assert!(model.status.failure().is_none());
}

#[test]
fn nothing_to_undo_says_so() {
    let mut model = listed();
    send(&mut model, OperationMessage::Redo);
    answer_find(&mut model, None);
    assert!(model.files.take_effects().is_empty() && model.operations.idle());
    let said = model.status.failure().expect("说一句");
    assert_eq!(
        (said.message.as_str(), said.warning),
        ("没有可以重做的", true)
    );
}

/// 只改元数据的不会让播放器放开文件；动文件的不知道动了哪些，按整个资源库算。
#[test]
fn only_file_operations_make_the_player_let_go() {
    for (kind, expected) in [
        (OperationKind::Metadata, false),
        (OperationKind::Trash, true),
    ] {
        let mut model = listed();
        send(&mut model, OperationMessage::Undo);
        answer_find(&mut model, Some(summary("op", kind)));
        let effects = model.files.take_effects();
        let moves = effects.iter().find_map(|effect| match effect {
            FilesEffect::ApplyOperation { moves_files, .. } => Some(*moves_files),
            _ => None,
        });
        assert_eq!(moves, Some(expected), "{kind:?}");
    }
}

#[test]
fn what_did_not_go_back_is_listed_one_by_one() {
    let mut model = acceptance_scene("operations-list");
    model.files.take_effects();
    let entry = model.operations.entries[0].clone();
    send(
        &mut model,
        OperationMessage::UndoOne(entry.operation_id.clone()),
    );
    let failures = [
        ("甲.png", "之后又改过"),
        ("乙.png", "原来的位置已经有别的文件"),
    ];
    answer(&mut model, &[], &failures);
    let said = model.status.failure().expect("状态区说一句");
    assert!(said.message.contains("2 项没有撤销：甲.png：之后又改过"));
    let shown = view::OperationsView::project(&model);
    let notes = shown.notes(&entry.operation_id);
    assert!(notes.ends_with(&["乙.png：原来的位置已经有别的文件".to_string()]));
    let effects = model.operations.take_effects();
    let list = |effect: &OperationEffect| matches!(effect, OperationEffect::List { .. });
    assert!(effects.iter().any(list), "列表要重读：{effects:?}");
}

/// 点中间一行的「撤销」，撤的就是那一件；撤着的时候别的行点不动。
#[test]
fn a_row_undoes_its_own_operation() {
    let model = acceptance_scene("operations-list");
    let ids = model.operations.entries.iter();
    let ids = ids
        .map(|entry| entry.operation_id.clone())
        .collect::<Vec<_>>();
    let mut harness = ShellHarness::mount_at(model, 1440.0, 900.0);
    harness.model.files.take_effects();
    for index in [2, 0] {
        let key = format!("operation-undo-{}", key_part(&ids[index]));
        let button = harness.keyed(&key).expect("这一行的撤销");
        let (x, y) = harness.center(button);
        let messages = harness.click_messages(x, y);
        harness.settle(messages);
    }
    let request = request(&mut harness.model);
    assert_eq!(request.operation_id.as_ref(), Some(&ids[2]));
}

/// 撤的时候换了资源库：结果不落到新的资源库上，换回来以后还能接着撤。
#[test]
fn a_result_for_another_repository_is_dropped() {
    let mut model = listed();
    send(&mut model, OperationMessage::Undo);
    answer_find(&mut model, Some(summary("op", OperationKind::Move)));
    let own = repo(&model);
    model.workspace.active_repo_id = Some("别的".into());
    let before = model.files.selected_paths().to_vec();
    let path = before[0].clone();
    answer_moved(&mut model, &[(&path, "别处.png")]);
    assert_eq!(model.files.selected_paths(), before);
    assert_ne!(own, repo(&model));
}

/// 不在这一页时不读列表，进来才读；过期的结果丢掉。
#[test]
fn the_list_is_read_when_the_page_opens() {
    let mut model = listed();
    model.reload_operations();
    assert!(model.operations.take_effects().is_empty());
    model.reduce(ShellMessage::SetWorkspacePanel(WorkspacePanel::Operations));
    assert_eq!(model.operations.take_effects().len(), 1);
    let stale = model.operations.generation() - 1;
    let loaded = |generation| OperationMessage::Loaded {
        generation,
        result: Ok(vec![summary("op", OperationKind::Move)]),
    };
    send(&mut model, loaded(stale));
    assert!(model.operations.entries.is_empty() && model.operations.loading);
    let generation = model.operations.generation();
    send(&mut model, loaded(generation));
    assert_eq!(model.operations.entries.len(), 1);
}
