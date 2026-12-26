//! 设计稿的预览：画面用看图的舞台（`image_view.rs`），这里管画面以外的——图层、画板、用到的字体、
//! 前几稿、旁边导出的图和链接的文件。
//!
//! 文件由设计稿插件打开和画（清单 `contributes.designReader`）。点一层就把舞台上的图换成单独那一层，大小一样，
//! 缩放和位置都不动；点一块画板给它描边，连点两下放大到它。
//! - `design_page/look.rs`：右栏要写的投影；
//! - `design_page/near.rs`：同一稿件的前几稿和旁边导出的图；
//! - `design_page/boards.rs`：铺在画板下面的白纸、名字和描边；
//! - `design_page/aside.rs`：右栏的画法。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::beside::{self, extension};
use super::font_page::LoadedFont;
use super::plugin_ui::UiPlace;
use super::{PreviewPixels, ShellMessage, ShellViewModel, image_view, read_page};
use crate::backend::services::mutsuki_host::{DesignFile, DesignLayer, DesignPicture};

mod aside;
mod boards;
mod look;
mod near;

pub(super) use aside::aside;
pub(super) use boards::{BoardsView, over as over_boards};
pub(super) use look::{DesignSignals, facts};
use near::Near;

/// 图层的小图多大。
const THUMB_EDGE: u32 = 64;
/// 图层先列这么多行，点了再全列。
const FIRST_ROWS: usize = 40;
/// 图层不超过这么多时，组一开始就是展开的。
const FEW_LAYERS: usize = 24;
/// 最多登记几款库里的字体来写样张。
const MAX_SAMPLES: usize = 12;

#[derive(Clone, Debug)]
pub enum DesignMessage {
    /// 打开了一个文件。
    Opened {
        ask: u64,
        path: String,
        result: Result<Arc<DesignFile>, String>,
    },
    Retry,
    /// 只看这一层；已经只看它时回到整张。
    Layer(String),
    /// 回到整张。
    Whole,
    /// 单独画好的一层，给舞台用。
    LayerDrawn {
        ask: u64,
        layer: String,
        result: Result<PreviewPixels, String>,
    },
    /// 图层的小图，`Err` 是画不出来。
    ThumbDrawn {
        ask: u64,
        layer: String,
        result: Result<String, String>,
    },
    /// 展开或收起一组。
    Fold(String),
    /// 把图层都列出来。
    AllLayers,
    /// 库里的一款字体登记好了。
    FontRead {
        ask: u64,
        path: String,
        result: Result<LoadedFont, String>,
    },
    /// 点了画面的这里，按整张宽高的比例。
    Pick {
        x: f32,
        y: f32,
    },
    /// 展开或收起前几稿。
    Drafts,
    /// 打开右栏里的一个文件，资源库里的路径。
    Open(String),
}

pub(crate) fn design_message(message: DesignMessage) -> ShellMessage {
    ShellMessage::Design(message)
}

/// 归约留下、交给派发执行的事。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum DesignEffect {
    Open {
        ask: u64,
        repo_id: String,
        path: String,
        retry: bool,
    },
    /// 单独画一层。`thumb` 有值时是小图的边长。
    Layer {
        ask: u64,
        repo_id: String,
        path: String,
        layer: String,
        thumb: Option<u32>,
    },
    Font {
        ask: u64,
        repo_id: String,
        path: String,
    },
}

/// 打开到哪一步。
#[derive(Clone, Debug)]
enum Opening {
    Asked(u64),
    Ready(Arc<DesignFile>),
    Failed(String),
}

/// 一张图层小图。
#[derive(Clone, Debug, PartialEq)]
enum Thumb {
    Asked(u64),
    /// PNG data URL。
    Drawn(String),
    Failed,
}

/// 只看一层时，舞台上换下来的整张。
#[derive(Clone, Debug)]
struct Kept {
    token: Option<String>,
    pixels: PreviewPixels,
}

/// 只看的那一层。
#[derive(Clone, Debug)]
struct Solo {
    layer: String,
    ask: u64,
    /// 画好、已经换上舞台。
    drawn: bool,
}

