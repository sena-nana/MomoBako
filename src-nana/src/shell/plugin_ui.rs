//! 插件自带的界面：把启用插件包里的 `.vue` 模板解析好，按素材类型交给文件卡片和详情用。
//!
//! 合同见 `docs/plugin-ui-proposal.md`。`tile` 是一张卡的画面，`inspector` 是详情里通用信息下面的一块，
//! 数据全由宿主给；`preview`、`settings`、`tool` 还能向插件后端取数据，见 `plugin_ui/session.rs`。
//! 模板在后台线程解析一次，各处共用；坏模板只影响它自己：记日志、记进 [`PluginUis::problem`]，
//! 那一处退回宿主画法。
//! - `plugin_ui/load.rs`：读包、解析模板、比较指纹；
//! - `plugin_ui/session.rs`：开着的界面，取数据、发事件；
//! - `plugin_ui/actions.rs`：插件提出的改动，确认、执行和撤销；
//! - `plugin_ui/view.rs`、`plugin_ui/surface.rs`：挂到界面上。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use nana_ui_template::Template;
use serde_json::Value;

use super::files::FileRow;
use crate::backend::services::repository::PluginUiGrid;

mod actions;
mod allow;
pub(super) use allow::grouped;
mod asset;
mod blocks;
mod load;
mod session;
mod surface;
mod view;

pub(crate) use actions::ActionsMessage;
pub(in crate::shell) use actions::{actions_dialog, confirming, undone};
pub(in crate::shell) use asset::Reads;
pub(in crate::shell) use blocks::{PluginBlock, plugin_block_list, plugin_blocks_for};
pub(in crate::shell) use session::{Notice, Target, UiPlace, UiSessions, reduce, settle};
pub use session::{PluginUiMessage, UiEffect};
pub(crate) use surface::SurfaceView;
pub(in crate::shell) use surface::{GridContext, HostBody, PreviewContext, surface};
pub(in crate::shell) use view::{panel, tile};

/// 用户按能力选的插件：能力编号 → 插件编号，和播放器共用一份。
pub(in crate::shell) type Preferences = BTreeMap<String, String>;

/// 装好的一个界面。
#[derive(Debug)]
pub(in crate::shell) struct LoadedUi {
    /// 内容的指纹：同一份模板重装以后不变，换了内容就不同。不会是 0。
    pub stamp: u64,
    pub plugin_id: String,
    pub plugin_name: String,
    /// 随 MomoBako 一起发的插件。
    pub official: bool,
    pub id: String,
    /// 详情里这一块的标题。
    pub label: Option<String>,
    /// `tile` 声明的宽高比，宽除以高。
    pub aspect: Option<f32>,
    /// 模板读素材的哪些内容，只有这些变了才重画。
    pub reads: Reads,
    /// 本地状态的初值。
    pub state: Arc<Value>,
    /// 模板读了 `data`，而且插件声明了取数据的能力。
    pub fetches: bool,
    /// 插件声明了处理事件的能力。
    pub handles_events: bool,
    /// `view` 里的素材网格怎么排。
    pub grid: PluginUiGrid,
    template: TemplateHandle,
}

impl LoadedUi {
    /// 会发事件或者有本地状态。
    pub(in crate::shell) fn interactive(&self) -> bool {
        !self.template.0.event_names().is_empty()
            || self
                .state
                .as_object()
                .is_some_and(|state| !state.is_empty())
    }
}

/// 模板没有实现 `Debug`，包一层。
#[derive(Clone)]
struct TemplateHandle(Template);

impl std::fmt::Debug for TemplateHandle {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Template")
    }
}

/// 一种素材的一个画法（`tile`、`preview`）或视图（`view`）。
#[derive(Clone, Debug)]
pub(in crate::shell) struct KindSource {
    pub capability: String,
    pub official: bool,
    pub plugin_id: String,
    pub plugin_name: String,
    ui: Arc<LoadedUi>,
}

impl KindSource {
    /// 记住用户选择时用的编号，换了插件版本也不变。
    pub(in crate::shell) fn key(&self) -> String {
        format!("{}/{}", self.plugin_id, self.ui.id)
    }

    /// 菜单里的名字。
    pub(in crate::shell) fn label(&self) -> String {
        self.ui
            .label
            .clone()
            .unwrap_or_else(|| self.plugin_name.clone())
    }

    pub(in crate::shell) fn ui(&self) -> &Arc<LoadedUi> {
        &self.ui
    }
}

/// 当前能用的全部插件界面。复制只加引用计数；换过插件以后整份换新。
#[derive(Clone, Debug, Default)]
pub struct PluginUis(Arc<Loaded>);

#[derive(Debug, Default)]
struct Loaded {
    /// 全部界面和字段声明的指纹。内容没变时重装出来的还是同一个数。
    revision: u64,
    /// 字段声明的指纹。
    fields_stamp: u64,
    /// 素材类型 → 能画卡片的界面，官方的排前面。
    tiles: BTreeMap<String, Vec<KindSource>>,
    /// 素材类型 → 能画预览的界面，官方的排前面。
    previews: BTreeMap<String, Vec<KindSource>>,
    inspectors: BTreeMap<String, Vec<Arc<LoadedUi>>>,
    /// 素材类型 → 只看这种类型时能选的视图，按清单的 `order` 和编号排。
    views: BTreeMap<String, Vec<KindSource>>,
    /// 插件编号 → 它自己的设置界面。
    settings: BTreeMap<String, Arc<LoadedUi>>,
    /// （插件编号，工具页编号）→ 这一页的界面。
    tools: BTreeMap<(String, String), Vec<Arc<LoadedUi>>>,
    /// 每种素材类型声明过的字段，模板只能读到这些。
    fields: BTreeMap<String, Vec<String>>,
    /// 插件编号 → 界面没装上的原因。
    problems: BTreeMap<String, String>,
}

