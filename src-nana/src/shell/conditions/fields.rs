//! 能拿来写条件的字段：叫什么、用什么控件改、数值怎么写怎么读。
//!
//! 宿主自己的字段在这里起名，元数据的键用 `field_labels.rs` 的名字。字段的含义以后端为准
//! （`docs/api-design.md` 的「Conditions」），这里只管怎么给人看。

use serde_json::{Value, json};

use super::super::ShellViewModel;
use super::super::field_labels::facet_label;
use super::super::inspect_search_view::presenter::kind_options;
use crate::backend::services::repository::{FieldCondition, FieldProfile};

pub(crate) const TEXT: &str = "asset.text";
pub(crate) const KIND: &str = "asset.kind";
pub(crate) const FOLDER: &str = "asset.folder";
pub(crate) const EXTENSION: &str = "asset.extension";
pub(crate) const SHAPE: &str = "media.shape";
pub(crate) const COLOR: &str = "media.color";
pub(crate) const TAGS: &str = "tags";
pub(crate) const RATING: &str = "rating";

/// 不管哪种素材都能用的字段，「更多条件」和「再加一条」先列这些。
const GENERAL: [&str; 12] = [
    TAGS,
    "asset.sizeBytes",
    "asset.addedAt",
    RATING,
    SHAPE,
    COLOR,
    KIND,
    EXTENSION,
    FOLDER,
    "asset.modifiedAt",
    TEXT,
    "progress.status",
];

/// 四种形状和它们的写法。
pub(crate) const SHAPES: [(&str, &str); 4] = [
    ("landscape", "横图"),
    ("portrait", "竖图"),
    ("square", "方图"),
    ("panorama", "全景"),
];

/// 一个能选的字段。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct FieldOption {
    pub field: String,
    pub label: String,
}

/// 用什么控件改。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Control {
    /// 从已有的取值里挑。
    Values,
    /// 打几个字。
    Text,
    Number(Unit),
    Time,
}

/// 数值的单位：库里存的是字节、毫秒，写给人看的是 MB、分钟。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unit {
    Plain,
    Bytes,
    Minutes,
    Percent,
    Stars,
}

/// 字段的名字。
pub(crate) fn label(field: &str) -> &str {
    match field {
        TEXT => "名字和信息",
        "asset.name" => "名字",
        "asset.path" => "路径",
        EXTENSION => "格式",
        "asset.status" => "状态",
        KIND => "类型",
        FOLDER => "文件夹",
        "asset.sizeBytes" => "大小",
        "asset.addedAt" => "添加时间",
        "asset.modifiedAt" => "修改时间",
        COLOR => "颜色",
        SHAPE => "形状",
        "media.ratio" => "宽高比",
        "progress.status" => "进度",
        "progress.percent" => "看到多少",
        "progress.lastOpenedAt" => "最近打开",
        TAGS => "标签",
        field => facet_label(field),
    }
}

/// 数值写成什么单位。
pub(crate) fn unit(field: &str) -> Unit {
    match field {
        RATING => Unit::Stars,
        "progress.percent" | "progressPercent" => Unit::Percent,
        "totalExpandedSize" => Unit::Bytes,
        field if field.ends_with("izeBytes") => Unit::Bytes,
        field if field.ends_with("urationMs") => Unit::Minutes,
        _ => Unit::Plain,
    }
}

/// 值是列表里挑出来的，比较用哪一个。
pub(crate) fn choosing_op(field: &str) -> &'static str {
    match field {
        COLOR => "near",
        FOLDER => "within",
        _ => "is",
    }
}

/// 这一条用什么控件。元数据的键没有写明类型：现在的比较能看出来就照它，看不出来看库里实际是什么。
pub(crate) fn control(leaf: &FieldCondition, profile: Option<&FieldProfile>) -> Control {
    let field = leaf.field.as_str();
    match field {
        "asset.addedAt" | "asset.modifiedAt" | "progress.lastOpenedAt" => return Control::Time,
        "asset.sizeBytes" | "media.ratio" | "progress.percent" | RATING => {
            return Control::Number(unit(field));
        }
        TEXT | "asset.name" | "asset.path" => return Control::Text,
        field
            if ["asset.", "media.", "progress."]
                .iter()
                .any(|host| field.starts_with(host)) =>
        {
            return Control::Values;
        }
        _ => {}
    }
    let dated = |value: &Value| value.as_str().is_some_and(|text| text.contains('-'));
    match leaf.op.as_str() {
        "contains" => Control::Text,
        "withinDays" => Control::Time,
        "gt" | "gte" | "lt" | "lte" | "between" => {
            let bounds = std::slice::from_ref(&leaf.value);
            let bounds = leaf.value.as_array().map_or(bounds, Vec::as_slice);
            if bounds.iter().any(dated) {
                Control::Time
            } else {
                Control::Number(unit(field))
            }
        }
        _ if is_date(field) => Control::Time,
        "is" if !values(leaf).is_empty() => Control::Values,
        _ if profile.is_some_and(|profile| profile.spread.is_some()) => {
            Control::Number(unit(field))
        }
        _ => Control::Values,
    }
}

