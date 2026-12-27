//! Eagle 资源库导入的端到端测试：长任务 `momobako.eagle.import` 走宿主内建的导入器。
//!
//! 夹具是仓库自带的 `External/EagleLibraryRichSample.library`：图片和文档、回收站、快捷方式、智能文件夹、动作、
//! 标签组、别名和硬链接组。
//! 导入后文件落进资源库、动作登记进资源库动作表，结果带上导入后的目录快照。

use std::fs;
use std::path::PathBuf;

use crate::services::repository::test_support::{
    create_local_repository_record_for_external_tests, create_test_state, gather_on,
    locked_without_hashing,
};
use crate::services::repository::Gather;
use crate::services::repository::{import_eagle_library, EagleLibraryImportRequest};

fn sample_library() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("External")
        .join("EagleLibraryRichSample.library")
}

/// 复制模式导入样例资源库：各类对象按样例数量导入，文件写进资源库，源资源库不动，结果带上目录快照。
#[test]
fn eagle_import_copies_the_sample_library_into_the_repository() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("eagle-import-copy");
    let repo_id = create_local_repository_record_for_external_tests(&state, &repo_root);

    let response = import_eagle_library(
        &gather_on(&state),
        EagleLibraryImportRequest {
            repo_id: repo_id.clone(),
            parent_path: None,
            library_path: sample_library().to_string_lossy().to_string(),
            mode: "copy".to_string(),
        },
    )
    .expect("sample Eagle library should import");

    let summary = &response.summary;
    assert_eq!(
        (
            summary.imported_files,
            summary.imported_directories,
            summary.imported_trash_entries,
            summary.imported_shortcuts,
            summary.imported_smart_folders,
            summary.imported_repository_actions,
            summary.imported_tag_groups,
            summary.imported_alias_groups,
            summary.imported_hardlink_groups,
        ),
        (4, 4, 1, 3, 2, 1, 3, 1, 1),
        "{summary:?}"
    );
    let imported: Vec<_> = walk(&repo_root)
        .into_iter()
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext == "png" || ext == "doc")
        })
        .collect();
    assert!(imported.len() >= 3, "{imported:?}");
    assert!(
        sample_library().join("metadata.json").is_file(),
        "copy 模式不能动源资源库"
    );
    assert!(
        !response.snapshot.entries.is_empty(),
        "导入结果要带上目录快照"
    );
    // 说文件本身的几项记成 Eagle 填的，用户在 Eagle 里写的没有来源。
    let filled = |key: &str| filled_by(&repo_root, key);
    let importer = Some("eagle-importer".to_string());
    for key in ["width", "color", "palette"] {
        assert!(filled(key).contains(&importer), "{key}");
    }
    let values = |key: &str, by: &str| {
        rusqlite::Connection::open(repo_root.join(".momo/metadata.db"))
            .and_then(|connection| {
                connection
                    .prepare(&format!(
                        "SELECT value_json FROM metadata WHERE key = ?1 AND filled_by {by} ORDER BY 1"
                    ))?
                    .query_map([key], |row| row.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()
            })
            .expect("values")
    };
    assert_eq!(
        values("palette", "= 'eagle-importer'"),
        [r##"["#64589D"]"##, r##"["#ECE8E8"]"##, r##"["#FBFBFB"]"##]
    );
    assert!(!filled("comment").contains(&importer));
    assert_eq!(filled("tagGroups"), [None]);
    // 名字和文件名一样也是用户的。
    let titles = [r#""未标题-1""#, r#""未标题-2""#, r#""论文 - 副本""#];
    assert_eq!(values("title", "IS NULL"), titles);
    fs::remove_dir_all(root).expect("test temp root should be removed");
}

/// 一个字段在整个资源库里都有哪些来源。
fn filled_by(repo_root: &std::path::Path, key: &str) -> Vec<Option<String>> {
    rusqlite::Connection::open(repo_root.join(".momo/metadata.db"))
        .and_then(|connection| {
            connection
                .prepare("SELECT DISTINCT filled_by FROM metadata WHERE key = ?1 ORDER BY 1")?
                .query_map([key], |row| row.get(0))?
                .collect()
        })
        .expect("origins")
}

/// Eagle 里没有名字的拿文件名顶上，记成宿主种的，插件以后读出标题换得掉。
#[test]
fn eagle_items_without_a_name_get_a_seeded_title() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("eagle-import-nameless");
    let repo_id = create_local_repository_record_for_external_tests(&state, &repo_root);
    let library = root.join("没名字.library");
    copy_folder(&sample_library(), &library);
    let mut stripped = 0;
    for info in walk(&library.join("images")) {
        if info.file_name().is_none_or(|name| name != "metadata.json") {
            continue;
        }
        let text = fs::read_to_string(&info).expect("info");
        let mut value: serde_json::Value = serde_json::from_str(&text).expect("json");
        if value["name"] == "未标题-1" {
            value.as_object_mut().expect("object").remove("name");
            fs::write(&info, value.to_string()).expect("info");
            stripped += 1;
        }
    }
    assert_eq!(stripped, 1);
    import_eagle_library(
        &gather_on(&state),
        EagleLibraryImportRequest {
            repo_id,
            parent_path: None,
            library_path: library.to_string_lossy().to_string(),
            mode: "copy".to_string(),
        },
    )
    .expect("import");
    let seeded = Some("momobako.filename".to_string());
    assert_eq!(filled_by(&repo_root, "title"), [None, seeded]);
    fs::remove_dir_all(root).expect("test temp root should be removed");
}

/// 移动模式：核对过的那些 Eagle 那边才删，删掉过的在回收站里核对；核对不占写锁。
#[test]
fn eagle_move_removes_only_what_the_library_really_has() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("eagle-import-move");
    let repo_id = create_local_repository_record_for_external_tests(&state, &repo_root);
    let library = root.join("搬家.library");
    copy_folder(&sample_library(), &library);
    let import = |library: &std::path::Path| {
        import_eagle_library(
            &Gather {
                locked: &locked_without_hashing,
                ..gather_on(&state)
            },
            EagleLibraryImportRequest {
                repo_id: repo_id.clone(),
                parent_path: None,
                library_path: library.to_string_lossy().to_string(),
                mode: "move".to_string(),
            },
        )
    };
    // 就在资源库里的，移走删掉的会是资源库自己的文件。
    let inside = repo_root.join("里面.library");
    copy_folder(&sample_library(), &inside);
    let before = walk(&inside).len();
    let error = import(&inside).expect_err("nested");
    assert!(error.contains("套在一起"), "{error}");
    assert_eq!(walk(&inside).len(), before);
    fs::remove_dir_all(&inside).expect("nested library should be removed");

    let response = import(&library).expect("move");
    assert!(response.warnings.is_empty(), "{:?}", response.warnings);
    let left = fs::read_dir(library.join("images"))
        .expect("images")
        .count();
    assert_eq!(left, 0, "收好的都移走了");
    fs::remove_dir_all(root).expect("test temp root should be removed");
}

