//! 混放验收：图片、音频、ASMR、影视、番剧、漫画、电子书、字体、3D 模型、压缩包、设计稿、游戏、软件和项目放在同一个文件夹里，按 `docs/product.md` 的六条标准逐个类型走一遍。
//! 图片在 `pictures.rs`，音频在 `audio.rs`，ASMR 在 `asmr.rs`，
//! 番剧在 `anime.rs`，影视在 `film.rs`，漫画在 `manga.rs`，电子书在 `ebooks.rs`，
//! 字体在 `fonts.rs`，3D 模型在 `models.rs`，压缩包在 `archives.rs`，
//! 设计稿在 `designs.rs`，游戏、软件和项目在 `works.rs`。
//!
//! 用真的插件包、插件宿主、同步、缩略图和预览解码，不用替身，所以要先打好插件包，本机还要有 ffmpeg：
//!
//! ```text
//! yarn plugins:build:dev && yarn plugins:package
//! cargo test -p momobako-nana --lib mixed_library -- --ignored
//! ```
//!
//! 会改当前目录、装上进程里唯一的插件宿主，只能单独跑，平时跳过。`MOMOBAKO_SAMPLE_DIR` 可以另给一个样本文件夹，
//! 里面的文件也放进去，并逐个打印结果。

mod anime;
mod archives;
mod asmr;
mod audio;
mod designs;
mod ebooks;
mod film;
mod fonts;
mod manga;
mod models;
mod pictures;
mod works;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::backend::services::mutsuki_runner::RepositoryCreate;
use crate::backend::services::repository::{
    FileBrowserEntry, FileBrowserRequest, RepositoryMutationRequest, ThumbnailRequest,
};
use crate::services::NativeServices;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");

/// 同步好的混放资源库。
struct Library {
    services: NativeServices,
    repo_id: String,
    /// 另给了样本文件夹：逐个打印，只对自带的样本成立的数目不查。
    sampled: bool,
}

impl Library {
    /// 一个文件夹里的条目，按路径取。
    fn entries(&self, folder: &str) -> BTreeMap<String, FileBrowserEntry> {
        let snapshot = self
            .services
            .file_browser
            .get_file_browser(FileBrowserRequest {
                repo_id: self.repo_id.clone(),
                directory_path: Some(folder.into()),
                include_tree: Some(false),
                special_location: None,
                offset: None,
                limit: None,
                sort: None,
            })
            .expect("读目录");
        snapshot
            .entries
            .into_iter()
            .map(|entry| (entry.path.clone(), entry))
            .collect()
    }

    /// 和网格里的卡片要缩略图走同一条路，交回图片文件。
    fn thumbnail(&self, path: &str) -> Option<String> {
        let request = ThumbnailRequest {
            repo_id: self.repo_id.clone(),
            path: path.into(),
            action: None,
            source_path: None,
            source_url: None,
            image_bytes: None,
            media_type: None,
        };
        let made = self.services.file_browser.ensure_thumbnail(request);
        made.expect("缩略图请求").thumbnail_path
    }
}

/// 类型插件清单里声明的 `libraryKind`。
fn library_kind(plugin: &str) -> serde_json::Value {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../External/Plugins")
        .join(plugin)
        .join("manifest.json");
    let manifest = fs::read(manifest).expect("类型插件清单");
    let mut manifest: serde_json::Value = serde_json::from_slice(&manifest).expect("清单格式");
    manifest["contributes"]["libraryKind"].take()
}

/// 清单里的一列字段名，没有写时为空。
fn names(list: &serde_json::Value) -> Vec<String> {
    serde_json::from_value(list.clone()).unwrap_or_default()
}

#[test]
#[ignore = "要先打好插件包、要有 ffmpeg，见文件注释"]
fn mixed_kinds_meet_the_six_criteria() {
    let packages = Path::new(env!("CARGO_MANIFEST_DIR")).join("../External/Plugins/.packages");
    let root = std::env::temp_dir().join(format!("momobako-mixed-{}", std::process::id()));
    let (plugins, folder) = (
        root.join(".service-data/plugins/builtin"),
        root.join("素材"),
    );
    fs::create_dir_all(&plugins).expect("插件目录");
    fs::create_dir_all(&folder).expect("素材文件夹");
    for package in fs::read_dir(&packages).expect("先打好插件包") {
        let package = package.expect("插件包");
        fs::copy(package.path(), plugins.join(package.file_name())).expect("放插件包");
    }
    pictures::write_samples(&folder);
    audio::write_samples(&folder);
    asmr::write_samples(&folder);
    anime::write_samples(&folder);
    film::write_samples(&folder);
    manga::write_samples(&folder);
    ebooks::write_samples(&folder);
    fonts::write_samples(&folder);
    models::write_samples(&folder);
    archives::write_samples(&folder);
    designs::write_samples(&folder);
    works::write_samples(&folder);
    fs::copy(format!("{FIXTURES}/clip.avi"), folder.join("clip.avi")).expect("放视频");
    let extra = std::env::var_os("MOMOBAKO_SAMPLE_DIR");
    for sample in extra
        .iter()
        .flat_map(|dir| fs::read_dir(dir).expect("样本文件夹"))
    {
        let sample = sample.expect("样本");
        fs::copy(sample.path(), folder.join(sample.file_name())).expect("放样本");
    }
    std::env::set_current_dir(&root).expect("服务目录落在临时目录");
    let services = NativeServices::start().expect("启动服务");
    let repo_id = "mixed".to_string();
    services
        .tasks
        .run::<RepositoryCreate>(RepositoryMutationRequest {
            repo_id: Some(repo_id.clone()),
            name: "混放".into(),
            path: folder.to_string_lossy().into_owned(),
            backend_plugin_id: None,
            backend_config: None,
            skip_initial_sync: false,
        })
        .expect("建资源库");
    let library = Library {
        services,
        repo_id,
        sampled: extra.is_some(),
    };

    let listed = library.entries("");
    assert_eq!(listed["clip.avi"].asset_kind.as_deref(), Some("video"));

    pictures::check(&library);
    audio::check(&library);
    asmr::check(&library);
    anime::check(&library);
    film::check(&library);
    manga::check(&library);
    ebooks::check(&library);
    fonts::check(&library);
    models::check(&library);
    archives::check(&library);
    designs::check(&library);
    works::check(&library);

    drop(library);
    let _ = fs::remove_dir_all(root);
}
