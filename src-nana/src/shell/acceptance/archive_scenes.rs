//! 压缩包的对照场景：墙上的装箱单和缺卷的一套、打开的包、选中几个、看里面的一张图、要密码的包。
//!
//! 走产品的归约：双击打开，由 [`answer_archives`] 替后台列出夹具里的内容。

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::super::archive_page::{
    ArchiveEffect, ArchiveMessage, Asked, Secret, archive_message, query_for,
};
use super::super::files::{FileContext, FilesEffect, FilesMessage, SelectionMode};
use super::super::inspect::prepare_text;
use super::super::{InspectEffect, InspectMessage, ShellMessage, ShellViewModel};
use super::Scene;
use super::base_scene::{Base, NOW, browser, dir, file, settle, tagged_file};
use super::group_scenes::load_plugin_uis;
use super::player_scenes::preview_detail;
use crate::backend::services::repository::{
    ArchiveBrowseResponse, ArchiveLockState, AssetGroup, FileBrowserEntry, MetadataEntry,
};

pub(in crate::shell) const PACK: &str = "海雾素材包.zip";
pub(in crate::shell) const SHORE: &str = "海雾素材包.zip//岸线.zip";
pub(in crate::shell) const LOCKED: &str = "旧相机样片.7z";
/// 有密码、分成四卷都在的一套，打开的是第一卷。
pub(in crate::shell) const SPLIT: &str = "胶片扫描.7z.001";
const NOTE: &str = "海雾素材包 2.1\n\n贴图可以商用，署名就行。\n模型的单位是米，朝上的轴是 Y。\n字体只收了标题用到的字。\n";
/// 锁着的包用这个密码打开。
pub(in crate::shell) const PASSWORD: &str = "潮位";

pub(super) const SCENES: &[Scene] = &[
    ("archive-wall", || settled(wall())),
    ("archive-open", || settled(opened(PACK))),
    ("archive-pick", || {
        let mut model = opened(PACK);
        for name in ["封面.png", "灯塔.glb", "说明.txt"] {
            let path = format!("{PACK}//{name}");
            let ctx = FileContext::from_model(&model);
            model.files.activate_row(&ctx, &path, SelectionMode::Toggle);
        }
        settled(model)
    }),
    ("archive-entry", || {
        let mut model = opened(PACK);
        open(&mut model, &format!("{PACK}//说明.txt"));
        settled(model)
    }),
    ("archive-locked", || {
        let mut model = opened(SPLIT);
        for message in [
            ArchiveMessage::SetPassword(Secret("不对".into())),
            ArchiveMessage::Unlock,
        ] {
            model.reduce(archive_message(message));
        }
        answer_archives(&mut model);
        settled(model)
    }),
];

/// 排好版面、答好封面再交出去。
fn settled(mut model: ShellViewModel) -> ShellViewModel {
    settle(&mut model);
    model
}

/// 双击。
pub(in crate::shell) fn open(model: &mut ShellViewModel, path: &str) {
    model.reduce(ShellMessage::Files(FilesMessage::OpenRow(path.into())));
    answer_archives(model);
}

pub(in crate::shell) fn opened(path: &str) -> ShellViewModel {
    let mut model = wall();
    open(&mut model, path);
    model
}

/// 根目录里混着压缩包和别的素材。
pub(in crate::shell) fn wall() -> ShellViewModel {
    let mut model = Base {
        entries: home(),
        ..Base::default()
    }
    .model();
    load_plugin_uis(&mut model);
    model
}

