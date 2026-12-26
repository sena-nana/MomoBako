//! 图片解码插件从清单到缩略图和预览的整条路径，用真的子进程。

use serde_json::json;

use super::ui_call_tests::{manifest, Fixture};
use super::*;
use crate::app::repository::RepositoryQueryService;
use crate::services::repository::{FileReadRequest, SyncRequest, ThumbnailRequest};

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