/// 元数据里记日期的键。按年、按月归并的不算，它们是取值。
fn is_date(field: &str) -> bool {
    !field.contains(':')
        && (field.ends_with("At") || field.ends_with("Date"))
        && !field.starts_with("date")
}

/// 新加的一条，还没填值。
pub(crate) fn blank(field: &str) -> FieldCondition {
    let leaf = |op: &str, value| FieldCondition {
        field: field.into(),
        op: op.into(),
        value,
    };
    match control(&leaf("", Value::Null), None) {
        Control::Values => leaf(choosing_op(field), json!([])),
        Control::Text => leaf("contains", json!("")),
        Control::Number(_) => leaf("gte", Value::Null),
        Control::Time => leaf("withinDays", Value::Null),
    }
}

/// 两头写反了没有。文字按先后比，日期正好也是；一头带时刻、一头只到日时只比日子。
pub(crate) fn after(from: &Value, to: &Value) -> bool {
    match (from.as_f64(), to.as_f64()) {
        (Some(from), Some(to)) => from > to,
        _ => match (from.as_str(), to.as_str()) {
            (Some(from), Some(to)) if from.len() == to.len() => from > to,
            (Some(from), Some(to)) => from.get(..10) > to.get(..10),
            _ => false,
        },
    }
}

/// 要填值的比较。别的不用填，或者是更新的版本才有的，都原样留着。
const NEED_VALUE: [&str; 10] = [
    "is",
    "contains",
    "gt",
    "gte",
    "lt",
    "lte",
    "between",
    "withinDays",
    "within",
    "near",
];

/// 填好了没有。没填好的只在界面上，不发给后端。
pub(crate) fn complete(leaf: &FieldCondition) -> bool {
    if !NEED_VALUE.contains(&leaf.op.as_str()) {
        return true;
    }
    match &leaf.value {
        Value::Null => false,
        Value::String(text) => !text.trim().is_empty() || leaf.op == "within",
        Value::Array(items) => items.iter().any(|item| !item.is_null()),
        _ => true,
    }
}

/// 一条里写的几个值，都当文字看。
pub(crate) fn values(leaf: &FieldCondition) -> Vec<String> {
    let one = |value: &Value| match value {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        value => Some(value.to_string()),
    };
    match &leaf.value {
        Value::Array(items) => items.iter().filter_map(one).collect(),
        value => one(value).into_iter().collect(),
    }
}

/// 数值条件的两头。
pub(crate) fn bounds(leaf: &FieldCondition) -> (Value, Value) {
    match (leaf.op.as_str(), &leaf.value) {
        ("gt" | "gte", value) => (value.clone(), Value::Null),
        ("lt" | "lte", value) => (Value::Null, value.clone()),
        ("between", Value::Array(items)) if items.len() == 2 => {
            (items[0].clone(), items[1].clone())
        }
        _ => (Value::Null, Value::Null),
    }
}

/// 照两头写成一条；两头都空时是没填好的。
pub(crate) fn between(field: &str, from: Value, to: Value) -> FieldCondition {
    let (op, value) = match (from.is_null(), to.is_null()) {
        (false, false) => ("between", json!([from, to])),
        (true, false) => ("lte", to),
        _ => ("gte", from),
    };
    FieldCondition {
        field: field.into(),
        op: op.into(),
        value,
    }
}

/// 现在能选的字段：先是哪里都有的，再是启用的类型各自声明的。眼前有素材的类型排在前面，用得上的先看到。
pub(crate) fn options(model: &ShellViewModel) -> Vec<FieldOption> {
    let here = kind_options(model);
    let mut kinds: Vec<_> = model.inspect.search_ui.filter.kinds.iter().collect();
    kinds.sort_by_key(|kind| here.iter().all(|option| option.id != kind.id));
    let mut found = Vec::<FieldOption>::new();
    let declared = kinds.iter().flat_map(|kind| &kind.facets);
    for field in GENERAL.into_iter().chain(declared.map(String::as_str)) {
        // 按年归并的字段就按日期选。
        let field = field.split(':').next().unwrap_or(field);
        let label = label(field);
        if found.iter().all(|option| option.label != label) {
            found.push(FieldOption {
                field: field.into(),
                label: label.into(),
            });
        }
    }
    found
}

