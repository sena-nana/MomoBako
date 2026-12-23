//! 插件自带的界面：把启用插件包里的 `.vue` 模板解析好，按素材类型交给文件卡片和详情用。
//!
//! 合同见 `docs/plugin-ui-proposal.md`。第一期只装 `tile`（一张卡的画面）和 `inspector`
//! （详情里通用信息下面的一块），只读，数据全由宿主给。模板在后台线程解析一次，所有卡片共用；
//! 坏模板只影响它自己：记日志、记进 [`PluginUis::problem`]，那一处退回宿主画法。

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use nana_ui_template::{AllowList, Limits, Template};
use serde_json::Value;

use super::files::FileRow;
use crate::backend::services::repository::{
    PluginManifest, PluginUiBundle, PluginUiItem, PluginUiSlot,
};

mod allow;
mod asset;
mod view;

pub(in crate::shell) use asset::Reads;
pub(in crate::shell) use view::{panel, tile};

/// 一张 `tile` 最多几个节点。
const TILE_NODES: usize = 40;

/// 用户按能力选的插件：能力编号 → 插件编号，和播放器共用一份。
pub(in crate::shell) type Preferences = BTreeMap<String, String>;

/// 装好的一个界面。
#[derive(Debug)]
pub(in crate::shell) struct LoadedUi {
    pub plugin_id: String,
    pub plugin_name: String,
    pub id: String,
    /// 详情里这一块的标题。
    pub label: Option<String>,
    /// `tile` 声明的宽高比，宽除以高。
    pub aspect: Option<f32>,
    /// 模板读素材的哪些内容，只有这些变了才重画。
    pub reads: Reads,
    template: TemplateHandle,
}

/// 模板没有实现 `Debug`，包一层。
#[derive(Clone)]
struct TemplateHandle(Template);

impl std::fmt::Debug for TemplateHandle {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Template")
    }
}

/// 当前能用的全部插件界面。复制只加引用计数；换过插件以后整份换新。
#[derive(Clone, Debug, Default)]
pub struct PluginUis(Arc<Loaded>);

#[derive(Debug, Default)]
struct Loaded {
    /// 每次装载都不同，卡片指纹和排行条件按它判断换没换。
    revision: u64,
    /// 素材类型 → 能画卡片的界面，官方的排前面。
    tiles: BTreeMap<String, Vec<(String, bool, Arc<LoadedUi>)>>,
    inspectors: BTreeMap<String, Vec<Arc<LoadedUi>>>,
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
    /// 解析全部模板。在后台线程里跑，一个插件的问题不影响别的。
    pub fn load(bundles: &[PluginUiBundle], plugins: &[PluginManifest]) -> Self {
        static REVISION: AtomicU64 = AtomicU64::new(1);
        let fields = declared_fields(plugins);
        let mut loaded = Loaded {
            revision: REVISION.fetch_add(1, Ordering::Relaxed),
            ..Loaded::default()
        };
        let mut inspectors: Vec<(i64, String, Vec<String>, Arc<LoadedUi>)> = Vec::new();
        for bundle in bundles {
            if let Some(error) = &bundle.error {
                loaded
                    .problems
                    .insert(bundle.plugin_id.clone(), error.clone());
                continue;
            }
            let allow = match allow::list(bundle) {
                Ok(allow) => allow,
                Err(error) => {
                    loaded.note_problem(bundle, error);
                    continue;
                }
            };
            for item in &bundle.items {
                if !matches!(item.slot, PluginUiSlot::Tile | PluginUiSlot::Inspector) {
                    continue;
                }
                let ui = match load_item(bundle, item, &allow) {
                    Ok(ui) => ui,
                    Err(error) => {
                        loaded.note_problem(bundle, error);
                        continue;
                    }
                };
                warn_undeclared(bundle, item, &ui.reads, &fields);
                let ui = Arc::new(ui);
                if item.slot == PluginUiSlot::Inspector {
                    inspectors.push((item.order, item.id.clone(), item.kinds.clone(), ui));
                    continue;
                }
                let capability = item.capability_id.clone().unwrap_or_default();
                for kind in &item.kinds {
                    loaded.tiles.entry(kind.clone()).or_default().push((
                        capability.clone(),
                        bundle.official,
                        ui.clone(),
                    ));
                }
            }
        }
        inspectors.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        for (_, _, kinds, ui) in inspectors {
            for kind in kinds {
                loaded.inspectors.entry(kind).or_default().push(ui.clone());
            }
        }
        loaded.fields = fields;
        Self(Arc::new(loaded))
    }

