//! 设计稿右栏要写的，和它的常驻信号。

use nana_ui::runtime::view::{Signal, Store, signal, store};

use super::near::Draft;
use super::{DesignState, FIRST_ROWS, Opening, Thumb, design, shown};
use crate::backend::services::mutsuki_host::{DesignFile, DesignLayer, DesignPicture};
use crate::shell::ShellViewModel;
use crate::shell::beside;
use crate::shell::files_view::PreviewLook;
use crate::shell::font_page::SampleCut;
use crate::shell::row_sync::sync_rows;

/// 右栏里能点开的一张小图。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Picture {
    pub path: String,
    pub name: String,
    pub look: PreviewLook,
}

/// 一稿。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct DraftCell {
    pub picture: Picture,
    pub day: String,
    pub current: bool,
}

/// 一层。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct LayerRow {
    pub id: String,
    pub name: String,
    pub level: usize,
    /// 右边的话：「文字」「正片叠底」「35%」。
    pub note: String,
    /// 是一组时，展开着没有。
    pub open: Option<bool>,
    pub drawable: bool,
    /// 小图，还没画好或者画不出来时没有。
    pub thumb: Option<String>,
    /// 正只看着它。
    pub chosen: bool,
}

/// 用到的一款字体。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct FontLine {
    pub name: String,
    /// 库里的文件，没有时没有。
    pub path: Option<String>,
    pub sample: Option<(String, SampleCut)>,
}

/// 链接的一个文件。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Link {
    pub name: String,
    pub path: Option<String>,
}

/// 右栏要写的。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct DesignView {
    /// 看不全或读不出来时的一句话，和能不能重试。
    pub note: String,
    pub retry: bool,
    /// 「这是第 3 稿，」和「看前两稿」。
    pub draft: (String, String),
    /// 「三稿」；没有展开时是空的。
    pub draft_title: String,
    pub drafts: Vec<DraftCell>,
    /// 正只看着的那一层的名字。
    pub solo: Option<String>,
    /// 有图层。
    pub layered: bool,
    /// 没列出来的还有多少层。
    pub more: usize,
    pub fonts: Vec<FontLine>,
    pub exports: Vec<Picture>,
    pub links: Vec<Link>,
    /// 「少一个 纸纹.tif，文件夹里没找到。」
    pub lost: String,
}

impl DesignView {
    pub(super) fn project(model: &ShellViewModel) -> Self {
        let state = &model.designs;
        if !shown(model) {
            return Self::default();
        }
        let mut view = Self::default();
        if let Some(Opening::Failed(reason)) = &state.opening {
            view.note = format!("图层和字体读不出来：{reason}");
            view.retry = true;
        }
        view.exports = state
            .near
            .exports
            .iter()
            .map(|file| Picture {
                name: name_of(&file.path).to_string(),
                look: beside::look(model, &file.path),
                path: file.path.clone(),
            })
            .collect();
        let layered = state
            .design()
            .is_some_and(|design| !design.layers.is_empty());
        view.write_drafts(model, layered);
        let Some(design) = state.design() else {
            return view;
        };
        view.note = design
            .reason
            .clone()
            .unwrap_or_else(|| match design.picture {
                DesignPicture::Full => String::new(),
                DesignPicture::Preview => "只能看到文件里自带的预览图。".into(),
                DesignPicture::None => "文件里没有能看的画面。".into(),
            });
        view.write_layers(state, design);
        view.fonts = design
            .fonts
            .iter()
            .map(|font| font_line(state, font))
            .collect();
        let (lost, found): (Vec<_>, Vec<_>) = design
            .links
            .iter()
            .partition(|link| link.missing || link.path.is_none());
        view.links = found
            .into_iter()
            .map(|link| Link {
                name: name_of(&link.name).to_string(),
                path: link.asset_id.is_some().then(|| link.path.clone()).flatten(),
            })
            .collect();
        let mut names = Vec::new();
        for link in lost {
            let name = name_of(&link.name);
            if !names.contains(&name) {
                names.push(name);
            }
        }
        view.lost = missing(&names);
        view
    }

    /// 前几稿：图层列着时先写成一句，点了才排出来；没有图层时地方够，直接排。
    fn write_drafts(&mut self, model: &ShellViewModel, layered: bool) {
        let near = &model.designs.near;
        let Some(at) = near.drafts.iter().position(|draft| draft.current) else {
            return;
        };
        let count = near.drafts.len();
        if count < 2 {
            return;
        }
        let unit = &near.unit;
        let open = !layered || model.designs.drafts;
        if layered {
            let words = match near.drafts[at].number {
                Some(number) => format!("这是第 {number} {unit}，"),
                None => format!("一共 {count} {unit}，"),
            };
            let others = numeral(count - 1);
            let link = match (open, at) {
                (true, _) => "收起".to_string(),
                (false, 0) => format!("看前{others}{unit}"),
                (false, _) => format!("看另外{others}{unit}"),
            };
            self.draft = (words, link);
        }
        if !open {
            return;
        }
        self.draft_title = format!("{}{unit}", numeral(count));
        let cell = |draft: &Draft| DraftCell {
            picture: Picture {
                name: match draft.number {
                    Some(number) => format!("第 {number} {unit}"),
                    None => name_of(&draft.file.path).to_string(),
                },
                look: beside::look(model, &draft.file.path),
                path: draft.file.path.clone(),
            },
            day: draft.day.clone(),
            current: draft.current,
        };
        self.drafts = near.drafts.iter().map(cell).collect();
    }

