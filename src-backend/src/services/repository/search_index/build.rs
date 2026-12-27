//! 把改过的素材补进索引，类型清单变了就整个重建。

use super::*;
use crate::services::repository::conditions::{
    field_type, is_blank, time_value, FieldType, Moment, Subject, HOST_FIELDS,
};
use crate::services::repository::entry_list::ListRow;
use crate::services::repository::field_values::field_values;
use crate::services::repository::progress::load_progress_for_assets;

/// 查询以前当场补多少件；再多就交给后台，这些先当成可能命中。
const INLINE_LIMIT: usize = 500;
/// 还差这么多件没索引到时，用索引反而比整库读慢。
const PENDING_LIMIT: usize = 10_000;
/// 查询时最多等别的写入这么久，等不到就先不补。
const WRITE_WAIT: Duration = Duration::from_millis(50);
/// 换下来的旧编号超过这么多、又比有效的一半还多时清一次。
const STALE_FLOOR: i64 = 2_000;

/// 查询以前调用：先补一小批，剩下的和要清的旧行交给后台。外面已有事务时不能补，直接返回。
pub(in super::super) fn catch_up(
    connection: &Connection,
    repo_id: &str,
    kinds: &Arc<AssetKinds>,
) -> Result<(), rusqlite::Error> {
    if !connection.is_autocommit() {
        return Ok(());
    }
    if !is_current(connection, kinds)? || pending_count(connection)? > 0 {
        connection.busy_timeout(WRITE_WAIT)?;
        let result = settle(connection, repo_id, kinds);
        connection.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS))?;
        if let Err(error) = result {
            log_failure("catchUpFailed", repo_id, &error);
        }
    }
    // 上次没清成的旧行，没有新改动时也要再清。
    if pending_count(connection)? > 0 || too_stale(connection)? {
        worker::spawn(connection, repo_id, kinds);
    }
    Ok(())
}

/// 索引和类型清单对得上，又补得差不多了。要和查索引在同一个读事务里问。
pub(super) fn is_ready(
    connection: &Connection,
    kinds: &AssetKinds,
) -> Result<bool, rusqlite::Error> {
    Ok(is_current(connection, kinds)? && pending_count(connection)? <= PENDING_LIMIT)
}

/// 清单变了先重新登记全部素材，再当场补一小批。
fn settle(
    connection: &Connection,
    repo_id: &str,
    kinds: &AssetKinds,
) -> Result<(), rusqlite::Error> {
    if !is_current(connection, kinds)? {
        write(connection, |tx| {
            if is_current(tx, kinds)? {
                return Ok(());
            }
            reset(tx, kinds)
        })?;
    }
    if pending_count(connection)? <= INLINE_LIMIT {
        write(connection, |tx| {
            index_batch(tx, repo_id, kinds, INLINE_LIMIT).map(|_| ())
        })?;
    }
    Ok(())
}

pub(super) fn write<T>(
    connection: &Connection,
    run: impl FnOnce(&Connection) -> Result<T, rusqlite::Error>,
) -> Result<T, rusqlite::Error> {
    let tx = Transaction::new_unchecked(connection, rusqlite::TransactionBehavior::Immediate)?;
    let result = run(&tx)?;
    tx.commit()?;
    Ok(result)
}

/// 换下来的旧编号太多时，把它们留在取值表里的行一起清掉。
pub(super) fn clean_stale(connection: &Connection) -> Result<(), rusqlite::Error> {
    if !too_stale(connection)? {
        return Ok(());
    }
    write(connection, |tx| {
        for table in ["asset_terms", "asset_numbers", "asset_rows"] {
            tx.execute(
                &format!("DELETE FROM {table} WHERE doc NOT IN (SELECT doc FROM asset_index)"),
                [],
            )?;
        }
        put_info(tx, "stale", "0")
    })
}

pub(in super::super) fn log_failure(action: &str, repo_id: &str, error: &rusqlite::Error) {
    crate::app_log!(
        "warn",
        "repository.search",
        action,
        "搜索索引这次没补完或者用不了，先整库看，下次查询再试。",
        serde_json::json!({ "repoId": repo_id, "error": error.to_string() })
    );
}

