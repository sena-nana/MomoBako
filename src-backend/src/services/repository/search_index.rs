//! 搜索索引：先用它把范围缩到可能命中的素材，再由条件树逐条判断。
//!
//! 索引只管「可能」，最后命不命中仍由 [`evaluate`](super::conditions::evaluate) 说了算，所以它不会多给结果；
//! 编译不了的条件、还没索引到的素材一律当成可能命中，所以也不会少给。
//! 表都是派生数据：触发器把改过的素材记进 `asset_index_queue`，查询以前补上；类型清单或索引写法变了就整个重建。

use super::*;

mod build;
mod docs;
mod lookup;
#[cfg(test)]
mod tests;
mod worker;

pub(super) use lookup::candidates;
pub(super) use worker::pause;

/// 索引写法的版本，改了取值或存法就加一，旧的会自动重建。
const INDEX_FORMAT: u32 = 1;
/// 存进索引的取值最多几个字；更长的只存开头，查的时候算「可能」。
const TERM_LIMIT: usize = 256;

/// 索引的几张表。重建时整张丢掉再建，比逐行删快得多。
const TABLES_SQL: &str = r#"
-- 搜索索引（search_index）：全是派生数据，随时可以整个重建。doc 只增不重用，改过的素材换一个新的。
CREATE TABLE IF NOT EXISTS asset_index (
  doc INTEGER PRIMARY KEY AUTOINCREMENT,
  asset_id TEXT NOT NULL UNIQUE
);
CREATE TABLE IF NOT EXISTS asset_index_fields (
  field INTEGER PRIMARY KEY,
  name TEXT NOT NULL UNIQUE
);
CREATE TABLE IF NOT EXISTS asset_terms (
  field INTEGER NOT NULL,
  term TEXT NOT NULL,
  doc INTEGER NOT NULL,
  PRIMARY KEY(field, term, doc)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS asset_numbers (
  field INTEGER NOT NULL,
  value REAL NOT NULL,
  doc INTEGER NOT NULL,
  PRIMARY KEY(field, value, doc)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS asset_text (
  doc INTEGER PRIMARY KEY,
  text TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS asset_index_info (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
"#;

/// 登记「改过」的队列和触发器。
const QUEUE_SQL: &str = r#"
-- 改过、还没重新索引的素材。由下面的触发器登记，和改动在同一个事务里，哪条路径写的都不会漏。
-- 不能写 INSERT OR IGNORE：触发器里的冲突处理会被外层语句的盖掉。
CREATE TABLE IF NOT EXISTS asset_index_queue (
  asset_id TEXT PRIMARY KEY
) WITHOUT ROWID;

CREATE TRIGGER IF NOT EXISTS index_asset_insert AFTER INSERT ON assets
BEGIN
  INSERT INTO asset_index_queue SELECT new.asset_id
  WHERE NOT EXISTS (SELECT 1 FROM asset_index_queue WHERE asset_id = new.asset_id);
END;
CREATE TRIGGER IF NOT EXISTS index_asset_update
AFTER UPDATE OF path, filename, extension, size_bytes, modified_at, status ON assets
BEGIN
  INSERT INTO asset_index_queue SELECT new.asset_id
  WHERE NOT EXISTS (SELECT 1 FROM asset_index_queue WHERE asset_id = new.asset_id);
END;
CREATE TRIGGER IF NOT EXISTS index_asset_delete AFTER DELETE ON assets
BEGIN
  INSERT INTO asset_index_queue SELECT old.asset_id
  WHERE NOT EXISTS (SELECT 1 FROM asset_index_queue WHERE asset_id = old.asset_id);
END;
CREATE TRIGGER IF NOT EXISTS index_metadata_insert AFTER INSERT ON metadata
BEGIN
  INSERT INTO asset_index_queue SELECT new.asset_id
  WHERE NOT EXISTS (SELECT 1 FROM asset_index_queue WHERE asset_id = new.asset_id);
END;
CREATE TRIGGER IF NOT EXISTS index_metadata_update AFTER UPDATE ON metadata
BEGIN
  INSERT INTO asset_index_queue SELECT new.asset_id
  WHERE NOT EXISTS (SELECT 1 FROM asset_index_queue WHERE asset_id = new.asset_id);
END;
CREATE TRIGGER IF NOT EXISTS index_metadata_delete AFTER DELETE ON metadata
BEGIN
  INSERT INTO asset_index_queue SELECT old.asset_id
  WHERE NOT EXISTS (SELECT 1 FROM asset_index_queue WHERE asset_id = old.asset_id);
END;
CREATE TRIGGER IF NOT EXISTS index_tag_insert AFTER INSERT ON tags
BEGIN
  INSERT INTO asset_index_queue SELECT new.asset_id
  WHERE NOT EXISTS (SELECT 1 FROM asset_index_queue WHERE asset_id = new.asset_id);
END;
CREATE TRIGGER IF NOT EXISTS index_tag_update AFTER UPDATE ON tags
BEGIN
  INSERT INTO asset_index_queue SELECT new.asset_id
  WHERE NOT EXISTS (SELECT 1 FROM asset_index_queue WHERE asset_id = new.asset_id);
END;
CREATE TRIGGER IF NOT EXISTS index_tag_delete AFTER DELETE ON tags
BEGIN
  INSERT INTO asset_index_queue SELECT old.asset_id
  WHERE NOT EXISTS (SELECT 1 FROM asset_index_queue WHERE asset_id = old.asset_id);
END;
CREATE TRIGGER IF NOT EXISTS index_progress_insert AFTER INSERT ON asset_progress
BEGIN
  INSERT INTO asset_index_queue SELECT new.asset_id
  WHERE NOT EXISTS (SELECT 1 FROM asset_index_queue WHERE asset_id = new.asset_id);
END;
CREATE TRIGGER IF NOT EXISTS index_progress_update AFTER UPDATE ON asset_progress
BEGIN
  INSERT INTO asset_index_queue SELECT new.asset_id
  WHERE NOT EXISTS (SELECT 1 FROM asset_index_queue WHERE asset_id = new.asset_id);
END;
CREATE TRIGGER IF NOT EXISTS index_progress_delete AFTER DELETE ON asset_progress
BEGIN
  INSERT INTO asset_index_queue SELECT old.asset_id
  WHERE NOT EXISTS (SELECT 1 FROM asset_index_queue WHERE asset_id = old.asset_id);
END;
"#;

/// 建索引要用的表和触发器。要在素材几张表都是当前结构以后做；旧素材等第一次查询时整个重建。
pub(super) fn create_tables(connection: &Connection) -> Result<(), rusqlite::Error> {
    connection.execute_batch(TABLES_SQL)?;
    connection.execute_batch(QUEUE_SQL)
}

/// 表或触发器缺了就补建，并让索引整个重建：缺着的时候改过什么已经不知道了。
///
/// 每次打开库都查一次。队列表不在时触发器会让写素材也失败，所以不能等到搜索时再补。
/// 补不上只记日志，库照样能用。
pub(super) fn repair_tables(connection: &Connection) {
    let repaired = is_complete(connection).and_then(|complete| {
        if complete {
            return Ok(false);
        }
        build::write(connection, |tx| {
            // 等锁的时候别的线程可能补好了。
            if is_complete(tx)? {
                return Ok(false);
            }
            create_tables(tx)?;
            tx.execute("DELETE FROM asset_index_info", [])?;
            Ok(true)
        })
    });
    let (level, message, error) = match repaired {
        Ok(false) => return,
        Ok(true) => ("info", "搜索索引缺了表，已经补建，下次查询时重建。", None),
        Err(error) => (
            "warn",
            "搜索索引的表没能补建，搜索先整库看。",
            Some(error.to_string()),
        ),
    };
    crate::app_log!(
        level,
        "repository.search",
        "repairIndexTables",
        message,
        serde_json::json!({ "path": connection.path(), "error": error })
    );
}

/// 上面两段建表语句里的表和触发器是不是都在。
fn is_complete(connection: &Connection) -> Result<bool, rusqlite::Error> {
    let present = connection
        .prepare_cached("SELECT name FROM sqlite_schema WHERE type IN ('table', 'trigger')")?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<HashSet<_>, _>>()?;
    Ok([TABLES_SQL, QUEUE_SQL]
        .iter()
        .flat_map(|sql| sql.split("IF NOT EXISTS ").skip(1))
        .filter_map(|rest| rest.split_whitespace().next())
        .all(|name| present.contains(name)))
}

/// 只写到日的日期存成从 1970 年起的天数，不带时区；换了时区不用重建。
fn day_field(field: &str) -> String {
    format!("{field}@day")
}

/// 带时刻的存成从 1970 年起的秒数，和同一字段里写成数的值分开放。
fn time_field(field: &str) -> String {
    format!("{field}@time")
}

fn seconds(time: OffsetDateTime) -> f64 {
    time.unix_timestamp_nanos() as f64 / 1e9
}

/// 索引里的取值只留前 [`TERM_LIMIT`] 个字。
fn clipped(text: &str) -> &str {
    text.char_indices()
        .nth(TERM_LIMIT)
        .map_or(text, |(at, _)| &text[..at])
}

fn is_clipped(term: &str) -> bool {
    term.len() >= TERM_LIMIT && term.chars().count() >= TERM_LIMIT
}
