//! 拿一件素材逐条判断条件。

use super::super::field_values::{field_values, split_field};
use super::super::search_engine::color_family;
pub(in super::super) use super::fields::Subject;
use super::*;

/// 一个条件的结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Verdict {
    Yes,
    No,
    /// 条件里有认不出来的字段、比较或值。
    Unknown,
}

impl From<bool> for Verdict {
    fn from(value: bool) -> Self {
        if value {
            Self::Yes
        } else {
            Self::No
        }
    }
}

/// 判断整棵树。
///
/// `all` 有一个「不是」就是「不是」，`any` 有一个「是」就是「是」；剩下的里面有「不知道」就是
/// 「不知道」。`none` 是 `any` 反过来，「不知道」反过来还是「不知道」。
pub(in super::super) fn evaluate(condition: &Condition, subject: &Subject<'_>) -> Verdict {
    let decided = |items: &[Condition], decisive: Verdict, otherwise: Verdict| {
        let mut unknown = false;
        for item in items {
            match evaluate(item, subject) {
                verdict if verdict == decisive => return decisive,
                Verdict::Unknown => unknown = true,
                _ => {}
            }
        }
        if unknown {
            Verdict::Unknown
        } else {
            otherwise
        }
    };
    match condition {
        Condition::All(items) => decided(&items.all, Verdict::No, Verdict::Yes),
        Condition::Any(items) => decided(&items.any, Verdict::Yes, Verdict::No),
        Condition::None(items) => match decided(&items.none, Verdict::Yes, Verdict::No) {
            Verdict::Yes => Verdict::No,
            Verdict::No => Verdict::Yes,
            Verdict::Unknown => Verdict::Unknown,
        },
        Condition::Field(leaf) => match Test::read(leaf) {
            Some(test) => test.matches(leaf.field.trim(), subject).into(),
            None => Verdict::Unknown,
        },
        Condition::Unread(_) => Verdict::Unknown,
    }
}

/// 整棵树里认不出来的叶子，写给用户看。
pub(in super::super) fn unread_conditions(condition: &Condition) -> Vec<String> {
    match condition {
        Condition::All(AllOf { all: items })
        | Condition::Any(AnyOf { any: items })
        | Condition::None(NoneOf { none: items }) => {
            items.iter().flat_map(unread_conditions).collect()
        }
        Condition::Field(leaf) if Test::read(leaf).is_none() => {
            vec![format!("{} {} {}", leaf.field, leaf.op, leaf.value)]
        }
        Condition::Field(_) => Vec::new(),
        Condition::Unread(value) => vec![value.to_string()],
    }
}

/// 时间的一段，两头都含。只写到日的上限算到那天结束。
type TimeSpan = (Option<OffsetDateTime>, Option<OffsetDateTime>);

/// 读懂了的一个叶子。
enum Test {
    Empty(bool),
    /// 等于其中一个，不分大小写。
    Is(Vec<String>),
    /// 文字里有其中一个。
    Contains(Vec<String>),
    Number {
        min: Option<f64>,
        max: Option<f64>,
        /// 「大于」「小于」不含两头。
        open: bool,
    },
    Time(TimeSpan, bool),
    WithinDays(f64),
    Within(Vec<String>),
    Color {
        near: Vec<[i32; 3]>,
        families: Vec<&'static str>,
    },
}

