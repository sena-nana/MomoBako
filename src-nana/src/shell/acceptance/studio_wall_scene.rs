//! 混排的一面墙：设计稿、游戏、软件、项目和图片、影视排在一起，看各自的角标和项目自己画的卡片。

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::super::ShellViewModel;
use super::super::files::DisplayMode;
use super::base_scene::{Base, settle, tagged_file};
use super::group_scenes::load_plugin_uis;
use crate::backend::services::repository::{AssetGroup, FileBrowserEntry, WorkFolder};

pub(super) fn models() -> Vec<(&'static str, ShellViewModel)> {
    let mut model = wall();
    settle(&mut model);
    vec![("live-studio-wall", model)]
}

/// 根目录里混着的东西。
pub(in crate::shell) fn wall() -> ShellViewModel {
    let mut entries = vec![
        item("植物速写.png", "image", (900, 1100), &[]),
        item(
            "包装展开图.ai",
            "design",
            (1200, 1200),
            &[("artboards", json!(6))],
        ),
        work(item(
            "灯塔守夜人/NightKeeper.exe",
            "game",
            (600, 800),
            &[
                ("title", json!("灯塔守夜人")),
                ("playStatus", json!("在玩")),
            ],
        )),
        work(item(
            "tide-clock/Cargo.toml",
            "project",
            (0, 0),
            &[
                ("title", json!("潮汐时钟")),
                (
                    "summary",
                    json!("桌面上的一只钟，指针跟着附近港口的潮水走。"),
                ),
                ("language", json!("Rust")),
                (
                    "languages",
                    json!([
                        { "name": "Rust", "percent": 71.0, "color": "#dea584" },
                        { "name": "TypeScript", "percent": 22.0, "color": "#3178c6" },
                        { "name": "CSS", "percent": 7.0, "color": "" },
                    ]),
                ),
            ],
        )),
        work(item(
            "没写说明/package.json",
            "project",
            (0, 0),
            &[("title", json!("没写说明"))],
        )),
        item(
            "取景框.exe",
            "software",
            (512, 512),
            &[("installerType", json!("便携版"))],
        ),
        item(
            "晨雾山谷.mp4",
            "video",
            (1920, 1080),
            &[("durationMs", json!(12_000))],
        ),
    ];
    for (at, name) in ["潮汐录音-1.0.exe", "潮汐录音-1.1.exe", "潮汐录音-2.0.exe"]
        .into_iter()
        .enumerate()
    {
        let mut one = item(name, "software", (512, 512), &[]);
        one.asset_group = Some(group("潮汐录音", "版本", "个版本", at + 1, 3));
        entries.push(one);
    }
    for at in 1..=2 {
        let name = format!("夏日主视觉 v{at}.psd");
        let mut one = item(&name, "design", (1000, 1200), &[]);
        one.asset_group = Some(group("夏日主视觉", "几稿", "稿", at, 2));
        entries.push(one);
    }
    let mut model = Base {
        entries,
        ..Base::default()
    }
    .model();
    load_plugin_uis(&mut model);
    model.files.display_mode = DisplayMode::Masonry;
    model
}

fn item(
    path: &str,
    kind: &str,
    (width, height): (u32, u32),
    metadata: &[(&str, Value)],
) -> FileBrowserEntry {
    let mut all: BTreeMap<String, Value> = metadata
        .iter()
        .map(|(key, value)| (key.to_string(), value.clone()))
        .collect();
    if width > 0 {
        all.insert("width".into(), json!(width));
        all.insert("height".into(), json!(height));
    }
    let mut entry = tagged_file(path, 24_000_000, &[], all);
    entry.asset_kind = Some(kind.into());
    entry
}

/// 整个文件夹当一件素材。
fn work(mut entry: FileBrowserEntry) -> FileBrowserEntry {
    let folder = entry.path.rsplit_once('/').map(|(folder, _)| folder);
    entry.work_folder = folder.map(|path| WorkFolder {
        path: path.into(),
        file_count: 214,
    });
    // 后端给的名字就是文件夹的。
    if let Some(folder) = &entry.work_folder {
        entry.name = folder.path.clone();
    }
    entry
}

fn group(title: &str, label: &str, noun: &str, position: usize, count: usize) -> AssetGroup {
    AssetGroup {
        noun: Some(noun.into()),
        key: title.into(),
        label: label.into(),
        title: title.into(),
        subtitle: None,
        count,
        position,
        unit: None,
        missing: Vec::new(),
    }
}
