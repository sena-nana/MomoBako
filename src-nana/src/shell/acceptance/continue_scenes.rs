//! 「继续」页的对照场景：四条未完成的内容、只剩一类、空的、读取中、读取失败和右键菜单。
//!
//! 条目直接放进列表状态，时间按固定的「现在」算，截图不随真实日期变。第一条用测试夹具里的图当封面，
//! 其余没有封面，方块里写扩展名。

use crate::backend::services::repository::{AssetProgress, ContinueEntry, FileBrowserEntry};

use super::super::continue_list::{ContinueFilter, ContinueMessage};
use super::super::files::local_time::parse_epoch_seconds;
use super::super::playback_progress::IN_PROGRESS;
use super::super::sidebar::SidebarMessage;
use super::super::{ShellMessage, ShellViewModel, ShortcutId};
use super::base_scene::{Base, dir, file};

/// 场景里的「现在」。
const NOW: &str = "2026-12-23T22:00:00Z";

/// 本面板的离屏对照场景。
pub(super) fn models() -> Vec<(&'static str, ShellViewModel)> {
    vec![
        ("continue-list", list_scene()),
        ("continue-books-empty", empty_filter_scene()),
        ("continue-empty", page(Vec::new())),
        ("continue-loading", loading_scene()),
        ("continue-failed", failed_scene()),
        ("continue-menu", menu_scene()),
    ]
}

/// 全部分段：一集剧、一轨音频、一本书和一部电影。
fn list_scene() -> ShellViewModel {
    page(entries())
}

/// 换到「书」分段，一本也没有。
fn empty_filter_scene() -> ShellViewModel {
    let mut items = entries();
    items.retain(|item| item.entry.extension.as_deref() != Some("epub"));
    let mut model = page(items);
    send(&mut model, ContinueMessage::SetFilter(ContinueFilter::Book));
    model
}

/// 第一次读取还没回来。
fn loading_scene() -> ShellViewModel {
    let mut model = page(Vec::new());
    send(&mut model, ContinueMessage::Reload);
    model
}

/// 读取失败，还没有旧内容。
fn failed_scene() -> ShellViewModel {
    let mut model = loading_scene();
    let generation = model.continues.generation();
    send(
        &mut model,
        ContinueMessage::Loaded {
            generation,
            result: Err("资源库索引打不开".into()),
        },
    );
    model
}

/// 第二行开着右键菜单。
fn menu_scene() -> ShellViewModel {
    let mut model = list_scene();
    send(
        &mut model,
        ContinueMessage::OpenMenu {
            asset_id: "音声-RJ000000-02 雨夜.flac".into(),
            x: 640.0,
            y: 262.0,
        },
    );
    model
}

/// 点侧栏的「继续」进来，列表已经读好。
fn page(items: Vec<ContinueEntry>) -> ShellViewModel {
    let mut model = Base {
        entries: vec![dir("影片"), dir("音声"), dir("书")],
        ..Base::default()
    }
    .model();
    model.reduce(ShellMessage::Sidebar(SidebarMessage::SelectShortcut(
        ShortcutId::Continue,
    )));
    let generation = model.continues.generation();
    model.continues.fix_now(parse_epoch_seconds(NOW));
    send(
        &mut model,
        ContinueMessage::Loaded {
            generation,
            result: Ok(items),
        },
    );
    model.continues.take_effects();
    model
}

fn send(model: &mut ShellViewModel, message: ContinueMessage) {
    model.reduce(ShellMessage::Continue(message));
}

/// 四条未完成的内容，最后打开的在前。
pub(in crate::shell) fn entries() -> Vec<ContinueEntry> {
    let cover = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/cover.png");
    let mut episode = media(
        "影片/海岸线/S01E03.mkv",
        "海岸线 第 3 集",
        (18 * 60 + 20, 44 * 60 + 5),
        "2026-12-23T21:14:00Z",
    );
    episode.entry.thumbnail_path = Some(cover.into());
    let mut book = item(
        "书/植物志.epub",
        "植物志",
        progress(35.0, "2026-12-20T10:00:00Z"),
    );
    book.progress.position_label = Some("第 6 章".into());
    vec![
        episode,
        media(
            "音声/RJ000000/02 雨夜.flac",
            "雨夜书店",
            (31 * 60 + 2, 52 * 60 + 40),
            "2026-12-22T23:50:00Z",
        ),
        book,
        media(
            "影片/城市漫游.mp4",
            "",
            (4_328, 5_400),
            "2026-12-17T20:00:00Z",
        ),
    ]
}

/// 一段音视频，`seconds` 是放到第几秒和总长。
fn media(path: &str, title: &str, seconds: (u64, u64), opened: &str) -> ContinueEntry {
    let percent = (seconds.0 as f64 / seconds.1 as f64 * 100.0).round();
    item(
        path,
        title,
        AssetProgress {
            position_ms: Some(seconds.0 * 1000),
            duration_ms: Some(seconds.1 * 1000),
            ..progress(percent, opened)
        },
    )
}

/// `title` 为空时没有标题，页面写去掉扩展名的文件名。
fn item(path: &str, title: &str, progress: AssetProgress) -> ContinueEntry {
    let mut entry: FileBrowserEntry = file(path, 1024);
    if !title.is_empty() {
        entry.metadata.insert("title".into(), title.into());
    }
    ContinueEntry { entry, progress }
}

fn progress(percent: f64, opened: &str) -> AssetProgress {
    AssetProgress {
        status: IN_PROGRESS.into(),
        percent,
        position_ms: None,
        duration_ms: None,
        position_label: None,
        last_opened_at: opened.into(),
    }
}
