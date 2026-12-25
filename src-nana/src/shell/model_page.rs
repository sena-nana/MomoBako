//! 3D 模型的预览页：左边一块能拖着转的画面，右边和别的素材一样是名字、备注和标签，再下面是用到的贴图。
//!
//! 文件由模型插件打开（清单 `contributes.modelReader`），交回来的 GLB 由宿主读成网格（`model_view.rs`），
//! 每一帧准备时画到宿主纹理上（`model_host.rs`），这里只管看哪个模型、从哪看、怎么显示。插件自己画预览的
//! 素材不用这一页。
//! - `model_page/ways.rs`：记住的显示方式、灯、尺寸线和背景；
//! - `model_page/look.rs`：要画的投影和信号；
//! - `model_page/stage.rs`：画面、尺寸线和能拖的那一层；
//! - `model_page/sheet.rs`：右下角的单子；
//! - `model_page/pictures.rs`：用到的贴图；
//! - `model_page/full.rs`：全屏。

use std::collections::BTreeMap;

use nana_ui_viewport3d::{LightRig, OrbitCamera};

use super::files::{FileContext, FileRow, FilesMessage};
use super::inspect_metadata_view::unlisted_entry;
use super::plugin_ui::UiPlace;
use super::{ShellMessage, ShellPage, ShellViewModel, files_view, inspect_view, read_page};
use crate::backend::services::mutsuki_host::UpAxis;
use crate::model_view::{LoadedModel, View};

mod full;
mod look;
mod pictures;
mod sheet;
mod stage;
mod ways;

pub(super) use full::model_full;
pub(super) use look::ModelSignals;
pub(super) use pictures::{covers, pictures as picture_list, sides};
pub(super) use stage::{SURFACE, page};
use ways::Back;
pub(crate) use ways::Show;
pub(crate) use ways::{Ways, ways_path};

/// 画面在宿主纹理表里的槽。
pub(crate) const SLOT: &str = "model-view";
/// 滚轮一格放大多少。
const NOTCH: f32 = 1.15;

#[derive(Clone, Debug)]
pub enum ModelMessage {
    /// 打开了一个文件。
    Opened {
        ask: u64,
        path: String,
        result: Result<LoadedModel, String>,
    },
    Retry,
    /// 显卡没画出来，`model` 是哪一次打开的。
    Undrawn {
        model: u64,
    },
    /// 拖了这么多。
    Turn {
        dx: f32,
        dy: f32,
    },
    /// 在画面的这里滚了滚轮：`x`、`y` 从左上角的 0 到右下角的 1。
    Wheel {
        delta: f32,
        pixels: bool,
        x: f32,
        y: f32,
    },
    /// 回到刚打开时的样子。
    Home,
    /// 画面排版以后多大。
    Sized {
        full: bool,
        width: f32,
        height: f32,
    },
    Show(Show),
    /// 光从哪边来，-1 是左，1 是右。
    Light(f32),
    Up(UpAxis),
    Sides(bool),
    Back(Back),
    /// 点了一张贴图，资源库里的路径。
    Texture(String),
}

pub(crate) fn model_message(message: ModelMessage) -> ShellMessage {
    ShellMessage::Model(message)
}

/// 归约留下、交给派发执行的事。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ModelEffect {
    Open {
        ask: u64,
        repo_id: String,
        path: String,
        retry: bool,
    },
    PersistWays,
}

/// 打开到哪一步。
#[derive(Clone, Debug)]
enum Opening {
    Asked(u64),
    Ready(LoadedModel),
    Failed(String),
}

/// 模型页的状态。
#[derive(Clone, Debug, Default)]
pub struct ModelState {
    ways: Ways,
    repo_id: String,
    path: String,
    /// 打开时的修改时间；变了要重新打开。
    stamp: String,
    opening: Option<Opening>,
    view: View,
    /// 用户改过的朝上的轴，没改过时照文件的。
    up: Option<UpAxis>,
    /// 页面上和全屏的画面多大。
    stages: [(f32, f32); 2],
    /// 贴图的缩略图文件，键是资源库里的路径。
    covers: BTreeMap<String, Option<String>>,
    asks: u64,
    effects: Vec<ModelEffect>,
}

impl ModelState {
    pub(crate) fn load_ways(&mut self, ways: Ways) {
        self.ways = ways;
    }

    pub(crate) fn ways(&self) -> &Ways {
        &self.ways
    }

    pub(crate) fn take_effects(&mut self) -> Vec<ModelEffect> {
        std::mem::take(&mut self.effects)
    }

    fn model(&self) -> Option<&LoadedModel> {
        match self.opening.as_ref()? {
            Opening::Ready(model) => Some(model),
            Opening::Asked(_) | Opening::Failed(_) => None,
        }
    }

    fn up(&self) -> UpAxis {
        let written = || self.model().map(|model| model.info().up);
        self.up.or_else(written).unwrap_or_default()
    }

