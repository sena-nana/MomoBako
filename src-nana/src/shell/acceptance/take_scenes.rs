//! 取用的验收场景：选了三项的详情（一段视频、两张图）、正在导出、导完有没成的、备文件、换软件打开，
//! 还有右键和整库的导出对话框。
//!
//! 状态都由真实消息归约出来，不碰磁盘和系统；软件的名字是编的。

use std::collections::BTreeMap;

use serde_json::json;

use super::super::files::{DisplayMode, FilesMessage};
use super::super::input::HeldModifiers;
use super::super::take::{ExportMessage, OpenMessage, TakeEffect, TakeMessage, task_id};
use super::super::{ShellMessage, ShellViewModel};
use super::Scene;
use super::base_scene::{Base, NOW, settle, tagged_file};
use super::files_scenes::note_selection;
use super::source_scenes::netease;
use crate::backend::services::mutsuki_runner::PROTOCOL_ENTRY_TAKE;
use crate::backend::services::repository::{
    FileBrowserEntry, TakeFailure, TakeResponse, TakenFile, TaskProgressSnapshot,
};
use crate::open_with::{AppEntry, SYSTEM_DEFAULT};
use crate::settings::{ExportChoices, UsualApp};

const VIDEO: &str = "晨雾山谷.mp4";
const PLANT: &str = "植物速写.png";
const PERSON: &str = "人物参考 04.png";
const PLACE: &str = "C:\\Users\\林屿\\桌面\\交付";

pub(super) const SCENES: &[Scene] = &[
    ("live-take", chosen_scene),
    ("take-exporting", exporting_scene),
    ("take-exported", exported_scene),
    ("take-preparing", preparing_scene),
    ("live-open-with", open_with_scene),
    ("export-dialog", dialog_scene),
    ("export-library", library_scene),
];

fn send(model: &mut ShellViewModel, message: TakeMessage) {
    model.reduce(ShellMessage::Take(message));
}

fn export(model: &mut ShellViewModel, message: ExportMessage) {
    send(model, TakeMessage::Export(message));
}

fn entry(path: &str, bytes: i64, kind: &str, size: (u32, u32)) -> FileBrowserEntry {
    let mut metadata = BTreeMap::from([
        ("width".to_string(), json!(size.0)),
        ("height".to_string(), json!(size.1)),
    ]);
    if kind == "video" {
        metadata.insert("durationMs".into(), json!(12_000));
    }
    let mut entry = tagged_file(path, bytes, &[], metadata);
    entry.asset_kind = Some(kind.into());
    entry
}

/// 几张图和一段视频，PNG 平时用 Photoshop，上次导出成 JPEG 放在桌面上。
fn shelf() -> ShellViewModel {
    let mut base = Base::default();
    base.mode = DisplayMode::Masonry;
    base.entries = vec![
        entry("夏日主视觉.png", 3_100_000, "image", (1550, 2000)),
        entry(VIDEO, 2_000_000, "video", (1920, 1580)),
        entry(PLANT, 1_300_000, "image", (1440, 2000)),
        entry(PERSON, 2_300_000, "image", (1600, 2000)),
        entry("雨夜街道.png", 1_900_000, "image", (1850, 2000)),
    ];
    let mut model = base.model();
    model.settings.open_with.insert(
        "png".into(),
        UsualApp {
            id: "photoshop".into(),
            name: "Photoshop".into(),
        },
    );
    model.settings.export = ExportChoices {
        format: Some("jpeg".into()),
        max_edge: Some(2000),
        place: Some(PLACE.into()),
        ..ExportChoices::default()
    };
    model
}

fn select(model: &mut ShellViewModel, path: &str, command: bool) {
    model.input.modifiers = HeldModifiers {
        shift: false,
        command,
    };
    model.reduce(ShellMessage::Files(FilesMessage::ActivateRow(path.into())));
    model.files.take_effects();
    model.input.modifiers = HeldModifiers::default();
}

fn chosen_scene() -> ShellViewModel {
    let mut model = shelf();
    select(&mut model, VIDEO, false);
    select(&mut model, PLANT, true);
    select(&mut model, PERSON, true);
    note_selection(&mut model, PERSON);
    settle(&mut model);
    model
}

