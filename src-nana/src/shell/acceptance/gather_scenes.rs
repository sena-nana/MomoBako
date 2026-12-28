//! 收集口的对照场景：照画板的「放在这里」、刚收进来和「库里有了」、盯着库外文件夹，和换别的排法时怎么写。

use serde_json::json;

use super::super::files::DisplayMode;
use super::super::files_view::DropTip;
use super::super::gather::{GatherMessage, gather_message, path_items};
use super::super::watch::{Editing, WatchMessage, watch_message};
use super::super::{ShellMessage, ShellViewModel};
use super::Scene;
use super::base_scene::{Base, browser, settle, tagged_file};
use crate::backend::services::repository::{
    DuplicateChoice, FileBrowserEntry, GatherDuplicate, GatherMethod, GatherRequest,
    GatherResponse, GatheredEntry, WatchRule,
};

const REPO: &str = "acceptance-repo";
const FOLDER: &str = "夏日企划";
const COVER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/cover.png");

/// 本面板的离屏对照场景。
pub(super) const SCENES: &[Scene] = &[
    ("gather-drop", drop_scene),
    ("gather-done", || done_scene(DisplayMode::Masonry)),
    ("gather-done-grid", || done_scene(DisplayMode::Grid)),
    ("gather-watch", || watch_scene(rule())),
    ("gather-watch-trouble", || {
        watch_scene(WatchRule {
            problem: Some("新图.png：磁盘满了".into()),
            ..rule()
        })
    }),
    ("gather-folder-tags", folder_tags_scene),
];

fn picture(name: &str, (width, height): (u32, u32)) -> FileBrowserEntry {
    let metadata = [("width", width), ("height", height)];
    let metadata = metadata.map(|(key, value)| (key.to_string(), json!(value)));
    let path = format!("{FOLDER}/{name}");
    let mut entry = tagged_file(&path, 2_400_000, &[], metadata.into());
    entry.asset_kind = Some("image".into());
    entry
}

/// 看着「夏日企划」。
fn folder(mode: DisplayMode) -> ShellViewModel {
    let names = [
        ("海边 01.png", (900, 1200)),
        ("海边 02.png", (1200, 900)),
        ("粘贴的图片.png", (1000, 1000)),
        ("灯塔.png", (900, 1300)),
        ("沙滩排球.png", (1600, 900)),
        ("冰箱贴.png", (800, 800)),
        ("浴衣.png", (900, 1400)),
        ("西瓜.png", (1200, 800)),
        ("烟花.png", (1000, 1250)),
        ("风铃.png", (700, 1000)),
    ];
    let mut model = Base::default().model();
    let mut snapshot = browser(names.map(|(name, size)| picture(name, size)).into());
    snapshot.current_path = FOLDER.into();
    model.reduce(ShellMessage::FileBrowserLoaded(Ok(snapshot)));
    model.files.current_path = FOLDER.into();
    model.files.display_mode = mode;
    settle(&mut model);
    model
}

/// 从浏览器拖着图停在列表上。
fn drop_scene() -> ShellViewModel {
    let mut model = folder(DisplayMode::Masonry);
    model.input.dragging_files = true;
    model.input.drop_tip = DropTip::over(&model, (330.0, 260.0), true);
    model
}

/// 从剪贴板收了四项，有一项库里有了。
fn done_scene(mode: DisplayMode) -> ShellViewModel {
    let mut model = folder(mode);
    let mut items = path_items((0..4).map(|index| format!("D:\\图\\{index}.png")));
    items[3]
        .metadata
        .insert("sourceUrl".into(), json!("https://example.com/a.png"));
    let request = GatherRequest {
        repo_id: REPO.into(),
        parent_path: Some(FOLDER.into()),
        method: GatherMethod::Paste,
        on_duplicate: DuplicateChoice::default(),
        items,
    };
    let came = ["海边 01.png", "海边 02.png", "粘贴的图片.png"];
    let collected = came.into_iter().enumerate().map(|(index, name)| {
        let path = format!("{FOLDER}/{name}");
        GatheredEntry {
            index,
            asset_id: Some(path.replace('/', "-")),
            path,
            is_folder: false,
        }
    });
    let response = GatherResponse {
        repo_id: REPO.into(),
        parent_path: FOLDER.into(),
        collected: collected.collect(),
        duplicates: vec![GatherDuplicate {
            index: 3,
            name: "帽子.png".into(),
            path: "角色与人物/帽子.png".into(),
            asset_id: Some("帽子".into()),
            thumbnail_path: Some(COVER.into()),
            is_folder: false,
            merged: true,
            unmerged: false,
            replaced: false,
        }],
        failed: Vec::new(),
        operation_id: Some("op".into()),
    };
    model.reduce(gather_message(GatherMessage::Settled {
        request,
        result: Ok(response),
    }));
    // 收完要重读目录，夹具里已经是收完的样子。
    settle(&mut model);
    model.files.loading = false;
    model
}

fn rule() -> WatchRule {
    WatchRule {
        rule_id: "watch".into(),
        repo_id: REPO.into(),
        parent_path: FOLDER.into(),
        source_path: "C:\\Users\\夏\\图片\\屏幕截图".into(),
        tags: vec!["截屏".into()],
        collected_today: 6,
        ..WatchRule::default()
    }
}

fn watch_scene(rule: WatchRule) -> ShellViewModel {
    let mut model = folder(DisplayMode::Masonry);
    model.watch.show(vec![rule], Vec::new());
    let editing = Editing::Source("watch".into());
    model.reduce(watch_message(WatchMessage::Edit(editing)));
    model
}

fn folder_tags_scene() -> ShellViewModel {
    let mut model = folder(DisplayMode::Grid);
    model
        .watch
        .show(Vec::new(), vec!["夏日".into(), "参考".into()]);
    model.reduce(watch_message(WatchMessage::Edit(Editing::FolderTags)));
    model
}