impl Test {
    fn read(leaf: &FieldCondition) -> Option<Self> {
        let kind = field_type(leaf.field.trim())?;
        match leaf.op.as_str() {
            "empty" => return Some(Self::Empty(true)),
            "present" => return Some(Self::Empty(false)),
            _ => {}
        }
        match (kind, leaf.op.as_str()) {
            (FieldType::Folder, "within") => {
                // 文件夹分大小写；空的是最上层，等于整个库。
                let folders = match &leaf.value {
                    serde_json::Value::Array(items) => items.as_slice(),
                    value => std::slice::from_ref(value),
                };
                let folders = folders
                    .iter()
                    .map(|folder| normalize_directory_path(folder.as_str()?).ok())
                    .collect::<Option<Vec<_>>>()
                    .filter(|folders| !folders.is_empty())?;
                Some(Self::Within(folders))
            }
            (FieldType::Color, "near") => {
                let wanted = texts(&leaf.value)?;
                let near = wanted
                    .iter()
                    .filter_map(|text| hex_rgb(text))
                    .collect::<Vec<_>>();
                let families = wanted
                    .iter()
                    .filter_map(|text| color_family::named(text))
                    .collect::<Vec<_>>();
                (near.len() + families.len() == wanted.len())
                    .then_some(Self::Color { near, families })
            }
            (FieldType::Text | FieldType::Open | FieldType::Number, "is") => {
                Some(Self::Is(texts(&leaf.value)?))
            }
            (FieldType::Text | FieldType::Open | FieldType::Everything, "contains") => {
                Some(Self::Contains(texts(&leaf.value)?))
            }
            (FieldType::Time | FieldType::Open, "withinDays") => json_value_to_f64(&leaf.value)
                .filter(|days| days.is_finite() && *days >= 0.0)
                .map(Self::WithinDays),
            (FieldType::Number | FieldType::Time | FieldType::Open, op) => {
                let (min, max) = match op {
                    "gt" | "gte" => (Some(&leaf.value), None),
                    "lt" | "lte" => (None, Some(&leaf.value)),
                    "between" => match leaf.value.as_array()?.as_slice() {
                        [min, max] => (Some(min), Some(max)),
                        _ => return None,
                    },
                    _ => return None,
                };
                let min = min.filter(|value| !value.is_null());
                let max = max.filter(|value| !value.is_null());
                let open = matches!(op, "gt" | "lt");
                Self::range(kind, min, max, open)
            }
            _ => None,
        }
    }

    /// 两头都是数就比数，都是日期就比时间；一头也没有或两头不一样时认不出。
    fn range(
        kind: FieldType,
        min: Option<&serde_json::Value>,
        max: Option<&serde_json::Value>,
        open: bool,
    ) -> Option<Self> {
        if min.is_none() && max.is_none() {
            return None;
        }
        if kind != FieldType::Time {
            let read = |value: Option<&serde_json::Value>| {
                value
                    .map(json_value_to_f64)
                    .map_or(Some(None), |found| found.map(Some))
            };
            if let (Some(min), Some(max)) = (read(min), read(max)) {
                return Some(Self::Number { min, max, open });
            }
            if kind == FieldType::Number {
                return None;
            }
        }
        // 「晚于某天」从那天结束算起，「早于某天」到那天开始为止。
        let read = |value: Option<&serde_json::Value>, end: bool| {
            value
                .map(|value| time_of(value.as_str()?, end != open))
                .map_or(Some(None), |found| found.map(Some))
        };
        Some(Self::Time((read(min, false)?, read(max, true)?), open))
    }

    fn matches(&self, field: &str, subject: &Subject<'_>) -> bool {
        match self {
            Self::Empty(empty) => {
                let missing = match field {
                    "asset.folder" => !subject.asset.path.contains('/'),
                    "asset.text" => false,
                    "media.color" => subject.colors().next().is_none(),
                    _ => subject.values(split_field(field).0).iter().all(is_blank),
                };
                missing == *empty
            }
            Self::Is(wanted) => self::is_one_of(field, subject, wanted),
            Self::Contains(wanted) if field == "asset.text" => {
                let text = subject.everything();
                wanted.iter().any(|wanted| text.contains(wanted))
            }
            Self::Contains(wanted) => {
                // 元数据的列表和对象按整段文字找，和以前一样。
                let whole = subject
                    .metadata
                    .get(field)
                    .filter(|_| field_type(field) == Some(FieldType::Open));
                let found = |value: &serde_json::Value| {
                    let text = json_value_to_search_text(value).to_lowercase();
                    wanted.iter().any(|wanted| text.contains(wanted))
                };
                match whole {
                    Some(value) => found(value),
                    None => subject.values(field).iter().any(found),
                }
            }
            Self::Number { min, max, open } => subject
                .values(field)
                .iter()
                .filter_map(json_value_to_f64)
                .any(|value| inside(&value, min.as_ref(), max.as_ref(), *open)),
            Self::Time((min, max), open) => subject
                .times(field)
                .any(|value| inside(&value, min.as_ref(), max.as_ref(), *open)),
            Self::WithinDays(days) => {
                let since = OffsetDateTime::now_utc() - time::Duration::seconds_f64(days * 86400.0);
                subject.times(field).any(|value| value >= since)
            }
            Self::Within(folders) => folders.iter().any(|folder| {
                folder.is_empty()
                    || subject
                        .asset
                        .path
                        .strip_prefix(folder.as_str())
                        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            }),
            Self::Color { near, families } => subject.colors().any(|color| {
                families.contains(&color_family::family(color))
                    || near.iter().any(|wanted| close_color(color, *wanted))
            }),
        }
    }
}