/// 后端报的进度。
fn report(
    model: &mut ShellViewModel,
    ticket: u64,
    phase: &str,
    label: &str,
    current: u64,
    total: u64,
) {
    model.reduce(ShellMessage::TaskProgressLoaded(vec![
        TaskProgressSnapshot {
            task_id: task_id(ticket),
            protocol_id: PROTOCOL_ENTRY_TAKE.into(),
            status: "running".into(),
            phase: Some(phase.into()),
            label: Some(label.into()),
            current: Some(current),
            total: Some(total),
            percent: (total > 1).then(|| current as f32 / total as f32 * 100.0),
            error: None,
            updated_at: NOW.into(),
        },
    ]));
    settle(model);
}

/// 宿主收下的那一次备文件或导出的编号。
fn ticket(model: &mut ShellViewModel) -> u64 {
    let effects = model.take.take_effects();
    let ticket = effects.iter().find_map(|effect| match effect {
        TakeEffect::Prepare { ticket, .. } | TakeEffect::Export { ticket, .. } => Some(*ticket),
        _ => None,
    });
    ticket.unwrap_or_else(|| {
        eprintln!("Nana 取用场景没有排下请求");
        0
    })
}

fn exporting_scene() -> ShellViewModel {
    let mut model = chosen_scene();
    export(&mut model, ExportMessage::Run);
    let ticket = ticket(&mut model);
    report(&mut model, ticket, "export", PLANT, 1, 3);
    model
}

fn exported_scene() -> ShellViewModel {
    let mut model = chosen_scene();
    export(&mut model, ExportMessage::Run);
    let ticket = ticket(&mut model);
    let taken = |name: &str, path: &str| TakenFile {
        source: name.into(),
        path: format!("{PLACE}\\{path}"),
        ..TakenFile::default()
    };
    let result = Ok(TakeResponse {
        output: Some(PLACE.into()),
        files: vec![taken(VIDEO, VIDEO), taken(PLANT, "植物速写.jpg")],
        failed: vec![TakeFailure {
            path: PERSON.into(),
            reason: "图片打不开，文件可能坏了".into(),
        }],
        bytes: 2_600_000,
        picture: None,
    });
    export(&mut model, ExportMessage::Finished { ticket, result });
    settle(&mut model);
    model
}

/// 复制一首在线的歌：先从来源下载下来。
fn preparing_scene() -> ShellViewModel {
    let mut model = netease(true, false, Vec::new());
    let path = model.files.rows.first().map(|row| row.path.clone());
    let path = path.unwrap_or_default();
    select(&mut model, &path, false);
    note_selection(&mut model, &path);
    send(&mut model, TakeMessage::Copy);
    let ticket = ticket(&mut model);
    report(&mut model, ticket, "stage", &path, 0, 1);
    model
}

fn open_with_scene() -> ShellViewModel {
    let mut model = shelf();
    select(&mut model, PERSON, false);
    note_selection(&mut model, PERSON);
    send(&mut model, TakeMessage::OpenWith(OpenMessage::Toggle(true)));
    model.take.take_effects();
    let app = |id: &str, name: &str, system| AppEntry {
        id: id.into(),
        name: name.into(),
        system,
    };
    let listed = OpenMessage::Listed {
        extension: "png".into(),
        result: Ok(vec![
            app(SYSTEM_DEFAULT, "画图", true),
            app("photoshop", "Photoshop", false),
            app("krita", "Krita", false),
        ]),
    };
    send(&mut model, TakeMessage::OpenWith(listed));
    settle(&mut model);
    model
}

/// 单独选一张图，从右键打开导出。
fn dialog_scene() -> ShellViewModel {
    let mut model = shelf();
    select(&mut model, PERSON, false);
    note_selection(&mut model, PERSON);
    export(&mut model, ExportMessage::OpenSelected);
    settle(&mut model);
    model
}

fn library_scene() -> ShellViewModel {
    let mut model = shelf();
    export(&mut model, ExportMessage::OpenLibrary);
    settle(&mut model);
    model
}
