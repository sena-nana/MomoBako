//! 「重复的」的对照场景：照画板的三组一样的和并排比，加上选了别的、会拆散一套的、只能看的、没看完的和空的。
//!
//! 列表照后端的样子拼好交回，封面用测试夹具里的图，并排比的大图现画一张海报。

use crate::backend::services::repository::{
    CollectionName, DuplicatePicture, PartLink, PartOf, SameCopy, SameFiles, SameGroup,
    SimilarFacts, SimilarGroup, SimilarPictures, UnseenFiles,
};

use super::super::duplicates::{Drawn, DuplicateEffect, DuplicateMessage, duplicate_message};
use super::super::{ShellMessage, ShellViewModel, WorkspacePanel};
use super::Scene;
use super::base_scene::{Base, dir};

const MB: i64 = 1024 * 1024;

/// 本面板的离屏对照场景。
pub(super) const SCENES: &[Scene] = &[
    ("duplicates-same", || same_page(board(35))),
    ("duplicates-same-choices", choices_scene),
    ("duplicates-same-reading", || {
        // 还没看完有没有别的文件用着它们，先不给「全部并好」。
        same_page(SameFiles {
            reading: true,
            ..board(35)
        })
    }),
    ("duplicates-same-managed", || same_page(managed())),
    ("duplicates-same-unseen", || {
        same_page(SameFiles {
            unseen: long_named(),
            ..board(35)
        })
    }),
    ("duplicates-same-empty", || same_page(SameFiles::default())),
    ("duplicates-loading", open),
    ("duplicates-failed", || {
        let mut model = open();
        answer_same(&mut model, Err("资源库索引打不开".into()));
        model
    }),
    ("duplicates-near", || near_page(near_board())),
    ("duplicates-near-reading", || {
        near_page(SimilarPictures {
            reading: true,
            ..near_board()
        })
    }),
    ("duplicates-near-unfinished", unfinished_scene),
    ("duplicates-near-crowd", crowd_scene),
    ("duplicates-near-managed", || {
        near_page(SimilarPictures {
            managed_by: Some("Eagle 资源库".into()),
            ..near_board()
        })
    }),
    ("duplicates-near-unseen", || {
        near_page(SimilarPictures {
            unseen: long_named(),
            ..near_board()
        })
    }),
    ("duplicates-near-empty", || {
        near_page(SimilarPictures {
            total: 1284,
            ..SimilarPictures::default()
        })
    }),
];

/// 改留了另一份，有一组会拆散模型的贴图，有一组上次没并成。
fn choices_scene() -> ShellViewModel {
    let mut files = board(0);
    files.groups[0].copies[2].picture.tags = vec!["参考".into(), "人物".into()];
    files.groups[1].copies[1].picture.part_of = Some(PartOf {
        id: "model".into(),
        name: "旧城街角".into(),
        link: PartLink::Uses,
    });
    let failed = files.groups[2].clone();
    let mut model = same_page(files.clone());
    let chosen = files.groups[0].copies[1].picture.asset_id.clone();
    send(
        &mut model,
        DuplicateMessage::Choose {
            group: files.groups[0].key.clone(),
            asset_id: chosen,
        },
    );
    model.duplicates.fail_for_scene(&failed.key, "内容又变了");
    model
}

/// 还有图没看完，正在比有三张的那一组。
fn unfinished_scene() -> ShellViewModel {
    let list = SimilarPictures {
        pending: 860,
        ..near_board()
    };
    let three = list.groups[4].key.clone();
    let mut model = near_page(list);
    send(&mut model, DuplicateMessage::Compare(three));
    read_large(&mut model);
    model
}

/// 正在比的一组有 40 张，一次画不完；第二张被一个网页用着，第三张旁边有读不了的模型，刚说过上一组不是一回事。
fn crowd_scene() -> ShellViewModel {
    let mut list = crowd(40);
    let part_of = |name: &str, link| {
        Some(PartOf {
            id: name.into(),
            name: name.into(),
            link,
        })
    };
    list.groups[0].members[1].part_of = part_of("作品集.html", PartLink::Uses);
    list.groups[0].members[2].part_of = part_of("椅子.fbx", PartLink::Beside);
    let first = list.groups[1].clone();
    list.groups.insert(0, first);
    list.groups[0].key = "settled".into();
    for (at, member) in list.groups[0].members.iter_mut().enumerate() {
        member.asset_id = format!("settled-{at}");
    }
    let settled = Drawn::of(&list.groups[0]);
    let mut model = near_page(list);
    send(&mut model, DuplicateMessage::Apart(settled));
    let mut effects = model.duplicates.take_effects();
    if let Some(DuplicateEffect::Keep(request)) = effects.pop() {
        let result = Ok(Some("op".into()));
        send(&mut model, DuplicateMessage::Kept { request, result });
    }
    read_large(&mut model);
    model
}