impl Subject<'_> {
    fn times(&self, field: &str) -> impl Iterator<Item = OffsetDateTime> {
        self.values(field)
            .into_iter()
            .filter_map(|value| time_of(value.as_str()?, false))
    }

    /// 素材有哪几个色系，不重复。
    pub(in super::super) fn color_families(&self) -> Vec<&'static str> {
        let mut families = self.colors().map(color_family::family).collect::<Vec<_>>();
        families.sort_unstable();
        families.dedup();
        families
    }

    /// 素材记下的主色和两种色板。
    fn colors(&self) -> impl Iterator<Item = [i32; 3]> + '_ {
        ["color", "palette", "thumbnailPalette"]
            .into_iter()
            .flat_map(|key| self.values(key))
            .filter_map(|value| hex_rgb(value.as_str()?))
    }
}

fn is_one_of(field: &str, subject: &Subject<'_>, wanted: &[String]) -> bool {
    if field_type(field) == Some(FieldType::Open) {
        // 日期可以按年按月，列表每项算一个值，和分面里数出来的一致。
        return field_values(subject.asset, subject.metadata, field)
            .iter()
            .any(|value| wanted.contains(&value.key));
    }
    subject.values(field).iter().any(|value| {
        let text = json_value_to_search_text(value).trim().to_lowercase();
        wanted.contains(&text)
    })
}

fn inside<T: PartialOrd>(value: &T, min: Option<&T>, max: Option<&T>, open: bool) -> bool {
    min.is_none_or(|min| value > min || (!open && value == min))
        && max.is_none_or(|max| value < max || (!open && value == max))
}

fn is_blank(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => true,
        serde_json::Value::String(text) => text.trim().is_empty(),
        serde_json::Value::Array(items) => items.iter().all(is_blank),
        serde_json::Value::Object(map) => map.is_empty(),
        _ => false,
    }
}

/// 条件的值：一个或几个文字，去掉空白和空的，转成小写。一个也没有时认不出。
fn texts(value: &serde_json::Value) -> Option<Vec<String>> {
    let items = match value {
        serde_json::Value::Array(items) => items.as_slice(),
        value => std::slice::from_ref(value),
    };
    let texts = items
        .iter()
        .filter(|item| !item.is_null() && !item.is_object() && !item.is_array())
        .map(|item| json_value_to_search_text(item).trim().to_lowercase())
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>();
    (!texts.is_empty()).then_some(texts)
}

/// 完整时间，或只写到日的日期。`end` 时取那天的最后一刻。
fn time_of(text: &str, end: bool) -> Option<OffsetDateTime> {
    let text = text.trim();
    if let Some(time) = parse_rfc3339_timestamp(text) {
        return Some(time);
    }
    if text.len() != 10 || !text.is_ascii() {
        return None;
    }
    let day = parse_rfc3339_timestamp(&format!("{}T00:00:00Z", text.replace('/', "-")))?;
    Some(if end {
        day + time::Duration::DAY - time::Duration::NANOSECOND
    } else {
        day
    })
}
