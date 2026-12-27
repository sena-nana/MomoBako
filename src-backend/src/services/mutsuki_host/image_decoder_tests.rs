//! 图片解码插件从清单到缩略图和预览的整条路径，用真的子进程。

use serde_json::json;

use super::ui_call_tests::{manifest, Fixture};
use super::*;
use crate::app::repository::RepositoryQueryService;
use crate::services::repository::{
    draw_until_current, CoverFrom, FileReadRequest, NeverCancelled, SyncRequest, ThumbnailRequest,
};

/// 声明了图片解码的假插件清单。
fn decoder(extensions: &[&str]) -> Value {
    let mut manifest = manifest(&["readRepository"], Value::Null);
    manifest["contributes"] =
        json!({ "imageDecoder": { "action": "image.decode", "extensions": extensions } });
    manifest
}

/// 左红右蓝的 PNG，假插件把它当解出的图原样交回。
pub(super) fn picture() -> Vec<u8> {
    let image = image::RgbImage::from_fn(400, 300, |x, _| {
        image::Rgb(if x < 200 {
            [220, 30, 30]
        } else {
            [30, 30, 220]
        })
    });
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgb8(image)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    bytes
}

pub(super) struct Library {
    pub(super) fixture: Fixture,
    pub(super) folder: PathBuf,
}

impl Library {
    fn new(label: &str, files: &[(&str, &[u8])]) -> Self {
        Self::with_plugin(label, &decoder(&[".ARQ", "png"]), files)
    }

    pub(super) fn with_plugin(label: &str, plugin: &Value, files: &[(&str, &[u8])]) -> Self {
        let fixture = Fixture::with_manifest(label, plugin);
        let snapshot = fixture
            .runtime
            .repository_state
            .load_snapshot(&fixture.repo_id)
            .unwrap();
        let folder = PathBuf::from(snapshot.repository.path);
        for (name, bytes) in files {
            let file = folder.join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, bytes).unwrap();
        }
        fixture
            .runtime
            .repository_state
            .sync_repository(SyncRequest {
                repo_id: fixture.repo_id.clone(),
            })
            .unwrap();
        Self { fixture, folder }
    }

    pub(super) fn thumbnail(&self, path: &str, action: &str) -> Result<Option<String>, String> {
        self.fixture
            .runtime
            .repository_state
            .ensure_thumbnail(ThumbnailRequest {
                repo_id: self.fixture.repo_id.clone(),
                path: path.to_string(),
                action: Some(action.to_string()),
                source_path: None,
                source_url: None,
                image_bytes: None,
                media_type: None,
            })
            .map(|response| response.thumbnail_path)
    }

    fn preview(&self, path: &str) -> Option<Result<PluginImage, String>> {
        RepositoryQueryService::new(self.fixture.runtime.clone()).decode_image(
            FileReadRequest {
                repo_id: self.fixture.repo_id.clone(),
                path: path.to_string(),
            },
            8192,
        )
    }

    /// 插件收到过哪些文件。
    pub(super) fn calls(&self) -> Vec<String> {
        test_plugin::logged(&self.folder.join("calls"))
    }
}

#[test]
fn a_plugin_decodes_thumbnails_and_previews() {
    let library = Library::new("decoder-good", &[("照片 1.ARQ", &picture())]);
    assert!(library.calls().is_empty(), "同步不等解码插件");
    let path = library.thumbnail("照片 1.ARQ", "ensure").unwrap().unwrap();
    assert_eq!(image::image_dimensions(path).unwrap(), (256, 192));

    let preview = library.preview("照片 1.ARQ").unwrap().unwrap();
    assert_eq!((preview.width, preview.height), (4000, 3000));
    assert_eq!(preview.image.width(), 400);

    // 已经有缩略图的不再解，刷新才重来。
    assert_eq!(library.calls().len(), 2);
    library.thumbnail("照片 1.ARQ", "ensure").unwrap();
    assert_eq!(library.calls().len(), 2);
    library.thumbnail("照片 1.ARQ", "refresh").unwrap();
    assert_eq!(library.calls().len(), 3);

    // 颜色从缩略图来，按颜色筛选认得到。
    let colors = library.thumbnail_colors("照片 1.ARQ");
    assert!(colors.is_array(), "{colors}");
    // 临时文件用完就删。
    let plugin_data = plugin_data_dir(&library.fixture.runtime.service_root(), "user.ui-sample");
    let left = fs::read_dir(plugin_data.join("decoded")).unwrap().count();
    assert_eq!(left, 0);
}

impl Library {
    pub(super) fn thumbnail_colors(&self, path: &str) -> Value {
        let response = self
            .fixture
            .runtime
            .repository_state
            .ensure_thumbnail(ThumbnailRequest {
                repo_id: self.fixture.repo_id.clone(),
                path: path.to_string(),
                action: None,
                source_path: None,
                source_url: None,
                image_bytes: None,
                media_type: None,
            })
            .unwrap();
        response
            .metadata
            .and_then(|metadata| metadata.get("thumbnailPalette").cloned())
            .unwrap_or_default()
    }
}