/// 索引是按哪一版写法、哪一份类型清单建的。
fn signature(kinds: &AssetKinds) -> String {
    let text = format!("{INDEX_FORMAT} {TERM_LIMIT} {HOST_FIELDS:?} {kinds:?}");
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(super) fn is_current(
    connection: &Connection,
    kinds: &AssetKinds,
) -> Result<bool, rusqlite::Error> {
    Ok(info(connection, "signature")?.as_deref() == Some(signature(kinds).as_str()))
}

fn info(connection: &Connection, key: &str) -> Result<Option<String>, rusqlite::Error> {
    connection
        .prepare_cached("SELECT value FROM asset_index_info WHERE key = ?1")?
        .query_row([key], |row| row.get(0))
        .optional()
}

pub(super) fn put_info(
    connection: &Connection,
    key: &str,
    value: &str,
) -> Result<(), rusqlite::Error> {
    connection.execute(
        "INSERT OR REPLACE INTO asset_index_info (key, value) VALUES (?1, ?2)",
        [key, value],
    )?;
    Ok(())
}

fn pending_count(connection: &Connection) -> Result<usize, rusqlite::Error> {
    connection
        .prepare_cached("SELECT COUNT(*) FROM asset_index_queue")?
        .query_row([], |row| row.get::<_, i64>(0))
        .map(|count| usize::try_from(count).unwrap_or_default())
}

fn stale_count(connection: &Connection) -> Result<i64, rusqlite::Error> {
    Ok(info(connection, "stale")?
        .and_then(|count| count.parse().ok())
        .unwrap_or_default())
}

fn too_stale(connection: &Connection) -> Result<bool, rusqlite::Error> {
    let stale = stale_count(connection)?;
    if stale <= STALE_FLOOR {
        return Ok(false);
    }
    let live = connection.query_row("SELECT COUNT(*) FROM asset_index", [], |row| {
        row.get::<_, i64>(0)
    })?;
    Ok(stale > live / 2)
}

/// 清空索引，把全部素材重新登记。
pub(super) fn reset(tx: &Connection, kinds: &AssetKinds) -> Result<(), rusqlite::Error> {
    for table in [
        "asset_index",
        "asset_index_fields",
        "asset_terms",
        "asset_numbers",
        "asset_text",
        "asset_rows",
        "asset_index_info",
    ] {
        tx.execute_batch(&format!("DROP TABLE {table}"))?;
    }
    tx.execute_batch(TABLES_SQL)?;
    tx.execute_batch(
        r#"
        INSERT OR IGNORE INTO asset_index_queue
        SELECT asset_id FROM assets WHERE status != 'deleted';
        "#,
    )?;
    let built = OffsetDateTime::now_utc().unix_timestamp_nanos();
    put_info(tx, "built", &built.to_string())?;
    put_info(tx, "signature", &signature(kinds))
}

/// 资源库内容的版本：索引里管的东西变了它就变。索引没建好、还有没补上的时候说不准，返回 `None`。
///
/// 改过的素材会换一个更大的编号，删掉的会让件数变少，整个重建会换开始的时间，三样合起来就不会重复。
pub(in super::super) fn revision(
    connection: &Connection,
    kinds: &AssetKinds,
) -> Result<Option<String>, rusqlite::Error> {
    if !is_current(connection, kinds)? || pending_count(connection)? > 0 {
        return Ok(None);
    }
    let last = connection
        .prepare_cached("SELECT seq FROM sqlite_sequence WHERE name = 'asset_index'")?
        .query_row([], |row| row.get::<_, i64>(0))
        .optional()?
        .unwrap_or_default();
    let live = connection.query_row("SELECT COUNT(*) FROM asset_index", [], |row| {
        row.get::<_, i64>(0)
    })?;
    let built = info(connection, "built")?.unwrap_or_default();
    Ok(Some(format!("{built}-{last}-{live}")))
}

/// 从队列里取一批补上，返回取了几件。
///
/// 改过的素材换一个新编号：旧编号从 `asset_index` 里去掉就算作废，它留在取值表里的行以后一起清，
/// 不用为了找到它们再多建一份索引。
pub(super) fn index_batch(
    tx: &Connection,
    repo_id: &str,
    kinds: &AssetKinds,
    limit: usize,
) -> Result<usize, rusqlite::Error> {
    let ids = tx
        .prepare_cached("SELECT asset_id FROM asset_index_queue LIMIT ?1")?
        .query_map([limit as i64], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    if ids.is_empty() {
        return Ok(0);
    }
    let mut stale = 0;
    for id in &ids {
        let old = tx
            .prepare_cached("DELETE FROM asset_index WHERE asset_id = ?1 RETURNING doc")?
            .query_row([id], |row| row.get::<_, i64>(0))
            .optional()?;
        if let Some(old) = old {
            tx.prepare_cached("DELETE FROM asset_text WHERE doc = ?1")?
                .execute([old])?;
            stale += 1;
        }
    }
    let mut metadata = load_repository_metadata(tx, repo_id, None, Some(&ids))?;
    let progress = load_progress_for_assets(tx, &ids)?;
    let mut writer = Writer {
        tx,
        kinds,
        fields: HashMap::new(),
    };
    for asset in load_assets(tx, repo_id, Some(&ids))? {
        let metadata = metadata.remove(&asset.asset_id).unwrap_or_default();
        let kind = kinds.resolve(&asset.extension, &metadata);
        writer.add(&Subject {
            repo_name: "",
            asset: &asset,
            metadata: &metadata,
            kind: kind.as_deref(),
            progress: progress.get(&asset.asset_id),
            dimensions: kinds.dimensions(kind.as_deref()),
        })?;
    }
    for id in &ids {
        tx.prepare_cached("DELETE FROM asset_index_queue WHERE asset_id = ?1")?
            .execute([id])?;
    }
    if stale > 0 {
        put_info(tx, "stale", &(stale_count(tx)? + stale).to_string())?;
    }
    Ok(ids.len())
}

struct Writer<'a> {
    tx: &'a Connection,
    kinds: &'a AssetKinds,
    /// 字段名在索引里的编号。
    fields: HashMap<String, i64>,
}

impl Writer<'_> {
    /// 写一件素材。取值和条件判断时看的是同一份（[`Subject`]），两边才对得上。
    fn add(&mut self, subject: &Subject<'_>) -> Result<(), rusqlite::Error> {
        self.tx
            .prepare_cached("INSERT INTO asset_index (asset_id) VALUES (?1)")?
            .execute([&subject.asset.asset_id])?;
        let doc = self.tx.last_insert_rowid();
        self.tx
            .prepare_cached("INSERT INTO asset_text (doc, text) VALUES (?1, ?2)")?
            .execute(params![doc, subject.everything()])?;
        rows::write_row(self.tx, doc, &ListRow::of(subject, self.kinds))?;
        for field in HOST_FIELDS {
            let values = subject.values(field);
            let terms = if field_type(field) == Some(FieldType::Text) {
                values
                    .iter()
                    .map(|value| json_value_to_search_text(value).trim().to_lowercase())
                    .collect()
            } else {
                Vec::new()
            };
            self.field(doc, field, &values, &terms)?;
        }
        for field in subject.metadata.keys() {
            // 和宿主字段同名、或者空的键，条件里都写不出来。
            if field_type(field) != Some(FieldType::Open) {
                continue;
            }
            let values = subject.values(field);
            let terms = field_values(subject.asset, subject.metadata, field)
                .into_iter()
                .map(|value| value.key)
                .collect::<Vec<_>>();
            self.field(doc, field, &values, &terms)?;
        }
        self.colors(doc, subject)
    }

    /// 一个字段的取值：文字、数、时间各放各的。有值却三样都不是的（对象之类）留一行空的，
    /// 「有没有填」才查得出来。
    fn field(
        &mut self,
        doc: i64,
        field: &str,
        values: &[serde_json::Value],
        terms: &[String],
    ) -> Result<(), rusqlite::Error> {
        if values.iter().all(is_blank) {
            return Ok(());
        }
        let mut found = false;
        for term in terms.iter().filter(|term| !term.is_empty()) {
            found = true;
            self.term(doc, field, clipped(term))?;
        }
        for value in values {
            if let Some(number) = json_value_to_f64(value).filter(|number| !number.is_nan()) {
                found = true;
                self.number(doc, field, number)?;
            } else if let Some(time) = value.as_str().and_then(time_value) {
                found = true;
                match time {
                    Moment::At(at) => self.number(doc, &time_field(field), seconds(at))?,
                    Moment::Day(day) => self.number(doc, &day_field(field), day as f64)?,
                }
            }
        }
        if !found {
            self.term(doc, field, "")?;
        }
        Ok(())
    }

    fn colors(&mut self, doc: i64, subject: &Subject<'_>) -> Result<(), rusqlite::Error> {
        for family in subject.color_families() {
            self.term(doc, "media.color", family)?;
        }
        for [red, green, blue] in subject.colors() {
            let packed = red << 16 | green << 8 | blue;
            self.number(doc, "media.color", f64::from(packed))?;
        }
        Ok(())
    }

    fn term(&mut self, doc: i64, field: &str, term: &str) -> Result<(), rusqlite::Error> {
        let field = self.field_id(field)?;
        self.tx
            .prepare_cached("INSERT OR IGNORE INTO asset_terms VALUES (?1, ?2, ?3)")?
            .execute(params![field, term, doc])?;
        Ok(())
    }

    fn number(&mut self, doc: i64, field: &str, value: f64) -> Result<(), rusqlite::Error> {
        let field = self.field_id(field)?;
        self.tx
            .prepare_cached("INSERT OR IGNORE INTO asset_numbers VALUES (?1, ?2, ?3)")?
            .execute(params![field, value, doc])?;
        Ok(())
    }

    fn field_id(&mut self, name: &str) -> Result<i64, rusqlite::Error> {
        if let Some(id) = self.fields.get(name) {
            return Ok(*id);
        }
        self.tx
            .prepare_cached("INSERT OR IGNORE INTO asset_index_fields (name) VALUES (?1)")?
            .execute([name])?;
        let id = self
            .tx
            .prepare_cached("SELECT field FROM asset_index_fields WHERE name = ?1")?
            .query_row([name], |row| row.get(0))?;
        self.fields.insert(name.to_string(), id);
        Ok(id)
    }
}
