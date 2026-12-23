//! 模板能用什么：数据名、格式化函数、样式变量和宿主组件 `AssetImage`。

use nana_ui_template::{AllowError, AllowList, Attr, Component};
use serde_json::Value;

use super::super::field_labels::field_text;
use super::super::files::local_time;
use super::view::asset_image;
use crate::backend::services::repository::PluginUiBundle;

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

/// 一个插件的模板共用的允许清单。
pub(super) fn list(bundle: &PluginUiBundle) -> Result<AllowList, String> {
    build().map_err(|error| format!("插件 {} 的允许清单：{error}", bundle.plugin_id))
}

fn build() -> Result<AllowList, AllowError> {
    let mut allow = AllowList::new();
    allow.data("asset")?;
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
fn grouped(count: i64) -> String {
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
        build().expect("允许清单");
        assert_eq!(size_text(1536.0), "1.5 KB");
        assert_eq!(size_text(12.0), "12 B");
        assert_eq!(grouped(1_234_567), "1,234,567");
        assert_eq!(grouped(-100), "-100");
    }
}