/// 设计稿页的状态。
#[derive(Clone, Debug, Default)]
pub struct DesignState {
    repo_id: String,
    path: String,
    /// 打开时的修改时间；变了要重新打开。
    stamp: String,
    opening: Option<Opening>,
    solo: Option<Solo>,
    kept: Option<Kept>,
    /// 展开的组。
    open: BTreeSet<String>,
    all_layers: bool,
    thumbs: BTreeMap<String, Thumb>,
    /// 库里的字体，键是路径；登记不了的是空的。
    fonts: BTreeMap<String, Option<LoadedFont>>,
    font_asked: Option<u64>,
    /// 描着边的画板。
    board: Option<usize>,
    drafts: bool,
    near: Near,
    asks: u64,
    effects: Vec<DesignEffect>,
}

impl DesignState {
    pub(crate) fn take_effects(&mut self) -> Vec<DesignEffect> {
        std::mem::take(&mut self.effects)
    }

    fn design(&self) -> Option<&Arc<DesignFile>> {
        match self.opening.as_ref()? {
            Opening::Ready(design) => Some(design),
            Opening::Asked(_) | Opening::Failed(_) => None,
        }
    }

    fn next(&mut self) -> u64 {
        self.asks += 1;
        self.asks
    }

    fn ask(&mut self, retry: bool) {
        let ask = self.next();
        self.effects.push(DesignEffect::Open {
            ask,
            repo_id: self.repo_id.clone(),
            path: self.path.clone(),
            retry,
        });
        self.opening = Some(Opening::Asked(ask));
    }

    /// 换了文件或者离开，只留请求的编号，晚到的结果认不成新的。
    fn close(&mut self) {
        *self = Self {
            asks: self.asks,
            ..Self::default()
        };
    }

    /// 现在列出来的图层。
    ///
    /// 算法：图层从上到下平铺，组在它里面的图层前面、层级比它小；走一遍，遇到收着的组就跳过后面所有层级比它大的。
    fn rows(&self) -> Vec<&DesignLayer> {
        let Some(design) = self.design() else {
            return Vec::new();
        };
        let mut closed = None;
        let mut rows = Vec::new();
        for layer in &design.layers {
            if closed.is_some_and(|level| layer.level > level) {
                continue;
            }
            closed =
                (layer.kind == "group" && !self.open.contains(&layer.id)).then_some(layer.level);
            rows.push(layer);
        }
        rows
    }

    /// 露着的那几行。
    fn shown_rows(&self) -> Vec<&DesignLayer> {
        let mut rows = self.rows();
        if !self.all_layers {
            rows.truncate(FIRST_ROWS);
        }
        rows
    }
}

/// 正在预览的是设计稿插件认的文件，画面归宿主画。
pub(super) fn shown(model: &ShellViewModel) -> bool {
    image_view::showing_image(model)
        && model.plugin_ui.surface(&UiPlace::Preview).is_none()
        && model
            .inspect
            .open_path()
            .is_some_and(|path| read_page::declares(model, "designReader", extension(path), false))
}

/// 打开好了的设计稿。
fn design(model: &ShellViewModel) -> Option<&Arc<DesignFile>> {
    let design = model.designs.design()?;
    shown(model).then_some(design)
}

/// 右栏已经写了的字段。
pub(super) fn drawn_fields(model: &ShellViewModel) -> &'static [&'static str] {
    if design(model).is_none() {
        return &[];
    }
    &[
        "width",
        "height",
        "format",
        "tool",
        "colorMode",
        "artboards",
        "requiredFonts",
        "draftTitle",
        "draftNumber",
    ]
}

/// 舞台上这一点（按整张宽高的比例）是哪块画板，和它按比例的位置。后画的在上面，从后往前找。
fn board_at(design: &DesignFile, x: f32, y: f32) -> Option<(usize, [f32; 4])> {
    let boards = design.boards.iter().enumerate().rev();
    boards
        .map(|(index, board)| (index, boards::place(design, board)))
        .find(|(_, [left, top, width, height])| {
            (*left..left + width).contains(&x) && (*top..top + height).contains(&y)
        })
}

/// 连点两下时要放大到的那块画板。只有一块时照旧放到原始大小。
pub(super) fn board_under(model: &ShellViewModel, x: f32, y: f32) -> Option<[f32; 4]> {
    let design = design(model).filter(|design| design.boards.len() > 1)?;
    board_at(design, x, y).map(|(_, place)| place)
}