/// 根目录里的东西。
fn home() -> Vec<FileBrowserEntry> {
    vec![
        file("夏日主视觉.png", 2_100_000),
        archive(
            PACK,
            197_132_288,
            &[
                ("archiveFormat", json!("ZIP")),
                ("entryCount", json!(46)),
                ("totalExpandedSize", json!(327_155_712)),
                (
                    "contents",
                    json!(["35 张图", "8 个模型", "1 款字体", "2 个别的"]),
                ),
                ("previewEntries", json!(["封面.png"])),
                ("rating", json!(4)),
            ],
        ),
        archive(
            "旧书标题字体.rar",
            31_457_280,
            &[
                ("archiveFormat", json!("RAR")),
                ("entryCount", json!(11)),
                ("totalExpandedSize", json!(88_080_384)),
                ("contents", json!(["9 款字体", "2 个别的"])),
                (
                    "packingNames",
                    json!(["字体", "授权说明.pdf", "安装方法.txt"]),
                ),
                ("packingDetails", json!(["9 个", "1.2 MB", "2 KB"])),
            ],
        ),
        volume("laoxiangji.7z", 1, 3, &[3], false),
        volume("laoxiangji.7z", 2, 3, &[3], false),
        volume("laoxiangji.7z", 4, 3, &[3], false),
        volume("胶片扫描.7z", 1, 4, &[], true),
        volume("胶片扫描.7z", 2, 4, &[], true),
        volume("胶片扫描.7z", 3, 4, &[], true),
        volume("胶片扫描.7z", 4, 4, &[], true),
        archive(
            LOCKED,
            2_469_606_195,
            &[("archiveFormat", json!("7z")), ("hasPassword", json!(true))],
        ),
        file("植物速写.png", 1_200_000),
    ]
}

fn archive(path: &str, size: i64, fields: &[(&str, Value)]) -> FileBrowserEntry {
    let fields = fields
        .iter()
        .map(|(key, value)| ((*key).to_string(), value.clone()))
        .collect::<BTreeMap<_, _>>();
    FileBrowserEntry {
        work_folder: None,
        asset_kind: Some("archive".into()),
        ..tagged_file(path, size, &["素材包"], fields)
    }
}

/// 一套分卷里的一卷，每卷 700 MB，最后一卷小一些。
fn volume(set: &str, number: i64, count: usize, missing: &[i64], locked: bool) -> FileBrowserEntry {
    let last = number == 4;
    let mut fields = vec![("splitSet", json!(set)), ("splitNumber", json!(number))];
    if locked {
        fields.extend([("archiveFormat", json!("7z")), ("hasPassword", json!(true))]);
    }
    FileBrowserEntry {
        work_folder: None,
        asset_group: Some(AssetGroup {
            noun: None,
            key: set.into(),
            label: "压缩包".into(),
            title: set.into(),
            subtitle: None,
            count,
            position: if last { count - 1 } else { number as usize - 1 },
            unit: Some("卷".into()),
            missing: missing.to_vec(),
        }),
        ..archive(
            &format!("{set}.{number:03}"),
            if last { 222_298_112 } else { 734_003_200 },
            &fields,
        )
    }
}

/// 外面的文件夹列好了。
pub(in crate::shell) fn home_listed() -> ShellMessage {
    ShellMessage::FileBrowserLoaded(Ok(browser(home())))
}

/// 替后台列目录、试密码。
pub(in crate::shell) fn answer_archives(model: &mut ShellViewModel) {
    let mut unlocked = false;
    loop {
        let mut messages = Vec::new();
        for effect in model.files.take_effects() {
            let (repo_id, path, append) = match effect {
                FilesEffect::Browse {
                    repo_id,
                    path,
                    append,
                    ..
                } => (repo_id, path, append),
                FilesEffect::LoadAsset { asset_id, .. } => {
                    messages.extend(detail(&asset_id));
                    continue;
                }
                _ => continue,
            };
            if path.contains("//") {
                let query = query_for(model, &path).to_string();
                let result = Ok(list(&path, &query, unlocked));
                let asked = Asked {
                    repo_id,
                    path,
                    query,
                    append,
                };
                messages.push(archive_message(ArchiveMessage::Listed { asked, result }));
            } else {
                messages.push(home_listed());
            }
        }
        for effect in model.archives.take_effects() {
            if let ArchiveEffect::Unlock {
                archive_path,
                password,
                ..
            } = effect
            {
                let right = password.0 == PASSWORD;
                unlocked |= right;
                let result = Ok((!right).then_some(ArchiveLockState {
                    wrong_password: true,
                    names_hidden: true,
                }));
                messages.push(archive_message(ArchiveMessage::Unlocked {
                    archive_path,
                    result,
                }));
            }
        }
        let reading = model.inspect.take_effects();
        for effect in reading {
            if let InspectEffect::LoadText {
                path,
                markdown,
                generation,
                ..
            } = effect
            {
                let result = Ok(prepare_text(NOTE.as_bytes()));
                messages.push(ShellMessage::Inspect(InspectMessage::BodyLoaded {
                    path,
                    markdown,
                    generation,
                    result,
                }));
            }
        }
        if messages.is_empty() {
            return;
        }
        for message in messages {
            model.reduce(message);
        }
    }
}

