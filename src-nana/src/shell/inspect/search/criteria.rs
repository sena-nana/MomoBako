//! 搜索框里现在的条件：一列要同时满足的条件，加上怎么排。
//!
//! 就是后端查询的那棵条件树，不另存一份。打开的文件夹是范围，不写在这一列里，发请求时才拼上。

use serde_json::json;

use super::super::super::conditions::{self, fields};
use super::FilterScope;
use crate::backend::services::repository::{
    Condition, EntryQuery, FieldCondition, SearchRequest, SearchSort,
};

/// 现在生效的条件。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Criteria {
    pub(crate) items: Vec<Condition>,
    /// 空着时按路径。
    pub(crate) sort: Vec<SearchSort>,
}

impl Criteria {
    pub(crate) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// 只有打的字。在全部资源库里找时只能这样。
    pub(crate) fn only_words(&self) -> bool {
        fn words(condition: &Condition) -> bool {
            match condition {
                Condition::Field(leaf) => leaf.field == fields::TEXT,
                Condition::Unread(_) => false,
                group => conditions::children(group).is_none_or(|items| items.iter().all(words)),
            }
        }
        self.items.iter().all(words)
    }

    /// 在这个范围里按这些条件找。
    pub(crate) fn request(&self, scope: &FilterScope) -> SearchRequest {
        let within = scope
            .folder()
            .map(|folder| Condition::field(fields::FOLDER, "within", folder));
        SearchRequest {
            repo_id: scope.repo_id.clone(),
            query: EntryQuery {
                sort: self.sort.clone(),
                collection_id: scope.collection.clone(),
                ..EntryQuery::of(Condition::all(within.into_iter().chain(self.items.clone())))
            },
            ..SearchRequest::default()
        }
    }

    /// 最外层关于这个字段的一条。
    pub(crate) fn leaf(&self, field: &str) -> Option<&FieldCondition> {
        conditions::top_leaf(&self.items, field)
    }

    /// 这个字段选了哪些取值。
    pub(crate) fn chosen(&self, field: &str) -> Vec<String> {
        conditions::chosen(&self.items, field)
    }

    /// 换成这一条，`leaf` 为空时去掉这个字段的。
    pub(crate) fn put(&mut self, field: &str, leaf: Option<Condition>) {
        let index = self
            .items
            .iter()
            .position(|item| matches!(item, Condition::Field(leaf) if leaf.field == field));
        match (index, leaf) {
            (Some(index), Some(leaf)) => self.items[index] = leaf,
            (Some(index), None) => {
                self.items.remove(index);
            }
            (None, Some(leaf)) => self.items.push(leaf),
            (None, None) => {}
        }
    }

    /// 至少几星。
    pub(crate) fn set_rating(&mut self, rating: Option<f64>) {
        let rating = rating.filter(|rating| *rating > 0.0);
        self.put(
            fields::RATING,
            rating.map(|rating| Condition::field(fields::RATING, "gte", json!(rating))),
        );
    }

    /// 至少几星，没有这条时是 0。
    pub(crate) fn rating(&self) -> f64 {
        self.leaf(fields::RATING)
            .filter(|leaf| leaf.op == "gte")
            .and_then(|leaf| leaf.value.as_f64())
            .unwrap_or_default()
    }

    /// 去掉从取值里选的（格式、艺术家这些），换了文件夹以后它们不一定还有。
    pub(super) fn drop_values(&mut self) {
        self.items.retain(|item| {
            let Condition::Field(leaf) = item else {
                return true;
            };
            let host = ["asset.", "media.", "progress."]
                .iter()
                .any(|prefix| leaf.field.starts_with(prefix));
            leaf.op != "is" || leaf.field == fields::TAGS || host && leaf.field != fields::EXTENSION
        });
    }
}