    fn write_layers(&mut self, state: &DesignState, design: &DesignFile) {
        let solo = state.solo.as_ref().map(|solo| solo.layer.as_str());
        let named = |id: &str| design.layers.iter().find(|layer| layer.id == id);
        self.solo = solo.and_then(named).map(|layer| layer.name.clone());
        if !state.all_layers {
            self.more = state.rows().len().saturating_sub(FIRST_ROWS);
        }
        self.layered = !design.layers.is_empty();
    }
}

/// 露着的每一层。
fn layer_rows(model: &ShellViewModel) -> Vec<LayerRow> {
    if !shown(model) {
        return Vec::new();
    }
    let state = &model.designs;
    let solo = state.solo.as_ref().map(|solo| solo.layer.as_str());
    let rows = state.shown_rows().into_iter().map(|layer| LayerRow {
        id: layer.id.clone(),
        name: layer.name.clone(),
        level: layer.level,
        note: layer_note(layer),
        open: (layer.kind == "group").then(|| state.open.contains(&layer.id)),
        drawable: layer.drawable,
        thumb: match state.thumbs.get(&layer.id) {
            Some(Thumb::Drawn(url)) => Some(url.clone()),
            _ => None,
        },
        chosen: solo == Some(layer.id.as_str()),
    });
    rows.collect()
}

fn font_line(
    state: &DesignState,
    font: &crate::backend::services::mutsuki_host::DesignFont,
) -> FontLine {
    let path = font.found.as_ref().map(|found| found.path.clone());
    let family = if font.family.trim().is_empty() {
        &font.name
    } else {
        &font.family
    };
    let style = font.style.as_deref().unwrap_or_default();
    FontLine {
        name: format!("{family} {style}").trim_end().to_string(),
        sample: path
            .as_ref()
            .and_then(|path| state.fonts.get(path)?.as_ref()?.sample()),
        path,
    }
}

/// 图层右边的话，几样都有时接着写。
fn layer_note(layer: &DesignLayer) -> String {
    let kind = match layer.kind.as_str() {
        "text" => "文字",
        "adjustment" => "调整",
        _ => "",
    };
    let opacity = (layer.opacity < 99.5).then(|| format!("{}%", layer.opacity.round()));
    let parts = [
        kind.to_string(),
        layer.blend.clone().unwrap_or_default(),
        opacity.unwrap_or_default(),
        if layer.visible { "" } else { "藏着" }.to_string(),
    ];
    let parts = parts.into_iter().filter(|part| !part.is_empty());
    parts.collect::<Vec<_>>().join("，")
}

fn name_of(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// 几稿的几：十以内写汉字，二写「两」。
fn numeral(count: usize) -> String {
    const WORDS: [&str; 11] = [
        "零", "一", "两", "三", "四", "五", "六", "七", "八", "九", "十",
    ];
    WORDS
        .get(count)
        .map_or_else(|| format!(" {count} "), |word| word.to_string())
}

/// 缺的文件写成一句，多了只写头两个的名字。
fn missing(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => format!("少一个 {one}，文件夹里没找到。"),
        [first, second] => format!("少两个 {first}、{second}，文件夹里没找到。"),
        [first, second, ..] => {
            let count = names.len();
            format!("少 {count} 个，{first}、{second} 等在文件夹里没找到。")
        }
    }
}

/// 右栏头一行：「3000 × 4110，CMYK，300 dpi」，或者「6 个画板，AI，RGB」；和格式。没有打开好时没有。
pub(in crate::shell) fn facts(model: &ShellViewModel) -> Option<(String, String)> {
    let design = design(model)?;
    let boards = design.boards.len();
    let color = design.color_mode.clone().unwrap_or_default();
    let dpi = design.dpi.filter(|dpi| *dpi > 0.0);
    let parts = if boards > 1 {
        [format!("{boards} 个画板"), design.format.clone(), color]
    } else {
        let sized = design.width > 0 && design.height > 0;
        [
            sized
                .then(|| format!("{} × {}", design.width, design.height))
                .unwrap_or_default(),
            color,
            dpi.map(|dpi| format!("{} dpi", dpi.round()))
                .unwrap_or_default(),
        ]
    };
    let parts = parts.into_iter().filter(|part| !part.trim().is_empty());
    let format = if boards > 1 {
        String::new()
    } else {
        design.format.clone()
    };
    Some((parts.collect::<Vec<_>>().join("，"), format))
}

/// 常驻信号。
#[derive(Clone, Copy)]
pub(in crate::shell) struct DesignSignals {
    pub(super) view: Signal<DesignView>,
    /// 每一层的键不变，画好小图时只改那一行。
    pub(super) layers: Store<Vec<LayerRow>>,
}

impl DesignSignals {
    pub(in crate::shell) fn new(model: &ShellViewModel) -> Self {
        Self {
            view: signal(DesignView::project(model)),
            layers: store(layer_rows(model)),
        }
    }

    pub(in crate::shell) fn write(&self, model: &ShellViewModel) {
        self.view.try_set_if_changed(DesignView::project(model));
        sync_rows(
            self.layers,
            |row: &LayerRow| row.id.clone(),
            layer_rows(model),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_read_like_sentences() {
        assert_eq!(numeral(2), "两");
        assert_eq!(numeral(12), " 12 ");
        assert_eq!(missing(&["纸纹.tif"]), "少一个 纸纹.tif，文件夹里没找到。");
        let layer = DesignLayer {
            kind: "text".into(),
            opacity: 35.0,
            visible: true,
            ..DesignLayer::default()
        };
        assert_eq!(layer_note(&layer), "文字，35%");
    }
}