/// 画好以后、写进去以前文件换了内容，或者当时有的缩略图已经被同步去掉：画好的不用，重新来。
#[test]
fn a_thumbnail_of_older_content_is_not_stored() {
    let library = Library::new("decoder-late", &[("a.arq", &picture())]);
    let state = &library.fixture.runtime.repository_state;
    let request = ThumbnailRequest {
        repo_id: library.fixture.repo_id.clone(),
        path: "a.arq".to_string(),
        action: Some("ensure".to_string()),
        source_path: None,
        source_url: None,
        image_bytes: None,
        media_type: None,
    };
    let rewrite = |extra: usize| {
        let mut bytes = picture();
        bytes.resize(bytes.len() + extra, 0);
        fs::write(library.folder.join("a.arq"), bytes).unwrap();
        state
            .sync_repository(SyncRequest {
                repo_id: library.fixture.repo_id.clone(),
            })
            .unwrap();
    };
    let old = state.prepare_thumbnail(&request, CoverFrom::Found, &NeverCancelled);
    rewrite(1);
    assert!(state.store_thumbnail(&request, old).unwrap().is_none());

    assert!(library.thumbnail("a.arq", "ensure").unwrap().is_some());
    let existing = state.prepare_thumbnail(&request, CoverFrom::Found, &NeverCancelled);
    rewrite(2);
    assert!(state.store_thumbnail(&request, existing).unwrap().is_none());

    // 画的时候变了一次，重来就画成；一直在变的画几遍就停。
    let draws = std::cell::Cell::new(0);
    let draw = |changes: usize| {
        draws.set(0);
        draw_until_current(
            || {
                let prepared = state.prepare_thumbnail(&request, CoverFrom::Found, &NeverCancelled);
                draws.set(draws.get() + 1);
                if draws.get() <= changes {
                    rewrite(changes * 10 + draws.get());
                }
                Ok(prepared)
            },
            |prepared| state.store_thumbnail(&request, prepared),
        )
    };
    assert!(draw(1).unwrap().thumbnail_path.is_some());
    assert_eq!(draws.get(), 2);
    rewrite(3);
    assert!(draw(9).is_err());
    assert_eq!(draws.get(), 3);
}

/// 让插件退出的文件只送一次；别的文件照常解。文件改过以后再试。
#[test]
fn a_file_that_kills_the_plugin_is_not_sent_again() {
    let library = Library::new(
        "decoder-exit",
        &[("exit.arq", b"bad"), ("good.arq", &picture())],
    );
    assert_eq!(library.thumbnail("exit.arq", "ensure"), Ok(None));
    assert!(library.thumbnail("good.arq", "ensure").unwrap().is_some());
    let error = library.preview("exit.arq").unwrap().err().unwrap();
    assert!(error.contains("没有再试"), "{error}");
    assert_eq!(library.calls(), ["exit.arq", "good.arq"]);

    fs::write(library.folder.join("exit.arq"), "changed").unwrap();
    assert!(library.preview("exit.arq").unwrap().is_err());
    // 第二次失败以后要等一会儿才能重启，后面的文件会等，不会直接失败。
    assert!(library.preview("good.arq").unwrap().is_ok());
    assert_eq!(library.calls().len(), 4);
}

/// 插件说成了但没写文件，或者写的不是图片，都报原因，同一个尺寸不再送；刷新缩略图时重试。
#[test]
fn a_bad_result_is_reported() {
    let library = Library::new(
        "decoder-bad",
        &[("empty.arq", b"x"), ("text.arq", b"not a picture")],
    );
    for (path, reason) in [("empty.arq", "没有写出图片"), ("text.arq", "读不出来")] {
        let error = library.preview(path).unwrap().err().unwrap();
        assert!(error.contains(reason), "{error}");
        let sent = library.calls().len();
        assert!(library.preview(path).unwrap().is_err());
        assert_eq!(library.calls().len(), sent, "{path} 不该再送");
        assert_eq!(library.thumbnail(path, "ensure"), Ok(None));
        assert_eq!(library.thumbnail(path, "ensure"), Ok(None));
        assert_eq!(library.calls().len(), sent + 1, "缩略图是另一个尺寸");
        assert!(library.thumbnail(path, "refresh").is_err());
        assert_eq!(library.calls().len(), sent + 2);
    }
}

