//! 打开字体和 3D 模型的插件从清单到内容、缩略图的整条路径，用真的子进程。

use serde_json::json;

use super::image_decoder_tests::{picture, Library};
use super::ui_call_tests::manifest;
use super::*;
use crate::app::repository::RepositoryQueryService;
use crate::services::repository::FileReadRequest;

/// 两种都声明了的假插件清单。
fn reader() -> Value {
    let mut manifest = manifest(&["readRepository"], Value::Null);
    let declared = |extension: &str| {
        json!({
            "openAction": "asset.open",
            "thumbnailAction": "asset.draw",
            "extensions": [extension],
        })
    };
    manifest["contributes"] = json!({
        "fontReader": declared(".FQQ"),
        "modelReader": declared("mqq"),
    });
    manifest
}

fn library(label: &str) -> Library {
    let picture = picture();
    let files: [(&str, &[u8]); 5] = [
        ("p.png", &picture),
        ("a.fqq", b"font"),
        ("b.fqq", b"packed"),
        ("bad.fqq", b"locked"),
        ("a.mqq", b"model"),
    ];
    Library::with_plugin(label, &reader(), &files)
}

fn request(library: &Library, path: &str) -> FileReadRequest {
    FileReadRequest {
        repo_id: library.fixture.repo_id.clone(),
        path: path.to_string(),
    }
}

/// 插件没另写一份的用原文件，写了的用写出来的那份。
#[test]
fn a_font_comes_with_its_faces_and_usable_bytes() {
    let library = library("fonts-good");
    let query = RepositoryQueryService::new(library.fixture.runtime.clone());
    let font = query.open_font(request(&library, "a.fqq"), false).unwrap();
    assert_eq!(&*font.bytes, b"font");
    let face = &font.faces[0];
    assert_eq!((face.family.as_str(), face.weight), ("Test Serif", 700));
    assert_eq!(face.axes[0].max, 900.0);
    assert_eq!(face.sets[0].blocks[0].ranges, [(28526, 28527)]);
    let packed = query.open_font(request(&library, "b.fqq"), false).unwrap();
    assert_eq!(&*packed.bytes, "packed解开的".as_bytes());

    let root = library.fixture.runtime.service_root();
    let left = plugin_data_dir(&root, "user.ui-sample").join("fonts");
    assert_eq!(fs::read_dir(left).unwrap().count(), 0, "用完就删");
}

/// 贴图的路径换成资源库里的，找不到的说明没有。
#[test]
fn a_model_comes_with_its_glb_and_textures() {
    let library = library("models-good");
    let query = RepositoryQueryService::new(library.fixture.runtime.clone());
    let model = query.open_model(request(&library, "a.mqq"), false).unwrap();
    assert_eq!(&*model.glb, "model解开的".as_bytes());
    assert_eq!((model.info.triangles, model.info.up), (12, UpAxis::Z));
    let [found, lost] = &model.info.textures[..] else {
        panic!("{:?}", model.info.textures);
    };
    assert_eq!(found.path.as_deref(), Some("p.png"));
    assert!(found.asset_id.is_some(), "点开贴图要知道是哪个素材");
    assert!(lost.missing && lost.path.is_none() && lost.asset_id.is_none());
}

/// 模型的缩略图记颜色，字体的样张不记；打不开的文件不反复问插件。
#[test]
fn thumbnails_are_drawn_by_the_plugin_and_failures_are_remembered() {
    let library = library("assets-drawn");
    for (path, coloured) in [("a.mqq", true), ("a.fqq", false)] {
        let drawn = library.thumbnail(path, "ensure").unwrap().unwrap();
        assert_eq!(image::image_dimensions(drawn).unwrap(), (256, 192));
        assert_eq!(
            library.thumbnail_colors(path).is_array(),
            coloured,
            "{path}"
        );
    }
    let query = RepositoryQueryService::new(library.fixture.runtime.clone());
    let open = |retry| query.open_font(request(&library, "bad.fqq"), retry);
    let before = library.calls().len();
    assert!(open(false).unwrap_err().contains("坏了"));
    assert!(open(false).unwrap_err().contains("没有再试"));
    assert_eq!(library.calls().len(), before + 1);
    assert!(open(true).is_err());
    assert_eq!(library.calls().len(), before + 2);
}

#[test]
fn a_reader_must_name_both_actions() {
    let library = library("assets-rules");
    assert!(plugin_opens(ReaderKind::Font, "FQQ") && !plugin_opens(ReaderKind::Font, "mqq"));
    let mut nameless = reader();
    nameless["contributes"]["modelReader"]["thumbnailAction"] = json!(" ");
    library.fixture.replace_plugin(&nameless, "user");
    assert!(plugin_opens(ReaderKind::Font, "fqq") && !plugin_opens(ReaderKind::Model, "mqq"));
    let plugins = library.fixture.runtime.repository_state.list_plugins();
    let shown = plugins
        .unwrap()
        .into_iter()
        .find(|plugin| plugin.plugin_id == "user.ui-sample")
        .unwrap();
    let degraded = shown.degradation_reason.unwrap_or_default();
    assert!(degraded.contains("打开 3D 模型"), "{degraded}");
}