    fn ask(&mut self, retry: bool) {
        self.asks += 1;
        self.effects.push(ModelEffect::Open {
            ask: self.asks,
            repo_id: self.repo_id.clone(),
            path: self.path.clone(),
            retry,
        });
        self.opening = Some(Opening::Asked(self.asks));
    }

    fn persist(&mut self) {
        if !self.effects.contains(&ModelEffect::PersistWays) {
            self.effects.push(ModelEffect::PersistWays);
        }
    }

    /// 换了文件或者离开：模型跟着放掉，只留记住的显示方式。
    fn close(&mut self) {
        *self = Self {
            ways: std::mem::take(&mut self.ways),
            stages: self.stages,
            asks: self.asks,
            effects: std::mem::take(&mut self.effects),
            ..Self::default()
        };
        self.effects
            .retain(|effect| matches!(effect, ModelEffect::PersistWays));
    }

    fn stage(&self, full: bool) -> (f32, f32) {
        let (width, height) = self.stages[usize::from(full)];
        if width > 0.0 && height > 0.0 {
            (width, height)
        } else {
            // 还没排版时先当成设计稿的大小。
            (800.0, 800.0)
        }
    }

    /// 现在的相机，打开好了才有。
    fn camera(&self, full: bool) -> Option<OrbitCamera> {
        let half = self.model()?.half(self.up());
        let (width, height) = self.stage(full);
        Some(self.view.camera(half, width / height))
    }
}

/// 要画的一帧。
pub(crate) struct Shot {
    pub model: LoadedModel,
    pub show: Show,
    pub up: UpAxis,
    pub camera: OrbitCamera,
    pub lights: LightRig,
    /// 线框的颜色（线性）。
    pub ink: [f32; 3],
    /// 画面排出来多大（逻辑像素）。
    pub stage: (f32, f32),
}

/// 现在露着的那块画面要画什么。
pub(crate) fn shot(model: &ShellViewModel) -> Option<Shot> {
    if !shown(model) || !files_view::preview_on_screen(model) {
        return None;
    }
    let state = &model.models;
    let full = model.image_view.is_full();
    let (top, bottom) = state.ways.backdrop(full, model.read.dark());
    let linear = |color: [u8; 3]| color.map(ways::linear);
    let sun_dir = state.view.sun(state.ways.light);
    let dark = ways::is_dark(bottom);
    Some(Shot {
        model: state.model()?.clone(),
        show: state.ways.show,
        up: state.up(),
        camera: state.camera(full)?,
        lights: LightRig {
            sun_dir,
            sun_color: [0.70, 0.68, 0.64],
            sky_color: [0.44, 0.46, 0.50],
            ground_color: [0.24, 0.23, 0.23],
            background_top: linear(top),
            background_bottom: linear(bottom),
        },
        ink: linear(if dark {
            [0x9c, 0xbf, 0xe8]
        } else {
            [0x3d, 0x5a, 0x7a]
        }),
        stage: state.stage(full),
    })
}

/// 正在预览的模型用这一页。
pub(super) fn shown(model: &ShellViewModel) -> bool {
    files_view::previewing(model)
        && model.plugin_ui.surface(&UiPlace::Preview).is_none()
        && model
            .inspect
            .open_path()
            .and_then(|path| path.rsplit_once('.'))
            .is_some_and(|(_, extension)| {
                read_page::declares(model, "modelReader", extension, false)
            })
}

/// 模型打开好了才能全屏。
pub(super) fn can_full(model: &ShellViewModel) -> bool {
    shown(model) && model.models.model().is_some()
}

/// 模型页上已经写了的字段，右栏不再重复列。
pub(super) fn drawn_fields(model: &ShellViewModel) -> &'static [&'static str] {
    if can_full(model) {
        &["dimensions", "unit", "textures", "format"]
    } else {
        &[]
    }
}

/// 插件写的格式：「glTF 2.0」。没写时照旧列扩展名。
pub(super) fn format(model: &ShellViewModel) -> Option<String> {
    if !can_full(model) {
        return None;
    }
    let row = inspect_view::list_fact_row(model, &model.models.path)?;
    Some(row.metadata.get("format")?.as_str()?.to_string())
}

/// 缩略图的结果写回贴图。
pub(super) fn note_cover(
    model: &mut ShellViewModel,
    repo_id: &str,
    path: &str,
    cover: Option<&str>,
) {
    if model.models.repo_id != repo_id {
        return;
    }
    if let Some(known) = model.models.covers.get_mut(path) {
        *known = cover.map(str::to_string);
    }
}

