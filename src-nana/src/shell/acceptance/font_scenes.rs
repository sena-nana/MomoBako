//! 看字体的对照场景：样张和各档字重、开着单子的全屏试排、字表。
//!
//! 字体用界面自带的那份可变字体，和真的一样登记，收字的范围只写了几段。

use serde_json::json;

use super::super::font_page::{FontEffect, FontMessage, LoadedFont, PaperPick, font_message};
use super::super::image_view::{ImageViewMessage, image_message};
use super::super::{ShellMessage, ShellViewModel};
use super::Scene;
use super::group_scenes::load_plugin_uis;
#[cfg(test)]
use super::group_scenes::show_group;
use super::player_scenes::preview_scene_with;
use crate::backend::services::mutsuki_host::{
    FontAxis, FontFace, FontFile, FontInstance, GlyphBlock, GlyphSet,
};

/// 分在三个文件里的一族：名字、样式、字重。
const FAMILY: [(&str, &str, u16); 3] = [
    ("灯塔黑体-Regular.otf", "Regular", 400),
    ("灯塔黑体-Medium.otf", "Medium", 500),
    ("灯塔黑体-Bold.otf", "Bold", 700),
];

/// 全屏时写的样张。
const LETTER: &str = "信写给守灯的人\nLighthouse 1938\n潮水退了去吧";

pub(super) const SCENES: &[Scene] = &[
    ("live-font", || scene(Vec::new())),
    ("live-font-full", || {
        scene(vec![
            font_message(FontMessage::Write(LETTER.into())),
            font_message(FontMessage::Paper(PaperPick::Brick)),
            font_message(FontMessage::Weight(600.0)),
            image_message(ImageViewMessage::EnterFull),
            image_message(ImageViewMessage::MenuToggled(true)),
        ])
    }),
    ("live-font-glyphs", || {
        scene(vec![
            font_message(FontMessage::Weight(700.0)),
            font_message(FontMessage::Table(true)),
            font_message(FontMessage::Set("汉字".into())),
            font_message(FontMessage::Glyph('丈')),
        ])
    }),
];

fn scene(messages: Vec<ShellMessage>) -> ShellViewModel {
    let mut model = preview_scene_with(
        "思源黑体.ttf",
        17_800_000,
        &[
            ("libraryKind", json!("font")),
            ("family", json!("思源黑体")),
            ("style", json!("Regular")),
            ("weight", json!(400)),
            ("foundry", json!("Adobe、Google")),
            ("version", json!("2.004")),
            ("scripts", json!(["简体中文", "拉丁", "假名", "西里尔"])),
            ("glyphCoverage", json!(28_300)),
            ("license", json!("开源许可（OFL），可以商用和嵌入")),
            ("variable", json!(true)),
        ],
    );
    load_plugin_uis(&mut model);
    answer_fonts(&mut model);
    for message in messages {
        model.reduce(message);
        answer_fonts(&mut model);
    }
    model
}

/// 一族三个文件，正在看第一个，字体还没有打开。
#[cfg(test)]
pub(in crate::shell) fn family_scene() -> ShellViewModel {
    let mut model = preview_scene_with(
        FAMILY[0].0,
        9_000_000,
        &[
            ("libraryKind", json!("font")),
            ("family", json!("灯塔黑体")),
        ],
    );
    let members = FAMILY.map(|(path, ..)| (path, 0, None));
    show_group(&mut model, "字族", "灯塔黑体", None, &[], &members);
    if let Some(members) = &mut model.group_list.members {
        for member in &mut members.members {
            member.size_bytes = 9_000_000;
        }
    }
    model
}

/// 替后台任务打开字体。
pub(in crate::shell) fn answer_fonts(model: &mut ShellViewModel) {
    for effect in model.fonts.take_effects() {
        let FontEffect::Open { ask, path, .. } = effect else {
            continue;
        };
        let result = LoadedFont::register(font(&path));
        model.reduce(font_message(FontMessage::Opened { ask, path, result }));
    }
}

/// 别的场景要一款能写字的字体时用的。
pub(super) fn sample_font() -> FontFile {
    font("")
}

/// 字体插件会交出来的样子。
fn font(path: &str) -> FontFile {
    let single = FAMILY.iter().find(|(name, ..)| *name == path);
    if let Some((_, style, weight)) = single {
        let mut file = font("");
        let face = &mut file.faces[0];
        face.style = (*style).into();
        face.weight = *weight;
        face.axes.clear();
        face.instances.clear();
        return file;
    }
    let [bytes] = nana_ui_core::fonts::ui_font_sources();
    let instance = |(name, weight): (&str, u16)| FontInstance {
        name: name.into(),
        weight,
    };
    let block = |title: &str, ranges: &[(u32, u32)]| GlyphBlock {
        title: title.into(),
        ranges: ranges.to_vec(),
    };
    let sets = vec![
        GlyphSet {
            title: "拉丁".into(),
            blocks: vec![
                block("基本拉丁字母", &[(0x20, 0x7e)]),
                block("拉丁字母补充一", &[(0xa1, 0xac), (0xae, 0xff)]),
            ],
        },
        GlyphSet {
            title: "假名".into(),
            blocks: vec![
                block("平假名", &[(0x3041, 0x3096)]),
                block("片假名", &[(0x30a1, 0x30fa)]),
            ],
        },
        GlyphSet {
            title: "汉字".into(),
            blocks: vec![block("中日韩统一表意文字", &[(0x4e00, 0x9fa5)])],
        },
        GlyphSet {
            title: "标点和符号".into(),
            blocks: vec![block("中日韩符号和标点", &[(0x3001, 0x3011)])],
        },
    ];
    let count = |block: &GlyphBlock| {
        let ranges = block.ranges.iter();
        ranges.map(|(first, last)| last - first + 1).sum::<u32>()
    };
    let glyphs = sets
        .iter()
        .flat_map(|set| &set.blocks)
        .map(count)
        .sum::<u32>();
    FontFile {
        faces: vec![FontFace {
            family: "Noto Sans SC".into(),
            style: "Regular".into(),
            weight: 400,
            glyphs: glyphs as _,
            axes: vec![FontAxis {
                tag: "wght".into(),
                name: "字重".into(),
                min: 400.0,
                default: 400.0,
                max: 700.0,
            }],
            instances: [
                ("Regular", 400),
                ("Medium", 500),
                ("SemiBold", 600),
                ("Bold", 700),
            ]
            .map(instance)
            .into(),
            sample: "海边的灯塔".into(),
            sets,
            ..FontFace::default()
        }],
        bytes: bytes.into(),
    }
}