/// 声明了逐帧读取的扩展名一批一批地要，用到哪一批才要；没声明的照静态图显示。
#[test]
fn a_plugin_hands_over_frames_in_batches() {
    use crate::services::image_codec::samples::{gif, After, Patch, BLUE, GREEN, RED};

    let batch = |colors: &[[u8; 4]]| {
        let frames = colors
            .iter()
            .map(|color| Patch::filled((0, 0), (4, 2), *color, After::Keep))
            .collect::<Vec<_>>();
        gif((4, 2), None, &frames)
    };
    // 左边有颜色、右边透明的。
    let half = |colors: &[[u8; 4]]| {
        let clear = Patch::filled((0, 0), (4, 2), [0; 4], After::Keep).pixels;
        let frames = colors
            .iter()
            .map(|color| {
                let mut frame = Patch::filled((0, 0), (4, 2), *color, After::Clear);
                (frame.pixels[2..4]).copy_from_slice(&clear[2..4]);
                (frame.pixels[6..8]).copy_from_slice(&clear[6..8]);
                frame
            })
            .collect::<Vec<_>>();
        gif((4, 2), None, &frames)
    };
    let mut plugin = decoder(&["arq", "still"]);
    plugin["contributes"]["imageDecoder"]["frames"] =
        json!({ "action": "image.frames", "extensions": [".ARQ"] });
    let library = Library::with_plugin(
        "decoder-frames",
        &plugin,
        &[
            ("动.arq", b"5"),
            ("坏.arq", b"9"),
            ("一张.arq", b"1"),
            ("别的.still", b"5"),
            ("0-4", &batch(&[RED, GREEN, BLUE, RED])),
            ("4-1", &batch(&[GREEN])),
            ("0-5", &batch(&[RED, GREEN, BLUE, RED])),
            ("透/透.arq", b"5"),
            ("透/0-4", &half(&[[20, 20, 20, 255]; 4])),
            ("透/4-1", &half(&[[250, 250, 250, 255]])),
        ],
    );
    let query = RepositoryQueryService::new(library.fixture.runtime.clone());
    let open = |path: &str| {
        query.open_animation(
            FileReadRequest {
                repo_id: library.fixture.repo_id.clone(),
                path: path.to_string(),
            },
            8192,
        )
    };
    assert!(open("别的.still").unwrap().is_none());
    assert!(open("一张.arq").unwrap().is_none());

    let mut frames = open("动.arq").unwrap().expect("会动");
    let info = frames.info().clone();
    assert_eq!((info.frames, info.plays), (5, Some(2)));
    assert_eq!((info.width, info.height), (4000, 2000));
    let color = |frames: &mut Box<dyn crate::services::image_codec::FrameReader>, index| {
        let frame = frames.read(index).unwrap();
        (frame.image.get_pixel(0, 0).0, frame.delay_ms)
    };
    let before = library.calls().len();
    assert_eq!(color(&mut frames, 1), (GREEN, 100));
    assert_eq!(library.calls().len(), before, "手上这一批里有");
    assert_eq!(color(&mut frames, 4), (GREEN, 40));
    assert_eq!(color(&mut frames, 0), (RED, 40));
    assert_eq!(library.calls()[before..], ["4-1", "0-5"]);

    // 透明的底色整段定一次：后面一批的内容偏浅，也接着用第一批定下的。
    let mut frames = open("透/透.arq").unwrap().expect("会动");
    let corner = |frames: &mut Box<dyn crate::services::image_codec::FrameReader>, index| {
        frames.read(index).unwrap().image.get_pixel(3, 0).0
    };
    let first = corner(&mut frames, 0);
    assert_eq!(corner(&mut frames, 4), first);

    // 第二批插件没写出来：前面的照放，到这里说原因。
    let mut frames = open("坏.arq").unwrap().expect("会动");
    assert!(frames.read(3).is_ok());
    assert!(frames.read(4).err().unwrap().contains("没有写出图片"));

    plugin["contributes"]["imageDecoder"]["frames"] = json!({ "action": "image.frames" });
    library.fixture.replace_plugin(&plugin, "user");
    assert!(!plugin_decodes("arq"), "写了一半的声明整个不用");
}

/// 宿主自己会解的不交出去；不合规则的声明不用；插件换掉以后马上跟着变。
#[test]
fn only_well_formed_declarations_are_used() {
    let library = Library::new("decoder-rules", &[]);
    assert!(plugin_decodes("arq") && plugin_decodes("ARQ"));
    assert!(!plugin_decodes("png") && !plugin_decodes("heic"));

    let mut unread = decoder(&["arq"]);
    unread["permissions"] = json!([]);
    let mut nameless = decoder(&["arq"]);
    nameless["contributes"]["imageDecoder"]["action"] = json!(" ");
    for (manifest, reason) in [
        (unread, "readRepository"),
        (nameless, "action"),
        (decoder(&[]), "extensions"),
    ] {
        library.fixture.replace_plugin(&manifest, "user");
        assert!(!plugin_decodes("arq"));
        let plugins = library.fixture.runtime.repository_state.list_plugins();
        let shown = plugins
            .unwrap()
            .into_iter()
            .find(|plugin| plugin.plugin_id == "user.ui-sample")
            .unwrap();
        let degraded = shown.degradation_reason.unwrap_or_default();
        assert!(degraded.contains(reason), "{degraded}");
    }
    library.fixture.replace_plugin(&decoder(&["arq"]), "user");
    assert!(plugin_decodes("arq"));
}
