//! 打开以后的后台同步：先出上次的内容，有变化才静默重读，换走就停。

use crate::backend::services::repository::RepositorySummary;
use crate::shell::data_load_tests::{answer_settings, snapshot, summary};
use crate::shell::status::StatusLine;
use crate::shell::workspace_switch_tests::{ALPHA, BETA, directory};
use crate::shell::{FilesMessage, MainRegion, ShellMessage, ShellViewModel, WorkspaceEffect};

fn synced(repo_id: &str) -> RepositorySummary {
    RepositorySummary {
        synced: true,
        ..summary(repo_id, "ready")
    }
}

/// 读回列表，停在选定资源库以后。
fn listed(items: Vec<RepositorySummary>) -> ShellViewModel {
    let mut model = ShellViewModel::default();
    model.workspace.last_active_repo_id = Some(ALPHA.into());
    let generation = model.workspace.prepare_initial_list();
    model.reduce(ShellMessage::WorkspaceListLoaded {
        generation,
        result: Ok(items),
    });
    model
}

/// 摘要和首屏目录都读回来。
fn contents_arrive(model: &mut ShellViewModel, repo_id: &str) {
    model.reduce(ShellMessage::RepositorySnapshotLoaded {
        generation: model.workspace.list_generation,
        result: Ok(snapshot(repo_id)),
    });
    let files = directory(repo_id, "", &["a.png", "b.png"]);
    model.reduce(ShellMessage::FileBrowserLoaded(Ok(files)));
}

fn effects(model: &mut ShellViewModel) -> Vec<WorkspaceEffect> {
    model.workspace.take_effects()
}

fn synchronizes_first(effects: &[WorkspaceEffect]) -> bool {
    let first = |effect: &WorkspaceEffect| matches!(effect, WorkspaceEffect::SyncRepository { .. });
    effects.iter().any(first)
}

/// 打开好了、正在后台同步的工作区，和这次的号。侧栏、文件和设置的读取都答过。
fn opened() -> (ShellViewModel, u64) {
    let mut model = listed(vec![synced(ALPHA), synced(BETA)]);
    assert!(!synchronizes_first(&effects(&mut model)));
    contents_arrive(&mut model, ALPHA);
    let started = effects(&mut model);
    let token = started
        .iter()
        .find_map(|effect| match effect {
            WorkspaceEffect::SyncQuietly { repo_id, token } if repo_id == ALPHA => Some(*token),
            _ => None,
        })
        .expect("首屏出来以后开始后台同步");
    answer_settings(&mut model);
    model.sidebar.tree_loading = false;
    model.sidebar.take_effects();
    model.files.take_effects();
    model.admin.take_effects();
    (model, token)
}

fn finish(model: &mut ShellViewModel, token: u64, result: Result<bool, String>) {
    model.reduce(ShellMessage::QuietSynced { token, result });
}

/// 完整同步过的先出内容；同步期间能用，状态区写着在同步。没有变化什么也不重读，有变化静默重读、选中不动。
#[test]
fn a_known_library_shows_first_and_reloads_only_for_changes() {
    for changed in [false, true] {
        let (mut model, token) = opened();
        assert_eq!(model.workspace.main_region(), MainRegion::HasRepository);
        assert_eq!(
            StatusLine::project(&model),
            StatusLine::Busy(crate::shell::status::SYNCING)
        );
        assert!(!model.files.loading);
        model.reduce(ShellMessage::Files(FilesMessage::SelectAll));
        effects(&mut model);
        model.files.take_effects();
        let shown = |model: &ShellViewModel| {
            let selected = model.files.selected_paths().to_vec();
            (model.page.clone(), selected)
        };
        let before = shown(&model);
        assert_eq!(before.1.len(), 2);

        finish(&mut model, token, Ok(changed));
        let after = effects(&mut model);
        assert_eq!(
            after.contains(&WorkspaceEffect::LoadSnapshotSilent {
                repo_id: ALPHA.into()
            }),
            changed
        );
        assert_eq!(!after.is_empty(), changed);
        assert_eq!(!model.files.take_effects().is_empty(), changed);
        assert_eq!(StatusLine::project(&model), StatusLine::Hidden);
        assert_eq!(shown(&model), before);
        assert_eq!(model.workspace.main_region(), MainRegion::HasRepository);
        assert!(!model.files.loading, "静默重读不显示读取中");
    }
}

