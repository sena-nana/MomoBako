//! 条件就地改的对照场景：点开搜索框里的一枚小片，点开智能文件夹那段话里的一个词。

use std::collections::BTreeMap;

use serde_json::json;

use super::super::ShellViewModel;
use super::super::conditions::editor::{self, EditorMessage, Place};
use super::super::conditions::{Path, fields};
use super::super::files::{DisplayMode, FileRow};
use super::super::inspect::InspectEffect;
use super::super::inspect::search::finder;
use super::super::sidebar::{SidebarMessage, SidebarSmartFolder};
use super::Scene;
use super::base_scene::{Base, REPO_ID, settle, tagged_file};
use super::search_scenes::answer_filter;
use crate::backend::services::repository::{
    Condition, EntryQuery, FacetValue, FieldProfile, FileBrowserEntry, NumberSpread, SearchSort,
};
use crate::shell::ShellMessage;

/// 本面板的离屏对照场景。
pub(super) const SCENES: &[Scene] = &[
    ("condition-size", size_scene),
    ("condition-size-none", quiet_size_scene),
    ("smart-sentence", || smart_scene(false)),
    ("smart-sentence-tags", || smart_scene(true)),
];

const MB: f64 = 1024.0 * 1024.0;
const FOLDER: &str = "高评分参考";

/// 搜索框里点开「5 MB 以上」：两头、分布、滑块和几个常用的。
fn size_scene() -> ShellViewModel {
    let mut model = searched();
    edit(&mut model, Place::Search, vec![1]);
    answer(&mut model, sizes());
    model
}

/// 一样大小都没有记下来的时候。
fn quiet_size_scene() -> ShellViewModel {
    let mut model = searched();
    edit(&mut model, Place::Search, vec![1]);
    answer(&mut model, profile("asset.sizeBytes", &[]));
    model
}

/// 按三条条件看的墙。
fn searched() -> ShellViewModel {
    let mut model = wall();
    model.inspect.criteria.items = vec![
        Condition::field(fields::SHAPE, "is", vec!["portrait"]),
        Condition::field("asset.sizeBytes", "gte", json!(5.0 * MB)),
        Condition::none([tag("已用过")]),
    ];
    finder::rerun(&mut model);
    answer_filter(&mut model, tall());
    settle(&mut model);
    model
}

/// 智能文件夹：标题、那段话和它的顺序；`editing` 时点开了「标签有 人物」。
fn smart_scene(editing: bool) -> ShellViewModel {
    let mut model = wall();
    let query = EntryQuery {
        sort: vec![SearchSort {
            field: "rating".into(),
            direction: "desc".into(),
        }],
        ..EntryQuery::of(Condition::all([
            Condition::field("asset.sizeBytes", "gte", json!(5.0 * MB)),
            Condition::field(fields::SHAPE, "is", vec!["portrait"]),
            Condition::any([
                tag("人物"),
                Condition::field(fields::RATING, "gte", json!(4.0)),
            ]),
            Condition::none([tag("已用过")]),
        ]))
    };
    let folder = SidebarSmartFolder {
        id: FOLDER.into(),
        parent_id: None,
        name: FOLDER.into(),
        query,
        inherits: true,
        detached_by_upgrade: false,
        children: Vec::new(),
    };
    model.sidebar.apply_smart_folders(REPO_ID, Ok(vec![folder]));
    model.reduce(ShellMessage::Sidebar(SidebarMessage::OpenSmartFolder(
        FOLDER.into(),
    )));
    super::search_scenes::answer_smart_folder(&mut model, tall());
    settle(&mut model);
    if editing {
        edit(&mut model, Place::Smart(FOLDER.into()), vec![2, 0]);
        answer(
            &mut model,
            profile(
                fields::TAGS,
                &[("人物", 46), ("服装", 31), ("姿势", 22), ("暖色", 64)],
            ),
        );
    }
    model
}

/// 几张大小不一的图。
fn wall() -> ShellViewModel {
    let entries = [
        ("夏日主视觉.png", 900, 1190),
        ("人物参考 04.png", 900, 1270),
        ("雨夜街道.png", 900, 1230),
        ("午夜航线.png", 900, 1140),
        ("港口清晨.png", 900, 1270),
        ("植物速写.png", 900, 1140),
        ("横幅.png", 1600, 900),
    ]
    .map(|(name, width, height)| picture(name, width, height));
    let mut model = Base {
        entries: Vec::from(entries),
        ..Base::default()
    }
    .model();
    model.files.display_mode = DisplayMode::Masonry;
    model
}

fn picture(name: &str, width: u32, height: u32) -> FileBrowserEntry {
    let size = BTreeMap::from([
        ("width".to_string(), json!(width)),
        ("height".to_string(), json!(height)),
    ]);
    let mut entry = tagged_file(name, 8_000_000, &["人物"], size);
    entry.asset_kind = Some("image".into());
    entry
}

/// 墙上竖着的那几张。
fn tall() -> Vec<FileRow> {
    let rows = wall().files.rows.into_iter();
    rows.filter(|row| row.path != "横幅.png").collect()
}

fn tag(name: &str) -> Condition {
    Condition::field(fields::TAGS, "is", vec![name])
}

fn edit(model: &mut ShellViewModel, place: Place, path: Path) {
    model.reduce(editor::message(EditorMessage::Edit { place, path }));
}

/// 交回取值。
fn answer(model: &mut ShellViewModel, profile: FieldProfile) {
    let asked = super::await_inspect_effect(model, |effect| match effect {
        InspectEffect::LoadFieldProfile { generation, .. } => Some(generation),
        _ => None,
    });
    match asked {
        Some(generation) => model.reduce(editor::message(EditorMessage::Loaded {
            generation,
            result: Ok(profile),
        })),
        None => eprintln!("Nana 条件场景没有等到取值请求"),
    }
}

fn profile(field: &str, values: &[(&str, usize)]) -> FieldProfile {
    FieldProfile {
        repo_id: REPO_ID.into(),
        field: field.into(),
        total: 214,
        values: values
            .iter()
            .map(|(value, count)| FacetValue {
                value: value.to_string(),
                count: *count,
            })
            .collect(),
        distinct: values.len(),
        missing: 0,
        spread: None,
    }
}

/// 从几十 KB 到几百 MB，中间最多。
fn sizes() -> FieldProfile {
    let counts = vec![
        8, 13, 21, 36, 54, 66, 78, 70, 58, 46, 33, 25, 18, 13, 9, 5, 4, 3, 1,
    ];
    let bounds = (0..=counts.len() as i32).map(|at| 0.05 * MB * 1.62_f64.powi(at));
    let bounds: Vec<f64> = bounds.collect();
    let (min, max) = (bounds[0], bounds[counts.len()]);
    FieldProfile {
        spread: Some(NumberSpread {
            one_by_one: false,
            bounds,
            counts,
            min,
            max,
        }),
        ..profile("asset.sizeBytes", &[])
    }
}
