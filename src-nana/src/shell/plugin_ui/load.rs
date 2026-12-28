//! 读插件包里的界面：解析模板、按插槽归类，内容没变的沿用上一份。

use std::collections::BTreeMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use nana_ui_template::{AllowList, Limits, Template};
use serde_json::Value;

use super::{KindSource, Loaded, LoadedUi, PluginUis, Reads, TemplateHandle, allow};
use crate::backend::services::repository::{
    PluginManifest, PluginUiBundle, PluginUiItem, PluginUiSlot,
};

/// 一张 `tile` 最多几个节点。
const TILE_NODES: usize = 40;

/// 插件声明了哪些界面调用。
#[derive(Clone, Copy, Default, Hash)]
struct Handlers {
    data: bool,
    event: bool,
}

/// 一个并列的界面，等着按 `order` 和编号排序。
struct Placed<'a> {
    bundle: &'a PluginUiBundle,
    item: &'a PluginUiItem,
    ui: Arc<LoadedUi>,
}

impl PluginUis {
    /// 解析全部模板。在后台线程里跑，一个插件的问题不影响别的。`previous` 里内容没变的模板直接沿用，
    /// 什么都没变时交回原来那一份，已经画出来的卡片不动。
    pub fn load(bundles: &[PluginUiBundle], plugins: &[PluginManifest], previous: &Self) -> Self {
        let fields = declared_fields(plugins);
        let fields_stamp = stamp_of(&fields);
        let revision = stamp_of(&(
            fields_stamp,
            bundles
                .iter()
                .map(|bundle| bundle_stamp(bundle, handlers(plugins, &bundle.plugin_id)))
                .collect::<Vec<_>>(),
        ));
        if revision == previous.0.revision {
            return previous.clone();
        }
        let mut loaded = Loaded {
            revision,
            fields_stamp,
            ..Loaded::default()
        };
        let mut placed = Vec::new();
        for bundle in bundles {
            if let Some(error) = &bundle.error {
                loaded
                    .problems
                    .insert(bundle.plugin_id.clone(), error.clone());
                continue;
            }
            let handlers = handlers(plugins, &bundle.plugin_id);
            for item in &bundle.items {
                let ui = match previous.reusable(item_stamp(bundle, item, handlers)) {
                    Some(ui) => Ok(ui),
                    None => load_item(bundle, item, handlers).map(Arc::new),
                };
                let ui = match ui {
                    Ok(ui) => ui,
                    Err(error) => {
                        loaded.note_problem(bundle, error);
                        continue;
                    }
                };
                warn_undeclared(bundle, item, &ui.reads, &fields);
                match item.slot {
                    PluginUiSlot::Tile => add_source(&mut loaded.tiles, bundle, item, &ui),
                    PluginUiSlot::Preview => add_source(&mut loaded.previews, bundle, item, &ui),
                    PluginUiSlot::Settings => {
                        loaded
                            .settings
                            .entry(bundle.plugin_id.clone())
                            .or_insert(ui);
                    }
                    _ => placed.push(Placed { bundle, item, ui }),
                }
            }
        }
        placed.sort_by(|a, b| (a.item.order, &a.item.id).cmp(&(b.item.order, &b.item.id)));
        for Placed { bundle, item, ui } in placed {
            match (item.slot, &item.tool_page_id) {
                (PluginUiSlot::Inspector, _) => {
                    for kind in &item.kinds {
                        let same = loaded.inspectors.entry(kind.clone()).or_default();
                        same.push(ui.clone());
                    }
                }
                (PluginUiSlot::Tool, Some(page)) => {
                    let page = (ui.plugin_id.clone(), page.trim().to_string());
                    loaded.tools.entry(page).or_default().push(ui);
                }
                (PluginUiSlot::View, _) => add_source(&mut loaded.views, bundle, item, &ui),
                (slot, _) => eprintln!(
                    "Nana 插件 {} 的界面 {} 用在宿主还没有的位置：{slot:?}",
                    ui.plugin_id, ui.id
                ),
            }
        }
        loaded.fields = fields;
        Self(Arc::new(loaded))
    }

