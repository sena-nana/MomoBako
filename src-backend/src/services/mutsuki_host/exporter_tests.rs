//! 导出格式插件和在线条目的下载，从取用的描述到写好的文件，用真的子进程。

use serde_json::json;

use super::image_decoder_tests::{picture, Library};
use super::ui_call_tests::manifest;
use super::*;
use crate::services::repository::{
    NeverCancelled, Take, TakeConvert, TakeDownload, TakeItem, TakeNaming, TakeRequest,
    TakeResponse, TakeTarget,
};

/// 会写一种假格式、也会下载的插件清单。
fn exporter() -> Value {
    let mut manifest = manifest(&["readRepository", "filesystem:write"], Value::Null);
    manifest["contributes"] = json!({ "exporter": {
        "action": "export.write",
        "extensions": ["png", "obj"],
        "formats": [{ "id": "toy", "label": "TOY", "extension": "toy", "quality": true }],
    } });
    manifest
}

fn take(
    library: &Library,
    items: Vec<TakeItem>,
    format: Option<&str>,
) -> Result<TakeResponse, String> {
    let target = library.folder.with_file_name("交付");
    Take {
        state: &library.fixture.runtime.repository_state,
        cancellation: &NeverCancelled,
        report: &|_| {},
        free_bytes: &|_| None,
    }
    .run(TakeRequest {
        repo_id: library.fixture.repo_id.clone(),
        items,
        convert: format.map(|format| TakeConvert {
            format: Some(format.to_string()),
            plugin_id: Some("user.ui-sample".to_string()),
            max_edge: Some(100),
            quality: Some(70),
        }),
        picture: false,
        target: TakeTarget::Folder {
            path: target.display().to_string(),
            naming: TakeNaming::Original,
            metadata: false,
        },
    })
}

fn item(path: &str) -> TakeItem {
    TakeItem {
        path: path.to_string(),
        download: None,
    }
}

#[test]
fn a_plugin_writes_its_own_format() {
    let picture = picture();
    let files: &[(&str, &[u8])] = &[
        ("图.png", &picture),
        ("模型.obj", b"v 0 0 0"),
        ("坏.obj", "坏的".as_bytes()),
        ("说明.txt", b"hello"),
    ];
    let library = Library::with_plugin("exporter", &exporter(), files);
    let items = files.iter().map(|(name, _)| item(name)).collect();
    let done = take(&library, items, Some("toy")).unwrap();

    let read = |index: usize| fs::read(&done.files[index].path).unwrap();
    assert!(done.files[0].path.ends_with("图.toy"));
    // 图先由宿主缩好、转成 PNG 再交过去。
    let png = read(0);
    let png = png.strip_prefix(b"toy 70\n").unwrap();
    let small = image::load_from_memory(png).unwrap();
    assert_eq!((small.width(), small.height()), (100, 75));
    assert_eq!(read(1), b"toy 70\nv 0 0 0");
    // 插件不会读的照原样，带一句说明。
    assert_eq!(read(2), b"hello");
    assert!(done.files[2].note.as_deref().unwrap().contains("TOY"));
    assert_eq!(done.failed.len(), 1);
    assert_eq!(done.failed[0].path, "坏.obj");
    assert!(done.failed[0].reason.contains("写不成"));

    assert!(take(&library, vec![item("图.png")], Some("nope")).is_err());
    let _ = fs::remove_dir_all(library.folder.with_file_name("交付"));
}

#[test]
fn online_entries_are_downloaded_first() {
    let library = Library::with_plugin("exporter-online", &exporter(), &[("a.txt", b"a")]);
    let online = |name: &str| TakeItem {
        path: "歌单/在线.mp3".to_string(),
        download: Some(TakeDownload {
            plugin_id: "user.ui-sample".to_string(),
            method: "online.get".to_string(),
            payload: json!({ "name": name }),
        }),
    };
    let done = take(&library, vec![online("里面")], None).unwrap();
    assert_eq!(fs::read_to_string(&done.files[0].path).unwrap(), "下载的");
    assert!(done.files[0].path.ends_with("歌.mp3"));
    // 导出完暂存的删掉。
    let staging = library.fixture.runtime.service_root().join("take");
    assert_eq!(fs::read_dir(staging).unwrap().count(), 0);

    let error = take(&library, vec![online("外面")], None).unwrap_err();
    assert!(error.contains("外面"), "{error}");
    let error = take(&library, vec![item("歌单/在线.mp3")], None).unwrap_err();
    assert!(error.contains("本机没有"), "{error}");
    let _ = fs::remove_dir_all(library.folder.with_file_name("交付"));
}

/// 一件一件下：编号照选的次序，写完一件删一件，暂存里不会攒着两件。
#[test]
fn downloads_take_turns_with_the_other_files() {
    let library = Library::with_plugin("exporter-turns", &exporter(), &[("a.txt", b"a")]);
    let online = TakeItem {
        path: "歌单/在线.mp3".to_string(),
        download: Some(TakeDownload {
            plugin_id: "user.ui-sample".to_string(),
            method: "online.get".to_string(),
            payload: json!({ "name": "里面" }),
        }),
    };
    let staging = library.fixture.runtime.service_root().join("take");
    let most = std::cell::Cell::new(0);
    let count = |_| {
        let folders = fs::read_dir(&staging).into_iter().flatten().flatten();
        let files = folders.flat_map(|folder| fs::read_dir(folder.path()).unwrap().flatten());
        most.set(most.get().max(files.count()));
    };
    let target = library.folder.with_file_name("交付");
    let done = Take {
        state: &library.fixture.runtime.repository_state,
        cancellation: &NeverCancelled,
        report: &count,
        free_bytes: &|_| None,
    }
    .run(TakeRequest {
        repo_id: library.fixture.repo_id.clone(),
        items: vec![online.clone(), item("a.txt"), online],
        convert: None,
        picture: false,
        target: TakeTarget::Folder {
            path: target.display().to_string(),
            naming: TakeNaming::Numbered,
            metadata: false,
        },
    })
    .unwrap();
    let names = done.files.iter().map(|file| {
        let name = std::path::Path::new(&file.path).file_name().unwrap();
        name.to_str().unwrap()
    });
    assert_eq!(names.collect::<Vec<_>>(), ["01.mp3", "02.txt", "03.mp3"]);
    assert_eq!(most.get(), 1);
    let _ = fs::remove_dir_all(target);
}
