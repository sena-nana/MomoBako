//! 条件写成字：搜索框的小片用短的，标题和智能文件夹的句子用全的。

use serde_json::Value;

use super::super::ShellViewModel;
use super::super::field_labels::facet_value_text;
use super::super::kind_view;
use super::fields::{self, Unit};
use crate::backend::services::repository::{
    AllOf, AnyOf, Condition, FieldCondition, NoneOf, PluginManifest,
};

/// 写字要用到的名字：类型叫什么由插件说。
#[derive(Clone, Copy)]
pub(crate) struct Words<'a> {
    pub plugins: &'a [PluginManifest],
}

/// 写多全。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Style {
    /// 小片里：「人物」「5 MB 以上」。
    Short,
    /// 句子里：「标签有 人物」「评分 4 星以上」。
    Full,
}

impl<'a> Words<'a> {
    pub(crate) fn of(model: &'a ShellViewModel) -> Self {
        Self {
            plugins: &model.admin.plugins,
        }
    }

    pub(crate) fn short(&self, condition: &Condition) -> String {
        self.condition(condition, Style::Short)
    }

    pub(crate) fn full(&self, condition: &Condition) -> String {
        self.condition(condition, Style::Full)
    }

    /// 叶子在「不要」里：「标了 已用过」。
    pub(crate) fn unwanted(&self, condition: &Condition) -> String {
        match condition {
            Condition::Field(leaf) if leaf.field == fields::TAGS && leaf.op == "is" => {
                format!("标了 {}", self.values(leaf))
            }
            other => self.full(other),
        }
    }

    fn condition(&self, condition: &Condition, style: Style) -> String {
        let join = |items: &[Condition], with: &str| {
            let words = items.iter().map(|item| match item {
                Condition::All(AllOf { all }) if all.len() > 1 => {
                    format!("（{}）", self.condition(item, style))
                }
                item => self.condition(item, style),
            });
            words.collect::<Vec<_>>().join(with)
        };
        match condition {
            Condition::All(AllOf { all }) => join(all, " 并且 "),
            Condition::Any(AnyOf { any }) => join(any, " 或 "),
            Condition::None(NoneOf { none }) => format!("不要 {}", join(none, " 或 ")),
            Condition::Field(leaf) => self.leaf(leaf, style),
            Condition::Unread(value) => format!("读不懂的条件 {}", cut(&value.to_string())),
        }
    }

    /// 一个值怎么写。
    pub(crate) fn value(&self, field: &str, value: &str) -> String {
        match field {
            fields::KIND => kind_view::kind_label(self.plugins, value),
            fields::SHAPE => fields::SHAPES
                .into_iter()
                .find(|(shape, _)| *shape == value)
                .map_or(value, |(_, label)| label)
                .into(),
            fields::FOLDER => match value.rsplit('/').next() {
                Some(name) if !name.is_empty() => name.into(),
                _ => "整个资源库".into(),
            },
            "progress.status" => facet_value_text("progressStatus", value),
            fields::RATING => format!("{value} 星"),
            field => facet_value_text(field, value),
        }
    }

    fn values(&self, leaf: &FieldCondition) -> String {
        fields::values(leaf)
            .iter()
            .map(|value| self.value(&leaf.field, value))
            .collect::<Vec<_>>()
            .join(" 或 ")
    }

    fn leaf(&self, leaf: &FieldCondition, style: Style) -> String {
        let field = leaf.field.as_str();
        let label = fields::label(field);
        if !fields::complete(leaf) {
            return format!("{label}…");
        }
        let full = style == Style::Full;
        match (field, leaf.op.as_str()) {
            (fields::TAGS, "empty") => "一个标签都没标".into(),
            (_, "empty") => format!("没有{label}"),
            (_, "present") => format!("有{label}"),
            (fields::TAGS, "is") if full => format!("标签有 {}", self.values(leaf)),
            (fields::FOLDER, "within") if full => format!("在 {} 里", self.values(leaf)),
            (fields::TAGS | fields::FOLDER | fields::KIND | fields::SHAPE | fields::COLOR, _)
                if matches!(leaf.op.as_str(), "is" | "near" | "within") =>
            {
                self.values(leaf)
            }
            (_, "is") if full => format!("{label}是 {}", self.values(leaf)),
            (_, "is") => self.values(leaf),
            (fields::TEXT, "contains") if full => format!("提到「{}」", self.values(leaf)),
            (fields::TEXT, "contains") => format!("「{}」", self.values(leaf)),
            (_, "contains") => format!("{label}有「{}」", self.values(leaf)),
            (_, "withinDays") => {
                let days = leaf.value.as_f64().unwrap_or_default();
                format!("{label} {}", fields::recent(days))
            }
            (_, "gt" | "gte" | "lt" | "lte" | "between") => range(leaf, label, style)
                .unwrap_or_else(|| format!("{label} {} {}", leaf.op, cut(&leaf.value.to_string()))),
            _ => format!("{label} {} {}", leaf.op, cut(&leaf.value.to_string())),
        }
    }
}

