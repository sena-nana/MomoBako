//! 看图的对照场景：打开时适合窗口、放大到原始大小、全屏。
//!
//! 列表里混着图片、音频、视频和番剧，前后素材那一排照这个顺序。

use std::collections::BTreeMap;

use serde_json::json;

use super::super::files::FileRow;
use super::super::image_view::{ImageViewMessage, image_message};
use super::super::{InspectEffect, PreviewPixels, ShellMessage, ShellViewModel};
use super::Scene;
use super::base_scene::{NOW, tagged_file};
use super::player_scenes::{preview_scene_with, take_effect};
use crate::backend::services::repository::FilePreviewSourceResponse;

const PATH: &str = "人物参考 04.png";
const WIDTH: u32 = 800;
const HEIGHT: u32 = 1000;

pub(super) const SCENES: &[Scene] = &[
    ("image-fit", || image(&[])),
    ("image-zoom", || {
        image(&[
            // 先给一个舞台，点「原始大小」才有得算；截图时换成真的尺寸。
            ImageViewMessage::StageSized {
                full: false,
                width: 754.0,
                height: 600.0,
            },
            ImageViewMessage::Actual,
            ImageViewMessage::Center { x: 0.5, y: 0.3 },
        ])
    }),
    ("image-full", || image(&[ImageViewMessage::EnterFull])),
];

fn image(messages: &[ImageViewMessage]) -> ShellViewModel {
    let mut model = preview_scene_with(
        PATH,
        2_400_000,
        &[
            ("width", json!(WIDTH)),
            ("height", json!(HEIGHT)),
            (
                "thumbnailPalette",
                json!(["#F3C9C4", "#B3434A", "#5B2333", "#FDF1EC"]),
            ),
            ("rating", json!(4)),
        ],
    );
    let current = model
        .files
        .rows
        .iter()
        .position(|row| row.path == PATH)
        .expect("图片在列表里");
    let current = model.files.rows.remove(current);
    let others = |names: &[&str]| {
        names
            .iter()
            .map(|name| FileRow::from_entry(&tagged_file(name, 1, &[], BTreeMap::new())))
            .collect::<Vec<_>>()
    };
    let mut rows = others(&[
        "夏日海报.png",
        "雨夜书店.mp3",
        "海边延时.mp4",
        "盆栽线稿.png",
    ]);
    rows.push(current);
    rows.extend(others(&[
        "晨雾山谷.png",
        "色块练习.png",
        "雾港列车 01.mkv",
        "城市白噪音.mp3",
        "盆栽上色.png",
        "海报草稿.png",
        "说明.md",
    ]));
    model.files.rows = rows;
    let (repo_id, path) = take_effect(&mut model, |effect| match effect {
        InspectEffect::LoadImage { repo_id, path } => Some((repo_id, path)),
        _ => None,
    })
    .expect("读图片");
    model.reduce(ShellMessage::PreviewPixelsLoaded {
        source: FilePreviewSourceResponse {
            repo_id,
            path,
            token: "image".into(),
            local_path: None,
            media_type: "image/png".into(),
            size_bytes: 2_400_000,
            modified_at: Some(NOW.into()),
        },
        pixels: Ok(portrait()),
    });
    // 离屏没有宿主纹理，直接画像素。
    model.inspect.preview_token = None;
    for message in messages {
        model.reduce(image_message(*message));
    }
    model
}

/// 一张平涂的人像：底色、肩、脸和头发。
fn portrait() -> PreviewPixels {
    let ellipse = |x: f32, y: f32, center: (f32, f32), radius: (f32, f32)| {
        ((x - center.0) / radius.0).powi(2) + ((y - center.1) / radius.1).powi(2) <= 1.0
    };
    let mut rgba = Vec::with_capacity((WIDTH * HEIGHT * 4) as usize);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let (x, y) = (x as f32, y as f32);
            let color = if ellipse(x, y, (400.0, 330.0), (215.0, 150.0)) {
                [0xfd, 0xf1, 0xec]
            } else if ellipse(x, y, (400.0, 450.0), (190.0, 180.0)) {
                [0x5b, 0x23, 0x33]
            } else if ellipse(x, y, (400.0, 1000.0), (320.0, 340.0)) {
                [0xb3, 0x43, 0x4a]
            } else {
                [0xf3, 0xc9, 0xc4]
            };
            rgba.extend_from_slice(&color);
            rgba.push(0xff);
        }
    }
    PreviewPixels {
        natural: None,
        width: WIDTH,
        height: HEIGHT,
        rgba,
    }
}
