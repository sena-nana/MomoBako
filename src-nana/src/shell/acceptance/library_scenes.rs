//! 库类型视图的对照场景：专辑封面、打开的专辑、专辑列表、照片时间线。
//!
//! 走产品的归约：切到视图以后，由 [`answer`] 照夹具里的条目回答统计、分组和列文件的请求。分组规则比后端
//! 简单（只按第一个字段），够验收画面和归约用，真实规则在后端有自己的测试。

use std::collections::BTreeMap;

use serde_json::Value;

use crate::backend::services::repository::{
    EntryGroup, Facet, FacetResponse, FacetValue, FileBrowserEntry, FileBrowserSnapshot,
    GroupFieldValue, GroupRequest, GroupResponse, GroupSelection, GroupShape, GroupsSummary,
    GroupsSummaryRequest, date_bucket,
};

use super::super::files::DisplayMode;
use super::super::library_views::{LibraryViewEffect, LibraryViewMessage};
use super::super::{ShellMessage, ShellViewModel};
use super::Scene;
use super::base_scene::{Base, REPO_ID, browser, settle, tagged_file};

pub(super) const SCENES: &[Scene] = &[
    ("library-albums", || albums_scene(None)),
    ("library-albums-list", || {
        let mut model = albums_scene(None);
        model.files.display_mode = DisplayMode::List;
        model
    }),
    ("library-album-open", || albums_scene(Some("夜航"))),
    ("library-albums-chosen", chosen_scene),
    ("library-timeline", timeline_scene),
    ("library-failed", || failed_scene(albums_scene(None), true)),
    ("library-partial", || failed_scene(timeline_scene(), false)),
];

/// 读取失败：`blank` 时一点内容都没有，否则是后台重读失败、原来的内容还在。
fn failed_scene(mut model: ShellViewModel, blank: bool) -> ShellViewModel {
    if blank {
        model.reduce(ShellMessage::LibraryView(LibraryViewMessage::OpenGroup {
            group_id: "夜航".into(),
            select_all: false,
        }));
    } else {
        crate::shell::library_views::refresh(&mut model);
    }
    for effect in model.library_views.take_effects() {
        if let LibraryViewEffect::Entries {
            generation,
            purpose,
            ..
        } = effect
        {
            model.reduce(ShellMessage::LibraryView(
                LibraryViewMessage::EntriesLoaded {
                    generation,
                    purpose,
                    result: Err("资源库正在被别的程序使用".into()),
                },
            ));
        }
    }
    model.library_views.take_effects();
    model
}

/// 选中第一张专辑；`open` 有值时打开那一张。
fn albums_scene(open: Option<&str>) -> ShellViewModel {
    let songs = music();
    let mut model = scene(songs.clone(), "albums");
    send(
        &mut model,
        &songs,
        match open {
            Some(album) => LibraryViewMessage::OpenGroup {
                group_id: album.into(),
                select_all: false,
            },
            None => LibraryViewMessage::SelectGroup("夜航".into()),
        },
    );
    settle(&mut model);
    model
}

/// 选着两张专辑，正要整组拿出去。
fn chosen_scene() -> ShellViewModel {
    let songs = music();
    let mut model = albums_scene(None);
    send(
        &mut model,
        &songs,
        LibraryViewMessage::MoveToGroup {
            group_id: "山谷来信".into(),
            extend: true,
        },
    );
    settle(&mut model);
    model
}

fn timeline_scene() -> ShellViewModel {
    let mut model = scene(photos(), "timeline");
    settle(&mut model);
    model
}

/// 根目录是这些条目、切到了 `view` 的文件页。
pub(in crate::shell) fn scene(entries: Vec<FileBrowserEntry>, view: &str) -> ShellViewModel {
    let mut model = Base {
        entries: entries.clone(),
        ..Base::default()
    }
    .model();
    answer(&mut model, &entries);
    send(
        &mut model,
        &entries,
        LibraryViewMessage::SelectView(Some(view.into())),
    );
    model
}

/// 归约一条视图消息，再把它排下的请求都答完。
pub(in crate::shell) fn send(
    model: &mut ShellViewModel,
    entries: &[FileBrowserEntry],
    message: LibraryViewMessage,
) {
    model.reduce(ShellMessage::LibraryView(message));
    answer(model, entries);
}

