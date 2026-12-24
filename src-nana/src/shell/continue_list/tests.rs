//! 「继续」列表的归约：读取的代次、进度落到行上、标记和打开。

use crate::backend::services::repository::AssetProgress;
use crate::shell::acceptance::continue_scenes::entries;
use crate::shell::{FilesEffect, ShellMessage, ShellViewModel, WorkspacePanel};

use super::{ContinueKind, ContinueMark, ContinueMessage, ProgressEffect};

const EPISODE: &str = "影片-海岸线-S01E03.mkv";
const AUDIO: &str = "音声-RJ000000-02 雨夜.flac";

fn scene() -> ShellViewModel {
    crate::shell::acceptance_gap_models()
        .into_iter()
        .find(|(name, _)| *name == "continue-list")
        .map(|(_, model)| model)
        .expect("场景")
}

fn send(model: &mut ShellViewModel, message: ContinueMessage) {
    model.reduce(ShellMessage::Continue(message));
}

fn repo(model: &ShellViewModel) -> String {
    model.workspace.active_repo_id.clone().expect("有仓库")
}

fn ids(model: &ShellViewModel) -> Vec<String> {
    model
        .continues
        .entries()
        .iter()
        .filter_map(|item| item.entry.asset_id.clone())
        .collect()
}

fn record(model: &mut ShellViewModel, repo_id: &str, asset_id: &str, status: &str, percent: f64) {
    let progress = AssetProgress {
        status: status.into(),
        percent,
        ..entries()[0].progress.clone()
    };
    send(
        model,
        ContinueMessage::Recorded {
            repo_id: repo_id.into(),
            asset_id: asset_id.into(),
            result: Ok(progress),
        },
    );
}

fn mark(model: &mut ShellViewModel, mark: ContinueMark, result: Result<(), String>) {
    send(
        model,
        ContinueMessage::Mark {
            asset_id: AUDIO.into(),
            mark,
        },
    );
    let request = model
        .continues
        .take_effects()
        .into_iter()
        .find_map(|effect| match effect {
            ProgressEffect::Mark { request, .. } => Some(request),
            _ => None,
        });
    assert_eq!(request.expect("要发出标记").asset_ids, vec![AUDIO]);
    let repo_id = repo(model);
    send(
        model,
        ContinueMessage::Marked {
            repo_id,
            asset_id: AUDIO.into(),
            mark,
            result,
        },
    );
}

#[test]
fn kinds_follow_the_known_extensions() {
    for (extension, kind) in [
        ("mkv", ContinueKind::Video),
        ("FLAC", ContinueKind::Audio),
        ("epub", ContinueKind::Book),
        ("pdf", ContinueKind::Book),
    ] {
        assert_eq!(ContinueKind::of(extension), kind, "{extension}");
    }
}

/// 播放写入以后：在列表里的更新并挪到最前，看完的移走，新出现的重读列表。别的仓库的不理。
#[test]
fn recorded_progress_moves_updates_and_removes_rows() {
    let mut model = scene();
    let repo_id = repo(&model);
    record(&mut model, &repo_id, AUDIO, "inProgress", 70.0);
    assert_eq!(ids(&model)[0], AUDIO);
    assert_eq!(model.continues.entries()[0].progress.percent, 70.0);
    record(&mut model, "别的仓库", AUDIO, "finished", 100.0);
    assert_eq!(model.continues.count(), 4);
    record(&mut model, &repo_id, AUDIO, "finished", 100.0);
    assert!(!ids(&model).contains(&AUDIO.to_string()));
    assert!(model.continues.take_effects().is_empty());

    record(&mut model, &repo_id, "新的", "inProgress", 0.0);
    assert!(model.continues.take_effects().is_empty(), "不到 1% 的不列");
    record(&mut model, &repo_id, "新的", "inProgress", 3.0);
    assert!(matches!(
        model.continues.take_effects().as_slice(),
        [ProgressEffect::List { .. }]
    ));
}

/// 过期的读取丢掉；读取失败留着旧列表。
#[test]
fn stale_results_are_dropped_and_failures_keep_the_list() {
    let mut model = scene();
    let stale = model.continues.generation();
    send(&mut model, ContinueMessage::Reload);
    let loaded = |generation, result| ContinueMessage::Loaded { generation, result };
    send(&mut model, loaded(stale, Ok(Vec::new())));
    assert_eq!(model.continues.count(), 4);
    let current = model.continues.generation();
    send(&mut model, loaded(current, Err("读不了".into())));
    assert_eq!(model.continues.count(), 4);
    assert_eq!(model.continues.error, "读不了");
    assert!(!model.continues.loading);
}

#[test]
fn marking_finished_removes_the_row_only_after_it_is_saved() {
    let mut model = scene();
    mark(&mut model, ContinueMark::Finished, Err("只读".into()));
    assert_eq!(model.continues.count(), 4, "失败时列表不动");
    assert!(
        model
            .status
            .failure()
            .is_some_and(|failure| failure.message.contains("标为已完成"))
    );
    mark(&mut model, ContinueMark::Finished, Ok(()));
    assert_eq!(model.continues.count(), 3);
    assert_eq!(model.workspace.panel, WorkspacePanel::Continue);
}

/// 「从头开始」：清掉进度，接着打开它；等结果时已经离开这一页的不打开。
#[test]
fn restarting_clears_progress_and_opens_the_file() {
    let mut model = scene();
    mark(&mut model, ContinueMark::Restart, Ok(()));
    assert_eq!(model.continues.count(), 3);
    assert_eq!(model.workspace.panel, WorkspacePanel::Files);

    let mut away = scene();
    away.reduce(ShellMessage::SetWorkspacePanel(WorkspacePanel::Logs));
    mark(&mut away, ContinueMark::Restart, Ok(()));
    assert_eq!(away.continues.count(), 3);
    assert_eq!(away.workspace.panel, WorkspacePanel::Logs);
}

/// 打开一条：回到文件面板，读它所在的目录并选中它。
#[test]
fn opening_reads_the_folder_of_the_entry() {
    let mut model = scene();
    model.files.take_effects();
    send(&mut model, ContinueMessage::Open(EPISODE.into()));
    assert_eq!(model.workspace.panel, WorkspacePanel::Files);
    assert_eq!(
        model.files.primary.as_deref(),
        Some("影片/海岸线/S01E03.mkv")
    );
    assert!(
        model.files.take_effects().iter().any(
            |effect| matches!(effect, FilesEffect::Browse { path, .. } if path == "影片/海岸线")
        ),
        "要读所在目录"
    );
}

/// 菜单只对着还在的条目；那一条移走时菜单收起。
#[test]
fn the_menu_closes_with_its_row() {
    let mut model = scene();
    let menu = |asset_id: &str| ContinueMessage::OpenMenu {
        asset_id: asset_id.into(),
        x: 1.0,
        y: 2.0,
    };
    send(&mut model, menu("没有这一条"));
    assert!(model.continues.menu.is_none());
    send(&mut model, menu(AUDIO));
    let repo_id = repo(&model);
    record(&mut model, &repo_id, AUDIO, "finished", 100.0);
    assert!(model.continues.menu.is_none());
}