/// 有两头的条件。大小和星级看单位就知道说的是什么，短的不写字段名；看不出两头时为空。
fn range(leaf: &FieldCondition, label: &str, style: Style) -> Option<String> {
    let (from, to) = fields::bounds(leaf);
    let open = matches!(leaf.op.as_str(), "gt" | "lt");
    if from.is_string() || to.is_string() {
        let day = |value: &Value| {
            let text = value.as_str()?;
            Some(text.get(..10).unwrap_or(text).to_string())
        };
        let words = match (day(&from), day(&to)) {
            (Some(from), Some(to)) => format!("{from} 到 {to}"),
            (Some(from), None) => format!("{from} 以后"),
            (None, Some(to)) => format!("{to} 以前"),
            (None, None) => return None,
        };
        return Some(format!("{label} {words}"));
    }
    let unit = fields::unit(&leaf.field);
    let number = |value: &Value| {
        value
            .as_f64()
            .or_else(|| value.as_str()?.trim().parse::<f64>().ok())
    };
    let (from, to) = (number(&from), number(&to));
    let words = match (from, to) {
        (Some(from), None) if open => format!("超过 {}", unit.text(from)),
        (None, Some(to)) if open => format!("不到 {}", unit.text(to)),
        (None, None) => return None,
        (from, to) => unit.range(from, to),
    };
    let plain = matches!(unit, Unit::Bytes) && leaf.field == "asset.sizeBytes"
        || unit == Unit::Stars && style == Style::Short;
    Some(if plain {
        words
    } else {
        format!("{label} {words}")
    })
}

/// 太长的原文只留开头。
pub(crate) fn cut(text: &str) -> String {
    const MOST: usize = 40;
    match text.char_indices().nth(MOST) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.into(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn conditions_read_like_the_boards() {
        let words = Words { plugins: &[] };
        let size = Condition::field("asset.sizeBytes", "gte", 5 * 1024 * 1024);
        let used = Condition::field("tags", "is", "已用过");
        let rating = Condition::field("rating", "gte", 4);
        for (condition, short, full) in [
            (size.clone(), "5 MB 以上", "5 MB 以上"),
            (used.clone(), "已用过", "标签有 已用过"),
            (rating.clone(), "4 星以上", "评分 4 星以上"),
            (
                Condition::field("media.shape", "is", "portrait"),
                "竖图",
                "竖图",
            ),
            (
                Condition::field("artist", "is", json!(["甲", "乙"])),
                "甲 或 乙",
                "艺术家是 甲 或 乙",
            ),
            (
                Condition::field("asset.text", "contains", "封面"),
                "「封面」",
                "提到「封面」",
            ),
            (
                Condition::field("asset.folder", "within", "a/角色"),
                "角色",
                "在 角色 里",
            ),
            (
                Condition::field("tags", "empty", Value::Null),
                "一个标签都没标",
                "一个标签都没标",
            ),
            (
                Condition::field("width", "lt", 100),
                "宽度 不到 100",
                "宽度 不到 100",
            ),
            (
                Condition::field(
                    "shotAt",
                    "between",
                    json!(["2026-01-01", "2026-02-01T00:00:00Z"]),
                ),
                "拍摄时间 2026-01-01 到 2026-02-01",
                "拍摄时间 2026-01-01 到 2026-02-01",
            ),
            (
                Condition::field("asset.addedAt", "withinDays", 7),
                "添加时间 最近 7 天",
                "添加时间 最近 7 天",
            ),
            (Condition::field("tags", "is", json!([])), "标签…", "标签…"),
        ] {
            assert_eq!(words.short(&condition), short);
            assert_eq!(words.full(&condition), full);
        }
        assert_eq!(words.short(&Condition::none([used.clone()])), "不要 已用过");
        assert_eq!(words.unwanted(&used), "标了 已用过");
        let nested = Condition::any([Condition::all([size, used]), rating]);
        assert_eq!(
            words.short(&nested),
            "（5 MB 以上 并且 已用过） 或 4 星以上"
        );
        assert!(
            words
                .short(&Condition::Unread(json!({"a": 1})))
                .starts_with("读不懂的条件")
        );
    }
}
