//! 各种展示方式的排行、行的身份和全部卡片的位置。

use std::collections::BTreeMap;

use super::*;
use crate::backend::services::repository::FileBrowserEntry;
use crate::shell::files::FileRow;
use crate::shell::plugin_ui::{PluginUis, Preferences};

/// 一个文件条目的卡片。`width` 给出时当作缩略图已经画出，按 宽:100 的原始尺寸算比例。
fn face(path: &str, width: Option<u32>) -> Arc<CardFace> {
    let mut row = FileRow::from_entry(&FileBrowserEntry {
        thumbnail_size: None,
        asset_kind: None,
        asset_group: None,
        path: path.into(),
        name: path.into(),
        kind: "file".into(),
        extension: Some("png".into()),
        size_bytes: None,
        size_label: None,
        modified_at: None,
        asset_id: Some(path.into()),
        status: None,
        thumbnail_path: None,
        thumbnail_custom: false,
        hardlink_group_id: None,
        hardlink_state: None,
        tags: Vec::new(),
        alias_paths: Vec::new(),
        folder_metadata: None,
        metadata: BTreeMap::new(),
        is_virtual: false,
        provider_id: None,
        provider_item_id: None,
        source_payload: None,
        local_absolute_path: None,
    });
    if let Some(width) = width {
        row.pixel_width = width;
        row.pixel_height = 100;
        row.thumbnail_path = Some(format!("thumbs/{path}"));
        row.texture_ready = true;
    }
    Arc::new(CardFace::of(&row))
}

/// 指定种类、像素和缩略图有没有画出。高固定 100，宽高比按这个算。
fn faced(path: &str, kind: &str, width: u32, drawn: bool) -> Arc<CardFace> {
    let mut row = FileRow::from_entry(&FileBrowserEntry {
        thumbnail_size: None,
        asset_kind: None,
        asset_group: None,
        path: path.into(),
        name: path.into(),
        kind: kind.into(),
        extension: (kind == "file").then(|| "png".to_string()),
        size_bytes: None,
        size_label: None,
        modified_at: None,
        asset_id: None,
        status: None,
        thumbnail_path: Some(format!("thumbs/{path}")),
        thumbnail_custom: false,
        hardlink_group_id: None,
        hardlink_state: None,
        tags: Vec::new(),
        alias_paths: Vec::new(),
        folder_metadata: None,
        metadata: BTreeMap::new(),
        is_virtual: false,
        provider_id: None,
        provider_item_id: None,
        source_payload: None,
        local_absolute_path: None,
    });
    row.pixel_width = width;
    row.pixel_height = 100;
    row.texture_ready = drawn;
    Arc::new(CardFace::of(&row))
}

fn packing(mode: DisplayMode, width: f32) -> Packing {
    Packing {
        mode,
        width,
        scale: 1.0,
        today: 0,
        more: false,
        columns: Arc::default(),
        uis: PluginUis::default(),
        chosen: Preferences::default(),
    }
}

fn faces(count: usize) -> Vec<Arc<CardFace>> {
    (0..count)
        .map(|index| face(&format!("{index}.png"), None))
        .collect()
}

#[test]
fn masonry_columns_follow_css_column_width() {
    assert_eq!(masonry_columns(516.0, 1.0).0, 2);
    assert!((masonry_columns(516.0, 1.0).1 - 251.0).abs() < 0.01);
    assert_eq!(masonry_columns(276.0, 1.0).0, 1);
    assert_eq!(masonry_columns(534.0, 1.0).0, 3);
    assert_eq!(masonry_columns(10.0, 1.0).0, 1);
}

#[test]
fn balanced_columns_keep_order_and_minimize_the_tallest() {
    assert_eq!(balanced_columns(&[100.0, 100.0], 2), vec![1, 2]);
    assert_eq!(balanced_columns(&[100.0], 3), vec![1]);
    assert_eq!(balanced_columns(&[50.0, 50.0, 100.0], 2), vec![2, 3]);
    assert_eq!(balanced_columns(&[10.0, 10.0, 10.0], 2), vec![2, 3]);
    assert!(balanced_columns(&[], 2).is_empty());
}

#[test]
fn balancing_two_thousand_cards_stays_fast_and_ordered() {
    let heights = (0..2000)
        .map(|index| 180.0 + (index % 7) as f32 * 23.5)
        .collect::<Vec<_>>();
    let started = std::time::Instant::now();
    let split = balanced_columns(&heights, 3);
    assert!(
        started.elapsed().as_millis() < 200,
        "两千条分列不能卡住：{:?}",
        started.elapsed()
    );
    assert_eq!(split.len(), 3);
    assert_eq!(*split.last().unwrap(), heights.len());
    assert!(split.windows(2).all(|pair| pair[0] < pair[1]));
}

#[test]
fn grid_lines_fill_left_to_right_like_auto_fill() {
    let lines = wrap_lines(&faces(7), 516.0, |_| cards::GRID_BOX);
    assert_eq!(
        lines
            .iter()
            .map(|line| line.cells.len())
            .collect::<Vec<_>>(),
        vec![3, 3, 1]
    );
    assert_eq!(&*lines[1].cells[0].key, "file:3.png", "第二行从第四张开始");
    let narrow = wrap_lines(&faces(2), 100.0, |_| cards::GRID_BOX);
    assert_eq!(narrow.len(), 2, "放不下一张时每张单独成行");
}

