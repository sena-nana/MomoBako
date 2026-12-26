//! 游戏、软件和项目那一页的对照场景：有截图的游戏、几个版本的安装包、写了说明的代码项目，和看不了里面的一件。
//!
//! 画面是平涂的颜色，文字照画板写。

use std::sync::Arc;

use serde_json::{Value, json};

use super::super::files::FileRow;
use super::super::group_list::{GroupMessage, group_message};
use super::super::image_view::{ImageViewMessage, image_message};
use super::super::launch_page::{LaunchEffect, LaunchMessage, launch_message};
use super::super::{PreviewPixels, ShellMessage, ShellViewModel, rgba_png_data_url};
use super::player_scenes::preview_scene_among;
use crate::backend::app::repository::WorkFile;
use crate::backend::services::mutsuki_host::{
    WorkCommit, WorkDocument, WorkInfo, WorkLanguage, WorkLaunch, WorkPlace, WorkSkipped, WorkText,
};
use crate::backend::services::repository::{
    AssetGroup, AssetGroupMember, AssetGroupMembers, WorkFolder,
};
use crate::editors::Editor;

pub(in crate::shell) const GAME: &str = "夜航灯塔/NightKeeper.exe";
pub(in crate::shell) const SETUP: &str = "TideClock-3.2.1-win64.exe";
pub(in crate::shell) const PROJECT: &str = "tide-clock/Cargo.toml";

const README: &str = "# 潮汐时钟\n\n一只放在桌面角落里的潮汐时钟。它按你所在的海湾算出今天的涨落，\
    用一条慢慢移动的曲线告诉你**现在的水位**，不联网也能用。\n\n![](docs/shot.png)\n\n\
    ## 先跑起来\n\n需要 Rust 1.85 以上和 pnpm，完整步骤见[贡献指南](docs/guide.md)。\n\n\
    ```sh\npnpm install\npnpm tauri dev\n```\n\n## 换一个海湾\n\n- 在设置里选离你最近的验潮站\n\
    - 或者把潮汐表放进 `tables/`\n";

const MANUAL: &str = "==============\n\n你是岛上最后一个守灯人。白天修补灯塔，夜里把迷路的船引回来。\
    每一次点灯都要用油，油不够的时候，得自己决定先照亮哪一边。\n\n\
    方向键走动，空格点灯。睡觉时自动存档。\n\n手柄也能用，在设置里换键位。\n";

pub(super) fn models() -> Vec<(&'static str, ShellViewModel)> {
    let shot = || launch_message(LaunchMessage::Stage("夜航灯塔/shots/2.png".into()));
    vec![
        ("live-game", game(Vec::new())),
        (
            "live-game-full",
            game(vec![image_message(ImageViewMessage::EnterFull), shot()]),
        ),
        (
            "live-game-text",
            game(vec![launch_message(LaunchMessage::Whole)]),
        ),
        ("live-software", software()),
        ("live-project", project()),
        ("live-game-broken", broken()),
    ]
}

/// 打开一件文件夹素材。
fn whole(path: &str, files: usize, bytes: i64, metadata: &[(&str, Value)]) -> ShellViewModel {
    let mut model = preview_scene_among(path, bytes, metadata, Vec::new());
    let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
    let of = |row: &mut FileRow| {
        row.work_folder = Some(WorkFolder {
            path: folder.into(),
            file_count: files,
        });
    };
    let mut rows = model.files.rows.iter_mut();
    of(rows.find(|row| row.path == path).expect("列表里有这一件"));
    model
}

pub(in crate::shell) fn game(messages: Vec<ShellMessage>) -> ShellViewModel {
    let metadata = [
        ("libraryKind", json!("game")),
        ("title", json!("夜航灯塔")),
        ("developer", json!("檐角工房")),
        ("publisher", json!("北岸发行")),
        ("version", json!("1.2.0")),
        ("platform", json!("Windows")),
        ("architecture", json!("64 位")),
        ("releaseDate", json!("2025-11")),
        ("language", json!("zh-CN")),
        ("playStatus", json!("在玩")),
        ("launchCount", json!(14)),
        ("lastLaunchedAt", json!("2026-10-07T21:40:00Z")),
        ("rating", json!(4)),
    ];
    let mut model = whole(GAME, 2318, 1_503_238_553, &metadata);
    answer_launch(&mut model, false);
    for message in messages {
        model.reduce(message);
        answer_launch(&mut model, false);
    }
    // 离屏没有宿主纹理，直接画像素。
    model.inspect.preview_token = None;
    model
}

fn broken() -> ShellViewModel {
    let metadata = [("libraryKind", json!("game")), ("title", json!("夜航灯塔"))];
    let mut model = whole(GAME, 2318, 1_503_238_553, &metadata);
    answer_launch(&mut model, true);
    model
}