impl PartialEq for PluginUis {
    fn eq(&self, other: &Self) -> bool {
        self.0.revision == other.0.revision
    }
}

impl PluginUis {
    /// 字段声明换没换过：声明变了，同一个模板拿到的数据也会变。
    pub(in crate::shell) fn fields_stamp(&self) -> u64 {
        self.0.fields_stamp
    }

    /// 每种素材类型有哪些卡片画法。
    pub(in crate::shell) fn tile_sources(&self) -> impl Iterator<Item = (&str, &[KindSource])> {
        by_kind(&self.0.tiles)
    }

    /// 每种素材类型有哪些预览画法。
    pub(in crate::shell) fn preview_sources(&self) -> impl Iterator<Item = (&str, &[KindSource])> {
        by_kind(&self.0.previews)
    }

    /// 这种素材的卡片由谁画：用户按 `capabilityId` 选的插件，没选时用官方的，都没有时是宿主自己画。
    pub(in crate::shell) fn tile(
        &self,
        kind: Option<&str>,
        preferences: &Preferences,
    ) -> Option<&Arc<LoadedUi>> {
        pick(self.0.tiles.get(kind?)?, preferences)
    }

    /// 只看这种类型时能选的视图。
    pub(in crate::shell) fn views(&self, kind: &str) -> &[KindSource] {
        self.0.views.get(kind).map_or(&[], Vec::as_slice)
    }

    /// 这种素材的预览由谁画，规则和卡片一样。
    pub(in crate::shell) fn preview(
        &self,
        kind: Option<&str>,
        preferences: &Preferences,
    ) -> Option<&Arc<LoadedUi>> {
        pick(self.0.previews.get(kind?)?, preferences)
    }

    /// 插件自己的设置界面。
    pub(in crate::shell) fn settings(&self, plugin_id: &str) -> Option<&Arc<LoadedUi>> {
        self.0.settings.get(plugin_id)
    }

    /// 插件给自己的工具页画的界面，按清单的 `order` 和编号排。
    pub(in crate::shell) fn tools(&self, plugin_id: &str, page_id: &str) -> &[Arc<LoadedUi>] {
        self.0
            .tools
            .get(&(plugin_id.to_string(), page_id.to_string()))
            .map_or(&[], Vec::as_slice)
    }

    /// 有没有要开会话的界面。
    fn has_surfaces(&self) -> bool {
        let kinds = [&self.0.previews, &self.0.views];
        kinds.iter().any(|sources| !sources.is_empty())
            || !self.0.settings.is_empty()
            || !self.0.tools.is_empty()
    }

    /// 按指纹找详情里的一块。
    fn inspector_by_stamp(&self, stamp: u64) -> Option<&Arc<LoadedUi>> {
        let mut all = self.0.inspectors.values().flatten();
        all.find(|ui| ui.stamp == stamp)
    }

    /// 这种素材的详情里要加的几块，按清单的 `order` 和编号排。
    pub(in crate::shell) fn inspectors(&self, kind: Option<&str>) -> &[Arc<LoadedUi>] {
        kind.and_then(|kind| self.0.inspectors.get(kind))
            .map_or(&[], Vec::as_slice)
    }

    /// 这种素材的信息块已经画出来的字段，元数据里不再重复列。
    pub(in crate::shell) fn drawn_fields(&self, kind: Option<&str>) -> BTreeSet<&str> {
        self.inspectors(kind)
            .iter()
            .flat_map(|ui| ui.reads.fields())
            .collect()
    }

    /// 自带插件的信息块只是把几个字段一行行列出来时，按模板里的先后给出这些字段：宿主可以自己排这几行，
    /// 把查到的候选写在字段旁边。别的插件画的块，或者还画了别的东西时没有，照插件的画。
    pub(in crate::shell) fn plain_fields(&self, kind: Option<&str>) -> Option<Vec<&str>> {
        let blocks = self.inspectors(kind);
        let plain = !blocks.is_empty()
            && blocks.iter().all(|ui| {
                ui.official && !ui.fetches && !ui.interactive() && ui.reads.only_fields()
            });
        plain.then(|| blocks.iter().flat_map(|ui| ui.reads.fields()).collect())
    }

    /// 给界面的素材数据。`overlay` 是已经读回的素材详情，盖在列表元数据上。
    pub(in crate::shell) fn asset(
        &self,
        ui: &LoadedUi,
        row: &FileRow,
        overlay: Option<&BTreeMap<String, Value>>,
    ) -> Arc<Value> {
        let declared = row
            .asset_kind
            .as_ref()
            .and_then(|kind| self.0.fields.get(kind));
        ui.reads
            .data(row, declared.map_or(&[], Vec::as_slice), overlay)
    }

    /// 这个插件的界面没装上的原因。
    pub(in crate::shell) fn problem(&self, plugin_id: &str) -> Option<&str> {
        self.0.problems.get(plugin_id).map(String::as_str)
    }
}

fn by_kind(
    sources: &BTreeMap<String, Vec<KindSource>>,
) -> impl Iterator<Item = (&str, &[KindSource])> {
    sources
        .iter()
        .map(|(kind, sources)| (kind.as_str(), sources.as_slice()))
}

/// 用户所选、官方，都没有时为空。
fn pick<'a>(sources: &'a [KindSource], preferences: &Preferences) -> Option<&'a Arc<LoadedUi>> {
    sources
        .iter()
        .find(|source| preferences.get(&source.capability) == Some(&source.plugin_id))
        .or_else(|| sources.iter().find(|source| source.official))
        .map(|source| &source.ui)
}

#[cfg(test)]
mod example_tests;
#[cfg(test)]
pub(in crate::shell) mod tests;
