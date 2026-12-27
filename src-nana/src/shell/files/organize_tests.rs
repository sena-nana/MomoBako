//! 按模板整理的归约：打开和预览、防抖和过期、筛选、提交、没做完的计划、整批退回。

use super::super::{FilesEffect, FilesMessage};
use super::*;
use crate::backend::services::repository::FileRenamed;
use crate::shell::ShellMessage;

fn scene(name: &str) -> ShellViewModel {
    let mut model = crate::shell::acceptance_scene(name);
    model.files.take_effects();
    model
}

fn send(model: &mut ShellViewModel, message: OrganizeMessage) {
    model.reduce(ShellMessage::Files(FilesMessage::Organize(message)));
}

fn files(model: &mut ShellViewModel, message: FilesMessage) {
    model.reduce(ShellMessage::Files(message));
}

fn effects(model: &mut ShellViewModel) -> Vec<OrganizeEffect> {
    model
        .files
        .take_effects()
        .into_iter()
        .filter_map(|effect| match effect {
            FilesEffect::Organize(effect) => Some(effect),
            _ => None,
        })
        .collect()
}

fn previews(model: &mut ShellViewModel) -> Vec<(u64, String)> {
    effects(model)
        .into_iter()
        .filter_map(|effect| match effect {
            OrganizeEffect::Preview { seq, request } => Some((seq, request.template)),
            _ => None,
        })
        .collect()
}

fn repo(model: &ShellViewModel) -> String {
    model.workspace.active_repo_id.clone().expect("资源库")
}

fn plan(id: &str, status: OrganizePlanStatus) -> OrganizePlanSummary {
    OrganizePlanSummary {
        repo_id: "repo".into(),
        plan_id: id.into(),
        template: "{artist}/{name}".into(),
        status,
        total: 3,
        moved: 1,
        created_at: String::new(),
        updated_at: String::new(),
    }
}

/// 打开资源库时的计划读取有结果了。
fn plans_loaded(model: &mut ShellViewModel, plans: Vec<OrganizePlanSummary>) {
    let repo_id = repo(model);
    let epoch = model.files.organize.plans_epoch;
    send(
        model,
        OrganizeMessage::PlansLoaded {
            repo_id,
            epoch,
            result: Ok(plans),
        },
    );
}

/// 选中音乐时先用音乐的模板，界面写中文名，发给后端的是字段 key。
#[test]
fn opening_picks_the_template_of_the_selected_files() {
    let mut model = scene("organize-selected");
    send(&mut model, OrganizeMessage::Open);
    let state = &model.files.organize;
    assert_eq!(model.files.dialog, FileDialog::Organize);
    assert_eq!(state.total(), 12);
    assert_eq!(state.pattern, "音乐/{艺术家}/{年份} {专辑}/{音轨号} {标题}");
    assert!(!state.settled());
    assert_eq!(
        previews(&mut model)[0].1,
        "音乐/{artist}/{year} {album}/{trackNumber} {title}"
    );
}

/// 智能文件夹里选中的还没读到内容：对话框自己请求，读齐了按字段重新挑模板；用户改过的不动。
#[test]
fn unread_files_choose_the_template_once_read() {
    let ready = scene("organize-selected");
    let ctx = FileContext::from_model(&ready);
    let full = ready.files.batch_rows(&ctx).into_iter().cloned();
    let full = full.collect::<Vec<_>>();
    let first = offers(&ready, &full.iter().collect::<Vec<_>>()).0[0].clone();
    let opened = || {
        let mut model = ready.clone();
        model.workspace.panel = crate::shell::WorkspacePanel::SmartFolder;
        let mut rows = full.clone();
        for row in &mut rows {
            row.metadata.clear();
            row.content = crate::shell::files::RowContent::Blank {
                aspect: None,
                pictured: false,
            };
        }
        model.files.selected = rows.iter().map(|row| row.path.clone()).collect();
        model.files.set_virtual_rows(rows);
        send(&mut model, OrganizeMessage::Open);
        assert!(model.files.organize.unread);
        // 换成别的模板当第一个，读齐以后要换回来。
        let state = &mut model.files.organize;
        state.templates.rotate_left(1);
        state.selected = state.templates[0].value.clone();
        model
    };
    let read = |model: &mut ShellViewModel| {
        let effects = model.files.take_effects().into_iter();
        let mut asked = effects.filter_map(|effect| match effect {
            FilesEffect::LoadContent { asset_ids, .. } => Some(asset_ids),
            _ => None,
        });
        assert_eq!(asked.next().expect("自己请求").len(), full.len());
        let page = crate::shell::ContentPage {
            rows: full.clone(),
            ..Default::default()
        };
        let repo_id = repo(model);
        let result = Ok(page);
        files(model, FilesMessage::ContentLoaded { repo_id, result });
    };
    let mut model = opened();
    read(&mut model);
    assert!(!model.files.organize.unread);
    assert_eq!(model.files.organize.selected, first.value);
    assert_eq!(previews(&mut model).len(), 1, "照新模板再算一次");

    let mut model = opened();
    let own = OrganizeMessage::SetPattern("{标题}".into());
    send(&mut model, own);
    read(&mut model);
    assert_eq!(model.files.organize.pattern, "{标题}");
    assert!(previews(&mut model).is_empty());
}

