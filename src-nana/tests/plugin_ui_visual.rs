//! 插件界面的验收：番剧、歌曲、图片放在同一个文件夹，番剧和歌曲由内置插件的模板画。
//!
//! 截图留在 `target/nana-live-visual/plugin-ui-*.png`；断言查模板的文字画出来了、在自己的卡片里，
//! 而且选中素材后详情里有插件的一块。

use std::path::{Path, PathBuf};

use momobako_nana::acceptance_document_at_width;
use momobako_nana::backend::services::repository::{
    FileBrowserSnapshot, PluginManifest, PluginUiBundle, PluginUiItem,
};
use momobako_nana::shell::{
    AdminMessage, DisplayMode, FilesMessage, PluginUis, ShellMessage, ShellViewModel,
    WorkspaceRepository,
};
use nana_ui_devtools::agent::{AgentSession, RuntimeAgentSession, protocol::ThemeName};
use nana_ui_devtools::offscreen;
use serde_json::{Map, Value, json};

#[test]
fn anime_songs_and_pictures_share_a_folder() {
    assert!(offscreen::pixels_available(), "读不到像素，不能当作通过");
    let uis = bundled(&["library-anime", "library-audio"]);
    for (mode, theme, width) in [
        (DisplayMode::Masonry, ThemeName::Light, 1440),
        (DisplayMode::Grid, ThemeName::Light, 1440),
        (DisplayMode::Modular, ThemeName::Dark, 1440),
        (DisplayMode::Timeline, ThemeName::Light, 1200),
    ] {
        for selected in ["第01话.mkv", "夜航.flac"] {
            let document = acceptance_document_at_width(model(mode, &uis, selected), width as f32)
                .expect("文档");
            let mut session = RuntimeAgentSession::new(document, width, 900).expect("会话");
            session.set_theme(theme).expect("主题");
            session.flush().expect("排版");
            let kind = if selected.ends_with("mkv") {
                "anime"
            } else {
                "audio"
            };
            let name = format!("plugin-ui-{}-{theme:?}-{kind}.png", mode.storage_value());
            session
                .screenshot_png(directory().join(name))
                .expect("截图");
            let labels = session
                .accessibility_dump()
                .into_iter()
                .filter_map(|node| node.label.map(|label| (label, node.bounds)))
                .collect::<Vec<_>>();
            for text in ["第 1 集", "第 2 集", "林屿", "3:05"] {
                let (_, bounds) = labels
                    .iter()
                    .find(|(label, _)| label == text)
                    .unwrap_or_else(|| panic!("{mode:?} 没画出 {text}：{labels:?}"));
                assert!(bounds.width > 0.0 && bounds.height > 0.0, "{mode:?} {text}");
            }
            let panel = if kind == "anime" {
                "番剧信息"
            } else {
                "音频信息"
            };
            assert!(
                labels.iter().any(|(label, _)| label == panel),
                "{mode:?} 详情里没有{panel}"
            );
        }
    }
}

/// 从源码目录拼出内置插件的界面，和装好的包内容一样。
fn bundled(names: &[&str]) -> PluginUis {
    let mut plugins = Vec::new();
    let mut bundles = Vec::new();
    for name in names {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../External/Plugins")
            .join(name);
        let read = |path: &str| std::fs::read_to_string(root.join(path)).expect(path);
        let mut raw = json!({ "status": "ready" });
        let own: Map<String, Value> = serde_json::from_str(&read("manifest.json")).expect("清单");
        raw.as_object_mut().expect("对象").extend(own);
        let manifest: PluginManifest = serde_json::from_value(raw).expect("清单");
        let items: Vec<PluginUiItem> =
            serde_json::from_value(manifest.contributes["ui"]["items"].clone()).expect("界面声明");
        bundles.push(PluginUiBundle {
            plugin_id: manifest.plugin_id.clone(),
            plugin_name: manifest.name.clone(),
            official: true,
            templates: items
                .iter()
                .map(|item| (item.entry.clone(), read(&item.entry)))
                .collect(),
            items,
            ..PluginUiBundle::default()
        });
        plugins.push(manifest);
    }
    PluginUis::load(&bundles, &plugins, &PluginUis::default())
}

