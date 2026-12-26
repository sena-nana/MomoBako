//! 把改过的素材补进索引，类型清单变了就整个重建。

use super::*;
use crate::services::repository::conditions::{
    field_type, is_blank, time_value, FieldType, Moment, Subject, HOST_FIELDS,
};
use crate::services::repository::field_values::field_values;
use crate::services::repository::progress::load_progress_for_assets;
use std::sync::PoisonError;

/// 查询以前当场补多少件；再多就交给后台，这些先当成可能命中。
const INLINE_LIMIT: usize = 500;
/// 还差这么多件没索引到时，用索引反而比整库读慢。
const PENDING_LIMIT: usize = 10_000;
/// 后台一次补多少件，补完一次就让别的写入先走。
const BATCH: usize = 1_000;
/// 查询时最多等别的写入这么久，等不到就先不补。
const WRITE_WAIT: Duration = Duration::from_millis(50);
/// 换下来的旧编号超过这么多、又比有效的一半还多时清一次。
const STALE_FLOOR: i64 = 2_000;

/// 查询以前调用：索引和类型清单对得上、又补得差不多时返回真。补不上只记日志，查询照常整库看。
pub(super) fn catch_up(
    connection: &Connection,
    repo_id: &str,
    kinds: &Arc<AssetKinds>,
) -> Result<bool, rusqlite::Error> {
    let current = is_current(connection, kinds)?;
    let mut pending = pending_count(connection)?;
    if (!current || pending > 0) && connection.is_autocommit() {
        connection.busy_timeout(WRITE_WAIT)?;
        let result = settle(connection, repo_id, kinds);
        connection.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS))?;
        if let Err(error) = result {
            log_failure("catchUpFailed", repo_id, &error);
        }
        pending = pending_count(connection)?;
        if pending > 0 || too_stale(connection)? {
            spawn(connection, repo_id, kinds);
        }
    }
    Ok(pending <= PENDING_LIMIT && is_current(connection, kinds)?)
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

fn write<T>(
    connection: &Connection,
    run: impl FnOnce(&Connection) -> Result<T, rusqlite::Error>,
) -> Result<T, rusqlite::Error> {
    let tx = Transaction::new_unchecked(connection, rusqlite::TransactionBehavior::Immediate)?;
    let result = run(&tx)?;
    tx.commit()?;
    Ok(result)
}

/// 正在后台补的库，一个库一次只有一个线程。
fn running() -> std::sync::MutexGuard<'static, HashSet<PathBuf>> {
    static RUNNING: std::sync::LazyLock<Mutex<HashSet<PathBuf>>> =
        std::sync::LazyLock::new(Mutex::default);
    RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 后台把剩下的补完，再清掉旧编号留下的行。
fn spawn(connection: &Connection, repo_id: &str, kinds: &Arc<AssetKinds>) {
    let Some(path) = connection.path().filter(|path| !path.is_empty()) else {
        return;
    };
    let path = PathBuf::from(path);
    if !running().insert(path.clone()) {
        return;
    }
    let (repo_id, kinds, database) = (repo_id.to_string(), kinds.clone(), path.clone());
    let started = thread::Builder::new()
        .name("search-index".to_string())
        .spawn(move || {
            if let Err(error) = finish(&database, &repo_id, &kinds) {
                log_failure("backgroundBuildFailed", &repo_id, &error);
            }
            running().remove(&database);
        });
    if let Err(error) = started {
        running().remove(&path);
        crate::app_log!(
            "warn",
            "repository.search",
            "startIndexThreadFailed",
            "没能启动补搜索索引的线程，下次查询再试。",
            serde_json::json!({ "error": error.to_string() })
        );
    }
}

fn finish(database: &Path, repo_id: &str, kinds: &AssetKinds) -> Result<(), rusqlite::Error> {
    // 库可能刚被移走，不能顺手建一个空的。
    let connection =
        Connection::open_with_flags(database, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    configure_repository_connection(&connection)?;
    loop {
        let done = write(&connection, |tx| {
            // 别的进程换过清单就让它去补，免得两边来回重建。
            if !is_current(tx, kinds)? {
                return Ok(0);
            }
            index_batch(tx, repo_id, kinds, BATCH)
        })?;
        if done == 0 {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    if too_stale(&connection)? {
        write(&connection, |tx| {
            for table in ["asset_terms", "asset_numbers"] {
                tx.execute(
                    &format!("DELETE FROM {table} WHERE doc NOT IN (SELECT doc FROM asset_index)"),
                    [],
                )?;
            }
            put_info(tx, "stale", "0")
        })?;
    }
    Ok(())
}

fn log_failure(action: &str, repo_id: &str, error: &rusqlite::Error) {
    crate::app_log!(
        "warn",
        "repository.search",
        action,
        "搜索索引没有补完，这次先整库看，下次查询再补。",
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

fn is_current(connection: &Connection, kinds: &AssetKinds) -> Result<bool, rusqlite::Error> {
    Ok(info(connection, "signature")?.as_deref() == Some(signature(kinds).as_str()))
}

fn info(connection: &Connection, key: &str) -> Result<Option<String>, rusqlite::Error> {
    connection
        .prepare_cached("SELECT value FROM asset_index_info WHERE key = ?1")?
        .query_row([key], |row| row.get(0))
        .optional()
}

fn put_info(connection: &Connection, key: &str, value: &str) -> Result<(), rusqlite::Error> {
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
fn reset(tx: &Connection, kinds: &AssetKinds) -> Result<(), rusqlite::Error> {
    for table in [
        "asset_index",
        "asset_index_fields",
        "asset_terms",
        "asset_numbers",
        "asset_text",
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
    put_info(tx, "signature", &signature(kinds))
}

/// 从队列里取一批补上，返回取了几件。
///
/// 改过的素材换一个新编号：旧编号从 `asset_index` 里去掉就算作废，它留在取值表里的行以后一起清，
/// 不用为了找到它们再多建一份索引。
fn index_batch(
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
