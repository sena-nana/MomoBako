//! 「最近做过的事」的对照场景：照画板的六件事、有几项没退回的、空的、读取中和读取失败。
//!
//! 记录直接放进列表状态，时间按固定的「现在」算，截图不随真实日期变。封面用测试夹具里的图。

use crate::backend::services::repository::{
    OperationAction, OperationFailure, OperationKind, OperationOutcome, OperationRequest,
    OperationSample, OperationState, OperationSummary,
};

use super::super::files::local_time::parse_epoch_seconds;
use super::super::operations::OperationMessage;
use super::super::{ShellMessage, ShellViewModel, WorkspacePanel};
use super::Scene;
use super::base_scene::{Base, dir};

/// 场景里的「现在」。
const NOW: &str = "2026-12-23T14:20:00Z";

/// 本面板的离屏对照场景。
pub(super) const SCENES: &[Scene] = &[
    ("operations-list", || page(entries())),
    ("operations-left", left_scene),
    ("operations-empty", || page(Vec::new())),
    ("operations-loading", loading_scene),
    ("operations-failed", failed_scene),
];

/// 撤了第一件，有两项没退回。
fn left_scene() -> ShellViewModel {
    let entry = entries().remove(0);
    let mut model = page(entries());
    let request = OperationRequest {
        repo_id: entry.repo_id.clone(),
        action: OperationAction::Undo,
        operation_id: Some(entry.operation_id.clone()),
    };
    let failure = |path: &str, error: &str| OperationFailure {
        path: path.into(),
        error: error.into(),
    };
    let outcome = OperationOutcome {
        repo_id: entry.repo_id.clone(),
        operation: Some(entry),
        changed: 10,
        moved: Vec::new(),
        asset_ids: Vec::new(),
        files_changed: true,
        record_kinds: Vec::new(),
        failures: vec![
            failure("角色与人物/人物参考 02.png", "移过去以后又改过"),
            failure("角色与人物/草图.psd", "原来的位置已经有别的文件"),
        ],
    };
    let result = Ok(outcome);
    send(&mut model, OperationMessage::Applied { request, result });
    loaded(&mut model, Ok(entries()));
    model
}

/// 第一次读取还没回来。
fn loading_scene() -> ShellViewModel {
    let mut model = page(Vec::new());
    send(&mut model, OperationMessage::Reload);
    model
}

/// 读取失败，还没有旧内容。
fn failed_scene() -> ShellViewModel {
    let mut model = loading_scene();
    loaded(&mut model, Err("资源库索引打不开".into()));
    model
}

/// 进到这一页，列表已经读好。
fn page(items: Vec<OperationSummary>) -> ShellViewModel {
    let mut model = Base {
        entries: vec![dir("夏日企划"), dir("音声"), dir("想看的番")],
        ..Base::default()
    }
    .model();
    model.operations.fix_now(parse_epoch_seconds(NOW));
    model.reduce(ShellMessage::SetWorkspacePanel(WorkspacePanel::Operations));
    loaded(&mut model, Ok(items));
    model.operations.take_effects();
    model
}

fn loaded(model: &mut ShellViewModel, result: Result<Vec<OperationSummary>, String>) {
    let generation = model.operations.generation();
    send(model, OperationMessage::Loaded { generation, result });
}

fn send(model: &mut ShellViewModel, message: OperationMessage) {
    model.reduce(ShellMessage::Operation(message));
}

/// 画板上的六件事，新的在前。
fn entries() -> Vec<OperationSummary> {
    vec![
        entry(
            (OperationKind::Move, 12, 3),
            "把 12 项移到「角色与人物」",
            None,
            "2026-12-23T14:19:00Z",
        ),
        entry(
            (OperationKind::Import, 3, 2),
            "从剪贴板收进来 3 项",
            None,
            "2026-12-23T14:02:00Z",
        ),
        entry(
            (OperationKind::Rename, 1, 1),
            "改了「人物参考 04」的名字",
            Some("原来叫 IMG_2041"),
            "2026-12-23T13:47:00Z",
        ),
        entry(
            (OperationKind::Import, 8, 3),
            "浏览器扩展收进来 8 项",
            Some("来自 example.com"),
            "2026-12-23T11:20:00Z",
        ),
        entry(
            (OperationKind::Metadata, 46, 0),
            "给 46 项加了标签「人物」",
            None,
            "2026-12-22T14:00:00Z",
        ),
        entry(
            (OperationKind::Trash, 5, 2),
            "删了 5 项到回收站",
            Some("其中 1 项已经彻底删掉，回不来"),
            "2026-12-22T13:00:00Z",
        ),
    ]
}

/// 一件事，`counts` 是哪一类、动了几项、有几张图。
fn entry(
    (kind, total, pictures): (OperationKind, usize, usize),
    summary: &str,
    note: Option<&str>,
    created_at: &str,
) -> OperationSummary {
    let cover = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/cover.png");
    let sample = |index: usize| OperationSample {
        path: format!("{summary} {index}.png"),
        is_folder: false,
        thumbnail_path: (index < pictures).then(|| cover.to_string()),
    };
    OperationSummary {
        repo_id: "acceptance-repo".into(),
        operation_id: format!("op-{created_at}"),
        kind,
        actor: "ui".into(),
        own: true,
        summary: summary.into(),
        note: note.map(str::to_string),
        state: OperationState::Done,
        can_undo: true,
        total,
        samples: (0..total.min(3)).map(sample).collect(),
        created_at: created_at.into(),
    }
}