pub(super) fn reduce(model: &mut ShellViewModel, message: ModelMessage) {
    let full = model.image_view.is_full();
    let state = &mut model.models;
    match message {
        ModelMessage::Opened { ask, path, result } => {
            let waiting = matches!(state.opening, Some(Opening::Asked(id)) if id == ask);
            if !waiting {
                eprintln!("Nana 忽略过期的 3D 模型：{path}");
                return;
            }
            state.opening = Some(match result {
                Ok(loaded) => Opening::Ready(loaded),
                Err(reason) => {
                    eprintln!("Nana 打不开 3D 模型 {path}：{reason}");
                    Opening::Failed(reason)
                }
            });
            want_covers(model);
        }
        ModelMessage::Retry => {
            if matches!(state.opening, Some(Opening::Failed(_))) {
                state.ask(true);
            }
        }
        ModelMessage::Undrawn { model } => {
            if state.model().is_some_and(|loaded| loaded.id() == model) {
                state.opening = Some(Opening::Failed("这台电脑的显卡画不出这个模型".into()));
            }
        }
        ModelMessage::Turn { dx, dy } => state.view.turn(dx, dy),
        ModelMessage::Wheel {
            delta,
            pixels,
            x,
            y,
        } => {
            let Some(half) = state.model().map(|model| model.half(state.up())) else {
                return;
            };
            let notches = if pixels { delta / 100.0 } else { delta };
            let (width, height) = state.stage(full);
            let at = (x * 2.0 - 1.0, 1.0 - y * 2.0);
            state
                .view
                .zoom(NOTCH.powf(notches), at, half, width / height);
        }
        ModelMessage::Home => state.view = View::default(),
        ModelMessage::Sized {
            full,
            width,
            height,
        } => state.stages[usize::from(full)] = (width, height),
        ModelMessage::Show(show) => {
            state.ways.show = show;
            state.persist();
        }
        ModelMessage::Light(light) => {
            state.ways.light = light.clamp(-1.0, 1.0);
            state.persist();
        }
        ModelMessage::Up(up) => {
            state.up = Some(up);
            state.view = View::default();
        }
        ModelMessage::Sides(sides) => {
            state.ways.sides = sides;
            state.persist();
        }
        ModelMessage::Back(back) => {
            state.ways.back = back;
            state.persist();
        }
        ModelMessage::Texture(path) => open_texture(model, &path),
    }
}

/// 贴图多半不在当前列表里：先记下来，再像选集那样请它们排缩略图。
fn want_covers(model: &mut ShellViewModel) {
    let Some(loaded) = model.models.model() else {
        return;
    };
    let found = loaded.info().textures.iter();
    let context = FileContext::from_model(model);
    let listed = model.files.listed_rows(&context);
    let mut covers = BTreeMap::new();
    let mut rows = Vec::new();
    for texture in found {
        let Some((path, asset_id)) = texture.path.as_ref().zip(texture.asset_id.as_ref()) else {
            continue;
        };
        let row = listed.iter().find(|row| row.path == *path);
        let cover = row.and_then(|row| row.thumbnail_path.clone());
        if cover.is_none() {
            let extension = path.rsplit_once('.').map_or("", |(_, extension)| extension);
            rows.push(FileRow::from_entry(&unlisted_entry(
                path, extension, asset_id,
            )));
        }
        covers.insert(path.clone(), cover);
    }
    model.models.covers = covers;
    model.files.want_thumbnails(rows);
}

/// 打开一张贴图：在当前列表里就像双击那一行，不在时只换预览。
fn open_texture(model: &mut ShellViewModel, path: &str) {
    let context = FileContext::from_model(model);
    let rows = model.files.listed_rows(&context);
    if rows.iter().any(|row| row.path == path) {
        let next = super::files::reduce(model, FilesMessage::OpenRow(path.to_string()));
        debug_assert!(next.is_none(), "打开文件没有后续消息");
        return;
    }
    let repo_id = model.models.repo_id.clone();
    let known = model.models.model().and_then(|loaded| {
        let mut textures = loaded.info().textures.iter();
        textures
            .find(|texture| texture.path.as_deref() == Some(path))?
            .asset_id
            .clone()
    });
    let Some(asset_id) = known else {
        eprintln!("Nana 贴图还没有同步进来，打不开：{path}");
        return;
    };
    model.player.disarm_preview_audio();
    model.detail_asks.void();
    model.inspect.open_playlist_item(path, &repo_id, &asset_id);
    model.files.reveal_explicit_preview(path);
    model.page = ShellPage::SelectedFile;
    inspect_view::seed_preview_facts(model, path);
}

/// 归约收尾：换了文件就打开，离开就放掉。
pub(super) fn settle(model: &mut ShellViewModel) {
    if !shown(model) {
        if !model.models.path.is_empty() {
            model.models.close();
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
    let state = &mut model.models;
    if state.repo_id != repo_id || state.path != path {
        state.close();
        state.repo_id = repo_id;
        state.path = path;
    }
    if !stamp.is_empty() && state.stamp != stamp {
        if !state.stamp.is_empty() {
            // 文件改过了，视角留着。
            state.opening = None;
        }
        state.stamp = stamp;
    }
    if state.opening.is_none() {
        state.ask(false);
    }
}

#[cfg(test)]
mod tests;
