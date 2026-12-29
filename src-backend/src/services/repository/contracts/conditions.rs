//! 条件的契约：搜索、智能文件夹、分面和列表共用一棵条件树。

use super::*;

/// 一个条件。`all` 全部满足、`any` 满足一个、`none` 都不满足，叶子是「字段 + 比较 + 值」。
///
/// 写法认不出来的原样留着（`Unread`），算「不知道」，不会因此变成全部通过，存回去也不丢。
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(untagged)]
pub enum Condition {
    All(AllOf),
    Any(AnyOf),
    None(NoneOf),
    Field(FieldCondition),
    Unread(serde_json::Value),
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AllOf {
    pub all: Vec<Condition>,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AnyOf {
    pub any: Vec<Condition>,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NoneOf {
    pub none: Vec<Condition>,
}

/// 叶子。字段和比较见 `docs/api-design.md` 的「Conditions」。
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FieldCondition {
    pub field: String,
    pub op: String,
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub value: serde_json::Value,
}

impl Default for Condition {
    fn default() -> Self {
        Self::all([])
    }
}

impl Condition {
    pub fn all(items: impl IntoIterator<Item = Condition>) -> Self {
        Self::All(AllOf {
            all: items.into_iter().collect(),
        })
    }

    pub fn any(items: impl IntoIterator<Item = Condition>) -> Self {
        Self::Any(AnyOf {
            any: items.into_iter().collect(),
        })
    }

    pub fn none(items: impl IntoIterator<Item = Condition>) -> Self {
        Self::None(NoneOf {
            none: items.into_iter().collect(),
        })
    }

    pub fn field(field: &str, op: &str, value: impl Into<serde_json::Value>) -> Self {
        Self::Field(FieldCondition {
            field: field.to_string(),
            op: op.to_string(),
            value: value.into(),
        })
    }

    /// 没有写任何条件，什么都满足。
    pub fn is_empty(&self) -> bool {
        match self {
            Self::All(AllOf { all }) => all.iter().all(Self::is_empty),
            Self::None(NoneOf { none }) => none.is_empty(),
            Self::Any(AnyOf { any }) => any.is_empty(),
            Self::Field(_) | Self::Unread(_) => false,
        }
    }

    /// 两个条件都要满足；最外层的 `all` 摊平，空的去掉。
    pub fn and(self, other: Self) -> Self {
        let mut items = Vec::new();
        for part in [self, other] {
            match part {
                part if part.is_empty() => {}
                Self::All(AllOf { all }) => items.extend(all),
                part => items.push(part),
            }
        }
        Self::all(items)
    }

    /// 从上到下走遍每个叶子。
    pub fn each_field<'a>(&'a self, visit: &mut impl FnMut(&'a FieldCondition)) {
        match self {
            Self::All(AllOf { all: items })
            | Self::Any(AnyOf { any: items })
            | Self::None(NoneOf { none: items }) => {
                items.iter().for_each(|item| item.each_field(visit))
            }
            Self::Field(leaf) => visit(leaf),
            Self::Unread(_) => {}
        }
    }
}

/// 一次查询：条件、排序和条数。智能文件夹存的就是它。
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EntryQuery {
    /// 写法的版本，现在是 2；1 是以前平铺的字段。
    pub version: u32,
    #[serde(default, rename = "where")]
    pub condition: Condition,
    /// 依次比较；空着时按路径。
    #[serde(default)]
    pub sort: Vec<SearchSort>,
    #[serde(default)]
    pub limit: Option<usize>,
    /// 只看这个合集里的，不按文件夹看。智能文件夹里不能写。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection_id: Option<String>,
}

impl Default for EntryQuery {
    fn default() -> Self {
        Self::of(Condition::default())
    }
}

impl EntryQuery {
    pub const VERSION: u32 = 2;

    pub fn of(condition: Condition) -> Self {
        Self {
            version: Self::VERSION,
            condition,
            sort: Vec::new(),
            limit: None,
            collection_id: None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.condition.is_empty()
            && self.sort.is_empty()
            && self.limit.is_none()
            && self.collection_id.is_none()
    }
}
