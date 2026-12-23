//! 批量重命名：模板和序号、不能用的名字不提交、改成以后行和选择跟着换、撤销改回原名。

use super::super::super::{ShellMessage, ShellViewModel};
use super::super::{BatchMessage, FilesEffect, FilesMessage};
use super::*;

/// 多选了 cover.png、notes/page.pdf 之类几个文件，并打开批量重命名。
fn opened() -> ShellViewModel {
    let mut model = crate::shell::acceptance_gap_models()
        .into_iter()
        .find(|(scene, _)| *scene == "files-multi-select")
        .map(|(_, model)| model)
        .expect("多选场景");
    model.files.take_effects();
    model.reduce(ShellMessage::Files(FilesMessage::OpenDialog(
        FileDialog::Rename,
    )));
    assert_eq!(model.files.dialog, FileDialog::RenameBatch);
    model
}

fn send(model: &mut ShellViewModel, message: RenameMessage) {
    model.reduce(ShellMessage::Files(FilesMessage::RenameBatch(message)));
}

fn names(model: &ShellViewModel) -> Vec<String> {
    let previews = model.files.rename_batch.previews();
    previews.into_iter().map(|item| item.new_name).collect()
}

#[test]
fn a_pattern_numbers_files_and_keeps_extensions() {
    let mut model = opened();
    send(&mut model, RenameMessage::SetPattern("参考-{09}".into()));
    let names = names(&model);
    assert_eq!(names.len(), 4);
    assert!(names[0].starts_with("参考-09."), "{names:?}");
    assert!(names[1].starts_with("参考-10."), "{names:?}");

    send(&mut model, RenameMessage::SetPattern("{原名}".into()));
    send(&mut model, RenameMessage::SetFind("clip-".into()));
    send(&mut model, RenameMessage::SetReplace("镜头 ".into()));
    assert!(self::names(&model).contains(&"镜头 01.png".to_string()));
}

#[test]
fn unusable_names_are_explained_and_not_submitted() {
    let mut model = opened();
    for (pattern, reason) in [
        ("同名", "重复"),
        ("{没有这个字段}", "没有"),
        ("  ", "空的"),
        ("a/{01}", "字符"),
    ] {
        send(&mut model, RenameMessage::SetPattern(pattern.into()));
        let previews = model.files.rename_batch.previews();
        assert!(
            previews.iter().any(|item| item
                .problem
                .as_deref()
                .is_some_and(|it| it.contains(reason))),
            "{pattern}：{previews:?}"
        );
        model.reduce(ShellMessage::Files(FilesMessage::SubmitDialog));
        assert!(model.files.take_effects().is_empty(), "{pattern}");
    }
    // clip-04 没有选中，不能改成它的名字。
    send(&mut model, RenameMessage::SetPattern("clip-{04}".into()));
    let previews = model.files.rename_batch.previews();
    assert!(
        previews
            .iter()
            .all(|item| (item.new_name == "clip-04.png") == item.problem.is_some()),
        "{previews:?}"
    );
}

#[test]
fn renamed_files_keep_the_selection_and_can_be_undone() {
    let mut model = opened();
    let before = model.files.selected.clone();
    send(&mut model, RenameMessage::SetPattern("新-{原名}".into()));
    model.reduce(ShellMessage::Files(FilesMessage::SubmitDialog));
    let effects = model.files.take_effects();
    let [
        FilesEffect::RenameBatch {
            repo_id,
            items,
            undo: false,
        },
    ] = effects.as_slice()
    else {
        panic!("应当只排一次批量重命名：{effects:?}");
    };
    assert_eq!(items.len(), 4);
    let renamed = items
        .iter()
        .map(|(path, name)| {
            let new_path = match path.rsplit_once('/') {
                Some((parent, _)) => format!("{parent}/{name}"),
                None => name.clone(),
            };
            (path.clone(), new_path)
        })
        .collect::<Vec<_>>();
    send(
        &mut model,
        RenameMessage::Finished {
            repo_id: repo_id.clone(),
            undo: false,
            result: Ok(RenameOutcome {
                renamed: renamed.clone(),
                failures: Vec::new(),
            }),
        },
    );
    assert_eq!(model.files.dialog, FileDialog::Closed);
    assert_eq!(model.files.selected.len(), before.len());
    assert!(
        renamed
            .iter()
            .all(|(_, new_path)| model.files.selected.contains(new_path))
    );
    assert_eq!(model.files.batch_note(), ("已重命名 4 个文件", true));
    assert!(
        model
            .files
            .take_effects()
            .iter()
            .any(|effect| matches!(effect, FilesEffect::Browse { .. })),
        "改名以后静默重读目录"
    );

    model.reduce(ShellMessage::Files(FilesMessage::Batch(BatchMessage::Undo)));
    let effects = model.files.take_effects();
    let [
        FilesEffect::RenameBatch {
            items, undo: true, ..
        },
    ] = effects.as_slice()
    else {
        panic!("撤销应当再排一次重命名：{effects:?}");
    };
    assert!(
        items
            .iter()
            .zip(&renamed)
            .all(|((path, name), (old, new))| path == new && old.ends_with(name.as_str()))
    );
}
