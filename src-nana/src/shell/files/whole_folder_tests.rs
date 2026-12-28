//! 代表整个文件夹的条目：移动和删除动的是文件夹，能改回普通文件夹再当成一件。

use crate::backend::services::repository::WorkFolder;
use crate::shell::files::FilesMessage;
use crate::shell::files::batch::{BatchChange, BatchMessage};
use crate::shell::files::{FileContext, FilesEffect};
use crate::shell::files_view::menu::entry_ids;
use crate::shell::{ShellMessage, ShellPage, ShellViewModel};

const PATH: &str = "games/Lantern/bin/Lantern.exe";
const FOLDER: &str = "games/Lantern";

/// 列表里头一个文件换成代表 `games/Lantern` 的那一条。
fn model() -> ShellViewModel {
    let mut model = ShellViewModel::for_page(ShellPage::FileList);
    let row = model
        .files
        .rows
        .iter_mut()
        .find(|row| row.kind == "file")
        .expect("一个文件");
    row.path = PATH.into();
    row.name = "Lantern".into();
    row.asset_id = Some("game".into());
    row.metadata.insert(super::LEVELS.into(), 2.into());
    row.work_folder = Some(WorkFolder {
        path: FOLDER.into(),
        file_count: 12,
    });
    model.files.selected = vec![PATH.into()];
    model.files.take_effects();
    model
}

/// 点「改回普通文件夹」或「当成一件」，交回写进去的层数。
fn set(model: &mut ShellViewModel, whole: bool) -> Option<i64> {
    let path = PATH.into();
    model.reduce(ShellMessage::Files(FilesMessage::Batch(
        BatchMessage::WholeFolder { path, whole },
    )));
    let effects = model.files.take_effects();
    effects.into_iter().find_map(|effect| match effect {
        FilesEffect::BatchMetadata {
            change: BatchChange::Fields(patches),
            ..
        } => patches.get("game")?.get(super::LEVELS)?.as_i64(),
        _ => None,
    })
}

#[test]
fn a_whole_folder_moves_and_deletes_as_the_folder() {
    let mut model = model();
    let mixed = [PATH.to_string(), "cover.png".to_string()];
    assert_eq!(
        model
            .files
            .disk_paths(&FileContext::from_model(&model), &mixed),
        [FOLDER, "cover.png"]
    );

    let ctx = FileContext::from_model(&model);
    assert!(model.files.delete_selected(&ctx));
    let deleted = model.files.take_effects().into_iter().any(|effect| {
        matches!(effect, FilesEffect::Delete { paths, .. } if paths == [FOLDER.to_string()])
    });
    assert!(deleted, "删除的是整个文件夹");
}

#[test]
fn a_whole_folder_turns_plain_and_back_with_the_same_depth() {
    let mut plain = model();
    let ids = entry_ids(&plain, PATH);
    assert!(ids.iter().any(|id| id == "folder-inside"), "{ids:?}");
    assert!(ids.iter().any(|id| id == "folder-plain"));
    assert_eq!(set(&mut plain, false), Some(-2));

    let mut whole = model();
    let row = whole.files.rows.iter_mut().find(|row| row.path == PATH);
    let row = row.expect("那一条");
    row.work_folder = None;
    row.metadata.insert(super::LEVELS.into(), (-2).into());
    assert!(
        entry_ids(&whole, PATH)
            .iter()
            .any(|id| id == "folder-whole")
    );
    assert_eq!(set(&mut whole, true), Some(2));
}