/// 有好几块画板：舞台是灰的，画板在上面铺开。
pub(super) fn spread_out(model: &ShellViewModel) -> bool {
    design(model)
        .is_some_and(|design| design.boards.len() > 1 && design.picture == DesignPicture::Full)
}

pub(super) fn reduce(model: &mut ShellViewModel, message: DesignMessage) {
    let state = &mut model.designs;
    match message {
        DesignMessage::Opened { ask, path, result } => {
            if !matches!(state.opening, Some(Opening::Asked(id)) if id == ask) {
                eprintln!("Nana 忽略过期的设计稿：{path}");
                return;
            }
            state.opening = Some(match result {
                Ok(design) => {
                    if design.layers.len() <= FEW_LAYERS {
                        let groups = design.layers.iter().filter(|layer| layer.kind == "group");
                        state.open = groups.map(|layer| layer.id.clone()).collect();
                    }
                    Opening::Ready(design)
                }
                Err(reason) => {
                    eprintln!("Nana 打不开设计稿 {path}：{reason}");
                    Opening::Failed(reason)
                }
            });
        }
        DesignMessage::Retry => {
            if matches!(state.opening, Some(Opening::Failed(_))) {
                state.ask(true);
            }
        }
        DesignMessage::Layer(layer) => {
            if state.solo.as_ref().is_some_and(|solo| solo.layer == layer) {
                show_whole(model);
                return;
            }
            let drawable = state.design().is_some_and(|design| {
                let mut layers = design.layers.iter();
                layers.any(|one| one.id == layer && one.drawable)
            });
            if !drawable {
                eprintln!("Nana 这一层不能单独看：{layer}");
                return;
            }
            let ask = state.next();
            state.effects.push(DesignEffect::Layer {
                ask,
                repo_id: state.repo_id.clone(),
                path: state.path.clone(),
                layer: layer.clone(),
                thumb: None,
            });
            state.solo = Some(Solo {
                layer,
                ask,
                drawn: false,
            });
        }
        DesignMessage::Whole => show_whole(model),
        DesignMessage::LayerDrawn { ask, layer, result } => layer_drawn(model, ask, &layer, result),
        DesignMessage::ThumbDrawn { ask, layer, result } => {
            if state.thumbs.get(&layer) != Some(&Thumb::Asked(ask)) {
                return;
            }
            let thumb = match result {
                Ok(url) => Thumb::Drawn(url),
                Err(error) => {
                    eprintln!("Nana 画不出图层的小图 {layer}：{error}");
                    Thumb::Failed
                }
            };
            state.thumbs.insert(layer, thumb);
        }
        DesignMessage::Fold(group) => {
            if !state.open.remove(&group) {
                state.open.insert(group);
            }
        }
        DesignMessage::AllLayers => state.all_layers = true,
        DesignMessage::FontRead { ask, path, result } => {
            if state.font_asked != Some(ask) {
                return;
            }
            state.font_asked = None;
            if let Err(error) = &result {
                eprintln!("Nana 登记不了设计稿用的字体 {path}：{error}");
            }
            state.fonts.insert(path, result.ok());
        }
        DesignMessage::Pick { x, y } => {
            let picked = state.design().filter(|design| design.boards.len() > 1);
            state.board = picked.and_then(|design| board_at(design, x, y).map(|(index, _)| index));
        }
        DesignMessage::Drafts => state.drafts = !state.drafts,
        DesignMessage::Open(path) => {
            let repo_id = state.repo_id.clone();
            let known = near::asset_of(state, &path);
            beside::open(model, &repo_id, &path, known.as_deref());
        }
    }
}

