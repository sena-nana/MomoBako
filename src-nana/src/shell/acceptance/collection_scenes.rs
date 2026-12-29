//! 合集和文件夹说明的对照场景：照画板的合集页、拖进合集、单件在哪几个合集里、拖着排先后、新建的合集和文件夹的说明。

use std::collections::BTreeMap;

use serde_json::json;

use super::super::collections::heading::HeadingMessage;
use super::super::collections::members::MembersMessage;
use super::super::collections::{
    CollectionEffect, CollectionMenu, CollectionMessage, Place, Shelf, collection_message,
};
use super::super::drag_look::DropLine;
use super::super::files::{DisplayMode, FileRow, FileSort, FilesMessage, SortField};
use super::super::input::{InputMessage, Spot};
use super::super::{ShellMessage, ShellViewModel};
use super::Scene;
use super::base_scene::{Base, REPO_ID, browser, settle, tagged_file, tree_node};
use super::search_scenes::answer_filter;
use crate::backend::services::repository::{
    AssetCollection, Collection, FileBrowserEntry, FolderInfo,
};

const FOLDER: &str = "夏日企划";
const COVER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/cover.png");

/// 本面板的离屏对照场景。
pub(super) const SCENES: &[Scene] = &[
    ("coll-page", || page("poster", 13)),
    ("coll-put", put_scene),
    ("coll-many", many_scene),
    ("coll-in", in_scene),
    ("coll-sort", sort_scene),
    ("coll-new", new_scene),
    ("coll-folder", folder_scene),
];

const PICTURES: [(&str, u32, u32); 13] = [
    ("夏日主视觉", 900, 1060),
    ("展览海报", 900, 1140),
    ("包装展开图", 900, 850),
    ("雨夜街道", 900, 1020),
    ("植物园导览", 900, 1100),
    ("封面草案", 900, 890),
    ("午夜航线", 900, 1060),
    ("红日片头", 900, 1100),
    ("几何纹样", 900, 980),
    ("山谷黄昏", 900, 800),
    ("夜航", 900, 810),
    ("夏祭 设定 01", 900, 1020),
    ("港口音乐节", 900, 1020),
];

fn picture((name, width, height): (&str, u32, u32)) -> FileBrowserEntry {
    let size = [("width", json!(width)), ("height", json!(height))];
    let size = size.map(|(key, value)| (key.to_string(), value));
    let path = format!("{FOLDER}/{name}.png");
    let mut entry = tagged_file(&path, 1_900_000, &["人物", "平涂"], size.into());
    entry.asset_kind = Some("image".into());
    entry.thumbnail_path = Some(COVER.into());
    entry
}

fn collection(id: &str, name: &str, parent: Option<&str>, count: usize) -> Collection {
    Collection {
        collection_id: id.into(),
        parent_id: parent.map(str::to_string),
        name: name.into(),
        count,
        manual_order: true,
        samples: vec![COVER.into(); 3],
        ..Collection::default()
    }
}

/// 侧栏和画板一样的资源库，看着「夏日企划」。`manual` 时那里按自己排的看。
fn library(manual: bool) -> ShellViewModel {
    let folders = [FOLDER, "音声", "想看的番"];
    let mut model = Base {
        tree: folders.map(|path| tree_node(path, Vec::new())).into(),
        mode: DisplayMode::Masonry,
        ..Base::default()
    }
    .model();
    let note = "留白多、标题压在下三分之一的都往这里放。";
    let shelf = Shelf {
        collections: vec![
            Collection {
                note: Some(note.into()),
                ..collection("poster", "海报灵感", None, 42)
            },
            collection("color", "配色", Some("poster"), 18),
            collection("type", "排版", Some("poster"), 11),
            collection("candidate", "投稿候选", None, 9),
        ],
        folders: BTreeMap::from([(
            FOLDER.to_string(),
            FolderInfo {
                manual_order: manual,
                ..FolderInfo::default()
            },
        )]),
    };
    model.collections.show(REPO_ID, shelf);
    let mut snapshot = browser(PICTURES.map(picture).into());
    snapshot.current_path = FOLDER.into();
    model.reduce(ShellMessage::FileBrowserLoaded(Ok(snapshot)));
    model.files.current_path = FOLDER.into();
    model.sidebar.current_directory = FOLDER.into();
    model.files.display_mode = DisplayMode::Masonry;
    send(&mut model, CollectionMessage::CloseMenu);
    settle(&mut model);
    model
}

fn send(model: &mut ShellViewModel, message: CollectionMessage) {
    model.reduce(collection_message(message));
}

/// 打开着一个合集。
fn page(id: &str, count: usize) -> ShellViewModel {
    let mut model = library(false);
    let rows = model.files.rows.iter().take(count).cloned();
    let rows = rows.collect::<Vec<FileRow>>();
    send(&mut model, CollectionMessage::Open(id.into()));
    answer_filter(&mut model, rows);
    settle(&mut model);
    model
}