    /// 换没换过。
    pub(in crate::shell) fn revision(&self) -> u64 {
        self.0.revision
    }

    /// 这种素材的卡片由谁画：用户按 `capabilityId` 选的插件，没选时用官方的，都没有时是宿主自己画。
    pub(in crate::shell) fn tile(
        &self,
        kind: Option<&str>,
        preferences: &Preferences,
    ) -> Option<&Arc<LoadedUi>> {
        let tiles = self.0.tiles.get(kind?)?;
        tiles
            .iter()
            .find(|(capability, _, ui)| preferences.get(capability) == Some(&ui.plugin_id))
            .or_else(|| tiles.iter().find(|(_, official, _)| *official))
            .map(|(_, _, ui)| ui)
    }

    /// 这种素材的详情里要加的几块，按清单的 `order` 和编号排。
    pub(in crate::shell) fn inspectors(&self, kind: Option<&str>) -> &[Arc<LoadedUi>] {
        kind.and_then(|kind| self.0.inspectors.get(kind))
            .map_or(&[], Vec::as_slice)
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

impl Loaded {
    fn note_problem(&mut self, bundle: &PluginUiBundle, error: String) {
        eprintln!("Nana 插件 {} 的界面没有装上：{error}", bundle.plugin_id);
        let problem = self.problems.entry(bundle.plugin_id.clone()).or_default();
        if !problem.is_empty() {
            problem.push('\n');
        }
        problem.push_str(&error);
    }
}

fn load_item(
    bundle: &PluginUiBundle,
    item: &PluginUiItem,
    allow: &AllowList,
) -> Result<LoadedUi, String> {
    let source = bundle
        .templates
        .get(&item.entry)
        .ok_or_else(|| format!("{}：包里没有这个文件", item.entry))?;
    let limits = Limits {
        nodes: if item.slot == PluginUiSlot::Tile {
            TILE_NODES
        } else {
            Limits::default().nodes
        },
        ..Limits::default()
    };
    let template = Template::parse(source, &limits, allow).map_err(|diagnostics| {
        let lines = diagnostics
            .iter()
            .map(|at| format!("{}:{}:{} {}", item.entry, at.line, at.column, at.message))
            .collect::<Vec<_>>();
        lines.join("\n")
    })?;
    Ok(LoadedUi {
        plugin_id: bundle.plugin_id.clone(),
        plugin_name: bundle.plugin_name.clone(),
        id: item.id.clone(),
        label: item.label.clone(),
        aspect: item.aspect_ratio(),
        reads: Reads::of(template.data_paths()),
        template: TemplateHandle(template),
    })
}

/// 每种素材类型在 `libraryKind.fields` 里声明的字段。
fn declared_fields(plugins: &[PluginManifest]) -> BTreeMap<String, Vec<String>> {
    plugins
        .iter()
        .filter(|plugin| plugin.enabled)
        .filter_map(|plugin| plugin.contributes.get("libraryKind"))
        .filter_map(|kind| {
            let fields = kind.get("fields").and_then(Value::as_array)?;
            Some((
                kind.get("id")?.as_str()?.to_string(),
                fields
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect(),
            ))
        })
        .collect()
}

/// 模板读了类型没声明的字段，这个字段永远是空的，记一条日志。
fn warn_undeclared(
    bundle: &PluginUiBundle,
    item: &PluginUiItem,
    reads: &Reads,
    fields: &BTreeMap<String, Vec<String>>,
) {
    for kind in &item.kinds {
        let declared = fields.get(kind).map_or(&[][..], Vec::as_slice);
        for field in reads.fields() {
            if !declared.iter().any(|known| known == field) {
                eprintln!(
                    "Nana 插件 {} 的 {} 读了类型 {kind} 没声明的字段：{field}",
                    bundle.plugin_id, item.entry
                );
            }
        }
    }
}

#[cfg(test)]
mod tests;