/// 单独的一层画好了：换上舞台，整张先收着。
fn layer_drawn(
    model: &mut ShellViewModel,
    ask: u64,
    layer: &str,
    result: Result<PreviewPixels, String>,
) {
    let state = &mut model.designs;
    let Some(solo) = state.solo.as_mut().filter(|solo| solo.ask == ask) else {
        return;
    };
    let pixels = match result {
        Ok(pixels) => pixels,
        Err(error) => {
            eprintln!("Nana 画不出这一层 {layer}：{error}");
            state.thumbs.insert(layer.to_string(), Thumb::Failed);
            show_whole(model);
            return;
        }
    };
    let Some(before) = model.inspect.preview_pixels.replace(pixels) else {
        // 整张还没画出来，先不换：这一层留着会让人以为就是整张。
        model.inspect.preview_pixels = None;
        state.solo = None;
        return;
    };
    solo.drawn = true;
    let token = model
        .inspect
        .preview_token
        .replace(format!("design-layer:{ask}"));
    // 从一层换到另一层时，收着的还是整张。
    state.kept.get_or_insert(Kept {
        token,
        pixels: before,
    });
}

/// 整张换回舞台。
fn show_whole(model: &mut ShellViewModel) {
    let state = &mut model.designs;
    state.solo = None;
    if let Some(kept) = state.kept.take() {
        model.inspect.preview_pixels = Some(kept.pixels);
        model.inspect.preview_token = kept.token;
    }
}

/// 归约收尾：换了文件就打开，离开就放掉；露出来的图层一张一张要小图，库里的字体一款一款登记。
pub(super) fn settle(model: &mut ShellViewModel) {
    if !shown(model) {
        if !model.designs.path.is_empty() {
            model.designs.close();
            beside::clear(model);
        }
        return;
    }
    let path = model.inspect.open_path().unwrap_or_default().to_string();
    let repo_id = model
        .inspect
        .current_repo_id()
        .or(model.workspace.active_repo_id.as_deref())
        .unwrap_or_default()
        .to_string();
    // 详情读回来以后才知道修改时间，换文件的那一会儿事实还是上一个的。
    let stamp = model
        .inspect
        .current_asset_id()
        .map(|_| model.inspect.facts.modified_at.clone())
        .unwrap_or_default();
    let state = &mut model.designs;
    if state.repo_id != repo_id || state.path != path {
        state.close();
        state.repo_id = repo_id;
        state.path = path;
    }
    if !stamp.is_empty() && state.stamp != stamp {
        if !state.stamp.is_empty() {
            // 文件改过了：先换回整张，画面由看图重新解，图层重新读。
            show_whole(model);
            model.designs.opening = None;
            model.designs.thumbs.clear();
        }
        model.designs.stamp = stamp;
    }
    let state = &mut model.designs;
    if state.opening.is_none() {
        state.ask(false);
    }
    // 看图把整张重新解出来了，换下来的那份不再对得上。
    let layered = |token: &String| token.starts_with("design-layer:");
    if state.kept.is_some() && !model.inspect.preview_token.as_ref().is_none_or(layered) {
        state.kept = None;
        state.solo = None;
    }
    want_thumb(state);
    want_font(state);
    near::settle(model);
}

/// 一次只要一张小图，免得插件排一长队。
fn want_thumb(state: &mut DesignState) {
    let asked = |thumb: &Thumb| matches!(thumb, Thumb::Asked(_));
    if state.thumbs.values().any(asked) {
        return;
    }
    let next = state.shown_rows().into_iter().find_map(|layer| {
        let bare = layer.drawable && !state.thumbs.contains_key(&layer.id);
        bare.then(|| layer.id.clone())
    });
    let Some(layer) = next else {
        return;
    };
    let ask = state.next();
    state.thumbs.insert(layer.clone(), Thumb::Asked(ask));
    state.effects.push(DesignEffect::Layer {
        ask,
        repo_id: state.repo_id.clone(),
        path: state.path.clone(),
        layer,
        thumb: Some(THUMB_EDGE),
    });
}

/// 库里有的字体一款一款登记，用来写样张。
fn want_font(state: &mut DesignState) {
    if state.font_asked.is_some() || state.fonts.len() >= MAX_SAMPLES {
        return;
    }
    let next = state.design().and_then(|design| {
        let mut found = design.fonts.iter().filter_map(|font| font.found.as_ref());
        let font = found.find(|font| !state.fonts.contains_key(&font.path))?;
        Some(font.path.clone())
    });
    let Some(path) = next else {
        return;
    };
    let ask = state.next();
    state.font_asked = Some(ask);
    state.effects.push(DesignEffect::Font {
        ask,
        repo_id: state.repo_id.clone(),
        path,
    });
}

#[cfg(test)]
mod tests;
