//! 按取值筛选的对照场景：在「音乐」文件夹里开着更多条件，认出是音乐库，按艺术家、年份、流派、编码和格式列出取值。
//!
//! 统计和搜索的应答都从这里的固定夹具来，走产品里同一条归约：点芯片以后排下搜索和统计，再把应答送回去。

use std::collections::BTreeMap;

use serde_json::Value;

use super::super::conditions::fields::EXTENSION;
use super::super::inspect::InspectMessage;
use super::super::{
    FileRow, FinderMessage, InspectEffect, ShellMessage, ShellViewModel, load_facets,
};
use super::Scene;
use super::base_scene::{Base, REPO_ID};
use super::search_scenes::answer_filter;
use crate::backend::services::repository::{Facet, FacetResponse, FacetValue};

/// 一个字段的取值和数量。
pub(super) type FacetFixture = (&'static str, &'static [(&'static str, usize)]);

/// 「音乐」文件夹的统计。
const MUSIC: &[FacetFixture] = &[
    (
        "artist",
        &[
            ("林间", 10),
            ("北纬", 7),
            ("山谷合唱团", 4),
            ("多位艺术家", 2),
            ("河岸电台", 2),
            ("The Quiet Harbor Ensemble", 2),
            ("午后三点", 1),
            ("Lumen", 1),
            ("旧仓库", 1),
        ],
    ),
    (
        "year",
        &[("2024", 9), ("2023", 8), ("2021", 6), ("2019", 4)],
    ),
    ("genre", &[("民谣", 14), ("氛围", 6), ("器乐", 5)]),
    ("codec", &[("flac", 18), ("mp3", 12)]),
    (EXTENSION, &[("flac", 18), ("mp3", 12)]),
];

/// 按取值筛选的离屏对照场景。
pub(super) const SCENES: &[Scene] = &[
    ("filter-facets", || music_scene(MUSIC, false)),
    ("filter-facets-expanded", || music_scene(MUSIC, true)),
    ("filter-facets-loading", loading_scene),
    ("filter-facets-failed", failed_scene),
];

/// 选了「林间」和「2024」「2023」，命中十首。`expanded` 时展开全部艺术家。
fn music_scene(facets: &[FacetFixture], expanded: bool) -> ShellViewModel {
    let mut model = music_folder();
    for (key, value) in [("artist", "林间"), ("year", "2024"), ("year", "2023")] {
        model.reduce(ShellMessage::Inspect(InspectMessage::ToggleValue {
            field: key.into(),
            value: value.into(),
        }));
    }
    if expanded {
        model.reduce(ShellMessage::Inspect(InspectMessage::ToggleFacetValues(
            "artist".into(),
        )));
    }
    answer(&mut model, facets);
    let songs = songs(&model);
    answer_filter(&mut model, songs);
    model
}

/// 刚打开更多条件，统计还没回来。
fn loading_scene() -> ShellViewModel {
    let mut model = music_folder();
    model.inspect.take_effects();
    model
}

/// 统计时领域服务没起来：写明原因，能重试。
fn failed_scene() -> ShellViewModel {
    let mut model = music_folder();
    let Some(error) = crate::dispatch::task_guard::failure_when_services_missing("统计筛选取值")
    else {
        eprintln!("Nana 统计失败场景没有拿到服务未启动时的失败原因");
        return model;
    };
    for effect in model.inspect.take_effects() {
        if let InspectEffect::LoadFacets { generation, .. } = effect {
            model.reduce(ShellMessage::Inspect(InspectMessage::FacetsLoaded {
                generation,
                result: Err(error.clone()),
            }));
        }
    }
    model
}

/// 「音乐」文件夹里打开搜索框的面板，展开更多条件。
fn music_folder() -> ShellViewModel {
    let mut model = Base::default().model();
    model.files.current_path = "音乐".into();
    model.reduce(ShellMessage::Finder(FinderMessage::OpenMore));
    model
}

/// 照夹具回答排下的统计。只答最后一次，前面的已经过期。
pub(super) fn answer(model: &mut ShellViewModel, facets: &[FacetFixture]) {
    let mut counted = None;
    for effect in model.inspect.take_effects() {
        if let InspectEffect::LoadFacets { generation, job } = effect {
            counted = Some((generation, job));
        }
    }
    match counted {
        Some((generation, job)) => {
            let result = load_facets(job, |ask| Ok(response(facets, &ask.fields)));
            model.reduce(ShellMessage::Inspect(InspectMessage::FacetsLoaded {
                generation,
                result,
            }));
        }
        None => eprintln!("Nana 筛选场景没有等到统计请求"),
    }
}

/// 只给问到的字段，顺序照问的来；夹具里没有的字段没有取值。
fn response(facets: &[FacetFixture], fields: &[String]) -> FacetResponse {
    FacetResponse {
        repo_id: REPO_ID.into(),
        total: 30,
        facets: fields
            .iter()
            .map(|field| {
                let values = facets
                    .iter()
                    .find(|(key, _)| key == field)
                    .map_or(&[][..], |(_, values)| *values);
                Facet {
                    key: field.clone(),
                    values: values
                        .iter()
                        .map(|(value, count)| FacetValue {
                            value: value.to_string(),
                            count: *count,
                        })
                        .collect(),
                    distinct: values.len(),
                    missing: 0,
                }
            })
            .collect(),
    }
}

/// 林间的十首歌，其余信息照夹具里现成的一个文件。
fn songs(model: &ShellViewModel) -> Vec<FileRow> {
    let Some(file) = model.files.rows.iter().find(|row| row.kind == "file") else {
        eprintln!("Nana 筛选场景的夹具里没有文件");
        return Vec::new();
    };
    [
        ("晨雾", "夜航", "2024", 222_000),
        ("灯塔", "夜航", "2024", 251_000),
        ("回程", "夜航", "2024", 198_000),
        ("海图", "夜航", "2024", 305_000),
        ("潮汐表", "夜航", "2024", 187_000),
        ("一封没有寄出的长信和它的回音", "夜航", "2024", 412_000),
        ("山谷", "远足记", "2023", 233_000),
        ("溪流", "远足记", "2023", 176_000),
        ("露营", "远足记", "2023", 264_000),
        ("下山", "远足记", "2023", 209_000),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, (title, album, year, duration))| {
        let filename = format!("{:02} {title}.flac", index + 1);
        let metadata = BTreeMap::from([
            ("artist".to_string(), Value::from("林间")),
            ("album".to_string(), Value::from(album)),
            ("year".to_string(), Value::from(year)),
            ("durationMs".to_string(), Value::from(duration)),
        ]);
        FileRow {
            asset_id: Some(format!("song-{index}")),
            path: format!("音乐/林间/{album}/{filename}"),
            name: filename,
            extension: Some("flac".into()),
            asset_kind: Some("audio".into()),
            asset_group: None,
            tags: Vec::new(),
            metadata,
            thumbnail_path: None,
            ..file.clone()
        }
    })
    .collect()
}
