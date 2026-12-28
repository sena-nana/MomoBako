//! 文件夹名字里有 `_`、`%`，或者只差大小写：动哪一个就只动哪一个，旁边名字相近的不受影响。

use super::grouping::open;
use super::moved_files::{body, Library};
use super::*;
use crate::services::repository::test_support::take_trashed_places_reads;

/// 名字相近的几个文件夹。`_` 和 `%` 当成通配符，或者不分大小写，就会认到一起去。
fn alike() -> Vec<&'static str> {
    let mut folders = vec!["a_b", "a b", "a%b", "a%b_", "axxb"];
    // 不分大小写的系统上它和 `a_b` 就是同一个文件夹。
    if !cfg!(any(windows, target_os = "macos")) {
        folders.push("A_B");
    }
    folders
}

/// 每个文件夹里有三个文件，其中一个已经删到回收站，还有一个空文件夹。
fn library(name: &str) -> Library {
    let folders = alike();
    let mut files = Vec::new();
    for folder in &folders {
        for name in ["one.png", "in/two.png", "old.png"] {
            files.push((format!("{folder}/{name}"), body(files.len() as u8)));
        }
    }
    let files = files.iter();
    let files = files.map(|(path, content)| (path.as_str(), content.clone()));
    let library = Library::new(name, &files.collect::<Vec<_>>());
    for folder in folders {
        delete(&library, &format!("{folder}/old.png"));
    }
    library
}

fn delete(library: &Library, path: &str) {
    library
        .state
        .delete_entries(&library.repo_id, &[path.to_string()], None, &NeverCancelled)
        .expect("delete");
}

/// 素材和文件夹编号各记在哪、还在不在。
fn records(library: &Library) -> BTreeMap<String, (String, bool)> {
    open(&library.state, &library.repo_id)
        .prepare(
            "SELECT asset_id, path, status = 'deleted' FROM assets
             UNION ALL SELECT folder_id, path, missing_since IS NOT NULL FROM folder_ids",
        )
        .expect("prepare")
        .query_map([], |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?))))
        .expect("records")
        .collect::<Result<_, _>>()
        .expect("records")
}

/// 改名、移动、删除，在程序里外都一样：只有那一个文件夹的记录跟着变。
#[test]
fn folders_with_similar_names_do_not_affect_each_other() {
    type Act = fn(&Library, &str);
    /// 做什么、怎么做、做完在哪（没有就是删掉了）。
    const ACTS: [(&str, Act, Option<&str>); 6] = [
        (
            "改名",
            |library, folder| {
                let request = FileRenameRequest {
                    repo_id: library.repo_id.clone(),
                    path: folder.to_string(),
                    new_name: "新名字".to_string(),
                    expected: Vec::new(),
                };
                library.state.rename_entry(request).expect("rename");
            },
            Some("新名字"),
        ),
        (
            "移动",
            |library, folder| {
                fs::create_dir_all(library.folder.join("别处")).expect("folder");
                let request = FileMoveRequest {
                    repo_id: library.repo_id.clone(),
                    source_paths: vec![folder.to_string()],
                    parent_path: "别处".to_string(),
                    expected: Vec::new(),
                };
                library
                    .state
                    .move_entries_cancellable(request, &NeverCancelled)
                    .expect("move");
            },
            Some("别处/{}"),
        ),
        ("删除", |library, folder| delete(library, folder), None),
        (
            "在外面改名",
            |library, folder| {
                library.rename(folder, "外面改的");
                library.sync();
            },
            Some("外面改的"),
        ),
        (
            "在外面改名，按变动同步",
            |library, folder| {
                library.rename(folder, "外面改的");
                library.sync_paths(&[folder, "外面改的"]);
            },
            Some("外面改的"),
        ),
        (
            "在外面删掉，按变动同步",
            |library, folder| {
                fs::remove_dir_all(library.folder.join(folder)).expect("remove");
                library.sync_paths(&[folder]);
            },
            None,
        ),
    ];
    for (act_name, act, target) in ACTS {
        for folder in alike() {
            let case = format!("{act_name}「{folder}」");
            let library = library("folder-names");
            let before = records(&library);
            act(&library, folder);
            let after = records(&library);
            for (id, (path, gone)) in &before {
                let inside = trash_path_matches_or_descends(path, folder);
                let expected = match (inside, target) {
                    (false, _) => (path.clone(), *gone),
                    (true, None) => (path.clone(), true),
                    (true, Some(target)) => {
                        let target = target.replace("{}", folder);
                        (format!("{target}{}", &path[folder.len()..]), *gone)
                    }
                };
                assert_eq!(after[id], expected, "{case}：{path}");
            }
            library.finish();
        }
    }
}