/// 文件夹封面和还没画出的文件缩略图都不改变卡片宽高比；文件缩略图画出来以后才按图的比例排。
#[test]
fn directory_cards_stay_square_and_files_wait_for_the_thumbnail() {
    let waiting = faced("cover.png", "file", 800, false);
    let drawn = faced("cover.png", "file", 800, true);
    let folder = faced("photos", "directory", 800, true);
    assert_eq!(
        waiting.aspect(),
        1.0,
        "缩略图还没画出时，元数据里的宽高不拉宽卡片"
    );
    assert_eq!(folder.aspect(), 1.0, "文件夹封面不改变卡片宽高比");
    assert!(
        (drawn.aspect() - 2.4).abs() < f32::EPSILON,
        "800:100 夹到 2.4，实际 {}",
        drawn.aspect()
    );
    let square = cards::adaptive_box(1.0, 1.0).width;
    assert_eq!(cards::adaptive_box(folder.aspect(), 1.0).width, square);
    assert!(
        cards::adaptive_box(drawn.aspect(), 1.0).width > square,
        "画出的宽图应比正方形卡片更宽"
    );
}

#[test]
fn adaptive_lines_wrap_by_each_card_width() {
    let faces = vec![
        face("wide.png", Some(240)),
        face("tall.png", Some(55)),
        face("square.png", Some(100)),
    ];
    let lines = wrap_lines(&faces, 300.0, |face| {
        cards::adaptive_box(face.aspect(), 1.0)
    });
    for line in &lines {
        let used = line
            .cells
            .iter()
            .map(|cell| cell.geometry.width)
            .sum::<f32>()
            + GAP * (line.cells.len() - 1) as f32;
        assert!(
            line.cells.len() == 1 || used <= 300.0 + 0.01,
            "一行装不下时要换行：{used}"
        );
    }
    assert_eq!(lines.iter().map(|line| line.cells.len()).sum::<usize>(), 3);
}

#[test]
fn list_lines_put_one_card_on_each_line() {
    let lines = list_lines(&faces(3), &Arc::default());
    assert_eq!(lines.len(), 3);
    assert!(lines.iter().all(|line| line.cells.len() == 1));
    assert_eq!(&*lines[1].cells[0].key, "file:1.png");
}

/// 行的身份是成员和尺寸：同样的卡片同样的宽度排出同样的行；换一张卡片或改了尺寸，那一行身份就变。
#[test]
fn line_identity_follows_members_and_geometry() {
    let first = pack(&faces(7), &packing(DisplayMode::Grid, 516.0)).1;
    let again = pack(&faces(7), &packing(DisplayMode::Grid, 516.0)).1;
    assert_eq!(first, again, "同样的输入排出同样的行");
    let mut renamed = faces(7);
    renamed[4] = face("renamed.png", None);
    let changed = pack(&renamed, &packing(DisplayMode::Grid, 516.0)).1;
    assert_eq!(
        first.columns[0][0], changed.columns[0][0],
        "没动的行身份不变"
    );
    assert_ne!(
        first.columns[0][1], changed.columns[0][1],
        "成员变了的那一行身份变了"
    );
    assert_eq!(first.columns[0][2], changed.columns[0][2]);
    let wide = pack(
        &[face("a.png", Some(100))],
        &packing(DisplayMode::Adaptive, 516.0),
    )
    .1;
    let narrow = pack(
        &[face("a.png", Some(240))],
        &packing(DisplayMode::Adaptive, 516.0),
    )
    .1;
    assert_ne!(wide, narrow, "宽高比变了卡片尺寸就变，行身份跟着变");
}

/// 列表行距固定。框住后半段时，前面没建出来的行不在范围内，后面的行按行距入选。
#[test]
fn row_slots_include_rows_beyond_the_mounted_window() {
    let rows = (0..5)
        .map(|index| {
            let path = format!("{index}.png");
            FileRow::from_entry(&FileBrowserEntry {
                thumbnail_size: None,
                asset_kind: None,
                asset_group: None,
                path: path.clone(),
                name: path,
                kind: "file".into(),
                extension: Some("png".into()),
                size_bytes: None,
                size_label: None,
                modified_at: None,
                asset_id: None,
                status: None,
                thumbnail_path: None,
                thumbnail_custom: false,
                hardlink_group_id: None,
                hardlink_state: None,
                tags: Vec::new(),
                alias_paths: Vec::new(),
                folder_metadata: None,
                metadata: BTreeMap::new(),
                is_virtual: false,
                provider_id: None,
                provider_item_id: None,
                source_payload: None,
                local_absolute_path: None,
            })
        })
        .collect::<Vec<_>>();
    let borrowed = crate::shell::files::fold(&rows, false);
    let slots = row_slots(&borrowed, &packing(DisplayMode::List, 400.0), false);
    assert_eq!(slots.len(), 5, "五行都有位置，不要求已经建出卡片");
    let pitch = LIST_CARD_HEIGHT + LIST_GAP;
    assert!(
        (slots[3].y - 3.0 * pitch).abs() < 0.01,
        "第四行落在固定行距上：{}",
        slots[3].y
    );
    let hit = slots
        .iter()
        .filter(|slot| slot.y + slot.height >= 250.0 && slot.y <= 400.0)
        .map(|slot| slot.path.as_str())
        .collect::<Vec<_>>();
    assert_eq!(hit, ["3.png", "4.png"]);
}