/// 有 `count` 张的一组，后面接画板上的六组。
pub(in crate::shell) fn crowd(count: usize) -> SimilarPictures {
    let mut pictures = near_board();
    let mut group = pictures.groups[4].clone();
    group.key = "crowd-0".into();
    let members = (0..count).map(|at| DuplicatePicture {
        width: Some(1600.0),
        height: Some(1200.0),
        ..picture(
            &format!("crowd-{at}"),
            &format!("连拍/山谷 {at:02}.png"),
            2 * MB,
            &[],
        )
    });
    group.members = members.collect();
    pictures.groups.insert(0, group);
    pictures
}

/// 停在「重复的」，列表还没读回来。
pub(in crate::shell) fn open() -> ShellViewModel {
    let mut model = Base {
        entries: vec![dir("夏日企划"), dir("音声"), dir("想看的番")],
        ..Base::default()
    }
    .model();
    model.reduce(ShellMessage::SetWorkspacePanel(WorkspacePanel::Duplicates));
    model
}

/// 一样的那一页，列表读好了。
pub(in crate::shell) fn same_page(files: SameFiles) -> ShellViewModel {
    let mut model = open();
    answer_same(&mut model, Ok(files));
    model.duplicates.take_effects();
    model
}

/// 看着像的那一页，两份列表和正在比的大图都读好了。
pub(in crate::shell) fn near_page(pictures: SimilarPictures) -> ShellViewModel {
    let mut model = same_page(board(35));
    send(&mut model, DuplicateMessage::ShowNear);
    answer_same(&mut model, Ok(board(35)));
    answer_near(&mut model, Ok(pictures));
    read_large(&mut model);
    model.duplicates.take_effects();
    model
}

pub(in crate::shell) fn answer_same(model: &mut ShellViewModel, result: Result<SameFiles, String>) {
    let generation = model.duplicates.generations().0;
    send(
        model,
        DuplicateMessage::SameLoaded {
            generation,
            took_ms: 40,
            result,
        },
    );
}

pub(in crate::shell) fn answer_near(
    model: &mut ShellViewModel,
    result: Result<SimilarPictures, String>,
) {
    let generation = model.duplicates.generations().1;
    send(
        model,
        DuplicateMessage::NearLoaded {
            generation,
            took_ms: 40,
            result,
        },
    );
}

/// 把正在比的几张大图都解好。
fn read_large(model: &mut ShellViewModel) {
    for (content_key, (width, height)) in model.duplicates.compared_for_scene() {
        let result = poster(width, height).ok_or_else(|| "海报编不成图".to_string());
        send(
            model,
            DuplicateMessage::LargeRead {
                content_key,
                result,
            },
        );
    }
}

pub(in crate::shell) fn send(model: &mut ShellViewModel, message: DuplicateMessage) {
    model.reduce(duplicate_message(message));
}

/// 一张海报：上深下浅的圆，下面两条横杠。
fn poster(width: f64, height: f64) -> Option<String> {
    let scale = 480.0 / width.max(height).max(1.0);
    let (width, height) = ((width * scale) as u32, (height * scale) as u32);
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let (x, y) = (x as f64 / width as f64, y as f64 / height as f64);
            let from_middle =
                (x - 0.5).powi(2) + ((y - 0.42) * height as f64 / width as f64).powi(2);
            let bar =
                |top: f64, half: f64| (top..top + 0.05).contains(&y) && (x - 0.5).abs() < half;
            let color = if from_middle < 0.11 {
                if y < 0.42 {
                    [74, 93, 60]
                } else {
                    [152, 168, 124]
                }
            } else if bar(0.78, 0.34) || bar(0.87, 0.2) {
                [217, 163, 65]
            } else {
                [223, 227, 211]
            };
            rgba.extend_from_slice(&[color[0], color[1], color[2], 255]);
        }
    }
    super::super::rgba_png_data_url(width, height, &rgba)
}

/// 一件素材，封面是夹具里的图。
pub(in crate::shell) fn picture(
    id: &str,
    path: &str,
    size: i64,
    tags: &[&str],
) -> DuplicatePicture {
    let filename = path.rsplit('/').next().unwrap_or(path);
    let extension = filename.rsplit_once('.').map_or("", |(_, end)| end);
    DuplicatePicture {
        asset_id: id.into(),
        path: path.into(),
        filename: filename.into(),
        size_bytes: size,
        extension: extension.into(),
        width: None,
        height: None,
        tags: tags.iter().map(|tag| tag.to_string()).collect(),
        thumbnail_path: Some(
            concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/cover.png").into(),
        ),
        content_key: format!("content-{id}"),
        part_of: None,
    }
}