/// 计数、筛选和每一行的说明。
#[test]
fn rows_are_counted_filtered_and_explained() {
    let mut model = scene("organize-dialog");
    let state = &model.files.organize;
    assert_eq!(
        OrganizeFilter::ALL.map(|filter| state.count(filter)),
        [12, 9, 1, 2]
    );
    assert!(state.rows()[0].first && !state.rows()[1].first);
    send(
        &mut model,
        OrganizeMessage::SetFilter(OrganizeFilter::Missing),
    );
    let rows = model.files.organize.rows();
    let notes = rows
        .iter()
        .map(|row| (row.target.as_str(), row.note.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(
        notes,
        [("留在原处", "没有艺术家和专辑"), ("留在原处", "没有专辑")]
    );
    assert!(rows[0].first);
}

/// 停下输入才重算，算好以前不能提交，过期的结果不采用。
#[test]
fn typing_waits_then_previews_once() {
    let mut model = scene("organize-dialog");
    for text in ["{艺", "{艺术家}/{标题}"] {
        send(&mut model, OrganizeMessage::SetPattern(text.into()));
    }
    assert!(model.files.organize.selected.is_empty(), "改过就是自己写的");
    assert_eq!(model.files.prefetch_due_in(), Some(PREVIEW_IDLE_MS));
    files(&mut model, FilesMessage::SubmitDialog);
    assert!(effects(&mut model).is_empty(), "没算好不提交");

    let repo_id = repo(&model);
    model
        .files
        .poll_organize_preview(Some(&repo_id), PREVIEW_IDLE_MS - 1);
    assert!(previews(&mut model).is_empty());
    let now = model.files.tick_prefetch(PREVIEW_IDLE_MS);
    model.files.poll_organize_preview(Some(&repo_id), now);
    let sent = previews(&mut model);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1, "{artist}/{title}");

    send(
        &mut model,
        OrganizeMessage::Previewed {
            seq: sent[0].0 - 1,
            result: Ok(Vec::new()),
        },
    );
    assert!(!model.files.organize.settled(), "旧结果不采用");
    send(
        &mut model,
        OrganizeMessage::Previewed {
            seq: sent[0].0,
            result: Err("模板不能用".into()),
        },
    );
    assert_eq!(model.files.organize.error, "模板不能用");
}

/// 写了认不出的字段当场说明，不去问后端。
#[test]
fn an_unknown_field_is_explained() {
    let mut model = scene("organize-dialog");
    send(&mut model, OrganizeMessage::SetPattern("{歌手}".into()));
    let repo_id = repo(&model);
    let now = model.files.tick_prefetch(PREVIEW_IDLE_MS);
    model.files.poll_organize_preview(Some(&repo_id), now);
    assert!(previews(&mut model).is_empty());
    assert!(model.files.organize.error.contains("歌手"));
}

/// 只交出会移动的那些，对话框当场关掉；做完说清楚结果，能整批退回。
#[test]
fn submitting_moves_only_the_clean_files_and_offers_undo() {
    let mut model = scene("organize-dialog");
    files(&mut model, FilesMessage::SubmitDialog);
    assert_eq!(model.files.dialog, FileDialog::Closed);
    assert!(model.files.mutating);
    let sent = effects(&mut model);
    let [OrganizeEffect::Run(request)] = sent.as_slice() else {
        panic!("{sent:?}");
    };
    assert_eq!(request.items.len(), 9);
    assert!(request.items.iter().all(|item| !item.path.contains("潮汐")));

    let repo_id = repo(&model);
    let (path, new_path) = ("下载/track01.flac", "音乐/林间/01 出港.flac");
    let result = |undo: bool| OrganizeMessage::Finished {
        repo_id: repo_id.clone(),
        undo,
        result: Ok(OrganizeResult {
            repo_id: repo_id.clone(),
            plan_id: "plan-1".into(),
            status: if undo {
                OrganizePlanStatus::Undone
            } else {
                OrganizePlanStatus::Done
            },
            moved: vec![if undo {
                FileRenamed {
                    path: new_path.into(),
                    new_path: path.into(),
                }
            } else {
                FileRenamed {
                    path: path.into(),
                    new_path: new_path.into(),
                }
            }],
            failures: Vec::new(),
        }),
    };
    send(&mut model, result(false));
    assert!(!model.files.mutating);
    assert_eq!(model.files.dialog, FileDialog::OrganizePlan);
    assert!(matches!(
        model.files.organize.notice,
        Some(OrganizeNotice::Finished {
            moved: 1,
            can_undo: true,
            ..
        })
    ));
    model.files.take_effects();

    send(&mut model, OrganizeMessage::Act(OrganizePlanAction::Undo));
    let sent = effects(&mut model);
    assert!(
        matches!(sent.as_slice(), [OrganizeEffect::Plan(request)]
            if request.plan_id == "plan-1" && request.action == OrganizePlanAction::Undo),
        "{sent:?}"
    );
    send(&mut model, result(true));
    assert!(matches!(
        model.files.organize.notice,
        Some(OrganizeNotice::Finished {
            undo: true,
            can_undo: false,
            ..
        })
    ));
}

/// 取消以后去查计划，接着问继续还是退回，不当成出错。
#[test]
fn cancelling_asks_what_to_do_with_the_plan() {
    let mut model = scene("organize-dialog");
    files(&mut model, FilesMessage::SubmitDialog);
    model.files.take_effects();
    let repo_id = repo(&model);
    send(
        &mut model,
        OrganizeMessage::Finished {
            repo_id,
            undo: false,
            result: Err("repository operation cancelled".into()),
        },
    );
    assert!(model.files.error.is_empty());
    let sent = effects(&mut model);
    assert!(
        matches!(sent.as_slice(), [OrganizeEffect::LoadPlans { .. }]),
        "{sent:?}"
    );
    plans_loaded(&mut model, vec![plan("a", OrganizePlanStatus::Running)]);
    assert_eq!(model.files.dialog, FileDialog::OrganizePlan);
}

/// 打开资源库会查一次计划；没做完的才问，先不管的这次运行里不再问，换了资源库的结果不采用。
#[test]
fn unfinished_plans_are_asked_about_once() {
    let mut model = scene("organize-selected");
    plans_loaded(&mut model, vec![plan("a", OrganizePlanStatus::Done)]);
    assert_eq!(model.files.dialog, FileDialog::Closed);

    let epoch = model.files.organize.plans_epoch;
    send(
        &mut model,
        OrganizeMessage::PlansLoaded {
            repo_id: "别的资源库".into(),
            epoch,
            result: Ok(vec![plan("a", OrganizePlanStatus::Running)]),
        },
    );
    assert_eq!(model.files.dialog, FileDialog::Closed);

    let open = |model: &mut ShellViewModel| {
        plans_loaded(model, vec![plan("a", OrganizePlanStatus::Running)])
    };
    open(&mut model);
    assert_eq!(model.files.dialog, FileDialog::OrganizePlan);
    files(&mut model, FilesMessage::CloseDialog);
    assert_eq!(model.files.dialog, FileDialog::Closed);
    open(&mut model);
    assert_eq!(model.files.dialog, FileDialog::Closed, "说过先不管");
}

/// 开着别的对话框时不打断。
#[test]
fn a_plan_does_not_cover_another_dialog() {
    let mut model = scene("organize-dialog");
    plans_loaded(&mut model, vec![plan("a", OrganizePlanStatus::Undoing)]);
    assert_eq!(model.files.dialog, FileDialog::Organize);
    assert!(model.files.organize.notice.is_none());
}

/// 失败很多时只列前几个，其余按原因合起来。
#[test]
fn many_failures_are_summed_up() {
    let failures = (0..300)
        .map(
            |index| crate::backend::services::repository::FileRenameFailure {
                path: format!("{index}.mp3"),
                error: if index % 3 == 0 {
                    "没有了"
                } else {
                    "被占了"
                }
                .into(),
            },
        )
        .collect();
    let notice = finished_notice(
        OrganizeResult {
            repo_id: "repo".into(),
            plan_id: "a".into(),
            status: OrganizePlanStatus::Done,
            moved: Vec::new(),
            failures,
        },
        false,
    );
    let OrganizeNotice::Finished {
        failures, can_undo, ..
    } = notice
    else {
        panic!("结果");
    };
    assert_eq!(failures.len(), SHOWN_FAILURES + 1);
    assert!(failures[SHOWN_FAILURES].starts_with("还有 296 个：被占了（"));
    assert!(!can_undo, "一个都没移动，没有可退的");
}

/// 几千个文件只建看得见的那些行，滚动以外的不建。
#[test]
fn a_large_preview_builds_only_visible_rows() {
    let mut model = scene("organize-dialog");
    let items = (0..5000)
        .map(|index| OrganizePreviewItem {
            path: format!("下载/{index}.flac"),
            status: OrganizePreviewStatus::Move,
            to_path: Some(format!("音乐/{index}.flac")),
            missing_fields: Vec::new(),
            reason: None,
            size_bytes: 1,
            modified_at: String::new(),
        })
        .collect();
    let seq = model.files.organize.seq;
    send(
        &mut model,
        OrganizeMessage::Previewed {
            seq,
            result: Ok(items),
        },
    );
    let harness = crate::shell::view_harness::ShellHarness::mount(model);
    let built = (0..5000)
        .filter(|index| harness.find(&format!("下载/{index}.flac")).is_some())
        .count();
    assert!((5..60).contains(&built), "建了 {built} 行");
}

/// 整理途中换资源库：新资源库照常能用；换回来时还在跑的不当成没做完来问，做完以后才问。
#[test]
fn switching_repositories_while_organizing_blocks_nothing() {
    let mut model = scene("organize-dialog");
    let here = repo(&model);
    files(&mut model, FilesMessage::SubmitDialog);
    assert!(model.files.mutating);
    model.files.reset_for_repository();
    assert!(!model.files.mutating);

    plans_loaded(&mut model, vec![plan("a", OrganizePlanStatus::Running)]);
    assert!(model.files.organize.notice.is_none(), "还在跑");
    model.files.reset_for_repository();
    model.workspace.active_repo_id = Some("别的".into());
    send(
        &mut model,
        OrganizeMessage::Finished {
            repo_id: here.clone(),
            undo: false,
            result: Err("cancelled".into()),
        },
    );
    model.workspace.active_repo_id = Some(here);
    plans_loaded(&mut model, vec![plan("a", OrganizePlanStatus::Running)]);
    assert!(model.files.organize.notice.is_some());
}

/// 在分类里整理以后回到文件夹：文件夹自己的行还是旧位置，要重读。
#[test]
fn organizing_in_a_category_rereads_the_folder_on_return() {
    use crate::shell::LibraryCategory;
    let mut model = scene("organize-dialog");
    files(&mut model, FilesMessage::SubmitDialog);
    model.workspace.library_category = LibraryCategory::Untagged;
    let repo_id = repo(&model);
    send(
        &mut model,
        OrganizeMessage::Finished {
            repo_id: repo_id.clone(),
            undo: false,
            result: Ok(OrganizeResult {
                repo_id,
                plan_id: "a".into(),
                status: OrganizePlanStatus::Done,
                moved: Vec::new(),
                failures: Vec::new(),
            }),
        },
    );
    let browses = |model: &mut ShellViewModel| {
        let effects = model.files.take_effects();
        effects
            .iter()
            .any(|effect| matches!(effect, FilesEffect::Browse { .. }))
    };
    assert!(!browses(&mut model));
    model.workspace.library_category = LibraryCategory::All;
    files(&mut model, FilesMessage::ClearSelection);
    assert!(browses(&mut model));
}

/// 换了资源库以后，上一个资源库的变更结果不画进来，也不放开这一个资源库的锁。
#[test]
fn a_late_result_of_another_repository_is_ignored() {
    let mut model = scene("organize-dialog");
    files(&mut model, FilesMessage::SubmitDialog);
    let rows = model.files.rows.len();
    for result in [Ok(()), Err("旧库的错误".to_string())] {
        files(
            &mut model,
            FilesMessage::ProtocolFinished {
                repo_id: "别的".into(),
                reload: result.is_ok(),
                result,
                hardlinks: false,
                folder_tree: None,
            },
        );
    }
    files(
        &mut model,
        FilesMessage::MutationSnapshot {
            repo_id: "别的".into(),
            result: Err("旧库的错误".into()),
            created_name: None,
        },
    );
    assert!(model.files.mutating);
    assert_eq!(model.files.rows.len(), rows);
    assert!(model.files.error.is_empty());
}

/// 变更途中切走再切回来：仍然锁着；结果回来时解锁、重读，不改选也不换目录。
#[test]
fn returning_to_a_repository_keeps_its_change_locked() {
    let mut model = scene("organize-dialog");
    let here = repo(&model);
    model.files.dialog = FileDialog::Closed;
    model.files.begin(None);
    let idle = |model: &mut ShellViewModel| files(model, FilesMessage::NoteError(String::new()));
    idle(&mut model);

    model.files.reset_for_repository();
    model.workspace.active_repo_id = Some("别的".into());
    idle(&mut model);
    assert!(!model.files.mutating, "别的资源库不受影响");

    model.files.reset_for_repository();
    model.workspace.active_repo_id = Some(here.clone());
    idle(&mut model);
    assert!(model.files.mutating);
    model.files.take_effects();

    files(
        &mut model,
        FilesMessage::ProtocolFinished {
            repo_id: here,
            result: Ok(()),
            reload: true,
            hardlinks: false,
            folder_tree: None,
        },
    );
    assert!(!model.files.mutating);
    let effects = model.files.take_effects();
    let browses = |effect: &FilesEffect| matches!(effect, FilesEffect::Browse { .. });
    assert!(effects.iter().any(browses));
}
