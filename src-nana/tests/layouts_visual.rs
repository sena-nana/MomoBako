//! 段落、版面和瀑布流的截图：混着图片、音频、专辑、视频、压缩包的目录，浅深两种主题。
//!
//! 离屏环境没有缩略图纹理，图片画占位底色和图标。截图留在 `target/nana-live-visual/layout-*.png`；
//! 断言只查每种布局都把卡片画出来，而且互不重叠。

use std::path::PathBuf;

use momobako_nana::acceptance_document_at_width;
use momobako_nana::backend::services::repository::{FileBrowserSnapshot, SearchSort};
use momobako_nana::shell::{DisplayMode, FilesMessage, ShellMessage, ShellViewModel};
use nana_ui_devtools::agent::{AgentSession, RuntimeAgentSession, protocol::ThemeName};
use nana_ui_devtools::offscreen;
use serde_json::{Value, json};

#[test]
fn every_layout_shows_a_mixed_folder_without_overlap() {
    assert!(offscreen::pixels_available(), "读不到像素，不能当作通过");
    for (mode, theme, width) in [
        (DisplayMode::Masonry, ThemeName::Light, 1440),
        (DisplayMode::Timeline, ThemeName::Light, 1440),
        (DisplayMode::Modular, ThemeName::Light, 1440),
        (DisplayMode::Modular, ThemeName::Dark, 1440),
        (DisplayMode::Masonry, ThemeName::Light, 1200),
        (DisplayMode::Timeline, ThemeName::Dark, 960),
    ] {
        let document = acceptance_document_at_width(model(mode), width as f32).expect("文档");
        let mut session = RuntimeAgentSession::new(document, width, 900).expect("会话");
        session.set_theme(theme).expect("主题");
        session.flush().expect("排版");
        let name = format!("layout-{}-{theme:?}-{width}.png", mode.storage_value());
        session
            .screenshot_png(directory().join(name))
            .expect("截图");
        let cards = session
            .accessibility_dump()
            .into_iter()
            .filter(|node| {
                node.label
                    .as_deref()
                    .is_some_and(|label| label.starts_with("素材 "))
            })
            .map(|node| node.bounds)
            .filter(|bounds| bounds.width > 40.0 && bounds.height > 40.0)
            .collect::<Vec<_>>();
        assert!(cards.len() > 6, "{mode:?} 只画了 {} 张", cards.len());
        for (index, a) in cards.iter().enumerate() {
            for b in &cards[index + 1..] {
                let apart = a.x + a.width <= b.x + 0.5
                    || b.x + b.width <= a.x + 0.5
                    || a.y + a.height <= b.y + 0.5
                    || b.y + b.height <= a.y + 0.5;
                let same = (a.x - b.x).abs() < 3.0 && (a.y - b.y).abs() < 3.0;
                assert!(apart || same, "{mode:?} 卡片重叠：{a:?} {b:?}");
            }
        }
    }
}

fn directory() -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/nana-live-visual");
    std::fs::create_dir_all(&path).expect("截图目录");
    path
}

fn model(mode: DisplayMode) -> ShellViewModel {
    let mut model = ShellViewModel::default();
    model
        .workspace
        .present_repository(momobako_nana::shell::WorkspaceRepository {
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
    model.reduce(ShellMessage::Files(FilesMessage::SetDisplayMode(mode)));
    let entries = (0..60).map(entry).collect::<Vec<_>>();
    let sort = (mode == DisplayMode::Timeline).then(|| SearchSort {
        field: "metadata.addedToLibraryAt".into(),
        direction: "desc".into(),
    });
    let mut snapshot: FileBrowserSnapshot = serde_json::from_value(json!({
        "repoId": "repo", "rootPath": "D:/Libraries", "backendPluginId": "local",
        "backendKind": "filesystem", "cacheState": "ready", "currentPath": "",
        "totalEntries": 60, "loadedCount": 60, "hasMore": false, "entries": entries,
    }))
    .expect("目录快照");
    snapshot.sort = sort;
    model.reduce(ShellMessage::FileBrowserLoaded(Ok(snapshot)));
    model.reduce(ShellMessage::Files(FilesMessage::ActivateRow(
        "素材 02.flac".into(),
    )));
    model
}

/// 第 `index` 个素材：几种类型轮着来，收集时间从今天往前散到两个月以前。
fn entry(index: usize) -> Value {
    let (extension, kind, width, height) = [
        ("png", "image", 1200, 1600),
        ("mp4", "video", 1920, 1080),
        ("flac", "audio", 0, 0),
        ("jpg", "image", 1000, 1000),
        ("zip", "archive", 0, 0),
        ("webp", "image", 1600, 900),
        ("flac", "audio", 0, 0),
    ][index % 7];
    let days = [0, 0, 0, 0, 0, 0, 0, 0, 5, 5, 8, 8, 8, 8, 8, 8, 8, 8]
        .get(index)
        .copied()
        .unwrap_or(30 + index as u64 / 2);
    let added = days_ago(days);
    let mut metadata = json!({ "addedToLibraryAt": added });
    if width > 0 {
        metadata["width"] = json!(width);
        metadata["height"] = json!(height);
    }
    let album = extension == "flac" && index % 7 == 2;
    if extension == "flac" {
        metadata["durationMs"] = json!(180_000 + index * 1_000);
    }
    let group = album.then(|| {
        json!({ "key": format!("album-{}", index / 28), "label": "专辑",
            "title": format!("素材 专辑 {}", index / 28), "subtitle": "林屿",
            "count": 4, "position": index / 7 % 4 + 1 , "missing": []})
    });
    let name = format!("素材 {index:02}.{extension}");
    json!({
        "path": name, "name": name, "kind": "file", "extension": extension, "sizeBytes": 1000,
        "sizeLabel": "2.3 MB", "modifiedAt": added, "assetId": format!("a{index}"),
        "status": "ready", "thumbnailPath": null, "thumbnailCustom": false, "tags": [],
        "aliasPaths": [], "metadata": metadata, "isVirtual": false,
        "assetKind": kind, "assetGroup": group,
    })
}

/// 今天往前 `days` 天的时间戳。
fn days_ago(days: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("时钟")
        .as_secs();
    let day = (now / 86_400 - days) as i64 + 719_468;
    let era = day.div_euclid(146_097);
    let of_era = day - era * 146_097;
    let year = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let shifted = (5 * of_year + 2) / 153;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year + era * 400 + i64::from(month <= 2);
    format!(
        "{year}-{month:02}-{:02}T00:00:01Z",
        of_year - (153 * shifted + 2) / 5 + 1
    )
}
