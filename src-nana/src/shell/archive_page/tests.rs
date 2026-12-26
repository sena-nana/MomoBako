//! 打开、翻看、离开压缩包，输密码，在包里找，取出来。

use super::super::ShellPage;
use super::super::acceptance::archive_scenes::{
    LOCKED, PACK, PASSWORD, SHORE, answer_archives, names, open, opened, wall,
};
use super::super::files::{FileDialog, FilesMessage};
use super::super::inspect::search::finder::FinderMessage;
use super::*;

fn files(model: &mut ShellViewModel, message: FilesMessage) {
    model.reduce(ShellMessage::Files(message));
    answer_archives(model);
}

fn send(model: &mut ShellViewModel, message: ArchiveMessage) {
    model.reduce(archive_message(message));
    answer_archives(model);
}

fn select(model: &mut ShellViewModel, path: String) {
    files(model, FilesMessage::ActivateRow(path));
}

/// 取出来的请求：哪个包、包里的哪些、放在哪。
fn take_request(model: &mut ShellViewModel) -> Option<(String, Vec<String>, String)> {
    model
        .archives
        .take_effects()
        .into_iter()
        .find_map(|effect| {
            let ArchiveEffect::Take {
                archive_path,
                entries,
                target,
                ..
            } = effect
            else {
                return None;
            };
            Some((archive_path, entries, target))
        })
}

#[test]
fn an_archive_opens_like_a_folder_and_back_selects_it() {
    let mut model = wall();
    open(&mut model, PACK);
    assert_eq!(model.files.current_path, format!("{PACK}//"));
    assert_eq!(model.page, ShellPage::FileList);
    assert_eq!(count_text(&model).as_deref(), Some("46 个文件"));
    // 没选东西时右栏写包自己。
    assert_eq!(model.inspect.target_path.as_deref(), Some(PACK));
    assert!(pack_row(&model).is_some_and(|row| row.path == PACK));

    // 进文件夹、进套着的包，再一级级回来。
    files(&mut model, FilesMessage::OpenPath(format!("{PACK}//贴图")));
    assert_eq!(names(&model), ["砖墙.png", "沙地.png"]);
    send(&mut model, ArchiveMessage::Back);
    assert_eq!(model.files.current_path, format!("{PACK}//"));
    open(&mut model, SHORE);
    assert_eq!(model.files.current_path, format!("{SHORE}//"));
    assert!(pack_row(&model).is_some_and(|row| row.path == SHORE));
    let labels = steps(&model.files.current_path)
        .into_iter()
        .map(|step| step.label);
    assert_eq!(labels.collect::<Vec<_>>(), ["海雾素材包", "岸线"]);
    send(&mut model, ArchiveMessage::Back);
    assert_eq!(model.files.primary.as_deref(), Some(SHORE));
    assert_eq!(model.inspect.target_path.as_deref(), Some(SHORE));

    send(&mut model, ArchiveMessage::Back);
    assert_eq!(model.files.current_path, "");
    assert_eq!(model.files.primary.as_deref(), Some(PACK));
}

#[test]
fn looking_for_a_name_stays_in_the_archive() {
    let mut model = opened(PACK);
    model.reduce(ShellMessage::Finder(FinderMessage::SetText("夜".into())));
    // 先问的一次回来晚了：框里的字已经变了，不要。
    let stale = Asked {
        repo_id: model.workspace.active_repo_id.clone().unwrap(),
        path: format!("{PACK}//"),
        query: String::new(),
        append: false,
    };
    let result = Err("晚到的".into());
    model.reduce(archive_message(ArchiveMessage::Listed {
        asked: stale,
        result,
    }));
    answer_archives(&mut model);
    assert_eq!(names(&model), ["夜航.png"]);
    assert_eq!(count_text(&model).as_deref(), Some("找到 1 个"));
    assert_eq!(finding(&model), Some("夜"));
}