/// 浏览一个文件夹、把它加进播放集，都只有它自己的文件。
#[test]
fn similar_names_are_listed_apart() {
    let library = library("folder-names-listed");
    let connection = open(&library.state, &library.repo_id);
    for folder in alike() {
        let request = FileBrowserRequest {
            repo_id: library.repo_id.clone(),
            directory_path: Some(folder.to_string()),
            include_tree: Some(false),
            special_location: None,
            offset: None,
            limit: None,
            sort: None,
        };
        let listed = library.state.load_file_browser(request).expect("browse");
        let entries = listed.entries.into_iter();
        assert_eq!(
            entries.map(|entry| entry.path).collect::<Vec<_>>(),
            [format!("{folder}/in"), format!("{folder}/one.png")]
        );
        connection
            .execute(
                "INSERT INTO playlists VALUES (?2, ?1, ?2, 'p', 'p', 'p', 'image', 0, '1', '1')",
                [&library.repo_id, folder],
            )
            .expect("playlist");
        // 没有能播图片的插件，能不能加进去是另一回事；加进去的只能是它自己的。
        let detail = library
            .state
            .add_playlist_items_by_paths(PlaylistItemsByPathsAddRequest {
                repo_id: library.repo_id.clone(),
                playlist_id: folder.to_string(),
                paths: vec![folder.to_string()],
                expected: Vec::new(),
            })
            .expect("add");
        let items = detail.items.into_iter();
        assert_eq!(
            items.map(|item| item.path).collect::<Vec<_>>(),
            [format!("{folder}/in/two.png"), format!("{folder}/one.png")]
        );
    }
    drop(connection);
    library.finish();
}

/// 一次认出许多搬走的文件夹：清单和编号最多读一遍；里面没有删过东西的，一遍也不读。
#[test]
fn many_moved_folders_read_the_trash_once() {
    const FOLDERS: usize = 8;
    let names = (0..FOLDERS)
        .flat_map(|index| ["one.png", "in/two.png", "old.png"].map(|name| (index, name)));
    let names = names.map(|(index, name)| format!("旧{index}/{name}"));
    let mut files = names.collect::<Vec<_>>();
    files.push("别的.png".to_string());
    let files = files.iter().enumerate();
    let files = files.map(|(seed, path)| (path.as_str(), body(seed as u8)));
    let library = Library::new("moved-many", &files.collect::<Vec<_>>());
    let move_all = |from: &str, to: &str| {
        for index in 0..FOLDERS {
            library.rename(&format!("{from}{index}"), &format!("{to}{index}"));
        }
        take_trashed_places_reads();
        library.sync();
        take_trashed_places_reads()
    };
    let rename = |from: &str, to: &str| {
        let request = FileRenameRequest {
            repo_id: library.repo_id.clone(),
            path: from.to_string(),
            new_name: to.to_string(),
            expected: Vec::new(),
        };
        take_trashed_places_reads();
        library.state.rename_entry(request).expect("rename");
        take_trashed_places_reads()
    };

    // 回收站里有东西，但不是从这些文件夹里删的。
    delete(&library, "别的.png");
    assert_eq!(move_all("旧", "新"), 0);
    assert_eq!(rename("新0", "改名"), 0);
    assert_eq!(rename("改名", "新0"), 0);

    let olds = (0..FOLDERS)
        .map(|index| {
            let old = format!("新{index}/old.png");
            let asset = library.asset(&old).expect("asset");
            delete(&library, &old);
            asset
        })
        .collect::<Vec<_>>();
    assert_eq!(move_all("新", "又"), 1);
    assert_eq!(rename("又0", "改名"), 1);
    assert_eq!(rename("改名", "又0"), 1);

    // 只读一遍也没认错：都放回到各自现在的文件夹里，还是原来的素材。
    let request = TrashMutationRequest {
        repo_id: library.repo_id.clone(),
        action: "restoreAll".to_string(),
        path: None,
    };
    library.state.mutate_trash(request).expect("restore");
    for (index, asset) in olds.into_iter().enumerate() {
        assert_eq!(library.asset(&format!("又{index}/old.png")), Some(asset));
    }
    library.finish();
}