/// 一组里的几份，每份各占一个文件，第一份最早收。
pub(in crate::shell) fn same_group(key: &str, size: i64, copies: &[(&str, &[&str])]) -> SameGroup {
    let copies = copies
        .iter()
        .enumerate()
        .map(|(at, (path, tags))| SameCopy {
            picture: picture(&format!("{key}-{at}"), path, size, tags),
            disk_file: at,
            added_at: Some(format!("2026-0{}-01T00:00:00Z", at + 1)),
            rating: None,
            collections: Vec::new(),
        });
    SameGroup {
        key: key.into(),
        size_bytes: size,
        kept: format!("{key}-0"),
        kept_is_earliest: true,
        copies: copies.collect(),
    }
}

/// 画板上的三组，后面再接 `more` 组。
pub(in crate::shell) fn board(more: usize) -> SameFiles {
    let mut face = same_group(
        "face",
        23 * MB / 10,
        &[
            ("角色与人物/人物参考 04.png", &["人物"]),
            ("夏日企划/人物参考 04.png", &["参考"]),
            ("下载/人物参考 04.png", &[]),
        ],
    );
    face.copies[0].rating = Some(4.0);
    let mut city = same_group(
        "city",
        81 * MB / 10,
        &[
            ("街景/旧城立面.png", &["建筑"]),
            ("夏日企划/旧城立面.png", &["建筑"]),
        ],
    );
    city.copies[0].rating = Some(4.0);
    city.copies[1].collections = vec![CollectionName {
        collection_id: "picks".into(),
        name: "投稿候选".into(),
    }];
    let mut coast = same_group(
        "coast",
        64 * MB,
        &[
            ("风景/海边延时.mp4", &["海"]),
            ("视频素材/海边延时.mp4", &["海"]),
        ],
    );
    coast.copies[1].disk_file = 0;
    let filler = (0..more).map(|at| {
        let (kept, extra) = (
            format!("夏日企划/速写 {at:04}.png"),
            format!("下载/速写 {at:04}.png"),
        );
        same_group(
            &format!("sketch-{at}"),
            34 * MB,
            &[(&kept, &[]), (&extra, &[])],
        )
    });
    let groups = [face, city, coast].into_iter().chain(filler).collect();
    SameFiles {
        groups,
        freeable: 0,
        similar_count: Some(64),
        similar_pending: 0,
        reading: false,
        unseen: None,
        managed_by: None,
    }
}

fn managed() -> SameFiles {
    SameFiles {
        managed_by: Some("Eagle 资源库".into()),
        ..board(0)
    }
}

/// 没看全的那一个名字有九十个字。
fn long_named() -> Option<UnseenFiles> {
    Some(UnseenFiles {
        count: 12,
        name: format!("{}第三版 定稿.html", "夏日企划的网页说明".repeat(9)),
    })
}

/// 画板上看着像的六组。
pub(in crate::shell) fn near_board() -> SimilarPictures {
    let sized = |id: &str, path: &str, (width, height): (f64, f64), size: i64, tags: &[&str]| {
        DuplicatePicture {
            width: Some(width),
            height: Some(height),
            ..picture(id, path, size, tags)
        }
    };
    let facts = |pixels, ratio, format| SimilarFacts {
        same_pixels: Some(pixels),
        same_ratio: Some(ratio),
        same_format: format,
        seconds_apart: None,
    };
    let group = |key: &str, members: Vec<DuplicatePicture>, facts| SimilarGroup {
        key: key.into(),
        members,
        facts,
    };
    let pair = |key: &str, name: &str, facts| {
        let one = sized(
            &format!("{key}-0"),
            &format!("夏日企划/{name}.png"),
            (1600.0, 1200.0),
            3 * MB,
            &[],
        );
        let two = sized(
            &format!("{key}-1"),
            &format!("下载/{name} 2.png"),
            (1600.0, 1200.0),
            2 * MB,
            &[],
        );
        group(key, vec![one, two], facts)
    };
    let poster = vec![
        sized(
            "poster-0",
            "夏日企划/展览海报.png",
            (3000.0, 4000.0),
            68 * MB / 10,
            &["海报", "绿色"],
        ),
        sized(
            "poster-1",
            "下载/展览海报 (1).jpg",
            (900.0, 1200.0),
            210 * 1024,
            &["参考"],
        ),
    ];
    let mut dusk = pair("dusk", "山谷黄昏", facts(true, true, true));
    dusk.facts.seconds_apart = Some(2);
    let third = sized(
        "dusk-2",
        "风景/山谷黄昏 3.png",
        (1600.0, 1200.0),
        2 * MB,
        &["黄昏"],
    );
    dusk.members.push(third);
    SimilarPictures {
        groups: vec![
            group("poster", poster, facts(false, true, false)),
            pair("street", "雨夜街道", facts(false, false, true)),
            pair("face", "人物参考 02", facts(true, true, true)),
            pair("plant", "盆栽上色", facts(true, true, true)),
            dusk,
            pair("grid", "几何纹样", facts(true, true, false)),
        ],
        pending: 0,
        total: 1284,
        reading: false,
        unseen: None,
        managed_by: None,
    }
}