impl Unit {
    /// 数和单位分开写，两头单位一样时只写一次。
    fn split(self, value: f64) -> (String, &'static str) {
        match self {
            Self::Plain => (trimmed(value), ""),
            Self::Percent => (trimmed(value), "%"),
            Self::Stars => (trimmed(value), " 星"),
            Self::Minutes => (trimmed(value / 60_000.0), " 分钟"),
            Self::Bytes => {
                const UNITS: [&str; 5] = [" B", " KB", " MB", " GB", " TB"];
                let mut value = value;
                let mut unit = 0;
                while value >= 1024.0 && unit + 1 < UNITS.len() {
                    value /= 1024.0;
                    unit += 1;
                }
                (trimmed(value), UNITS[unit])
            }
        }
    }

    pub(crate) fn text(self, value: f64) -> String {
        let (number, unit) = self.split(value);
        format!("{number}{unit}")
    }

    /// 「5 MB 以上」「1 到 10 MB」。
    pub(crate) fn range(self, from: Option<f64>, to: Option<f64>) -> String {
        match (from, to) {
            (Some(from), None) if self == Self::Stars && from >= 5.0 => "5 星".into(),
            // 「4 星以上」：星和后面的字之间不空格。
            (Some(from), None) if self == Self::Stars => format!("{}以上", self.text(from)),
            (None, Some(to)) if self == Self::Stars => format!("{}以下", self.text(to)),
            (Some(from), None) => format!("{} 以上", self.text(from)),
            (None, Some(to)) => format!("{} 以下", self.text(to)),
            (Some(from), Some(to)) => {
                let ((low, unit), (high, high_unit)) = (self.split(from), self.split(to));
                if (&low, unit) == (&high, high_unit) {
                    format!("{low}{unit}")
                } else if unit == high_unit {
                    format!("{low} 到 {high}{unit}")
                } else {
                    format!("{low}{unit} 到 {high}{high_unit}")
                }
            }
            (None, None) => String::new(),
        }
    }

    /// 读人打的数。`Ok(None)` 是没限制，`Err` 是看不懂。
    pub(crate) fn read(self, text: &str) -> Result<Option<f64>, String> {
        let text = text.trim().to_lowercase().replace(',', "");
        if text.is_empty() || text == "不限" {
            return Ok(None);
        }
        let end = text
            .find(|letter: char| !letter.is_ascii_digit() && letter != '.' && letter != '-')
            .unwrap_or(text.len());
        let (number, unit) = text.split_at(end);
        let scale = match (self, unit.trim()) {
            (_, "") if self == Self::Bytes => 1024.0 * 1024.0,
            (Self::Bytes, "b" | "字节") => 1.0,
            (Self::Bytes, "k" | "kb") => 1024.0,
            (Self::Bytes, "m" | "mb") => 1024.0 * 1024.0,
            (Self::Bytes, "g" | "gb") => 1024f64.powi(3),
            (Self::Bytes, "t" | "tb") => 1024f64.powi(4),
            (Self::Minutes, "" | "分" | "分钟" | "min" | "m") => 60_000.0,
            (Self::Minutes, "秒" | "s") => 1000.0,
            (Self::Minutes, "时" | "小时" | "h") => 3_600_000.0,
            (Self::Percent, "" | "%") | (Self::Stars, "" | "星") | (Self::Plain, "") => 1.0,
            _ => return Err(format!("看不懂「{}」", text)),
        };
        number
            .parse::<f64>()
            .ok()
            .filter(|number| number.is_finite())
            .map(|number| Some(number * scale))
            .ok_or_else(|| format!("看不懂「{}」", text))
    }

    /// 能直接点的几档。
    pub(crate) fn presets(self) -> &'static [(Option<f64>, Option<f64>)] {
        const MB: f64 = 1024.0 * 1024.0;
        const MINUTE: f64 = 60_000.0;
        match self {
            Self::Bytes => &[
                (None, Some(MB)),
                (Some(MB), Some(10.0 * MB)),
                (Some(100.0 * MB), None),
            ],
            Self::Minutes => &[
                (None, Some(5.0 * MINUTE)),
                (Some(5.0 * MINUTE), Some(30.0 * MINUTE)),
                (Some(60.0 * MINUTE), None),
            ],
            Self::Stars => &[(Some(3.0), None), (Some(4.0), None), (Some(5.0), None)],
            Self::Percent => &[(None, Some(50.0)), (Some(50.0), None)],
            Self::Plain => &[],
        }
    }
}

