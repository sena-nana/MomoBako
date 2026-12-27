//! 整组取用：专辑、整个文件夹的作品、混着散文件选、空了的组、筛选和重名。

use super::*;
use crate::services::repository::test_support::install_library_kind_plugin;

impl Shelf {
    /// 给一个文件写元数据。
    fn describe(&self, path: &str, metadata: serde_json::Value) {
        let repo = self.state.load_repository_record(&self.repo_id).unwrap();
        let connection = self
            .state
            .open_repository_connection(&self.repo_id, &repo.summary.path, &repo.backend_record)
            .unwrap();
        let asset_id = connection
            .query_row(
                "SELECT asset_id FROM assets WHERE path = ?1",
                [path],
                |row| row.get::<_, String>(0),
            )
            .unwrap();
        for (key, value) in metadata.as_object().unwrap() {
            put_test_metadata(&connection, &asset_id, key, value).unwrap();
        }
    }

    fn take(&self, paths: &[&str], groups: ChosenGroups, target: TakeTarget) -> TakeResponse {
        let mut request = self.request(paths, target);
        request.groups = Some(groups);
        self.run(request).unwrap()
    }

    fn count(&self, groups: ChosenGroups) -> GroupsSummary {
        let request = GroupsSummaryRequest {
            repo_id: self.repo_id.clone(),
            groups,
            ..GroupsSummaryRequest::default()
        };
        self.state.summarize_groups(request).unwrap()
    }
}

fn chosen(field: &str, groups: &[&str]) -> ChosenGroups {
    ChosenGroups {
        group_by: vec![field.to_string()],
        group_ids: groups
            .iter()
            .map(|group| serde_json::json!([group]).to_string())
            .collect(),
        ..ChosenGroups::default()
    }
}

/// 两张专辑，曲目散在三个文件夹里；`夜航` 里有两个同名的。
fn albums(label: &str) -> Shelf {
    let shelf = Shelf::new(
        label,
        &[
            ("下载/一.mp3", b"1"),
            ("下载/二.mp3", b"22"),
            ("旧/一.mp3", b"333"),
            ("旧/三.mp3", b"4444"),
            ("别的.txt", b"55555"),
        ],
    );
    for (path, album, track) in [
        ("下载/一.mp3", "夜航", 2),
        ("下载/二.mp3", "夜航", 1),
        ("旧/一.mp3", "夜航", 3),
        ("旧/三.mp3", "潮汐记", 1),
    ] {
        shelf.describe(
            path,
            serde_json::json!({ "album": album, "trackNumber": track }),
        );
    }
    shelf
}

/// 每组一个文件夹，里面重名的加数字；次序照给的排，数目和大小与取到的一致。
#[test]
fn albums_are_exported_into_their_own_folders() {
    let shelf = albums("take-albums");
    let mut groups = chosen("album", &["潮汐记", "夜航"]);
    groups.sort = vec![SearchSort {
        field: "metadata.trackNumber".into(),
        direction: "asc".into(),
    }];
    let summary = shelf.count(groups.clone());
    assert_eq!((summary.files, summary.bytes), (4, 10));

    let staged = shelf.take(&[], groups.clone(), TakeTarget::Staging);
    let sources = staged.files.iter().map(|file| file.source.as_str());
    assert_eq!(
        sources.collect::<Vec<_>>(),
        ["旧/三.mp3", "下载/二.mp3", "下载/一.mp3", "旧/一.mp3"]
    );
    assert!(staged
        .files
        .iter()
        .all(|file| Path::new(&file.path).starts_with(&shelf.library)));

    let done = shelf.take(&[], groups, shelf.folder());
    assert_eq!((done.files.len(), done.failed.len()), (4, 0));
    assert_eq!(names(&shelf.out()), ["夜航", "潮汐记"]);
    assert_eq!(
        names(&shelf.out().join("夜航")),
        ["一 (2).mp3", "一.mp3", "二.mp3"]
    );
}

/// 同时单独选了组里的一个文件：只取一次，放在单独选的那个位置。
#[test]
fn loose_files_and_groups_do_not_repeat() {
    let shelf = albums("take-mixed");
    let done = shelf.take(
        &["下载/一.mp3", "别的.txt"],
        chosen("album", &["夜航"]),
        shelf.folder(),
    );
    assert_eq!(done.files.len(), 4);
    assert_eq!(names(&shelf.out()), ["一.mp3", "别的.txt", "夜航"]);
    assert_eq!(names(&shelf.out().join("夜航")), ["一.mp3", "二.mp3"]);
}

/// 组里已经没有东西了：说出是哪一组，别的照样取；全空时失败。
#[test]
fn an_emptied_group_is_reported() {
    let shelf = albums("take-empty-group");
    let done = shelf.take(&[], chosen("album", &["没了", "潮汐记"]), shelf.folder());
    assert_eq!((done.files.len(), done.failed.len()), (1, 1));
    assert_eq!(done.failed[0].path, "没了");
    let mut request = shelf.request(&[], shelf.folder());
    request.groups = Some(chosen("album", &["没了"]));
    assert!(shelf.run(request).unwrap_err().contains("没有文件"));
}

