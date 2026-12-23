//! 按模板整理的验收场景：预览对话框、问没做完的整理、整理完的结果。

use std::collections::BTreeMap;

use super::super::super::input::HeldModifiers;
use super::super::super::{FilesMessage, OrganizeEffect, OrganizeMessage, ShellMessage};
use super::super::base_scene::{Base, REPO_ID, tagged_file};
use super::click_entry;
use crate::backend::services::repository::{
    FileRenameFailure, FileRenamed, OrganizePlanStatus, OrganizePlanSummary, OrganizePreviewItem,
    OrganizePreviewStatus, OrganizeResult,
};
use crate::shell::ShellViewModel;
use crate::shell::files::FilesEffect;

pub(super) fn models() -> Vec<(&'static str, ShellViewModel)> {
    vec![
        ("organize-selected", selected()),
        ("organize-dialog", dialog()),
        ("organize-unfinished", unfinished()),
        ("organize-finished", finished()),
    ]
}

fn send(model: &mut ShellViewModel, message: OrganizeMessage) {
    model.reduce(ShellMessage::Files(FilesMessage::Organize(message)));
}

/// 选中 12 首歌：9 首会移动，1 首新位置被占，2 首缺字段。
fn selected() -> ShellViewModel {
    let mut base = Base::default();
    base.entries = paths()
        .iter()
        .map(|path| {
            let fields = BTreeMap::from([
                ("artist".to_string(), "林间".into()),
                ("album".to_string(), "夜航".into()),
            ]);
            tagged_file(path, 6_400_000, &[], fields)
        })
        .collect();
    let mut model = base.model();
    let paths = paths();
    click_entry(&mut model, &paths[0], HeldModifiers::default());
    for path in &paths[1..] {
        click_entry(
            &mut model,
            path,
            HeldModifiers {
                shift: false,
                command: true,
            },
        );
    }
    model.input.modifiers = HeldModifiers::default();
    model
}

fn paths() -> Vec<String> {
    ["桌面/潮汐.mp3", "下载/录音 7.m4a", "下载/demo.wav"]
        .map(String::from)
        .into_iter()
        .chain((1..=9).map(|index| format!("下载/track{index:02}.flac")))
        .collect()
}

/// 后端对选中的文件答的预览。
fn preview() -> Vec<OrganizePreviewItem> {
    let item = |path: &str, status, to: Option<String>, missing: &[&str], reason: Option<&str>| {
        OrganizePreviewItem {
            path: path.into(),
            status,
            to_path: to,
            missing_fields: missing.iter().map(|field| field.to_string()).collect(),
            reason: reason.map(String::from),
            size_bytes: 6_400_000,
            modified_at: "2026-01-01T00:00:00Z".into(),
        }
    };
    let titles = [
        "出港", "夜航", "灯塔", "远岸", "雾", "归途", "星图", "锚地", "晨光",
    ];
    let mut items = titles
        .iter()
        .enumerate()
        .map(|(index, title)| {
            let track = index + 1;
            item(
                &format!("下载/track{track:02}.flac"),
                OrganizePreviewStatus::Move,
                Some(format!("音乐/林间/2024 夜航/{track:02} {title}.flac")),
                &[],
                None,
            )
        })
        .collect::<Vec<_>>();
    items.splice(
        3..3,
        [
            item(
                "桌面/潮汐.mp3",
                OrganizePreviewStatus::Conflict,
                Some("音乐/林间/2022 潮汐记/01 潮汐.mp3".into()),
                &[],
                Some("目标位置已有同名文件"),
            ),
            item(
                "下载/录音 7.m4a",
                OrganizePreviewStatus::Missing,
                None,
                &["artist", "album"],
                None,
            ),
            item(
                "下载/demo.wav",
                OrganizePreviewStatus::Missing,
                None,
                &["album"],
                None,
            ),
        ],
    );
    items
}

/// 打开对话框，预览照上面答好。
fn dialog() -> ShellViewModel {
    let mut model = selected();
    model.files.take_effects();
    send(&mut model, OrganizeMessage::Open);
    let seq = model
        .files
        .take_effects()
        .into_iter()
        .find_map(|effect| match effect {
            FilesEffect::Organize(OrganizeEffect::Preview { seq, .. }) => Some(seq),
            _ => None,
        });
    let Some(seq) = seq else {
        eprintln!("Nana 验收打不开整理对话框");
        return model;
    };
    send(
        &mut model,
        OrganizeMessage::Previewed {
            seq,
            result: Ok(preview()),
        },
    );
    model
}

/// 打开资源库时发现上次整理停在半路。
fn unfinished() -> ShellViewModel {
    let mut model = selected();
    model.files.check_organize_plans(REPO_ID);
    let epoch = model
        .files
        .take_effects()
        .into_iter()
        .find_map(|effect| match effect {
            FilesEffect::Organize(OrganizeEffect::LoadPlans { epoch, .. }) => Some(epoch),
            _ => None,
        })
        .unwrap_or_default();
    let plan = OrganizePlanSummary {
        repo_id: REPO_ID.into(),
        plan_id: "plan-1".into(),
        template: "音乐/{artist}/{title}".into(),
        status: OrganizePlanStatus::Running,
        total: 12,
        moved: 5,
        created_at: "2026-01-01T00:00:00Z".into(),
        updated_at: "2026-01-01T00:00:05Z".into(),
    };
    send(
        &mut model,
        OrganizeMessage::PlansLoaded {
            repo_id: REPO_ID.into(),
            epoch,
            result: Ok(vec![plan]),
        },
    );
    model
}

/// 整理完了，有一个文件没有动。
fn finished() -> ShellViewModel {
    let mut model = dialog();
    model.reduce(ShellMessage::Files(FilesMessage::SubmitDialog));
    model.files.take_effects();
    let moved = preview()
        .into_iter()
        .filter(|item| item.status == OrganizePreviewStatus::Move)
        .filter_map(|item| {
            Some(FileRenamed {
                path: item.path,
                new_path: item.to_path?,
            })
        })
        .take(8)
        .collect();
    let result = OrganizeResult {
        repo_id: REPO_ID.into(),
        plan_id: "plan-1".into(),
        status: OrganizePlanStatus::Done,
        moved,
        failures: vec![FileRenameFailure {
            path: "下载/track09.flac".into(),
            error: "目标位置已有同名文件".into(),
        }],
    };
    send(
        &mut model,
        OrganizeMessage::Finished {
            repo_id: REPO_ID.into(),
            undo: false,
            result: Ok(result),
        },
    );
    model
}
