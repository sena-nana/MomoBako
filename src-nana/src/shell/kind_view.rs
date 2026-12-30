//! 只看一种类型时的视图：现在是哪种类型、有哪些视图可选、用的是哪一个。
//!
//! 一种类型是筛选条件里只有它，或者打开的智能文件夹只收它。视图由插件提供；用户选过的按类型记住，
//! 没选过时用官方插件的第一个，第三方的不自动顶上。

use std::sync::Arc;

use serde_json::{Value, json};

use super::ShellViewModel;
use super::conditions::{items_of, only_kind};
use super::files::{FileContext, FileRow, fold};
use super::plugin_ui::{KindSource, LoadedUi};
use super::workspace::WorkspacePanel;
use crate::backend::services::repository::PluginManifest;

/// 布局菜单里这种类型的那一组。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct ViewMenu {
    /// 类型的名字，例如「番剧」。
    pub label: String,
    pub items: Vec<ViewItem>,
    /// 现在用的视图；用通用布局时为 `None`。
    pub current: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct ViewItem {
    pub key: String,
    pub label: String,
}

impl ViewMenu {
    pub(super) fn of(model: &ShellViewModel) -> Self {
        let Some(kind) = single_kind(model) else {
            return Self::default();
        };
        let sources = model.admin.plugin_uis.views(&kind);
        if sources.is_empty() {
            return Self::default();
        }
        Self {
            label: kind_label(&model.admin.plugins, &kind),
            items: sources
                .iter()
                .map(|source| ViewItem {
                    key: source.key(),
                    label: source.label(),
                })
                .collect(),
            current: chosen(model, &kind).map(KindSource::key),
        }
    }

    /// 现在用的视图叫什么。
    pub(super) fn current_label(&self) -> Option<&str> {
        let current = self.current.as_ref()?;
        let item = self.items.iter().find(|item| &item.key == current)?;
        Some(&item.label)
    }
}

/// 归约以后：文件网格换上现在该用的视图。
pub(super) fn settle(model: &mut ShellViewModel) {
    let kind = single_kind(model);
    let view = kind
        .as_ref()
        .and_then(|kind| chosen(model, kind))
        .map(|source| (source.key(), source.ui().grid.clone()));
    // 还没有视图的类型不记：以后插件带来了视图，仍按没选过处理。
    let kind = kind.filter(|kind| !model.admin.plugin_uis.views(kind).is_empty());
    let ctx = FileContext::from_model(model);
    model.files.use_view(&ctx, kind, view);
}

/// 现在用的视图界面和它的 `query`。查询还没回来时 `query` 为空。
pub(super) fn active(model: &ShellViewModel) -> Option<(Arc<LoadedUi>, Option<Value>)> {
    let kind = single_kind(model)?;
    let ui = chosen(model, &kind)?.ui().clone();
    let result = model.sidebar.shown_result();
    let query = result
        .filter(|_| !model.sidebar.smart_loading)
        .map(|result| {
            let ctx = FileContext::from_model(model);
            let rows = model.files.listed_rows(&ctx);
            json!({
                "kind": kind,
                "name": model.smart_view_title(),
                "count": rows.len(),
                "groups": fold(rows, true).len(),
                "query": result.query,
            })
        });
    Some((ui, query))
}

/// 现在只看的那一种类型；不是只看一种时为 `None`。
fn single_kind(model: &ShellViewModel) -> Option<String> {
    if model.workspace.panel != WorkspacePanel::SmartFolder {
        return None;
    }
    if let Some(view) = model.sidebar.filter_view() {
        return only_kind(&items_of(view.request.query.condition.clone()));
    }
    model.sidebar.shown_result()?.only_kind()
}

/// 这种类型现在用的视图：用户选过的，没选过或选的已经卸载时是官方的第一个。
fn chosen<'a>(model: &'a ShellViewModel, kind: &str) -> Option<&'a KindSource> {
    let sources = model.admin.plugin_uis.views(kind);
    match model.files.chosen_view(kind) {
        Some("") => return None,
        Some(key) => {
            if let Some(source) = sources.iter().find(|source| source.key() == key) {
                return Some(source);
            }
        }
        None => {}
    }
    sources.iter().find(|source| source.official)
}

/// 在合集里看的一句话：「42 项，来自 5 个文件夹」。合集里的素材分散在各处，写出来才知道文件没动过地方。
fn collection_subline(rows: &[&FileRow]) -> String {
    let folders = rows
        .iter()
        .map(|row| row.path.rsplit_once('/').map_or("", |(folder, _)| folder))
        .collect::<std::collections::HashSet<_>>();
    match folders.len() {
        0 => "0 项".into(),
        count => format!("{} 项，来自 {count} 个文件夹", rows.len()),
    }
}

/// 按条件看网格时的一句话：「38 个系列」，几种类型混在一起时写「214 项，各种类型都在」。条件写在标题里，
/// 这里不重复。查询还没回来时为空。
pub(super) fn filter_subline(model: &ShellViewModel) -> String {
    if model.sidebar.smart_loading || model.sidebar.shown_result().is_none() {
        return String::new();
    }
    let ctx = FileContext::from_model(model);
    let rows = model.files.listed_rows(&ctx);
    if super::collections::shown(model).is_some() {
        return collection_subline(&rows);
    }
    // 只看一种类型时，没凑成组的单个文件也算一个系列。
    let label = rows
        .iter()
        .find_map(|row| row.asset_group.as_ref())
        .map(|group| group.label.as_str())
        .filter(|_| single_kind(model).is_some() && model.files.folds_groups());
    let kinds = rows
        .iter()
        .filter(|row| row.kind != "directory")
        .map(|row| row.asset_kind.as_deref())
        .collect::<std::collections::HashSet<_>>();
    match label {
        Some(label) => format!("{} 个{label}", fold(rows.iter().copied(), true).len()),
        None if kinds.len() > 1 => format!("{} 项，各种类型都在", rows.len()),
        None => format!("{} 项", rows.len()),
    }
}

/// 启用插件声明的类型名，没有时用编号。
pub(super) fn kind_label(plugins: &[PluginManifest], kind: &str) -> String {
    declared(plugins, kind)
        .and_then(|declared| declared.get("label")?.as_str())
        .unwrap_or(kind)
        .to_string()
}

fn declared<'a>(plugins: &'a [PluginManifest], kind: &str) -> Option<&'a Value> {
    plugins
        .iter()
        .filter(|plugin| plugin.enabled)
        .filter_map(|plugin| plugin.contributes.get("libraryKind"))
        .find(|declared| declared.get("id").and_then(Value::as_str) == Some(kind))
}

#[cfg(test)]
mod tests;