fn path(name: &str) -> String {
    format!("{FOLDER}/{name}.png")
}

fn select(model: &mut ShellViewModel, names: &[&str]) {
    let paths = names.iter().map(|name| path(name)).collect::<Vec<_>>();
    let last = paths.last().cloned();
    model.files.set_drag_selection(paths, last.clone(), last);
    send(model, CollectionMessage::CloseMenu);
}

/// 答好选中的在哪几个合集里。
fn hold(model: &mut ShellViewModel, counts: &[(&str, usize)]) {
    let effects = model.collections.take_effects().into_iter();
    let asked = effects.filter_map(|effect| match effect {
        CollectionEffect::Held(_, seq) => Some(seq),
        _ => None,
    });
    let Some(seq) = asked.last() else {
        eprintln!("Nana 合集场景没有等到「在哪几个合集里」");
        return;
    };
    let found = counts.iter().map(|(id, count)| AssetCollection {
        collection_id: id.to_string(),
        count: *count,
    });
    let answer = MembersMessage::Held {
        repo_id: REPO_ID.into(),
        seq,
        result: Ok(found.collect()),
    };
    send(model, CollectionMessage::Members(answer));
}

const THREE: [&str; 3] = ["展览海报", "封面草案", "红日片头"];

fn many_scene() -> ShellViewModel {
    let mut model = library(false);
    select(&mut model, &THREE);
    hold(&mut model, &[("poster", 3), ("color", 1)]);
    settle(&mut model);
    model
}

/// 拖着三张停在侧栏的「投稿候选」上。
fn put_scene() -> ShellViewModel {
    let mut model = many_scene();
    let spot = Spot::Collection("candidate".into());
    drag(&mut model, THREE[0], (190.0, 612.0), spot);
    model
}

fn in_scene() -> ShellViewModel {
    let mut model = library(false);
    select(&mut model, &["红日片头"]);
    hold(&mut model, &[("poster", 1), ("candidate", 1)]);
    let open = MembersMessage::OpenPicker(true);
    send(&mut model, CollectionMessage::Members(open));
    settle(&mut model);
    model
}

/// 按添加时间看着合集，拖一张停在另一张上。
fn sort_scene() -> ShellViewModel {
    let mut model = page("poster", 13);
    let sort = FileSort {
        field: SortField::AddedAt,
        descending: true,
    };
    model.reduce(ShellMessage::Files(FilesMessage::SetSort(sort)));
    let effects = model.collections.take_effects().into_iter();
    let done = effects.filter_map(|effect| match effect {
        CollectionEffect::SetOrder(_, done) => Some(done),
        _ => None,
    });
    let rows = model.files.virtual_rows.to_vec();
    if let Some(done) = done.last() {
        let saved = CollectionMessage::Saved {
            repo_id: REPO_ID.into(),
            done,
            result: Ok(()),
        };
        send(&mut model, saved);
        answer_filter(&mut model, rows);
    }
    let spot = Spot::List {
        target: Some(path("午夜航线")),
        after: false,
    };
    drag(&mut model, "夏祭 设定 01", (510.0, 590.0), spot);
    model.input.drop_line = DropLine {
        left: 10.0,
        top: 263.0,
        width: 183.0,
    };
    settle(&mut model);
    model
}

fn drag(model: &mut ShellViewModel, name: &str, (x, y): (f32, f32), spot: Spot) {
    model.reduce(ShellMessage::Input(InputMessage::BeginEntryDrag {
        path: path(name),
        selected: model.files.selected_paths().to_vec(),
        x,
        y,
        writable: true,
        trash: false,
        backend_kind: "filesystem".into(),
        hover_folder: None,
        over_browser: false,
    }));
    model.reduce(ShellMessage::Input(InputMessage::EntryDragMove {
        x,
        y,
        bounds_width: 1440.0,
        bounds_height: 900.0,
        hover_folder: None,
        over_browser: false,
        spot: Some(spot),
    }));
}

/// 没有说明的合集：完整的标题，侧栏那一行开着右键菜单。
fn new_scene() -> ShellViewModel {
    let mut model = page("candidate", 9);
    send(
        &mut model,
        CollectionMessage::OpenMenu(CollectionMenu {
            collection_id: "candidate".into(),
            x: 150.0,
            y: 627.0,
        }),
    );
    model
}

/// 文件夹写着说明、选了图标和颜色，弹层开着。
fn folder_scene() -> ShellViewModel {
    let mut model = library(true);
    let place = Place::Folder(FOLDER.into());
    let note = "七月上线的活动。主视觉定稿在「交付」里，这里放过程稿和参考，别删。";
    for message in [
        HeadingMessage::SetNote(place.clone(), note.into()),
        HeadingMessage::SetLook {
            place: place.clone(),
            icon: Some("sun".into()),
            color: Some("orange".into()),
        },
        HeadingMessage::OpenLook(place, true),
    ] {
        send(&mut model, CollectionMessage::Heading(message));
    }
    settle(&mut model);
    model
}