fn directory() -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/nana-live-visual");
    std::fs::create_dir_all(&path).expect("截图目录");
    path
}

fn model(mode: DisplayMode, uis: &PluginUis, selected: &str) -> ShellViewModel {
    let mut model = ShellViewModel::default();
    model.workspace.present_repository(WorkspaceRepository {
        synced: false,
        repo_id: "repo".into(),
        name: "我的资源库".into(),
        path: "D:/Libraries".into(),
        status: "ready".into(),
        backend_plugin_id: "local".into(),
        capabilities: vec!["write".into()],
        cache_required: false,
        cache_status: String::new(),
        cache_path: None,
        login_expired: false,
        library: None,
        logged_out: false,
    });
    model.reduce(ShellMessage::Admin(AdminMessage::PluginUisLoaded {
        request: 0,
        result: Ok(uis.clone()),
    }));
    model.reduce(ShellMessage::Files(FilesMessage::SetDisplayMode(mode)));
    let entries = entries();
    let count = entries.len();
    let snapshot: FileBrowserSnapshot = serde_json::from_value(json!({
        "repoId": "repo", "rootPath": "D:/Libraries", "backendPluginId": "local",
        "backendKind": "filesystem", "cacheState": "ready", "currentPath": "",
        "totalEntries": count, "loadedCount": count, "hasMore": false, "entries": entries,
    }))
    .expect("目录快照");
    model.reduce(ShellMessage::FileBrowserLoaded(Ok(snapshot)));
    model.reduce(ShellMessage::Files(FilesMessage::ActivateRow(
        selected.into(),
    )));
    model
}

/// 两集番剧、两首歌、一部没有集数的视频和三张图片。
fn entries() -> Vec<Value> {
    let anime = |number: u32, title: &str, progress: u32| {
        json!({ "title": "雾港列车", "episodeNumber": number, "episodeTitle": title,
            "fansubGroup": "晨光字幕组", "resolution": "1080p", "airDate": "2026-10-08",
            "listeningProgress": progress })
    };
    let song = |title: &str, millis: u32| {
        json!({ "title": title, "artist": "林屿", "album": "潮汐表", "trackNumber": 2,
            "durationMs": millis, "codec": "FLAC" })
    };
    [
        ("第01话.mkv", "anime", anime(1, "启程", 100)),
        ("第02话.mkv", "anime", anime(2, "雾中的站台", 40)),
        ("夜航.flac", "audio", song("夜航", 185_000)),
        ("灯塔.flac", "audio", song("灯塔", 242_000)),
        (
            "旅行记录.mp4",
            "video",
            json!({ "width": 1920, "height": 1080 }),
        ),
        (
            "海报.png",
            "image",
            json!({ "width": 1200, "height": 1600 }),
        ),
        (
            "草图.jpg",
            "image",
            json!({ "width": 1000, "height": 1000 }),
        ),
        (
            "壁纸.webp",
            "image",
            json!({ "width": 1600, "height": 900 }),
        ),
    ]
    .into_iter()
    .map(|(name, kind, metadata)| {
        json!({
            "path": name, "name": name, "kind": "file",
            "extension": name.rsplit('.').next(), "sizeBytes": 1000, "sizeLabel": "2.3 MB",
            "modifiedAt": "2026-12-01T08:00:00Z", "assetId": name, "status": "ready",
            "thumbnailPath": null, "thumbnailCustom": false, "tags": [], "aliasPaths": [],
            "metadata": metadata, "isVirtual": false, "assetKind": kind, "assetGroup": null,
        })
    })
    .collect()
}
