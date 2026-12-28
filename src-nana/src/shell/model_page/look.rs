//! 模型页各处要画的，和它们的常驻信号。

use nana_ui::runtime::view::{Signal, signal};

use super::pictures::Pictures;
use super::ways::{Back, Show, is_dark};
use super::{ModelState, Opening, shown};
use crate::backend::services::mutsuki_host::UpAxis;
use crate::book_text::Paper;
use crate::model_view::{Outline, outline};
use crate::shell::ShellViewModel;
use crate::shell::inspect::PreviewBody;
use crate::shell::inspect_view::preview_title;
use crate::shell::plugin_ui::grouped;
use crate::shell::read_page::Look;

/// 光偏多少以内算正常。
const EVEN: f32 = 0.08;

/// 画面和单子要画的。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ModelView {
    /// 打开好了，而且画面现在归这一份。
    pub ready: bool,
    pub show: Show,
    pub light: f32,
    pub up: UpAxis,
    pub draw_sides: bool,
    pub back: Back,
    /// 底色和压在上面的字色。
    pub paper: Paper,
    /// 单子按钮上的字。
    pub words: String,
    /// 全屏左下角的一句。
    pub name: String,
    /// 单子开着。
    pub menu: bool,
    /// 看不到模型时说为什么，和能不能重试。
    pub note: String,
    pub retry: bool,
    /// 要画的外框。
    pub outline: Option<Outline>,
    /// 宽、深、高旁边写的字。
    pub sides: [String; 3],
}

impl ModelView {
    /// `full` 是全屏还是页面上那一份。
    fn project(model: &ShellViewModel, full: bool) -> Self {
        let state = &model.models;
        let ways = &state.ways;
        let on = shown(model);
        let here = model.image_view.is_full() == full;
        let loaded = state.model().filter(|_| on);
        let up = state.up();
        let (_, bottom) = ways.backdrop(full, model.read.dark());
        let ink = if is_dark(bottom) {
            [0xf0, 0xf0, 0xf2]
        } else {
            [0x1a, 0x1a, 0x1f]
        };
        let (note, retry) = if on { note(model) } else { Default::default() };
        let drawn = loaded.filter(|_| full && here && ways.sides);
        let written = |(sides, unit): ([String; 3], &str)| {
            sides.map(|side| format!("{side} {unit}").trim_end().to_string())
        };
        Self {
            ready: loaded.is_some() && here,
            show: ways.show,
            light: ways.light,
            up,
            draw_sides: ways.sides,
            back: ways.back,
            paper: Paper { paper: bottom, ink },
            words: words(state, full),
            name: loaded
                .map(|loaded| {
                    let faces = grouped(loaded.info().triangles as i64);
                    format!("{}，{faces} 个面", preview_title(model, &state.path))
                })
                .unwrap_or_default(),
            menu: model.image_view.menu_open() && here,
            note,
            retry,
            outline: drawn.and_then(|loaded| {
                let camera = state.camera(full)?;
                outline(&camera, loaded.half(up), state.stage(full))
            }),
            sides: drawn
                .map(|loaded| written(loaded.sides(up)))
                .unwrap_or_default(),
        }
    }

    pub(super) fn look(&self) -> Look {
        Look {
            paper: Some(self.paper),
            strip: false,
        }
    }
}

/// 「贴图，正常光」；全屏时画着尺寸就写「白模，画出尺寸」。
fn words(state: &ModelState, full: bool) -> String {
    if state.model().is_none() {
        return String::new();
    }
    let ways = &state.ways;
    let light = match ways.light {
        _ if full && ways.sides => "画出尺寸",
        light if light < -EVEN => "光从左边来",
        light if light > EVEN => "光从右边来",
        _ => "正常光",
    };
    format!("{}，{light}", ways.show.name())
}

/// 看不到模型时的一句话。
fn note(model: &ShellViewModel) -> (String, bool) {
    if let PreviewBody::Failed(reason) = &model.inspect.body {
        return (reason.clone(), false);
    }
    match &model.models.opening {
        Some(Opening::Ready(_)) => Default::default(),
        Some(Opening::Failed(reason)) => (reason.clone(), true),
        Some(Opening::Asked(_)) | None => ("正在打开…".into(), false),
    }
}

/// 常驻信号。
#[derive(Clone, Copy)]
pub(in crate::shell) struct ModelSignals {
    pub(super) view: Signal<ModelView>,
    /// 右栏里的尺寸和贴图，全屏时没有。
    pub(super) pictures: Signal<Pictures>,
    pub(super) full: bool,
}

impl ModelSignals {
    pub(in crate::shell) fn new(model: &ShellViewModel, full: bool) -> Self {
        Self {
            view: signal(ModelView::project(model, full)),
            pictures: signal(Pictures::project(model)),
            full,
        }
    }

    pub(in crate::shell) fn write(&self, model: &ShellViewModel) {
        self.view
            .try_set_if_changed(ModelView::project(model, self.full));
        if !self.full {
            self.pictures.try_set_if_changed(Pictures::project(model));
        }
    }
}
