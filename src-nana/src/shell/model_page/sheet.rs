//! 右下角的单子。页面上有显示、光和朝上的轴，全屏多了尺寸和背景。选了就换，单子留着。

use nana_ui::runtime::PopoverAlignment;
use nana_ui::runtime::view::{AnyView, IntoView, Signal, computed, dynamic};

use super::look::ModelView;
use super::ways::{Back, Show};
use super::{ModelMessage, model_message};
use crate::backend::services::mutsuki_host::UpAxis;
use crate::shell::image_view::{ImageViewMessage, image_message};
use crate::shell::media_page::controls::{
    Slide, segment, segments, slide_end, slider, swatch, swatches,
};
use crate::shell::media_page::menu::{self, Drop};
use crate::shell::read_page::paint;

/// 单子里面的宽。
const WIDTH: f32 = 272.0;
/// 页面上的单子离按钮多远。
const NEAR: f32 = 8.0;

/// 写着现在怎么看的按钮，点开是单子。
pub(super) fn menu(view: Signal<ModelView>, full: bool) -> AnyView {
    let words = move || view.with(|view| view.words.clone());
    let open = move || view.with(|view| view.menu);
    let body = dynamic(computed(open), move |open: &bool| match open {
        true => panel(view, full),
        false => ().into_any(),
    });
    menu::drop(
        Drop {
            key: "model-ways",
            alignment: PopoverAlignment::End,
            width: WIDTH,
            words: 200.0,
            gap: if full { menu::GAP } else { NEAR },
        },
        words,
        move || format!("怎么看，现在是{}", words()),
        open,
        body,
        |open| image_message(ImageViewMessage::MenuToggled(open)),
    )
}

fn panel(view: Signal<ModelView>, full: bool) -> AnyView {
    let shows = Show::ALL.map(|(key, name, one)| {
        let picked = move || view.with(|view| view.show == one);
        segment(key, name, picked, move || {
            model_message(ModelMessage::Show(one))
        })
    });
    let light = slider(
        Slide {
            key: "model-light",
            label: "光从哪边来",
            least: -1.0,
            most: 1.0,
            step: 0.02,
            live: true,
        },
        ["左", "右"].map(|end| slide_end(end, 13.0)),
        Default::default(),
        move || view.with(|view| f64::from(view.light)),
        |light| model_message(ModelMessage::Light(light as f32)),
    );
    let axes = [
        ("model-up-y", "Y", UpAxis::Y),
        ("model-up-z", "Z", UpAxis::Z),
    ]
    .map(|(key, name, one)| {
        let picked = move || view.with(|view| view.up == one);
        segment(key, name, picked, move || {
            model_message(ModelMessage::Up(one))
        })
    });
    let mut parts = vec![
        menu::titled("显示", segments("显示", Vec::from(shows))),
        menu::titled("光从哪边来", light),
        menu::titled("朝上的轴", segments("朝上的轴", Vec::from(axes))),
    ];
    if full {
        let sides = [
            ("model-sides-off", "不画", false),
            ("model-sides-on", "画出来", true),
        ]
        .map(|(key, name, one)| {
            let picked = move || view.with(|view| view.draw_sides == one);
            segment(key, name, picked, move || {
                model_message(ModelMessage::Sides(one))
            })
        });
        let backs = Back::ALL.map(|(key, name, one)| {
            let halves = [false, true].map(|dark| {
                let (top, _) = one.colors(dark);
                paint(top, 1.0)
            });
            let picked = move || view.with(|view| view.back == one);
            swatch(key, name, picked, halves, move || {
                model_message(ModelMessage::Back(one))
            })
        });
        parts.push(menu::titled("尺寸", segments("尺寸", Vec::from(sides))));
        parts.push(menu::titled("背景", swatches(Vec::from(backs))));
    }
    menu::sheet("model-ways", parts)
}
