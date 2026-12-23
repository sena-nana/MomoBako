//! 设置页「卡片和预览」：某种素材有第三方插件能画卡片或预览时，选由谁画。
//!
//! 只有官方画法时没有东西可选，整张卡片不出现。选择和播放器偏好存在一起，按 `capabilityId` 记插件编号；
//! 选「默认」就是清掉偏好：有官方画法用官方的，没有就由宿主画。

use std::sync::Arc;

use nana_ui::runtime::view::{
    AnyView, IntoView, SettingsRowElExt, Signal, dynamic, fields, group_row_on_line, settings_row,
    widget,
};
use nana_ui::runtime::{LengthSpec, Select, SelectChanged, SelectOption};
use nana_ui_core::SpacingStep;

use super::super::player::PlayerMessage;
use super::super::{ShellMessage, ShellViewModel};
use super::settings_view::{card, spaced};
use crate::backend::services::repository::PluginManifest;

/// 一种素材的画法选择。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TileChoice {
    /// 偏好的键。
    pub capability: String,
    /// 素材类型的名字和画在哪里。
    pub label: String,
    /// `(插件编号, 文字)`，第一项是默认，编号为空。
    pub options: Vec<(String, String)>,
    pub selected: String,
}

/// 有得选的素材类型，按类型编号排。
pub(crate) fn tile_choices(model: &ShellViewModel) -> Vec<TileChoice> {
    let preferences = &model.player.preferences;
    let mut choices: Vec<TileChoice> = Vec::new();
    let uis = &model.admin.plugin_uis;
    let tiles = uis
        .tile_sources()
        .map(|(kind, sources)| (kind, sources, "卡片"));
    let previews = uis
        .preview_sources()
        .map(|(kind, sources)| (kind, sources, "预览"));
    for (kind, tiles, place) in tiles.chain(previews) {
        if tiles.iter().all(|tile| tile.official) {
            continue;
        }
        for tile in tiles {
            if choices
                .iter()
                .any(|known| known.capability == tile.capability)
            {
                continue;
            }
            let same = || {
                tiles
                    .iter()
                    .filter(|other| other.capability == tile.capability)
            };
            let default = same()
                .find(|other| other.official)
                .map_or("自带画法", |other| other.plugin_name.as_str());
            let mut options = vec![(String::new(), format!("默认 · {default}"))];
            options.extend(
                same()
                    .filter(|other| !other.official)
                    .map(|other| (other.plugin_id.clone(), other.plugin_name.clone())),
            );
            let selected = preferences
                .get(&tile.capability)
                .filter(|chosen| options.iter().any(|(id, _)| id == *chosen))
                .cloned()
                .unwrap_or_default();
            choices.push(TileChoice {
                capability: tile.capability.clone(),
                label: format!("{} · {place}", kind_label(&model.admin.plugins, kind)),
                options,
                selected,
            });
        }
    }
    choices
}

/// 类型的名字，没有写时用编号。
fn kind_label(plugins: &[PluginManifest], kind: &str) -> String {
    plugins
        .iter()
        .filter_map(|plugin| plugin.contributes.get("libraryKind"))
        .find(|declared| declared["id"].as_str().map(str::trim) == Some(kind))
        .and_then(|declared| declared["label"].as_str())
        .unwrap_or(kind)
        .to_string()
}

/// 每种素材一行下拉框。
pub(super) fn tile_card(choices: Signal<Vec<TileChoice>>) -> AnyView {
    dynamic(choices, |choices: &Vec<TileChoice>| {
        if choices.is_empty() {
            return ().into_any();
        }
        let rows = choices
            .iter()
            .map(|choice| {
                let mut select = Select::new(Some(choice.selected.clone()))
                    .options(
                        choice
                            .options
                            .iter()
                            .map(|(id, name)| SelectOption::new(id.clone(), name.clone()))
                            .collect::<Vec<_>>(),
                    )
                    .fit_options(true);
                Arc::make_mut(&mut select.style.layout).width = Some(LengthSpec::Shrink);
                let capability = choice.capability.clone();
                let value = choice.selected.clone();
                let picker = widget(select)
                    .prop::<Option<Arc<str>>, fields::select::value>(move || {
                        Some(Arc::from(value.as_str()))
                    })
                    .key(format!("admin-tile-{}", choice.capability))
                    .on_cx(move |_, event: &SelectChanged, cx| {
                        let plugin = event.value.to_string();
                        cx.dispatch_program_all(ShellMessage::Player(
                            PlayerMessage::SetPreference {
                                capability_id: capability.clone(),
                                plugin_id: (!plugin.is_empty()).then_some(plugin),
                            },
                        ));
                    })
                    .into_any();
                group_row_on_line(
                    settings_row(choice.label.clone())
                        .hint(Some(Arc::from("所选插件停用后回到默认。")))
                        .control(picker),
                )
            })
            .collect();
        spaced(card("admin-tile-card", "卡片和预览", rows), SpacingStep::Xl)
    })
    .into_any()
}
