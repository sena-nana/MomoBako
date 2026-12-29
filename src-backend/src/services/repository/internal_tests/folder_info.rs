//! 文件夹说明、图标和颜色的测试：跟着文件夹改名，用户的盖在来源的上面，撤销以后回到来源的。

use super::super::folder_info::replace_source;
use super::grouping::open;
use super::operation::Bench;
use super::*;

fn info(bench: &Bench, path: &str) -> FolderInfo {
    let mut infos = bench.state.list_folder_info(&bench.repo_id).expect("infos");
    infos.remove(path).unwrap_or_default()
}

fn note(bench: &Bench, path: &str, note: &str) -> Result<FolderInfo, String> {
    bench.state.set_folder_info(FolderInfoRequest {
        repo_id: bench.repo_id.clone(),
        path: path.to_string(),
        note: Some(note.to_string()),
        ..FolderInfoRequest::default()
    })
}

#[test]
fn notes_follow_the_folder_and_can_be_undone() {
    let bench = Bench::new("folder-notes");
    note(&bench, "图", "原图都在这里").expect("写");
    let request = FolderInfoRequest {
        repo_id: bench.repo_id.clone(),
        path: "图".to_string(),
        icon: Some("star".to_string()),
        color: Some("red".to_string()),
        ..FolderInfoRequest::default()
    };
    let changed = bench.state.set_folder_info(request).expect("图标");
    assert_eq!(changed.note.as_deref(), Some("原图都在这里"));
    bench.rename("图", "画").expect("rename");
    assert_eq!(info(&bench, "画"), changed);
    assert_eq!(info(&bench, "图"), FolderInfo::default());
    // 最外层也能写。
    note(&bench, "", "整个库的说明").expect("最外层");
    assert_eq!(info(&bench, "").note.as_deref(), Some("整个库的说明"));
    assert!(note(&bench, "没有这个", "甲").is_err());

    for _ in 0..4 {
        assert!(bench.undo().failures.is_empty());
    }
    let left = bench.state.list_folder_info(&bench.repo_id).expect("infos");
    assert_eq!(left, BTreeMap::new());
    for _ in 0..4 {
        assert!(bench.redo().failures.is_empty());
    }
    assert_eq!(info(&bench, "画"), changed);
}

/// 来源给的显示着，用户写的盖住它；写成空的是盖成没有；来源换了，用户没盖的那几样跟着换。
#[test]
fn a_user_value_covers_the_one_from_the_source() {
    let bench = Bench::new("folder-source");
    note(&bench, "图", "先占一行").expect("写");
    let sync = |folders: &[(&str, &str)]| {
        let folders = folders.iter().map(|(path, text)| {
            let info = SourceFolderInfo {
                note: Some(text.to_string()),
                icon: Some("book".to_string()),
                color: None,
            };
            (path.to_string(), info)
        });
        let mut connection = open(&bench.state, &bench.repo_id);
        let (repo, _) = open_repository(&bench.state, &bench.repo_id).expect("repo");
        let tx = connection.transaction().expect("tx");
        replace_source(&tx, &repo.library, &folders.collect()).expect("source");
        tx.commit().expect("commit");
    };
    let source = |text: &str| sync(&[("图", text)]);
    source("来源的说明");
    let shown = info(&bench, "图");
    assert_eq!(shown.note.as_deref(), Some("先占一行"));
    assert_eq!(shown.icon.as_deref(), Some("book"));
    // 写得和来源一样，就是不盖了。
    note(&bench, "图", "来源的说明").expect("一样");
    source("来源又改了");
    assert_eq!(info(&bench, "图").note.as_deref(), Some("来源又改了"));
    assert_eq!(note(&bench, "图", "").expect("盖掉").note, None);
    source("第三次");
    assert_eq!(info(&bench, "图").note, None);
    assert!(bench.undo().failures.is_empty(), "同步换了来源的不挡着撤销");
    assert_eq!(info(&bench, "图").note.as_deref(), Some("第三次"));

    // 来源里去掉了的跟着没有，用户写的留着；没有写过的那一行整行不留。
    note(&bench, "图", "我写的").expect("写");
    sync(&[("图", "还在"), ("", "最外层的")]);
    assert_eq!(info(&bench, "").note.as_deref(), Some("最外层的"));
    sync(&[]);
    let left = info(&bench, "图");
    assert_eq!((left.note.as_deref(), left.icon), (Some("我写的"), None));
    let infos = bench.state.list_folder_info(&bench.repo_id).expect("infos");
    assert_eq!(infos.len(), 1);
}