/// 最多两位小数，末尾的零不写。
fn trimmed(value: f64) -> String {
    let text = format!("{value:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// 时间能直接点的几档，单位是天。
pub(crate) const RECENT: [f64; 4] = [1.0, 7.0, 30.0, 365.0];

/// 「最近 7 天」。
pub(crate) fn recent(days: f64) -> String {
    match days {
        1.0 => "最近一天".into(),
        365.0 => "最近一年".into(),
        days => format!("最近 {} 天", trimmed(days)),
    }
}

/// 读人打的日期：「2026」「2026-3」「2026 年 3 月 5 日」。只写到年或月时，`end` 为真取最后一天。
pub(crate) fn read_day(text: &str, end: bool) -> Result<Option<String>, String> {
    let wrong = || format!("看不懂「{}」，写成 2026-03-05 这样", text.trim());
    if matches!(text.trim(), "" | "不限") {
        return Ok(None);
    }
    let parts = text
        .split(|letter: char| !letter.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .map(|part| part.parse::<u32>().map_err(|_| wrong()))
        .collect::<Result<Vec<_>, _>>()?;
    let (year, month, day) = match parts[..] {
        [year] => (year, None, None),
        [year, month] => (year, Some(month), None),
        [year, month, day] => (year, Some(month), Some(day)),
        _ => return Err(wrong()),
    };
    let month = month.unwrap_or(if end { 12 } else { 1 });
    if !(1000..=9999).contains(&year) || !(1..=12).contains(&month) {
        return Err(wrong());
    }
    let last = match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    let day = day.unwrap_or(if end { last } else { 1 });
    if !(1..=last).contains(&day) {
        return Err(wrong());
    }
    Ok(Some(format!("{year:04}-{month:02}-{day:02}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 写出来的数打回去还是同一个数，单位怎么省略都认。
    #[test]
    fn numbers_read_back_what_they_write() {
        const MB: f64 = 1024.0 * 1024.0;
        let bytes = Unit::Bytes;
        assert_eq!(bytes.range(Some(5.0 * MB), None), "5 MB 以上");
        assert_eq!(bytes.range(Some(MB), Some(10.0 * MB)), "1 到 10 MB");
        assert_eq!(bytes.range(Some(1024.0), Some(MB)), "1 KB 到 1 MB");
        assert_eq!(Unit::Stars.range(Some(5.0), None), "5 星");
        for text in ["5 MB", "5", "5m", "5120 kb"] {
            assert_eq!(bytes.read(text), Ok(Some(5.0 * MB)), "{text}");
        }
        assert_eq!(bytes.read(" 不限 "), Ok(None));
        assert!(bytes.read("很大").is_err() && Unit::Plain.read("5 mb").is_err());
        assert_eq!(Unit::Minutes.text(90_000.0), "1.5 分钟");
        assert_eq!(Unit::Minutes.read("1 小时"), Ok(Some(3_600_000.0)));
    }

    #[test]
    fn dates_fill_in_the_missing_part() {
        let read = |text, end| read_day(text, end).ok().flatten();
        assert_eq!(read("2024", false).as_deref(), Some("2024-01-01"));
        assert_eq!(read("2024-2", true).as_deref(), Some("2024-02-29"));
        assert_eq!(
            read("2026 年 3 月 5 日", true).as_deref(),
            Some("2026-03-05")
        );
        assert_eq!(read_day("", false), Ok(None));
        assert!(read_day("2026-02-30", false).is_err() && read_day("上周", false).is_err());
    }

    /// 元数据的键照现在的比较和库里实际的值选控件。
    #[test]
    fn open_fields_choose_their_control() {
        let leaf = |field: &str, op: &str, value| FieldCondition {
            field: field.into(),
            op: op.into(),
            value,
        };
        let of = |leaf: FieldCondition| control(&leaf, None);
        assert_eq!(of(leaf("artist", "is", json!([]))), Control::Values);
        assert_eq!(of(leaf("artist", "contains", json!("a"))), Control::Text);
        assert_eq!(
            of(leaf("width", "gte", json!(3))),
            Control::Number(Unit::Plain)
        );
        assert_eq!(of(leaf("made", "gte", json!("2026-01-01"))), Control::Time);
        assert_eq!(of(blank("shotAt")), Control::Time);
        assert!(!complete(&blank("shotAt")) && !complete(&blank(TAGS)));
        assert!(complete(&leaf(TAGS, "empty", Value::Null)));
        let (from, to) = bounds(&between("width", json!(1), json!(2)));
        assert_eq!((from, to), (json!(1), json!(2)));
    }

    /// 一头带时刻时只比日子，同一天的不算写反。
    #[test]
    fn a_day_and_a_moment_on_it_are_in_order() {
        let (moment, day) = (json!("2026-12-10T08:00:00Z"), json!("2026-12-10"));
        assert!(!after(&moment, &day));
        assert!(after(&moment, &json!("2026-12-09")));
        assert!(after(&json!(3), &json!(2)));
    }
}