    /// 上一份里内容相同的界面。
    fn reusable(&self, stamp: u64) -> Option<Arc<LoadedUi>> {
        let kinds = self.0.tiles.values().chain(self.0.previews.values());
        let kinds = kinds.chain(self.0.views.values());
        let sources = kinds.flatten().map(|source| &source.ui);
        let lists = self.0.inspectors.values().chain(self.0.tools.values());
        sources
            .chain(lists.flatten())
            .chain(self.0.settings.values())
            .find(|ui| ui.stamp == stamp)
            .cloned()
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

/// 按素材类型登记一个画法。
fn add_source(
    sources: &mut BTreeMap<String, Vec<KindSource>>,
    bundle: &PluginUiBundle,
    item: &PluginUiItem,
    ui: &Arc<LoadedUi>,
) {
    for kind in &item.kinds {
        sources.entry(kind.clone()).or_default().push(KindSource {
            capability: item.capability_id.clone().unwrap_or_default(),
            official: bundle.official,
            plugin_id: bundle.plugin_id.clone(),
            plugin_name: bundle.plugin_name.clone(),
            ui: ui.clone(),
        });
    }
}

/// 插件在 `contributes.uiHandler` 里声明了哪几种调用。
fn handlers(plugins: &[PluginManifest], plugin_id: &str) -> Handlers {
    let declared = plugins
        .iter()
        .find(|plugin| plugin.plugin_id == plugin_id)
        .and_then(|plugin| plugin.contributes.get("uiHandler"));
    let has = |kind: &str| {
        declared
            .and_then(|handler| handler.get(kind)?.get("action"))
            .is_some_and(Value::is_string)
    };
    Handlers {
        data: has("data"),
        event: has("event"),
    }
}

/// 内容的指纹。用固定的哈希，两次装载同样的内容得到同一个数；避开 0，它表示宿主自己画。
fn stamp_of(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish().max(1)
}

/// 一个界面的指纹：插件包、声明和模板原文。只换了后端的新包也算换了界面，开着的会话要重开。
fn item_stamp(bundle: &PluginUiBundle, item: &PluginUiItem, handlers: Handlers) -> u64 {
    stamp_of(&(
        &bundle.plugin_id,
        &bundle.plugin_name,
        &bundle.package_hash,
        handlers,
        serde_json::to_string(item).unwrap_or_default(),
        bundle.templates.get(&item.entry),
    ))
}

/// 一个插件的全部界面的指纹。
fn bundle_stamp(bundle: &PluginUiBundle, handlers: Handlers) -> u64 {
    let items = bundle
        .items
        .iter()
        .map(|item| item_stamp(bundle, item, handlers));
    stamp_of(&(
        &bundle.plugin_id,
        bundle.official,
        &bundle.error,
        items.collect::<Vec<_>>(),
    ))
}

fn load_item(
    bundle: &PluginUiBundle,
    item: &PluginUiItem,
    handlers: Handlers,
) -> Result<LoadedUi, String> {
    let allow: AllowList =
        allow::list(item).map_err(|error| format!("{} 的允许清单：{error}", item.id))?;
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
    let template = Template::parse(source, &limits, &allow).map_err(|diagnostics| {
        let lines = diagnostics
            .iter()
            .map(|at| format!("{}:{}:{} {}", item.entry, at.line, at.column, at.message))
            .collect::<Vec<_>>();
        lines.join("\n")
    })?;
    Ok(LoadedUi {
        stamp: item_stamp(bundle, item, handlers),
        plugin_id: bundle.plugin_id.clone(),
        plugin_name: bundle.plugin_name.clone(),
        official: bundle.official,
        id: item.id.clone(),
        label: item.label.clone(),
        aspect: item.aspect_ratio(),
        reads: Reads::of(template.data_paths()),
        state: Arc::new(Value::Object(item.state.clone())),
        fetches: handlers.data
            && template
                .data_paths()
                .iter()
                .any(|path| path.segments().first().is_some_and(|name| name == "data")),
        handles_events: handlers.event,
        grid: item.grid.clone().unwrap_or_default(),
        template: TemplateHandle(template),
    })
}

/// 每种素材类型在 `libraryKind.fields` 里声明的字段。两个插件声明同一类型时用先出现的，和后端判定类型一致。
fn declared_fields(plugins: &[PluginManifest]) -> BTreeMap<String, Vec<String>> {
    let mut declared = BTreeMap::new();
    let kinds = plugins
        .iter()
        .filter(|plugin| plugin.enabled)
        .filter_map(|plugin| plugin.contributes.get("libraryKind"));
    for kind in kinds {
        let Some(id) = kind.get("id").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        let fields = kind.get("fields").and_then(Value::as_array);
        declared.entry(id.to_string()).or_insert_with(|| {
            fields
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        });
    }
    declared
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