fn copy_folder(from: &std::path::Path, to: &std::path::Path) {
    fs::create_dir_all(to).expect("folder");
    for entry in fs::read_dir(from).expect("read").flatten() {
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_folder(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).expect("copy");
        }
    }
}

/// 不是 Eagle 资源库的目录按失败交回，资源库里不多出文件。
#[test]
fn eagle_import_rejects_a_folder_that_is_not_an_eagle_library() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("eagle-import-invalid");
    let repo_id = create_local_repository_record_for_external_tests(&state, &repo_root);
    let not_a_library = root.join("plain-folder");
    fs::create_dir_all(&not_a_library).expect("plain folder should be created");

    let error = import_eagle_library(
        &gather_on(&state),
        EagleLibraryImportRequest {
            repo_id,
            parent_path: None,
            library_path: not_a_library.to_string_lossy().to_string(),
            mode: "copy".to_string(),
        },
    )
    .expect_err("a plain folder is not an Eagle library");

    assert!(!error.is_empty());
    fs::remove_dir_all(root).expect("test temp root should be removed");
}

fn walk(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)
        .expect("directory should be readable")
        .flatten()
    {
        let path = entry.path();
        if path.file_name().is_some_and(|name| name == ".momo") {
            continue;
        }
        if path.is_dir() {
            files.extend(walk(&path));
        } else {
            files.push(path);
        }
    }
    files
}