/// 根目录里这个素材的详情。
fn detail(asset_id: &str) -> Option<ShellMessage> {
    let entry = home()
        .into_iter()
        .find(|entry| entry.asset_id.as_deref() == Some(asset_id))?;
    let mut detail = preview_detail(&entry.path, entry.size_bytes.unwrap_or_default());
    detail.asset_kind = entry.asset_kind;
    detail.summary.tags = entry.tags;
    let fields = entry.metadata.into_iter();
    detail.metadata = fields
        .map(|(key, value)| MetadataEntry {
            key,
            value_type: "json".into(),
            value,
            version: 1,
            updated_at: NOW.into(),
        })
        .collect();
    Some(ShellMessage::AssetDetailLoaded(Ok(detail)))
}

fn list(path: &str, query: &str, unlocked: bool) -> ArchiveBrowseResponse {
    let (archive_path, _) = path.rsplit_once("//").expect("包里的路径");
    let locked =
        ([LOCKED, SPLIT].contains(&archive_path) && !unlocked).then_some(ArchiveLockState {
            wrong_password: false,
            names_hidden: true,
        });
    let folder = |name: &str, count: u64| {
        let mut entry = dir(&format!("{path}{name}"));
        entry.metadata.insert("fileCount".into(), json!(count));
        entry
    };
    let inside = |name: &str, size: i64| FileBrowserEntry {
        work_folder: None,
        asset_id: None,
        ..file(&format!("{path}{name}"), size)
    };
    let entries = match path.rsplit_once("//").expect("包里的路径") {
        _ if locked.is_some() => Vec::new(),
        (PACK, "") => vec![
            folder("贴图", 24),
            folder("模型", 6),
            folder("参考", 4),
            inside("封面.png", 2_400_000),
            inside("说明.txt", 182),
            inside("海雾标题.otf", 1_300_000),
            inside("灯塔.glb", 8_700_000),
            inside("杯子.glb", 8_000_000),
            inside("夜航.png", 2_400_000),
            FileBrowserEntry {
                work_folder: None,
                asset_kind: Some("archive".into()),
                ..inside("岸线.zip", 43_000)
            },
            inside("潮位图.png", 2_400_000),
        ],
        (SHORE, _) => vec![inside("岸线 01.svg", 14_000), inside("岸线 02.svg", 18_000)],
        _ => vec![inside("/砖墙.png", 900_000), inside("/沙地.png", 700_000)],
    };
    let entries = entries
        .into_iter()
        .filter(|entry| query.is_empty() || entry.kind == "file" && entry.name.contains(query))
        .collect();
    let mut snapshot = browser(entries);
    snapshot.current_path = path.into();
    ArchiveBrowseResponse {
        archive_path: archive_path.into(),
        locked,
        format: "ZIP".into(),
        file_count: 46,
        total_size: Some(327_155_712),
        snapshot,
    }
}

/// 现在列表上有哪些名字。
#[cfg(test)]
pub(in crate::shell) fn names(model: &ShellViewModel) -> Vec<&str> {
    let ctx = FileContext::from_model(model);
    let rows = model.files.listed_rows(&ctx);
    rows.into_iter().map(|row| row.name.as_str()).collect()
}
