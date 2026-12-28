//! 导出格式插件和在线条目的下载，从取用的描述到写好的文件，用真的子进程。

use serde_json::json;

use super::image_decoder_tests::{picture, Library};
use super::ui_call_tests::manifest;
use super::*;
use crate::services::repository::{
    CancellationCheck, NeverCancelled, Take, TakeConvert, TakeDownload, TakeItem, TakeNaming,
    TakeRequest, TakeResponse, TakeTarget, CANCELLED,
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
        groups: None,
        picture: false,
        target: TakeTarget::Folder {
            path: target.display().to_string(),
            naming: TakeNaming::Original,
            metadata: false,
        },
        urgent: false,
    })
}

/// 备给剪贴板。
fn stage(
    library: &Library,
    items: Vec<TakeItem>,
    cancellation: &dyn CancellationCheck,
) -> Result<TakeResponse, String> {
    Take {
        state: &library.fixture.runtime.repository_state,
        cancellation,
        report: &|_| {},
        free_bytes: &|_| None,
    }
    .run(TakeRequest {
        repo_id: library.fixture.repo_id.clone(),
        items,
        convert: None,
        groups: None,
        picture: false,
        target: TakeTarget::Staging,
        urgent: false,
    })
}

fn online(path: &str, name: &str) -> TakeItem {
    TakeItem {
        path: path.to_string(),
        download: Some(TakeDownload {
            plugin_id: "user.ui-sample".to_string(),
            method: "online.get".to_string(),
            payload: json!({ "name": name }),
        }),
        asset_id: None,
    }
}

/// 暂存目录里现在有哪些文件夹。
fn staged(library: &Library) -> Vec<std::path::PathBuf> {
    let staging = library.fixture.runtime.service_root().join("take");
    let entries = fs::read_dir(staging).into_iter().flatten().flatten();
    entries.map(|entry| entry.path()).collect()
}

/// 一个文件夹里的全部文件，路径从它开始算。
fn tree(folder: &std::path::Path) -> Vec<String> {
    fn walk(root: &std::path::Path, folder: &std::path::Path, found: &mut Vec<String>) {
        for entry in fs::read_dir(folder).unwrap().flatten() {
            let path = entry.path();
            match path.is_dir() {
                true => walk(root, &path, found),
                false => {
                    let inside = path.strip_prefix(root).unwrap();
                    found.push(inside.to_str().unwrap().replace('\\', "/"));
                }
            }
        }
    }
    let mut found = Vec::new();
    walk(folder, folder, &mut found);
    found.sort();
    found
}

fn item(path: &str) -> TakeItem {
    TakeItem {
        path: path.to_string(),
        download: None,
        asset_id: None,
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
    let online = |name: &str| online("歌单/在线.mp3", name);
    let done = take(&library, vec![online("里面")], None).unwrap();
    assert_eq!(fs::read_to_string(&done.files[0].path).unwrap(), "下载的");
    assert!(done.files[0].path.ends_with("歌.mp3"));
    // 导出完暂存的删掉。
    assert!(staged(&library).is_empty());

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
    let online = online("歌单/在线.mp3", "里面");
    let most = std::cell::Cell::new(0);
    let count = |_| {
        let folders = staged(&library).into_iter();
        let entries = folders.flat_map(|folder| fs::read_dir(folder).unwrap().flatten());
        let got = entries.filter(|entry| entry.file_name().to_str().unwrap().starts_with("get-"));
        most.set(most.get().max(got.count()));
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
        groups: None,
        picture: false,
        target: TakeTarget::Folder {
            path: target.display().to_string(),
            naming: TakeNaming::Numbered,
            metadata: false,
        },
        urgent: false,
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

/// 库里是一个文件夹的在线条目：备给剪贴板的是一个文件夹，导出的照样分层；没报的半截文件不带。
#[test]
fn an_online_folder_stays_one_folder() {
    let files: &[(&str, &[u8])] = &[("歌单/碟二/歌.mp3", b""), ("歌单/封面.jpg", b"")];
    let library = Library::with_plugin("exporter-folder", &exporter(), files);
    fs::remove_dir_all(library.folder.join("歌单")).unwrap();
    for (name, expected) in [
        ("文件夹", &["封面.jpg", "碟二/歌.mp3"][..]),
        ("同名", &["歌.mp3"]),
    ] {
        let done = stage(&library, vec![online("歌单", name)], &NeverCancelled).unwrap();
        let [folder] = &done.files[..] else {
            panic!("文件夹只交一项：{done:?}")
        };
        let place = std::path::Path::new(&folder.path);
        assert_eq!(
            (&*folder.source, place.file_name().unwrap()),
            ("歌单", "歌单".as_ref())
        );
        assert_eq!(tree(place), expected);

        let target = library.folder.with_file_name("交付");
        take(&library, vec![online("歌单", name)], None).unwrap();
        assert_eq!(tree(&target.join("歌单")), expected);
        fs::remove_dir_all(target).unwrap();
    }
}

/// 没下成的和空的当场删，不等这次取用结束。
#[test]
fn failed_downloads_leave_nothing_behind() {
    let library = Library::with_plugin("exporter-left", &exporter(), &[]);
    let items = ["外面", "空", "里面"].map(|name| online("歌单/在线.mp3", name));
    let done = stage(&library, items.into(), &NeverCancelled).unwrap();
    assert_eq!((done.files.len(), done.failed.len()), (1, 2));
    let folders = staged(&library);
    assert_eq!(tree(&folders[0]), ["get-4/歌.mp3"]);
}

/// 取消以后不等插件，还在写的文件夹等它放手才删。
#[test]
fn cancelling_does_not_wait_for_the_plugin() {
    struct Started<'a>(&'a Library);
    impl CancellationCheck for Started<'_> {
        fn is_cancelled(&self) -> bool {
            let mut folders = staged(self.0).into_iter();
            folders.any(|folder| tree(&folder).iter().any(|file| file.ends_with("开始了")))
        }
    }
    let library = Library::with_plugin("exporter-cancel", &exporter(), &[]);
    let items = vec![online("歌单/在线.mp3", "慢")];
    let error = stage(&library, items, &Started(&library)).unwrap_err();
    assert!(error.contains(CANCELLED), "{error}");
    let folders = staged(&library);
    assert_eq!(folders.len(), 1);
    assert!(
        !tree(&folders[0])
            .iter()
            .any(|file| file.ends_with("歌.mp3")),
        "没等它做完"
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !staged(&library).is_empty() {
        assert!(std::time::Instant::now() < deadline, "插件放手以后没有删");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}
