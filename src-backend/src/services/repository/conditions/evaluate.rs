//! 拿一件素材逐条判断条件。

use super::super::field_values::{field_values, split_field};
use super::super::search_engine::color_family;
pub(in super::super) use super::fields::Subject;
use super::*;
use crate::services::local_zone::day_start;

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
        // 空的一组等于没有条件。
        Condition::Any(items) if items.any.is_empty() => Verdict::Yes,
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

/// 一个时间：带时刻的，或者只写到日的。
///
/// 只写到日的没有时区，和同样只写到日的直接比日子；和带时刻的比时，算本机当地的那一整天。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in super::super) enum Moment {
    At(OffsetDateTime),
    /// 1970-01-01 起的天数。
    Day(i64),
}

impl Moment {
    /// 不早于 `start`；`open` 时要晚于它，`start` 只写到日的话就是那天过完以后。
    fn reaches(self, start: Self, open: bool) -> bool {
        match (self, start) {
            (Self::Day(day), Self::Day(start)) => day >= start + i64::from(open),
            (Self::At(at), Self::Day(start)) => {
                at.unix_timestamp() >= day_start(start + i64::from(open))
            }
            (_, Self::At(start)) => {
                let at = self.instant();
                at > start || (!open && at == start)
            }
        }
    }

    /// 不晚于 `end`；`open` 时要早于它。
    fn within(self, end: Self, open: bool) -> bool {
        match (self, end) {
            (Self::Day(day), Self::Day(end)) => day <= end - i64::from(open),
            (Self::At(at), Self::Day(end)) => {
                at.unix_timestamp() < day_start(end + i64::from(!open))
            }
            (_, Self::At(end)) => {
                let at = self.instant();
                at < end || (!open && at == end)
            }
        }
    }

    /// 只写到日的从当地那天开始算。
    fn instant(self) -> OffsetDateTime {
        match self {
            Self::At(at) => at,
            Self::Day(day) => OffsetDateTime::from_unix_timestamp(day_start(day))
                .unwrap_or(OffsetDateTime::UNIX_EPOCH),
        }
    }
}

/// 读懂了的一个叶子。
pub(in super::super) enum Test {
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
    Time {
        min: Option<Moment>,
        max: Option<Moment>,
        open: bool,
    },
    WithinDays(f64),
    Within(Vec<String>),
    Color {
        near: Vec<[i32; 3]>,
        families: Vec<&'static str>,
    },
}

impl Test {
    pub(in super::super) fn read(leaf: &FieldCondition) -> Option<Self> {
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
        let read = |value: Option<&serde_json::Value>| {
            value
                .map(|value| time_value(value.as_str()?))
                .map_or(Some(None), |found| found.map(Some))
        };
        Some(Self::Time {
            min: read(min)?,
            max: read(max)?,
            open,
        })
    }

    fn matches(&self, field: &str, subject: &Subject<'_>) -> bool {
        match self {
            Self::Empty(empty) => {
                let missing = match field {
                    // 代表整个文件夹的，看那个文件夹放在哪。
                    "asset.folder" => {
                        let asset = subject.asset;
                        let folder = asset.work_folder.as_ref();
                        let placed = folder.map_or(&asset.path, |folder| &folder.path);
                        !placed.contains('/')
                    }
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
            Self::Time { min, max, open } => subject.times(field).any(|time| {
                min.is_none_or(|min| time.reaches(min, *open))
                    && max.is_none_or(|max| time.within(max, *open))
            }),
            Self::WithinDays(days) => {
                let since = OffsetDateTime::now_utc() - time::Duration::seconds_f64(days * 86400.0);
                subject.times(field).any(|time| time.instant() >= since)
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
    pub(in super::super) fn times(&self, field: &str) -> impl Iterator<Item = Moment> {
        self.values(field)
            .into_iter()
            .filter_map(|value| time_value(value.as_str()?))
    }

    /// 素材有哪几个色系，不重复。
    pub(in super::super) fn color_families(&self) -> Vec<&'static str> {
        let mut families = self.colors().map(color_family::family).collect::<Vec<_>>();
        families.sort_unstable();
        families.dedup();
        families
    }

    /// 素材记下的主色和两种色板。
    pub(in super::super) fn colors(&self) -> impl Iterator<Item = [i32; 3]> + '_ {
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

pub(in super::super) fn is_blank(value: &serde_json::Value) -> bool {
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

/// 一段文字当时间看是什么时候：完整时间，或只写到日的日期。都不是时没有。
pub(in super::super) fn time_value(text: &str) -> Option<Moment> {
    let text = text.trim();
    if let Some(time) = parse_rfc3339_timestamp(text) {
        return Some(Moment::At(time));
    }
    if text.len() != 10 || !text.is_ascii() {
        return None;
    }
    let day = parse_rfc3339_timestamp(&format!("{}T00:00:00Z", text.replace('/', "-")))?;
    Some(Moment::Day(day.unix_timestamp().div_euclid(86_400)))
}
