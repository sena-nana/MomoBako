//! 样张右下角的字号，和全屏的单子：字重、字号、行距、方向、纸和墨。选了就换，单子留着。

use nana_ui::runtime::view::{AnyView, IntoView, Signal, computed, dynamic, widget};
use nana_ui::runtime::{AlignSpec, PopoverAlignment, RadiusTier, SemanticColorRole};
use nana_ui_core::{SemanticColor, SpacingStep};

use super::look::{FontView, Weights};
use super::sample::CHIP;
use super::ways::SIZES;
use super::{FontMessage, PaperPick, font_message};
use crate::book_text::Leading;
use crate::shell::files_view::style;
use crate::shell::image_view::{ImageViewMessage, dark_colors, image_message};
use crate::shell::media_page::controls::{
    Slide, measured, segment, segments, slide_end, slider, swatch, swatches,
};
use crate::shell::media_page::menu::{self, Drop};
use crate::shell::read_page::paint;
use crate::theme_map::tiers::{self, Edge};

/// 单子里面的宽。
const WIDTH: f32 = 272.0;
/// 单子离字号按钮多远。
const GAP: f32 = 8.0;

/// 样张右下角的字号。
pub(super) fn size(view: Signal<FontView>) -> AnyView {
    let open = move || view.with(|view| view.menu);
    let shown = computed(open);
    let body = dynamic(shown, move |open: &bool| match open {
        true => menu::sheet("font-size", vec![size_part(view)]),
        false => ().into_any(),
    });
    let words = move || view.with(|view| view.size.to_string());
    let button = menu::drop(
        Drop {
            key: "font-size-menu",
            alignment: PopoverAlignment::End,
            width: WIDTH,
            words: 64.0,
            gap: GAP,
        },
        words,
        move || format!("字号，现在是 {}", words()),
        open,
        body,
        |open| image_message(ImageViewMessage::MenuToggled(open)),
    );
    let chip = style::row(SpacingStep::Xs)
        .align(AlignSpec::Center)
        .grow(0.0)
        .shrink(0.0)
        .radius(RadiusTier::Full)
        .with_layout(|layout| {
            layout.paint_colors.background = Some(CHIP);
            tiers::padding(layout, &Edge::X, SpacingStep::Xs);
        });
    widget(chip)
        .theme_colors(dark_colors().with(
            SemanticColorRole::OnMedia,
            SemanticColor::rgb8(0xff, 0xff, 0xff),
        ))
        .children((button,))
        .into_any()
}

/// 全屏的单子，按钮上写着「600，152，横排」。
pub(super) fn all(view: Signal<FontView>) -> AnyView {
    let words = move || {
        view.with(|view| {
            if view.cut.is_none() {
                return String::new();
            }
            let weight = view.weights.as_ref();
            let weight = weight.map(|one| format!("{}，", one.at.round()));
            let way = if view.upright { "竖排" } else { "横排" };
            format!("{}{}，{way}", weight.unwrap_or_default(), view.size)
        })
    };
    let open = move || view.with(|view| view.menu);
    // 一族的文件陆续打开，字重多了几档时重建，选了什么只改样子。
    let shown = computed(move || {
        view.with(|view| {
            view.menu.then(|| {
                view.weights
                    .clone()
                    .map(|weights| Weights { at: 0.0, ..weights })
            })
        })
    });
    let body = dynamic(shown, move |shown: &Option<Option<Weights>>| match shown {
        Some(weights) => panel(view, weights.as_ref()),
        None => ().into_any(),
    });
    menu::drop(
        Drop {
            key: "font-ways",
            alignment: PopoverAlignment::Center,
            width: WIDTH,
            words: 200.0,
            gap: menu::GAP,
        },
        words,
        move || format!("怎么排，现在是{}", words()),
        open,
        body,
        |open| image_message(ImageViewMessage::MenuToggled(open)),
    )
}

/// 字号那一段。
fn size_part(view: Signal<FontView>) -> AnyView {
    let slide = Slide {
        key: "font-size-slider",
        label: "字号",
        least: f64::from(SIZES.0),
        most: f64::from(SIZES.1),
        step: 1.0,
        live: true,
    };
    let ends = [SIZES.0, SIZES.1].map(|end| slide_end(end.to_string(), 12.0));
    let slider = slider(
        slide,
        ends,
        Default::default(),
        move || view.with(|view| f64::from(view.size)),
        |size| font_message(FontMessage::Size(size.round() as u16)),
    );
    measured(
        "字号",
        move || view.with(|view| view.size.to_string()),
        slider,
    )
}

/// 字重那一段。
fn weight_part(view: Signal<FontView>, weights: &Weights) -> AnyView {
    let slide = Slide {
        key: "font-weight-slider",
        label: "字重",
        least: f64::from(weights.least),
        most: f64::from(weights.most),
        step: 1.0,
        // 一档一个文件的要打开别的文件，松手才换。
        live: view.with_untracked(|view| view.rows.iter().all(|row| row.key.weight.is_some())),
    };
    let ends = [weights.least, weights.most].map(|end| slide_end(end.round().to_string(), 12.0));
    let least = slide.least;
    let at = move || {
        view.with(|view| {
            let weights = view.weights.as_ref();
            weights.map_or(least, |weights| f64::from(weights.at))
        })
    };
    let slider = slider(slide, ends, weights.ticks.clone(), at, |weight| {
        font_message(FontMessage::Weight(weight as f32))
    });
    measured("字重", move || at().round().to_string(), slider)
}

fn panel(view: Signal<FontView>, weights: Option<&Weights>) -> AnyView {
    let leadings = [
        ("font-leading-tight", "紧", Leading::Tight),
        ("font-leading-normal", "适中", Leading::Normal),
        ("font-leading-loose", "松", Leading::Loose),
    ]
    .map(|(key, name, one)| {
        let picked = move || view.with(|view| view.leading == one);
        segment(key, name, picked, move || {
            font_message(FontMessage::Leading(one))
        })
    });
    let ways = [
        ("font-across", "横排", false),
        ("font-upright", "竖排", true),
    ]
    .map(|(key, name, one)| {
        let picked = move || view.with(|view| view.upright == one);
        segment(key, name, picked, move || {
            font_message(FontMessage::Upright(one))
        })
    });
    let papers = PaperPick::ALL.map(|(key, name, one)| {
        let halves = [false, true].map(|dark| paint(one.paper(dark).paper, 1.0));
        let picked = move || view.with(|view| view.picked_paper == one);
        swatch(key, name, picked, halves, move || {
            font_message(FontMessage::Paper(one))
        })
    });
    let mut parts = Vec::new();
    parts.extend(weights.map(|weights| weight_part(view, weights)));
    parts.push(size_part(view));
    parts.push(menu::titled("行距", segments("行距", Vec::from(leadings))));
    parts.push(menu::titled("方向", segments("方向", Vec::from(ways))));
    parts.push(menu::titled("纸和墨", swatches(Vec::from(papers))));
    menu::sheet("font-ways", parts)
}
