//! 设计稿、软件和游戏从清单到内容、画面、缩略图的整条路径，用真的子进程。

use serde_json::json;

use super::image_decoder_tests::{picture, Library};
use super::ui_call_tests::manifest;
use super::*;
use crate::app::repository::RepositoryQueryService;
use crate::services::repository::test_support::{insert_asset_metadata_number, test_asset_id};
use crate::services::repository::FileReadRequest;

/// 设计稿和作品都声明了的假插件，自己也是一种能代表整个文件夹的素材类型。
fn reader() -> Value {
    let mut manifest = manifest(&["readRepository"], Value::Null);
    manifest["contributes"] = json!({
        "designReader": {
            "openAction": "design.open", "drawAction": "design.draw", "extensions": [".DQQ", "png"]
        },
        "workReader": { "openAction": "work.open", "thumbnailAction": "work.draw", "kinds": ["fakegame"] },
        "libraryKind": { "id": "fakegame", "wholeFolder": true, "match": [{ "extensions": ["wqq"] }] },
    });
    manifest
}

fn library(label: &str) -> (Library, RepositoryQueryService) {
    let picture = picture();
    let files: [(&str, &[u8]); 8] = [
        ("p.png", &picture),
        ("a.dqq", b"design"),
        ("one.wqq", b"file"),
        ("game/run.wqq", b"folder"),
        ("game/p.png", &picture),
        ("blank.wqq", b"blank"),
        ("fonts/Sky_Bold.otf", b"font"),
        ("fonts/Sky.otf", b"font"),
    ];
    let library = Library::with_plugin(label, &reader(), &files);
    let query = RepositoryQueryService::new(library.fixture.runtime.clone());
    (library, query)
}

fn request(library: &Library, path: &str) -> FileReadRequest {
    FileReadRequest {
        repo_id: library.fixture.repo_id.clone(),
        path: path.to_string(),
    }
}

#[test]
fn a_design_file_opens_as_a_picture_with_parts() {
    let (library, query) = library("designs-good");
    let design = query
        .open_design(request(&library, "a.dqq"), false)
        .unwrap();
    assert_eq!(
        (design.format.as_str(), design.picture),
        ("PSD", DesignPicture::Full)
    );
    assert_eq!(design.boards.len(), 1, "没有大小的画板不要");
    assert_eq!(
        (design.layers[0].id.as_str(), design.layers[0].opacity),
        ("7", 50.0)
    );
    let [found, lost] = &design.links[..] else {
        panic!("{:?}", design.links);
    };
    assert!(found.path.as_deref() == Some("p.png") && found.asset_id.is_some());
    assert!(lost.missing && lost.path.is_none());

    let font = design.fonts[0].found.as_ref().expect("库里的字体");
    assert_eq!(font.path, "fonts/Sky_Bold.otf");

    // 整张和别的图片走同一个入口，缩略图也是；单独一层另外画。
    let whole = query
        .decode_image(request(&library, "a.dqq"), 8192)
        .unwrap()
        .unwrap();
    assert_eq!((whole.width, whole.image.width()), (4000, 400));
    assert!(library.thumbnail("a.dqq", "ensure").unwrap().is_some());
    let layer = DesignPart::Layer("7".into());
    query
        .draw_design(request(&library, "a.dqq"), &layer, 200)
        .unwrap();
    query
        .draw_design(request(&library, "a.dqq"), &DesignPart::Board(0), 200)
        .unwrap();
    let calls = library.calls();
    assert_eq!(calls[calls.len() - 2..], ["design.draw7", "design.draw0"]);
    assert!(!plugin_opens_design("png"), "宿主自己会解的不交出去");
}

#[test]
fn a_work_opens_by_kind_and_knows_its_folder() {
    let (library, query) = library("works-good");
    let alone = query
        .open_work(request(&library, "one.wqq"), false)
        .unwrap();
    assert_eq!(alone.folder, None);
    assert_eq!(alone.info.pictures, ["p.png"], "文件夹外面的去掉");
    assert_eq!(
        (
            alone.info.launch[0].path.as_str(),
            alone.info.launch[0].label.as_str()
        ),
        ("one.wqq", "false")
    );
    assert!(alone.info.save.is_some(), "存档可以在外面");
    assert!(alone.info.documents.is_empty());

    let state = &library.fixture.runtime.repository_state;
    insert_asset_metadata_number(
        state,
        &library.fixture.repo_id,
        "game/run.wqq",
        "folderLevels",
        "1",
    );
    let whole = query
        .open_work(request(&library, "game/run.wqq"), true)
        .unwrap();
    assert_eq!(whole.folder.as_deref(), Some("game"));
    assert_eq!(whole.info.pictures, ["game/p.png"]);
    assert_eq!(whole.info.documents[0].path, "game");
    assert_eq!(whole.info.launch[0].label, "true");

    // 缩略图由插件画；说没什么可画的就没有，不算出错。
    assert!(library
        .thumbnail("game/run.wqq", "ensure")
        .unwrap()
        .is_some());
    assert_eq!(library.thumbnail("blank.wqq", "ensure").unwrap(), None);
    assert!(query.open_work(request(&library, "a.dqq"), false).is_err());

    for _ in 0..2 {
        query.record_launch(request(&library, "one.wqq")).unwrap();
    }
    let asset = test_asset_id(&library.fixture.repo_id, "one.wqq");
    let detail = query
        .get_asset_detail(library.fixture.repo_id.clone(), asset)
        .unwrap();
    let count = detail
        .metadata
        .iter()
        .find(|entry| entry.key == "launchCount")
        .unwrap();
    assert_eq!(count.value, json!(2));
}

#[test]
fn a_broken_declaration_is_not_used_and_says_why() {
    let (library, _) = library("works-rules");
    assert!(plugin_opens_work("fakegame") && plugin_opens_design("DQQ"));
    let mut nameless = reader();
    nameless["contributes"]["workReader"]["kinds"] = json!([" "]);
    nameless["contributes"]["designReader"]["drawAction"] = json!("");
    library.fixture.replace_plugin(&nameless, "user");
    assert!(!plugin_opens_work("fakegame") && !plugin_opens_design("dqq"));
    let plugins = library
        .fixture
        .runtime
        .repository_state
        .list_plugins()
        .unwrap();
    let shown = plugins
        .into_iter()
        .find(|plugin| plugin.plugin_id == "user.ui-sample")
        .unwrap();
    let degraded = shown.degradation_reason.unwrap_or_default();
    assert!(
        degraded.contains("打开设计稿") && degraded.contains("软件、游戏"),
        "{degraded}"
    );
}
