//! 动文件时核对的是选中、打开对话框那一刻看到的那一件，不是派发时列表里同一路径上的。

use super::super::FilesEffect;
use super::super::tests::{entry, snapshot};
use super::tests::{content, list, showing};
use super::*;
use crate::backend::services::repository::{ExpectedEntry, FileBrowserEntry};
use crate::shell::{FilesMessage, RenameMessage, ShellMessage, ShellViewModel};

const PATH: &str = "图/1.png";

fn send(model: &mut ShellViewModel, message: FilesMessage) {
    model.reduce(ShellMessage::Files(message));
}

/// 选中这几个。
fn choose(model: &mut ShellViewModel, paths: &[&str]) {
    model.files.selected = paths.iter().map(|path| path.to_string()).collect();
    model.files.primary = model.files.selected.first().cloned();
    send(model, FilesMessage::CloseEntryMenu);
}

/// 普通目录，里面是这几个文件。
fn folder() -> ShellViewModel {
    let mut model = crate::shell::acceptance_scene("live-files");
    model.files.rows = rows(&["a0", "a1", "a2", "a3"]).into();
    choose(&mut model, &[]);
    model.files.take_effects();
    model
}

fn rows(ids: &[&str]) -> Vec<FileRow> {
    ids.iter().map(|id| content(id)).collect()
}

/// 这个目录重新读过，里面变成这几个。
fn relist(model: &mut ShellViewModel, rows: Vec<FileRow>) {
    let entries = rows.iter().map(|row| FileBrowserEntry {
        asset_id: row.asset_id.clone(),
        ..entry(&row.path, &row.name, &row.kind)
    });
    let snapshot = snapshot("", rows.len(), entries.collect());
    model.files.pending = None;
    assert!(model.files.apply_browser(&snapshot, false));
    send(model, FilesMessage::CloseEntryMenu);
}

/// `图/1.png` 上换成了别的文件。
fn swapped() -> Vec<FileRow> {
    let mut rows = rows(&["a0", "a1", "a2", "a3"]);
    rows[1].asset_id = Some("a9999".into());
    rows
}

/// 交出去的变更里要核对的。
fn asked(model: &mut ShellViewModel) -> Vec<ExpectedEntry> {
    let effects = model.files.take_effects().into_iter();
    let mut expected = effects.filter_map(|effect| match effect {
        FilesEffect::Rename { expected, .. }
        | FilesEffect::RenameBatch { expected, .. }
        | FilesEffect::Copy { expected, .. }
        | FilesEffect::Move { expected, .. }
        | FilesEffect::Delete { expected, .. } => Some(expected),
        _ => None,
    });
    expected.next().expect("交出去了")
}

fn ids(expected: &[ExpectedEntry]) -> Vec<(&str, &str)> {
    let pairs = expected.iter();
    pairs
        .map(|entry| (entry.path.as_str(), entry.asset_id.as_str()))
        .collect()
}

/// 重命名对话框开着时目录重新读过：别处改了名的，核对的还是打开时那个路径上的那一件；换成别的文件的，对话框关掉。
#[test]
fn a_rename_checks_the_file_the_dialog_was_opened_for() {
    let opened = || {
        let mut model = folder();
        choose(&mut model, &[PATH]);
        send(&mut model, FilesMessage::OpenDialog(FileDialog::Rename));
        assert_eq!(model.files.dialog, FileDialog::Rename);
        send(&mut model, FilesMessage::DraftChanged("新名字.png".into()));
        model
    };
    let mut model = opened();
    let mut now = swapped();
    now.push(FileRow {
        path: "图/别处改的.png".into(),
        ..content("a1")
    });
    relist(&mut model, now);
    assert_eq!(model.files.selected, ["图/别处改的.png"]);
    send(&mut model, FilesMessage::SubmitDialog);
    assert_eq!(ids(&asked(&mut model)), [(PATH, "a1")]);

    let mut model = opened();
    relist(&mut model, swapped());
    assert_eq!(model.files.dialog, FileDialog::Closed);
}

/// 批量重命名和复制也一样；已经不在列表里的照样核对。
#[test]
fn dialogs_keep_checking_files_that_left_the_list() {
    let left = || {
        let mut rows = swapped();
        rows.remove(2);
        rows
    };
    let both = [(PATH, "a1"), ("图/2.png", "a2")];
    let mut model = folder();
    choose(&mut model, &[PATH, "图/2.png"]);
    send(&mut model, FilesMessage::OpenDialog(FileDialog::Rename));
    assert_eq!(model.files.dialog, FileDialog::RenameBatch);
    let pattern = RenameMessage::SetPattern("新-{原名}".into());
    send(&mut model, FilesMessage::RenameBatch(pattern));
    relist(&mut model, left());
    send(&mut model, FilesMessage::SubmitDialog);
    assert_eq!(ids(&asked(&mut model)), both);

    let mut model = folder();
    choose(&mut model, &[PATH, "图/2.png"]);
    send(&mut model, FilesMessage::OpenDialog(FileDialog::Copy));
    assert_eq!(model.files.dialog, FileDialog::Copy);
    relist(&mut model, left());
    let sources = model.files.copy_sources.clone();
    assert_eq!(ids(&model.files.expected_of(&sources)), both);
    send(&mut model, FilesMessage::CloseDialog);
    let expected = model.files.expected_of(&sources);
    assert_eq!(ids(&expected), [(PATH, "a9999")], "放下以后照现在的列表");
}

/// 选着的认素材：原路径上换成别的文件时不再选着，删除不会带上它；改了名的跟过去。
#[test]
fn a_selection_follows_the_asset_in_a_folder() {
    let mut model = folder();
    choose(&mut model, &[PATH, "图/2.png"]);
    let mut now = swapped();
    now[2].path = "图/改过名.png".into();
    relist(&mut model, now);
    assert_eq!(model.files.selected, ["图/改过名.png"]);
    send(&mut model, FilesMessage::DeleteSelected);
    assert_eq!(ids(&asked(&mut model)), [("图/改过名.png", "a2")]);
}

/// 代表整个文件夹的按文件夹的路径核对。
#[test]
fn a_whole_folder_is_checked_by_its_folder() {
    let mut found = list(300, 0, "v1");
    found.rows[0].work_folder = Some("图".into());
    let model = showing(found);
    let whole = model.files.expected_of(&["图".to_string()]);
    assert_eq!(ids(&whole), [("图", "a0")]);
}
