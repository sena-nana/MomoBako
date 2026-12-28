//! 按一项元数据排全库时，值从取值表里顺着读，不用把元数据表里那一项逐个读出来解析。
//!
//! 取值表是给条件用的，多半能照它推出排序用的值；推不出来的（几个取值、截短了的长文字、对象）写索引时
//! 另记一行（[`odd_field`]），排序时按编号去读。

use super::*;
use crate::services::repository::browser::MetadataValue;

/// 取值表里推不出排序值的素材记在这个名下。
pub(super) fn odd_field(field: &str) -> String {
    format!("{field}@odd")
}

/// 只看取值表能不能推出排序用的值。`terms` 是写进表里的取值。
pub(super) fn is_plain(terms: &[String], value: Option<&serde_json::Value>) -> bool {
    let value = value.and_then(MetadataValue::of);
    let mut written = terms.iter().filter(|term| !term.is_empty());
    match (written.next(), written.next()) {
        (None, _) => value.is_none(),
        (Some(term), None) => value == term_value(clipped(term)),
        (Some(_), Some(_)) => false,
    }
}

/// 一个取值排序时算什么。
fn term_value(term: &str) -> Option<MetadataValue> {
    MetadataValue::of(&serde_json::Value::from(term))
}

/// 一项元数据在取值表里的样子。
pub(in super::super) struct FieldOrder {
    /// 各不相同的值。
    pub(in super::super) values: Vec<MetadataValue>,
    /// 哪一行是第几个值。换下来的旧行也在里面。
    pub(in super::super) docs: HashMap<i64, usize>,
    /// 要另外去读的行。
    pub(in super::super) odd: HashSet<i64>,
}

/// 读出一项元数据的取值，和 [`scan_rows`] 在同一个读事务里用。
pub(in super::super) fn field_order(
    connection: &Connection,
    field: &str,
) -> Result<FieldOrder, rusqlite::Error> {
    let id = |name: &str| {
        connection
            .prepare_cached("SELECT field FROM asset_index_fields WHERE name = ?1")?
            .query_row([name], |row| row.get::<_, i64>(0))
            .optional()
    };
    let mut order = FieldOrder {
        values: Vec::new(),
        docs: HashMap::new(),
        odd: HashSet::new(),
    };
    let mut statement = connection
        .prepare_cached("SELECT term, doc FROM asset_terms WHERE field = ?1 ORDER BY term, doc")?;
    if let Some(field) = id(&odd_field(field))? {
        let docs = statement.query_map([field], |row| row.get(1))?;
        order.odd = docs.collect::<Result<_, _>>()?;
    }
    let Some(field) = id(field)? else {
        return Ok(order);
    };
    let mut rows = statement.query([field])?;
    let mut last = String::new();
    while let Some(row) = rows.next()? {
        let term = row.get_ref(0)?.as_str()?;
        if term.is_empty() {
            continue;
        }
        if term != last {
            term.clone_into(&mut last);
            order.values.extend(term_value(term));
        }
        order.docs.insert(row.get(1)?, order.values.len() - 1);
    }
    Ok(order)
}