pub(in crate::shell) fn software() -> ShellViewModel {
    let metadata = [
        ("libraryKind", json!("software")),
        ("title", json!("潮汐时钟")),
        ("vendor", json!("潮间工作室")),
        ("version", json!("3.2.1")),
        (
            "summary",
            json!("放在桌面角落里的潮汐时钟，告诉你现在的水位。"),
        ),
        ("platform", json!("Windows")),
        ("architecture", json!("64 位")),
        ("installerType", json!("NSIS 安装包")),
        ("rating", json!(5)),
    ];
    let mut model = preview_scene_among(SETUP, 90_177_536, &metadata, Vec::new());
    let member = |path: &str, title: &str, note: &[(&str, &str)], mib: u64, day: &str| {
        let note = note.iter();
        AssetGroupMember {
            asset_id: path.into(),
            path: path.into(),
            title: title.into(),
            size_bytes: mib * 1024 * 1024,
            modified_at: format!("2026-{day}T09:00:00Z"),
            note: note
                .map(|(key, value)| ((*key).into(), json!(value)))
                .collect(),
            extension: path.rsplit('.').next().unwrap_or_default().into(),
            is_virtual: false,
            thumbnail_path: None,
            number: None,
            unit: None,
            duration_ms: None,
            progress: None,
        }
    };
    let windows = [
        ("platform", "Windows"),
        ("architecture", "64 位"),
        ("installerType", "NSIS 安装包"),
    ];
    let old = |comment| {
        let [platform, architecture, installer] = windows;
        [platform, architecture, installer, ("comment", comment)]
    };
    let mac = [
        ("platform", "macOS"),
        ("architecture", "苹果芯片和英特尔通用"),
        ("installerType", "DMG"),
    ];
    let members = vec![
        member(
            "TideClock-2.9.4.exe",
            "2.9.4",
            &old("能在旧电脑上跑"),
            77,
            "01-12",
        ),
        member("TideClock-3.0.0.exe", "3.0.0", &old(""), 81, "04-02"),
        member(SETUP, "3.2.1", &windows, 86, "07-03"),
        member("TideClock-3.2.1.dmg", "3.2.1", &mac, 94, "07-03"),
    ];
    let group = AssetGroup {
        key: "潮汐时钟".into(),
        label: "版本".into(),
        title: "潮汐时钟".into(),
        count: members.len(),
        position: 3,
        noun: Some("个版本".into()),
        subtitle: None,
        unit: None,
        missing: Vec::new(),
    };
    let mut requests = model.group_list.take_requests();
    let (seq, target) = requests.pop().expect("打开预览就读成员");
    model.reduce(group_message(GroupMessage::Loaded {
        seq,
        target,
        result: Ok(Some(AssetGroupMembers { group, members })),
    }));
    answer_launch(&mut model, false);
    model
}

pub(in crate::shell) fn project() -> ShellViewModel {
    let metadata = [
        ("libraryKind", json!("project")),
        ("title", json!("tide-clock")),
        ("packageManager", json!("Cargo 和 pnpm")),
        ("license", json!("MIT")),
        ("rating", json!(4)),
    ];
    let mut model = whole(PROJECT, 11_214, 1_242_000_000, &metadata);
    answer_launch(&mut model, false);
    model
}

/// 替后台任务看里面有什么、解图、读说明，一直到没有新的请求。`broken` 时说看不了。
pub(in crate::shell) fn answer_launch(model: &mut ShellViewModel, broken: bool) {
    loop {
        let effects = model.launch.take_effects();
        if effects.is_empty() {
            return;
        }
        for effect in effects {
            model.reduce(launch_message(answer(effect, broken)));
        }
    }
}

fn answer(effect: LaunchEffect, broken: bool) -> LaunchMessage {
    match effect {
        LaunchEffect::Open { ask, path, .. } => LaunchMessage::Opened {
            ask,
            result: match broken {
                true => Err("文件夹没有权限读".into()),
                false => Ok(Arc::new(work(&path))),
            },
            path,
            editors: vec![editor("vscode", "VS Code"), editor("zed", "Zed")],
        },
        LaunchEffect::Picture {
            ask, path, edge, ..
        } => {
            let pixels = picture(&path);
            match edge {
                None => LaunchMessage::StageRead {
                    ask,
                    path,
                    result: Ok(pixels),
                },
                Some(_) => LaunchMessage::PictureRead {
                    ask,
                    path,
                    result: rgba_png_data_url(pixels.width, pixels.height, &pixels.rgba)
                        .map(|url| (url, (pixels.width, pixels.height)))
                        .ok_or_else(|| "编不成".into()),
                },
            }
        }
        LaunchEffect::Text { ask, path, .. } => {
            let text = if path.ends_with(".md") {
                README
            } else {
                MANUAL
            };
            LaunchMessage::TextRead {
                ask,
                result: Ok(text.into()),
            }
        }
        LaunchEffect::Checksum { ask, .. } => LaunchMessage::ChecksumRead {
            ask,
            result: Ok(format!("9c417be0{}55d2", "0".repeat(52))),
        },
        LaunchEffect::Record { repo_id, path } => LaunchMessage::Recorded {
            repo_id,
            path,
            result: Ok(()),
        },
    }
}