/// 照 `entries` 回答视图的全部请求，直到不再有新请求。
pub(in crate::shell) fn answer(model: &mut ShellViewModel, entries: &[FileBrowserEntry]) {
    loop {
        let effects = model.library_views.take_effects();
        if effects.is_empty() {
            return;
        }
        for effect in effects {
            model.reduce(ShellMessage::LibraryView(reply(entries, effect)));
        }
    }
}

/// 一个请求的应答。
pub(in crate::shell) fn reply(
    entries: &[FileBrowserEntry],
    effect: LibraryViewEffect,
) -> LibraryViewMessage {
    match effect {
        LibraryViewEffect::Recognize { generation, .. } => {
            let mut counts = BTreeMap::<String, usize>::new();
            for entry in entries {
                *counts
                    .entry(entry.extension.clone().unwrap_or_default())
                    .or_default() += 1;
            }
            LibraryViewMessage::Recognized {
                generation,
                result: Ok(FacetResponse {
                    repo_id: REPO_ID.into(),
                    total: entries.len(),
                    facets: vec![Facet {
                        key: "asset.extension".into(),
                        distinct: counts.len(),
                        values: counts
                            .into_iter()
                            .map(|(value, count)| FacetValue { value, count })
                            .collect(),
                        missing: 0,
                    }],
                }),
            }
        }
        LibraryViewEffect::Groups {
            generation,
            request,
        } => LibraryViewMessage::GroupsLoaded {
            generation,
            result: Ok(groups(entries, &request)),
        },
        LibraryViewEffect::Summarize {
            generation,
            request,
        } => LibraryViewMessage::Summarized {
            generation,
            result: Ok(summary(entries, &request)),
        },
        LibraryViewEffect::Entries {
            generation,
            purpose,
            request,
        } => {
            let mut rows = entries
                .iter()
                .filter(|entry| {
                    request.group.as_ref().is_none_or(|group: &GroupSelection| {
                        group_value(entry, &group.group_by[0]) == group.group_id
                    })
                })
                .cloned()
                .collect::<Vec<_>>();
            for sort in request.sort.iter().rev() {
                let key = sort.field.trim_start_matches("metadata.");
                rows.sort_by_key(|entry| text(entry, key));
                if sort.direction == "desc" {
                    rows.reverse();
                }
            }
            let total = rows.len();
            LibraryViewMessage::EntriesLoaded {
                generation,
                purpose,
                result: Ok(snapshot(
                    rows.into_iter()
                        .skip(request.offset.unwrap_or(0))
                        .take(request.limit.unwrap_or(usize::MAX))
                        .collect(),
                    total,
                )),
            }
        }
    }
}

fn snapshot(entries: Vec<FileBrowserEntry>, total: usize) -> FileBrowserSnapshot {
    FileBrowserSnapshot {
        total_entries: total,
        ..browser(entries)
    }
}

/// 元数据的一个值，补零以便按文字排序。
fn text(entry: &FileBrowserEntry, key: &str) -> Option<String> {
    match entry.metadata.get(key)? {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(format!("{:0>8}", number.to_string())),
        _ => None,
    }
}

fn group_value(entry: &FileBrowserEntry, field: &str) -> Option<String> {
    match field.split_once(':') {
        Some((key, bucket)) => date_bucket(&text(entry, key)?, bucket),
        None => text(entry, field),
    }
}

fn summary(entries: &[FileBrowserEntry], request: &GroupsSummaryRequest) -> GroupsSummary {
    let groups = &request.groups;
    let chosen = entries.iter().filter(|entry| {
        group_value(entry, &groups.group_by[0]).is_some_and(|id| groups.group_ids.contains(&id))
    });
    let shapes = chosen
        .map(|entry| GroupShape {
            extension: entry.extension.clone().unwrap_or_default(),
            files: 1,
            bytes: entry.size_bytes.unwrap_or(0).unsigned_abs(),
            ..GroupShape::default()
        })
        .collect::<Vec<_>>();
    GroupsSummary {
        files: shapes.len(),
        bytes: shapes.iter().map(|shape| shape.bytes).sum(),
        shapes,
    }
}