/// 范围有条件时只取筛出来的，回收站里的不算，和卡片上的数量一样。
#[test]
fn the_scope_decides_who_belongs() {
    let shelf = albums("take-filtered");
    let mut groups = chosen("album", &["夜航"]);
    groups.condition = Condition::field("asset.folder", "within", "下载");
    assert_eq!(shelf.count(groups.clone()).files, 2);
    let done = shelf.take(&[], groups, shelf.folder());
    assert_eq!(done.files.len(), 2);
}

/// 组里不见了一个文件：别的照样写，那一个列出来。
#[test]
fn a_missing_member_is_listed() {
    let shelf = albums("take-missing-member");
    fs::remove_file(shelf.library.join("旧/一.mp3")).unwrap();
    let done = shelf.take(&[], chosen("album", &["夜航"]), shelf.folder());
    assert_eq!((done.files.len(), done.failed.len()), (2, 1));
    assert_eq!(done.failed[0].path, "旧/一.mp3");
}

/// 代表整个文件夹的交那个文件夹：单独一件时不再套一层，几件一组时放进组的文件夹里，层级都在。
#[test]
fn whole_folder_works_keep_their_folders() {
    let shelf = Shelf::new(
        "take-works",
        &[
            ("games/Night/bin.exe", b"1"),
            ("games/Night/data/a.png", b"22"),
            ("old/Night/bin.exe", b"333"),
            ("games/Day/bin.exe", b"4444"),
        ],
    );
    install_library_kind_plugin(
        &shelf.state,
        "user.kind-game",
        serde_json::json!({
            "id": "game", "wholeFolder": true, "match": [{ "extensions": ["exe"] }]
        }),
    );
    for (path, platform) in [
        ("games/Night/bin.exe", "Windows"),
        ("old/Night/bin.exe", "Windows"),
        ("games/Day/bin.exe", "Linux"),
    ] {
        shelf.describe(
            path,
            serde_json::json!({ "platform": platform, "folderLevels": 1 }),
        );
    }
    let both = chosen("platform", &["windows", "linux"]);
    let summary = shelf.count(both.clone());
    assert_eq!((summary.files, summary.bytes), (4, 10));
    assert!(summary.shapes.iter().all(|shape| shape.folder));

    let staged = shelf.take(&[], both.clone(), TakeTarget::Staging);
    assert_eq!(staged.files.len(), 3, "交的是文件夹");
    assert!(staged
        .files
        .iter()
        .all(|file| Path::new(&file.path).is_dir()));

    let done = shelf.take(&["games/Night"], both.clone(), shelf.folder());
    assert_eq!(done.files.len(), 4);
    // 单独选的先放，组里就只剩一个文件夹。
    assert_eq!(names(&shelf.out()), ["Day", "Night", "Windows"]);

    let _ = fs::remove_dir_all(shelf.out());
    shelf.take(&[], both, shelf.folder());
    assert_eq!(names(&shelf.out()), ["Day", "Windows"]);
    let windows = shelf.out().join("Windows");
    assert_eq!(names(&windows), ["Night", "Night (2)"]);
    let deep = |folder: &str| windows.join(folder).join("data/a.png").is_file();
    assert!(deep("Night") != deep("Night (2)"));
}

/// 单独选的按编号数，和组里重复的只数一次；代表整个文件夹的按里面的文件数。
#[test]
fn chosen_files_are_counted_with_the_groups() {
    let shelf = albums("take-count-ids");
    let list = shelf
        .state
        .list_entries(&shelf.repo_id, EntryQuery::default(), None)
        .unwrap()
        .list;
    let id = |path: &str| {
        let row = list.rows.iter().find(|row| row.path == path).unwrap();
        row.asset_id.clone()
    };
    shelf.describe("别的.txt", serde_json::json!({ "width": 30, "height": 20 }));
    let count = |groups, paths: &[&str]| {
        let request = GroupsSummaryRequest {
            repo_id: shelf.repo_id.clone(),
            groups,
            asset_ids: paths.iter().map(|path| id(path)).collect(),
            folder: String::new(),
        };
        shelf.state.summarize_groups(request).unwrap()
    };
    let alone = count(ChosenGroups::default(), &["别的.txt", "旧/三.mp3"]);
    assert_eq!((alone.files, alone.bytes), (2, 9));
    let text = alone.shapes.iter().find(|shape| shape.extension == "txt");
    let text = text.unwrap();
    assert_eq!((text.width, text.height, text.bytes), (30, 20, 5));
    let both = count(chosen("album", &["夜航"]), &["下载/一.mp3", "别的.txt"]);
    assert_eq!((both.files, both.bytes), (4, 11));
}