#[test]
fn a_password_opens_the_archive_and_is_forgotten() {
    let mut model = opened(LOCKED);
    assert!(locked(&model));
    assert!(names(&model).is_empty());
    let type_in = |model: &mut ShellViewModel, words: &str| {
        send(model, ArchiveMessage::SetPassword(Secret(words.into())));
        send(model, ArchiveMessage::Unlock);
    };
    type_in(&mut model, "不对");
    assert!(
        model
            .archives
            .lock()
            .is_some_and(|lock| lock.wrong_password)
    );
    // 又打字了，先不说不对。
    send(&mut model, ArchiveMessage::SetPassword(Secret("潮".into())));
    assert!(
        model
            .archives
            .lock()
            .is_some_and(|lock| !lock.wrong_password)
    );
    assert!(!format!("{:?}", model.archives).contains('潮'));

    type_in(&mut model, PASSWORD);
    assert!(!locked(&model));
    assert!(!names(&model).is_empty());
    assert!(model.archives.password.0.is_empty());
}

#[test]
fn an_archive_that_cannot_be_opened_says_why_in_place() {
    let mut model = wall();
    model.reduce(ShellMessage::Files(FilesMessage::OpenRow(PACK.into())));
    let asked = Asked {
        repo_id: model.workspace.active_repo_id.clone().unwrap(),
        path: format!("{PACK}//"),
        query: String::new(),
        append: false,
    };
    let result = Err("少第 3 卷".to_string());
    model.reduce(archive_message(ArchiveMessage::Listed { asked, result }));
    assert_eq!(model.files.current_path, format!("{PACK}//"));
    assert_eq!(model.files.error, "少第 3 卷");
    assert!(model.files.rows.is_empty());
}

#[test]
fn taking_out_picks_the_selection_or_the_whole_archive() {
    let mut model = opened(PACK);
    send_only(&mut model, ArchiveMessage::Take);
    let whole = (PACK.to_string(), Vec::new(), "海雾素材包".to_string());
    assert_eq!(take_request(&mut model), Some(whole));
    // 一次没取完不能再取。
    send_only(&mut model, ArchiveMessage::Take);
    assert_eq!(take_request(&mut model), None);
    finish(&mut model, "海雾素材包", 46);
    assert!(
        model
            .archives
            .taken
            .as_ref()
            .is_some_and(|taken| taken.count == 46)
    );

    // 换个地方放：挑一个，写进对话框里的文件夹。
    select(&mut model, format!("{PACK}//封面.png"));
    send_only(&mut model, ArchiveMessage::ChoosePlace);
    assert_eq!(model.files.dialog, FileDialog::TakeTo);
    assert_eq!(model.files.target_draft, "");
    model.reduce(ShellMessage::Files(FilesMessage::DraftChanged(
        "/夏日/".into(),
    )));
    model.reduce(ShellMessage::Files(FilesMessage::SubmitDialog));
    assert_eq!(model.files.dialog, FileDialog::Closed);
    send_only(&mut model, ArchiveMessage::Take);
    let picked = (PACK.into(), vec!["封面.png".into()], "夏日".into());
    assert_eq!(take_request(&mut model), Some(picked));
}

#[test]
fn files_inside_have_no_asset_but_can_be_looked_at() {
    let mut model = opened(PACK);
    let path = format!("{PACK}//说明.txt");
    select(&mut model, path.clone());
    assert_eq!(model.inspect.target_path.as_deref(), Some(path.as_str()));
    assert!(model.inspect.current_asset_id().is_none());
    open(&mut model, &path);
    assert_eq!(model.page, ShellPage::SelectedFile);
    assert_eq!(model.inspect.open_path(), Some(path.as_str()));
    assert!(!FileContext::from_model(&model).writable);
}

fn send_only(model: &mut ShellViewModel, message: ArchiveMessage) {
    model.reduce(archive_message(message));
}

fn finish(model: &mut ShellViewModel, folder: &str, count: usize) {
    let repo_id = model.workspace.active_repo_id.clone().unwrap();
    let response = ArchiveExtractResponse {
        repo_id: repo_id.clone(),
        target_path: folder.into(),
        paths: vec![format!("{folder}/封面.png"); count],
        failed: Vec::new(),
    };
    send_only(
        model,
        ArchiveMessage::Taken {
            repo_id,
            archive_path: PACK.into(),
            result: Ok(response),
        },
    );
}