fn groups(entries: &[FileBrowserEntry], request: &GroupRequest) -> GroupResponse {
    let mut found = BTreeMap::<String, Vec<&FileBrowserEntry>>::new();
    let mut missing = 0;
    for entry in entries {
        match group_value(entry, &request.group_by[0]) {
            Some(value) => found.entry(value).or_default().push(entry),
            None => missing += 1,
        }
    }
    let field = |members: &[&FileBrowserEntry], key: &str| {
        let mut values = members
            .iter()
            .filter_map(|entry| text(entry, key))
            .map(|value| value.trim_start_matches('0').to_string())
            .collect::<Vec<_>>();
        values.sort();
        values.dedup();
        Some(GroupFieldValue {
            value: values.first()?.clone(),
            distinct: values.len(),
        })
    };
    let mut groups = found
        .into_iter()
        .map(|(label, members)| EntryGroup {
            group_id: label.clone(),
            label,
            count: members.len(),
            total_duration_ms: members
                .iter()
                .filter_map(|entry| entry.metadata.get("durationMs")?.as_u64())
                .sum(),
            fields: request
                .subtitle
                .iter()
                .filter_map(|key| Some((key.clone(), field(&members, key)?)))
                .collect(),
            extensions: members
                .iter()
                .filter_map(|entry| entry.extension.clone())
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect(),
            cover_path: members[0].path.clone(),
            cover_thumbnail_path: None,
        })
        .collect::<Vec<_>>();
    if let Some(sort) = &request.sort {
        groups.sort_by_key(|group| {
            group
                .fields
                .get(&sort.field)
                .map(|field| field.value.clone())
        });
        if sort.direction == "desc" {
            groups.reverse();
        }
    }
    GroupResponse {
        repo_id: REPO_ID.into(),
        total_groups: groups.len(),
        groups,
        total: entries.len(),
        missing,
    }
}

/// 六张专辑、三首没有专辑的歌。
pub(in crate::shell) fn music() -> Vec<FileBrowserEntry> {
    let albums = [
        ("夜航", "林间", 2024, 10),
        ("潮汐记", "林间", 2022, 8),
        ("山谷来信", "山谷合唱团", 2023, 12),
        ("白噪", "北纬", 2021, 6),
        ("铁轨", "北纬", 2019, 9),
        ("夏至", "", 2020, 15),
    ];
    let titles = ["出港", "夜航", "灯塔", "逆风", "甲板"];
    let mut songs = Vec::new();
    for (album, artist, year, count) in albums {
        for track in 0..count {
            let title = titles
                .get(track)
                .map_or_else(|| format!("第 {} 首", track + 1), ToString::to_string);
            // 「夏至」是合辑，每首的艺术家都不同。
            let artist = if artist.is_empty() {
                format!("歌手 {}", track + 1)
            } else {
                artist.to_string()
            };
            songs.push(tagged_file(
                &format!("{album}/{:02} {title}.flac", track + 1),
                28_000_000,
                &[],
                BTreeMap::from([
                    ("title".to_string(), title.into()),
                    ("artist".to_string(), artist.into()),
                    ("album".to_string(), album.into()),
                    ("year".to_string(), year.into()),
                    ("trackNumber".to_string(), (track + 1).into()),
                    ("durationMs".to_string(), (222_000 + track * 7_000).into()),
                ]),
            ));
        }
    }
    for index in 1..=3 {
        songs.push(tagged_file(
            &format!("未整理/录音 {index}.mp3"),
            4_000_000,
            &[],
            BTreeMap::new(),
        ));
    }
    songs
}

/// 三年里的照片，横竖都有，还有两张没有拍摄时间。
pub(in crate::shell) fn photos() -> Vec<FileBrowserEntry> {
    let shapes = [(3000, 2000), (2000, 2000), (3000, 2100), (2000, 3000)];
    let months = [
        ("2026-10", 11),
        ("2026-09", 7),
        ("2025-07", 9),
        ("2024-01", 5),
        ("", 2),
    ];
    let mut photos = Vec::new();
    for (month, count) in months {
        for index in 0..count {
            let (width, height) = shapes[index % shapes.len()];
            let mut metadata = BTreeMap::from([
                ("width".to_string(), Value::from(width)),
                ("height".to_string(), Value::from(height)),
            ]);
            if !month.is_empty() {
                metadata.insert(
                    "shotAt".into(),
                    format!("{month}-{:02}T10:00:00", 28 - index).into(),
                );
            }
            let folder = if month.is_empty() { "扫描" } else { month };
            photos.push(tagged_file(
                &format!("{folder}/DSC_{index:04}.jpg"),
                5_000_000,
                &[],
                metadata,
            ));
        }
    }
    photos
}
