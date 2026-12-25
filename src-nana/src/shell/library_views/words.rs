//! 库类型视图里的文案：数量单位、卡片副标题、月份和状态条的一句话。

use crate::backend::services::repository::EntryGroup;

use super::super::field_labels::{field_label, field_text};
use super::super::library_kind::LibraryView;
use super::first_key;

/// 一个文件用什么量词。
fn unit(kind: &str) -> &'static str {
    match kind {
        "audio" => "首",
        "image" => "张",
        "ebook" | "manga" => "本",
        "video" | "anime" => "部",
        _ => "个",
    }
}

/// 几个文件：`10 首`。
pub(in crate::shell) fn files(kind: &str, count: usize) -> String {
    format!("{count} {}", unit(kind))
}

/// 几组：`17 张专辑`。
fn groups(key: &str, count: usize) -> String {
    let unit = match key {
        "title" | "workTitle" => return format!("{count} 部作品"),
        "album" => "张",
        "artist" | "albumArtist" | "author" | "authors" => "位",
        "camera" | "lens" => "台",
        "series" | "seriesTitle" => "套",
        _ => "个",
    };
    format!("{count} {unit}{}", field_label(key))
}

/// 组里这几个字段各写成什么。值不止一种时人名写「多位艺术家」，别的字段略过。
fn field_words(group: &EntryGroup, keys: &[String]) -> Vec<String> {
    keys.iter()
        .filter_map(|key| {
            let field = group.fields.get(key)?;
            if field.distinct <= 1 {
                let text = field_text(key, &serde_json::Value::String(field.value.clone()));
                return (!text.is_empty()).then_some(text);
            }
            matches!(
                key.as_str(),
                "artist" | "albumArtist" | "author" | "authors"
            )
            .then(|| format!("多位{}", field_label(key)))
        })
        .collect()
}

/// 卡片标题下的两行：第一个副标题字段，再是其余字段和数量。第一个字段没有时只剩一行。
pub(in crate::shell) fn card_lines(
    view: &LibraryView,
    kind: &str,
    group: &EntryGroup,
) -> (String, String) {
    let (first, rest) = view.subtitle.split_at(view.subtitle.len().min(1));
    let mut tail = field_words(group, rest);
    tail.push(files(kind, group.count));
    let lead = field_words(group, first).pop().unwrap_or_default();
    (lead, tail.join(" · "))
}

/// 详情标题下的一行：`林间 · 2024 · 10 首 · 41 分钟`。
pub(in crate::shell) fn detail_line(view: &LibraryView, kind: &str, group: &EntryGroup) -> String {
    let mut parts = field_words(group, &view.subtitle);
    parts.push(files(kind, group.count));
    if group.total_duration_ms > 0 {
        parts.push(duration(group.total_duration_ms));
    }
    parts.join(" · ")
}

/// 总时长，精确到分钟：`41 分钟`、`2 小时 5 分钟`。
fn duration(ms: u64) -> String {
    let minutes = (ms + 30_000) / 60_000;
    match (minutes / 60, minutes % 60) {
        (0, 0) => "不到 1 分钟".into(),
        (0, minutes) => format!("{minutes} 分钟"),
        (hours, 0) => format!("{hours} 小时"),
        (hours, minutes) => format!("{hours} 小时 {minutes} 分钟"),
    }
}

/// 月份标题：`2026-10` 写成 `2026 年 10 月`，没有日期时是「无日期」。
pub(in crate::shell) fn month(bucket: Option<&str>) -> String {
    let Some(bucket) = bucket else {
        return "无日期".into();
    };
    match bucket.split_once('-') {
        Some((year, month)) => format!("{year} 年 {} 月", month.trim_start_matches('0')),
        None => format!("{bucket} 年"),
    }
}

/// 状态条：`17 张专辑 · 128 首 · 3 首没有专辑`。`group_count` 为空时不写组数（时间线）。
pub(in crate::shell) fn footer(
    view: &LibraryView,
    kind: &str,
    group_count: Option<usize>,
    (total, missing): (usize, usize),
) -> String {
    let key = first_key(view);
    let mut parts = Vec::new();
    if let Some(count) = group_count {
        parts.push(groups(key, count));
    }
    parts.push(files(kind, total));
    if missing > 0 {
        parts.push(format!("{}没有{}", files(kind, missing), field_label(key)));
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn months_and_durations_read_naturally() {
        assert_eq!(month(Some("2026-07")), "2026 年 7 月");
        assert_eq!(month(Some("2026-10")), "2026 年 10 月");
        assert_eq!(month(None), "无日期");
        assert_eq!(duration(41 * 60_000 + 10_000), "41 分钟");
        assert_eq!(duration(125 * 60_000), "2 小时 5 分钟");
        assert_eq!(duration(5_000), "不到 1 分钟");
    }
}
