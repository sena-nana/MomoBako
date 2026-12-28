//! 模板能用什么：数据名、本地状态、格式化函数、样式变量和宿主组件。

use nana_ui::icons_tabler as tabler;
use nana_ui_core::Icon;
use nana_ui_template::{AllowError, AllowList, Attr, Component};
use serde_json::Value;

use super::super::field_labels::field_text;
use super::super::files::local_time;
use super::surface::{HostBody, asset_grid, host_body};
use super::view::asset_image;
use crate::backend::services::repository::{PluginUiItem, PluginUiSlot};

/// `DESIGN.md` 的变量对应的主题角色和档位。
const VARIABLES: &[(&str, &str)] = &[
    ("--bg", "theme(background)"),
    ("--bg-elev", "theme(surface)"),
    ("--bg-subtle", "theme(subtle)"),
    ("--bg-hover", "theme(hover)"),
    ("--bg-active", "theme(active)"),
    ("--border-soft", "theme(border-soft)"),
    ("--border", "theme(border)"),
    ("--border-strong", "theme(border-strong)"),
    ("--text", "theme(text)"),
    ("--text-muted", "theme(muted)"),
    ("--text-faint", "theme(faint)"),
    ("--on-media", "theme(on-media)"),
    ("--accent", "theme(accent)"),
    ("--accent-strong", "theme(accent-strong)"),
    ("--accent-soft", "theme(accent-soft)"),
    ("--accent-text", "theme(accent-text)"),
    ("--ok", "theme(success)"),
    ("--ok-soft", "theme(subtle)"),
    ("--warn", "theme(warning)"),
    ("--warn-soft", "theme(warning-soft)"),
    ("--err", "theme(danger)"),
    ("--err-soft", "theme(danger-soft-hover)"),
    ("--space-xxs", "theme(space-xxs)"),
    ("--space-xs", "theme(space-xs)"),
    ("--space-sm", "theme(space-sm)"),
    ("--space-md", "theme(space-md)"),
    ("--space-lg", "theme(space-lg)"),
    ("--space-xl", "theme(space-xl)"),
    ("--radius-xs", "theme(radius-xs)"),
    ("--radius-sm", "theme(radius-sm)"),
    ("--radius-md", "theme(radius-md)"),
    ("--radius-lg", "theme(radius-lg)"),
    ("--radius-xl", "theme(radius-xl)"),
];

/// 按钮的 `icon` 能写的名字。
const ICONS: [(&str, Icon); 18] = [
    ("check", tabler::CHECK),
    ("chevron-left", tabler::CHEVRON_LEFT),
    ("chevron-right", tabler::CHEVRON_RIGHT),
    ("close", tabler::X),
    ("download", tabler::DOWNLOAD),
    ("edit", tabler::PENCIL),
    ("external-link", tabler::EXTERNAL_LINK),
    ("folder-open", tabler::FOLDER_OPEN),
    ("grid", tabler::LAYOUT_GRID),
    ("heart", tabler::HEART),
    ("list", tabler::LIST),
    ("play", tabler::PLAYER_PLAY),
    ("playlist-add", tabler::PLAYLIST_ADD),
    ("plus", tabler::PLUS),
    ("refresh", tabler::REFRESH),
    ("search", tabler::SEARCH),
    ("star", tabler::STAR),
    ("trash", tabler::TRASH),
];

/// 一个界面的允许清单：能读哪些数据按插槽定，`tile` 以外的能用本地状态和事件。
pub(super) fn list(item: &PluginUiItem) -> Result<AllowList, AllowError> {
    let data: &[&str] = match item.slot {
        PluginUiSlot::Tile | PluginUiSlot::Inspector => &["asset"],
        PluginUiSlot::View => &["query", "data"],
        PluginUiSlot::Preview => &["asset", "data"],
        PluginUiSlot::Settings => &["config", "data"],
        PluginUiSlot::Tool => &["data"],
    };
    let mut allow = AllowList::new();
    for name in data {
        allow.data(name)?;
    }
    if item.slot != PluginUiSlot::Tile {
        allow.events();
        for name in item.state.keys() {
            allow.state(name)?;
        }
        for (name, icon) in ICONS {
            allow.icon(name, icon)?;
        }
    }
    if item.slot == PluginUiSlot::Preview {
        for (name, body) in [
            ("ImageViewport", HostBody::Image),
            ("MediaPlayer", HostBody::Media),
            ("ModelViewport", HostBody::Model),
        ] {
            allow.component(Component::new(name, move |props| host_body(props, body)).nodes(20))?;
        }
    }
    if item.slot == PluginUiSlot::View {
        allow.component(Component::new("AssetGrid", asset_grid).nodes(40))?;
    }
    for (name, value) in VARIABLES {
        allow.variable(name, value)?;
    }
    allow
        .formatter("date", |values| {
            let raw = values.first()?.as_str()?;
            let text = local_time::format(raw).unwrap_or_else(|| raw.to_string());
            // 只要日期，不要时分秒。
            Some(text.split(' ').next().unwrap_or_default().to_string())
        })?
        .formatter("text", |values| {
            // 多个值的字段用「、」连起来。
            let text = field_text("", values.first()?);
            (!text.is_empty()).then_some(text)
        })?
        .formatter("size", |values| Some(size_text(values.first()?.as_f64()?)))?
        .formatter("duration", |values| {
            let text = field_text("durationMs", values.first()?);
            (!text.is_empty()).then_some(text)
        })?
        .formatter("count", |values| match values.first()? {
            Value::Array(items) => Some(items.len().to_string()),
            Value::Object(items) => Some(items.len().to_string()),
            value => value.as_f64().map(|count| grouped(count as i64)),
        })?;
    allow.component(
        Component::new("AssetImage", asset_image)
            .attr(Attr::json("asset").reads(["_image"]))
            .attr(Attr::one_of("fit", ["cover", "contain"]))
            .nodes(2),
    )?;
    allow.component(
        Component::new("ShareBar", super::super::share_bar::share_bar)
            .attr(Attr::json("parts"))
            .nodes(8),
    )?;
    Ok(allow)
}

/// 字节数写成大小，和列表里的写法一样。
fn size_text(bytes: f64) -> String {
    const UNITS: [(&str, f64); 3] = [
        ("GB", 1024.0 * 1024.0 * 1024.0),
        ("MB", 1024.0 * 1024.0),
        ("KB", 1024.0),
    ];
    UNITS.iter().find(|(_, unit)| bytes >= *unit).map_or_else(
        || format!("{bytes:.0} B"),
        |(name, unit)| format!("{:.1} {name}", bytes / unit),
    )
}

/// 每三位加一个逗号。
pub(in crate::shell) fn grouped(count: i64) -> String {
    let digits = count.unsigned_abs().to_string();
    let mut text = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    if count < 0 { format!("-{text}") } else { text }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_allow_list_is_valid_and_formats_like_the_list() {
        for slot in ["tile", "inspector", "view", "preview", "settings", "tool"] {
            let item: PluginUiItem = serde_json::from_value(
                serde_json::json!({ "id": "a", "slot": slot, "entry": "ui/a.vue",
                    "state": { "tab": "a" } }),
            )
            .expect("声明");
            list(&item).expect(slot);
        }
        assert_eq!(size_text(1536.0), "1.5 KB");
        assert_eq!(size_text(12.0), "12 B");
        assert_eq!(grouped(1_234_567), "1,234,567");
        assert_eq!(grouped(-100), "-100");
    }
}