/// 没有完整同步过的、刚接上的（刷新时指定要切过去）先同步，同步完不再另跑一次。
#[test]
fn a_new_library_is_synchronized_first() {
    let mut model = listed(vec![summary(ALPHA, "ready")]);
    assert!(synchronizes_first(&effects(&mut model)));
    let generation = model.workspace.list_generation;
    model.reduce(ShellMessage::RepositorySynced {
        generation,
        result: Ok(crate::shell::SyncCounts::default()),
    });
    contents_arrive(&mut model, ALPHA);
    assert_eq!(model.workspace.quiet_sync, None);

    let (mut model, _) = opened();
    model.workspace.refresh_repositories(Some(BETA.into()));
    let generation = model.workspace.list_generation;
    model.reduce(ShellMessage::WorkspaceListLoaded {
        generation,
        result: Ok(vec![synced(ALPHA), synced(BETA)]),
    });
    assert_eq!(model.workspace.active_repo_id.as_deref(), Some(BETA));
    assert!(synchronizes_first(&effects(&mut model)));

    let (mut model, _) = opened();
    model.workspace.upsert_repository(&synced(BETA));
    model.workspace.select_repository(BETA);
    assert!(synchronizes_first(&effects(&mut model)));
}

/// 换到别的资源库：在跑的停下，它的结果不算；新的那个照样先出内容再同步。
#[test]
fn switching_away_stops_the_running_one() {
    let (mut model, token) = opened();
    model.reduce(ShellMessage::SelectWorkspaceRepository(BETA.into()));
    let after = effects(&mut model);
    assert!(after.contains(&WorkspaceEffect::StopQuietSync { token }));
    assert!(!synchronizes_first(&after));
    finish(&mut model, token, Ok(true));
    finish(&mut model, token, Err("取消了".into()));
    assert!(effects(&mut model).is_empty());
    assert_eq!(model.status.failure(), None);
    contents_arrive(&mut model, BETA);
    let next = model.workspace.quiet_sync.clone().expect("新的同步");
    assert_eq!(next.repo_id, BETA);
    assert_ne!(next.token, token);
}

/// 用户自己刷新：不取消，新的那次接手，后台那次的结果作废。
#[test]
fn a_refresh_takes_over() {
    let (mut model, token) = opened();
    model.reduce(ShellMessage::SelectWorkspaceRepository(ALPHA.into()));
    let after = effects(&mut model);
    assert!(synchronizes_first(&after));
    assert!(!after.contains(&WorkspaceEffect::StopQuietSync { token }));
    finish(&mut model, token, Ok(true));
    assert!(effects(&mut model).is_empty());
}

/// 失败写进状态区，内容留着，静默重读一次。
#[test]
fn a_failure_is_told_and_the_contents_stay() {
    let (mut model, token) = opened();
    finish(&mut model, token, Err("盘不见了".into()));
    assert_eq!(
        StatusLine::project(&model),
        StatusLine::Failure("同步资源库失败：盘不见了".into())
    );
    // 失败以前写进去的一部分也要看得见。
    let after = effects(&mut model);
    let repo_id = ALPHA.to_string();
    for wanted in [
        WorkspaceEffect::RefreshRepositoriesSilent,
        WorkspaceEffect::LoadSnapshotSilent { repo_id },
    ] {
        assert_eq!(after.iter().filter(|effect| **effect == wanted).count(), 1);
    }
    assert!(!model.files.take_effects().is_empty(), "目录也重读");
    assert!(!model.files.loading);
    assert_eq!(model.workspace.main_region(), MainRegion::HasRepository);
}

/// 首屏出来、还在等设置包时又换了资源库：新的那个照样补同步。
#[test]
fn switching_before_the_settings_arrive_still_catches_up() {
    let mut model = listed(vec![synced(ALPHA), synced(BETA)]);
    contents_arrive(&mut model, ALPHA);
    let first = model.workspace.quiet_sync.clone().expect("第一次");
    model.reduce(ShellMessage::SelectWorkspaceRepository(BETA.into()));
    assert!(effects(&mut model).contains(&WorkspaceEffect::StopQuietSync { token: first.token }));
    contents_arrive(&mut model, BETA);
    let next = model.workspace.quiet_sync.clone().expect("第二次");
    assert_eq!(next.repo_id, BETA);
}
