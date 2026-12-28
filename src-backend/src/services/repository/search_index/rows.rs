//! 结果清单要的几项：随索引一起写，按路径的自然序放着，列的时候扫一遍就是排好的。

use super::lookup::Narrowed;
use super::*;
use crate::services::repository::asset_group::GroupSeed;
use crate::services::repository::entry_list::{ListRow, SortValue};
use rusqlite::types::{Value, ValueRef};

/// 写一件素材的行。
pub(super) fn write_row(tx: &Connection, doc: i64, row: &ListRow) -> Result<(), rusqlite::Error> {
    let seed = row
        .seed
        .as_ref()
        .map(GroupSeed::stored)
        .transpose()
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
    tx.prepare_cached(
        "INSERT INTO asset_rows (sort_key, doc, asset_id, path, name, extension, kind, size_bytes,
                                 modified_ns, collected_at, aspect, progress, online, group_seed,
                                 added, rating)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
    )?
    .execute(params![
        row.sort_key(),
        doc,
        row.asset_id,
        row.path,
        row.name,
        row.extension,
        row.kind.as_deref(),
        row.size_bytes,
        row.modified_ns,
        row.collected_at,
        row.aspect,
        row.progress,
        row.online,
        seed,
        stored(row.added),
        stored(row.rating),
    ])?;
    Ok(())
}

/// 整数是时间，小数是数字，空文字是放不进来的。
fn stored(value: SortValue) -> Value {
    match value {
        SortValue::Empty => Value::Null,
        SortValue::Number(number) => Value::Real(number),
        SortValue::Time(time) => Value::Integer(time),
        SortValue::Elsewhere => Value::Text(String::new()),
    }
}

fn sort_value(stored: ValueRef<'_>) -> SortValue {
    match stored {
        ValueRef::Null => SortValue::Empty,
        ValueRef::Real(number) => SortValue::Number(number),
        ValueRef::Integer(time) => SortValue::Time(time),
        ValueRef::Text(_) | ValueRef::Blob(_) => SortValue::Elsewhere,
    }
}

/// 扫出来的一行。
pub(in super::super) enum Scanned<'a> {
    /// 命中的，带着排序键。
    Hit(&'a [u8], ListRow),
    /// 没命中、但有组的，只有路径和组内信息。
    Other(String, GroupSeed),
}

/// 按路径的自然序依次给出一定命中的行；没命中的只在有哪种类型的组要算缺号时给。
pub(in super::super) fn scan_rows(
    connection: &Connection,
    kinds: &AssetKinds,
    narrowed: &Narrowed,
    mut visit: impl FnMut(Scanned<'_>),
) -> Result<(), rusqlite::Error> {
    let numbered = kinds.numbers_groups();
    let mut statement = connection.prepare_cached(
        "SELECT doc, sort_key, asset_id, path, name, extension, kind, size_bytes, modified_ns,
                collected_at, aspect, progress, online, group_seed, added, rating
         FROM asset_rows ORDER BY sort_key, doc",
    )?;
    let mut rows = statement.query([])?;
    // 类型就那么几种，各行共用同一份文字。
    let mut known: Vec<Arc<str>> = Vec::new();
    while let Some(row) = rows.next()? {
        let doc = row.get(0)?;
        if !narrowed.sure.contains(doc) {
            if numbered && narrowed.missed.contains(doc) {
                let kind = row.get_ref(6)?.as_str_or_null()?;
                let seed = row.get_ref(13)?.as_str_or_null()?;
                if let Some(seed) = read_seed(kinds, kind, seed)? {
                    visit(Scanned::Other(row.get(3)?, seed));
                }
            }
            continue;
        }
        let kind = row.get_ref(6)?.as_str_or_null()?.map(|kind| {
            known
                .iter()
                .find(|known| known.as_ref() == kind)
                .cloned()
                .unwrap_or_else(|| {
                    known.push(Arc::from(kind));
                    known[known.len() - 1].clone()
                })
        });
        let seed = row.get_ref(13)?.as_str_or_null()?;
        let seed = read_seed(kinds, kind.as_deref(), seed)?;
        visit(Scanned::Hit(
            row.get_ref(1)?.as_blob()?,
            ListRow {
                doc: Some(doc),
                asset_id: row.get(2)?,
                path: row.get(3)?,
                name: row.get(4)?,
                extension: row.get(5)?,
                kind,
                size_bytes: row.get(7)?,
                modified_ns: row.get(8)?,
                collected_at: row.get(9)?,
                aspect: row.get(10)?,
                progress: row.get(11)?,
                online: row.get(12)?,
                work_folder: None,
                seed,
                added: sort_value(row.get_ref(14)?),
                rating: sort_value(row.get_ref(15)?),
            },
        ));
    }
    Ok(())
}

fn read_seed(
    kinds: &AssetKinds,
    kind: Option<&str>,
    stored: Option<&str>,
) -> Result<Option<GroupSeed>, rusqlite::Error> {
    let Some(stored) = stored else {
        return Ok(None);
    };
    kinds.read_group_seed(kind, stored).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(error))
    })
}
