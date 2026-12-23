//! 由插件画的卡片：谁来画、给它什么数据，以及把画面放进卡片。
//!
//! 谁来画在建卡片时定下来，并进了行的身份（[`CardFace::tile_stamp`]）：插件启停、升级或用户换了画法，
//! 这一行整行重建；只是数据变了就在原处更新。

use std::sync::Arc;

use nana_ui::icons_tabler::{FILE, FILE_MUSIC, PHOTO, VIDEO};
use nana_ui::runtime::view::{AnyView, StorePath};
use serde_json::{Value, json};

use super::super::super::files::FileRow;
use super::super::super::plugin_ui::{self, LoadedUi, PluginUis, Preferences};
use super::super::style::Tone;
use super::{CardCell, CardFace, CardItem, CardView, PreviewLook, view_key};

/// 由插件画的一张卡。
#[derive(Clone, Debug)]
pub(in crate::shell::files_view) struct TileFace {
    pub ui: Arc<LoadedUi>,
    pub data: Arc<Value>,
}

impl CardFace {
    /// 插件给这种卡片声明的宽高比。
    pub(super) fn tile_aspect(&self) -> Option<f32> {
        self.tile.as_ref()?.ui.aspect
    }

    /// 由哪个插件界面画，宿主自己画时为 0。换了画法的卡片要整张重建。
    pub(in crate::shell::files_view) fn tile_stamp(&self) -> u64 {
        self.tile.as_ref().map_or(0, |tile| tile.ui.stamp)
    }

    /// 带上插件画的画面。文件夹和折起来的一组由宿主画。
    pub(in crate::shell::files_view) fn with_tile(
        self,
        row: &FileRow,
        uis: &PluginUis,
        chosen: &Preferences,
    ) -> Self {
        self.tiled(row, uis, chosen, |ui| uis.asset(ui, row, None))
    }

    /// 只要排版的尺寸时用：知道由谁画，不拼给模板的数据。
    pub(in crate::shell::files_view) fn with_tile_shape(
        self,
        row: &FileRow,
        uis: &PluginUis,
        chosen: &Preferences,
    ) -> Self {
        let empty = Arc::default();
        self.tiled(row, uis, chosen, |_| Arc::clone(&empty))
    }

    fn tiled(
        mut self,
        row: &FileRow,
        uis: &PluginUis,
        chosen: &Preferences,
        data: impl Fn(&LoadedUi) -> Arc<Value>,
    ) -> Self {
        if self.group.is_none() && !self.directory() {
            self.tile = uis
                .tile(row.asset_kind.as_deref(), chosen)
                .map(|ui| TileFace {
                    ui: ui.clone(),
                    data: data(ui),
                });
        }
        self
    }
}

/// 模板的 `AssetImage` 用的写法：缩略图盒存进素材数据的 `_image`，再读回来。
impl PreviewLook {
    pub(in crate::shell) fn to_value(&self) -> Value {
        json!({
            "slot": self.slot,
            "ready": self.texture.is_some(),
            "icon": self.icon.map(|icon| icon.name()),
            "aspect": self.aspect,
        })
    }

    pub(in crate::shell) fn from_value(value: &Value) -> Self {
        let slot = value["slot"].as_str().map(str::to_string);
        let texture = slot.clone().filter(|_| value["ready"] == true);
        let icon = value["icon"].as_str().unwrap_or(FILE.name());
        Self {
            tone: Tone::Placeholder,
            icon: texture.is_none().then(|| {
                [PHOTO, VIDEO, FILE_MUSIC]
                    .into_iter()
                    .find(|known| known.name() == icon)
                    .unwrap_or(FILE)
            }),
            slot,
            texture,
            aspect: value["aspect"].as_f64().unwrap_or(1.0) as f32,
        }
    }
}

/// 插件画的画面，占缩略图那一块。不归插件画、或者数据超出上限时没有。
pub(super) fn draw(cell: &CardCell, item: CardItem, current: &CardView) -> Option<AnyView> {
    let face = current.face.tile.clone()?;
    let latest = face.data;
    plugin_ui::tile(
        &face.ui,
        move || {
            item.try_with(|card| card.face.tile.as_ref().map(|tile| tile.data.clone()))
                .flatten()
                .unwrap_or_else(|| latest.clone())
        },
        cell.geometry.preview_width,
        cell.geometry.preview_height,
        view_key("file-tile", &cell.key),
    )
}