fn editor(id: &str, name: &str) -> Editor {
    Editor {
        id: id.into(),
        name: name.into(),
        program: format!("/usr/bin/{id}"),
        arguments: Vec::new(),
    }
}

fn document(title: &str, path: &str, count: Option<usize>) -> WorkDocument {
    WorkDocument {
        title: title.into(),
        path: path.into(),
        count,
    }
}

/// 插件会交出来的内容。
fn work(path: &str) -> WorkFile {
    let folder = path.rsplit_once('/').map(|(folder, _)| folder.to_string());
    let info = match path {
        GAME => WorkInfo {
            pictures: (1..=7)
                .map(|at| format!("夜航灯塔/shots/{at}.png"))
                .collect(),
            readme: Some(WorkText {
                path: "夜航灯塔/说明.txt".into(),
                format: "text".into(),
            }),
            documents: vec![
                document("设定集.pdf", "夜航灯塔/设定集.pdf", None),
                document("原声带", "夜航灯塔/原声带", Some(18)),
                document(
                    "1.1 到 1.2 的补丁.zip",
                    "夜航灯塔/1.1 到 1.2 的补丁.zip",
                    None,
                ),
            ],
            launch: vec![
                WorkLaunch {
                    path: GAME.into(),
                    label: "NightKeeper.exe".into(),
                },
                WorkLaunch {
                    path: "夜航灯塔/Config.exe".into(),
                    label: "Config.exe".into(),
                },
            ],
            save: Some(WorkPlace {
                path: "/nowhere/NightKeeper".into(),
                label: "文档 / NightKeeper".into(),
            }),
            ..WorkInfo::default()
        },
        PROJECT => WorkInfo {
            readme: Some(WorkText {
                path: "tide-clock/README.md".into(),
                format: "markdown".into(),
            }),
            documents: vec![
                document("README.md", "tide-clock/README.md", None),
                document("CHANGELOG.md", "tide-clock/CHANGELOG.md", None),
                document("docs", "tide-clock/docs", Some(6)),
            ],
            languages: [
                ("Rust", 71.0, "#DEA584"),
                ("TypeScript", 22.0, "#3178C6"),
                ("其他", 7.0, ""),
            ]
            .map(|(name, percent, color)| WorkLanguage {
                name: name.into(),
                percent,
                color: color.into(),
            })
            .into(),
            commit: Some(WorkCommit {
                message: "潮位曲线改成平滑的".into(),
                branch: "main".into(),
                at: "2026-10-05T09:00:00Z".into(),
            }),
            skipped: Some(WorkSkipped {
                names: vec!["target".into(), "node_modules".into()],
                bytes: 1_932_600_000,
                files: 41_000,
                // node_modules 不收进库，只有 target 算在总数里。
                listed_bytes: Some(1_232_600_000),
                listed_files: Some(11_000),
            }),
            ..WorkInfo::default()
        },
        _ => WorkInfo {
            launch: vec![WorkLaunch {
                path: path.into(),
                label: path.into(),
            }],
            signer: Some("潮间工作室".into()),
            requirement: Some("Windows 10 以上".into()),
            ..WorkInfo::default()
        },
    };
    WorkFile { folder, info }
}

/// 一张夜景：天、海和一道光。
fn picture(path: &str) -> PreviewPixels {
    let tone = path
        .bytes()
        .fold(0u32, |sum, byte| sum * 7 % 61 + u32::from(byte))
        % 40;
    let (width, height) = (960, 540);
    let color = |x: u32, y: u32| {
        let light = x > 300 && (x as i32 - 300) / 3 > (y as i32 - 200).abs();
        match (light, y > 360) {
            (true, _) => [0xe8, 0xc9, 0x7a, 0xff],
            (_, true) => [0x14, 0x22 + tone as u8, 0x3a, 0xff],
            _ => [0x1d, 0x30, 0x52 + tone as u8, 0xff],
        }
    };
    let points = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
    PreviewPixels {
        natural: None,
        width,
        height,
        rgba: points.flat_map(|(x, y)| color(x, y)).collect(),
    }
}
