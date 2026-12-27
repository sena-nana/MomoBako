//! 元数据每一项是谁填的。
//!
//! `metadata.filled_by` 存插件编号；空着是用户填的或者说不清，宿主自己不动它。文件内容变了以后按它重读
//! （`sync_reread`）。修订把前后两份来源也记下，撤销、重做和恢复才带得回来。

use super::*;

/// 宿主自己从画面里取的：主色、色板和缩略图色板。
pub(super) const HOST_ORIGIN: &str = "momobako.host";

/// 缩略图的色板跟着缩略图走，不归重读管。
pub(super) const THUMBNAIL_PALETTE: &str = "thumbnailPalette";

/// 字段到填它的插件，没有记来源的不在里面。
pub(super) type Origins = BTreeMap<String, String>;

/// 一个素材某一刻的元数据和每一项是谁填的。
pub(super) struct MetadataState {
    pub(super) values: BTreeMap<String, serde_json::Value>,
    pub(super) origins: Origins,
}

impl MetadataState {
    pub(super) fn load(tx: &Transaction<'_>, asset_id: &str) -> Result<Self, rusqlite::Error> {
        let origins = tx
            .prepare_cached(
                "SELECT key, filled_by FROM metadata WHERE asset_id = ?1 AND filled_by IS NOT NULL",
            )?
            .query_map([asset_id], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        Ok(Self {
            values: load_metadata_map_from_transaction(tx, asset_id)?,
            origins,
        })
    }
}

/// 修订里存的前后两份来源。
#[derive(Default, Serialize, Deserialize)]
pub(super) struct RevisionOrigins {
    pub(super) before: Origins,
    pub(super) after: Origins,
}

/// 要写下的一条修订。编号由素材和它的新版本拼成。
pub(super) struct NewRevision<'a> {
    pub(super) repo_id: &'a str,
    pub(super) asset_id: &'a str,
    pub(super) version: i64,
    pub(super) at: &'a str,
    pub(super) operation: &'a str,
    pub(super) source: &'a str,
}

/// 写一条修订：改之前是什么样，改之后是什么样。
pub(super) fn record_revision(
    tx: &Transaction<'_>,
    revision: &NewRevision<'_>,
    before: MetadataState,
    after: MetadataState,
) -> Result<(), rusqlite::Error> {
    let json = |values: &BTreeMap<String, serde_json::Value>| {
        serde_json::to_string(values)
            .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))
    };
    tx.prepare_cached(
        r#"
        INSERT INTO revisions (
          revision_id, repo_id, asset_id, timestamp, operation, before_json, after_json, source,
          filled_by_json
        )
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
        "#,
    )?
    .execute(params![
        format!("rev-{}-{}", revision.asset_id, revision.version),
        revision.repo_id,
        revision.asset_id,
        revision.at,
        revision.operation,
        json(&before.values)?,
        json(&after.values)?,
        revision.source,
        origins_json(before.origins, after.origins)?,
    ])?;
    Ok(())
}

/// 修订的来源一栏。两边都没有时留空。
pub(super) fn origins_json(
    before: Origins,
    after: Origins,
) -> Result<Option<String>, rusqlite::Error> {
    if before.is_empty() && after.is_empty() {
        return Ok(None);
    }
    serde_json::to_string(&RevisionOrigins { before, after })
        .map(Some)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))
}

/// 一条修订记下的来源。以前的修订没有这一栏，都当成说不清。
pub(super) fn load_revision_origins(
    connection: &Connection,
    revision_id: &str,
) -> Result<RevisionOrigins, rusqlite::Error> {
    let stored = connection
        .prepare_cached("SELECT filled_by_json FROM revisions WHERE revision_id = ?1")?
        .query_row([revision_id], |row| row.get::<_, Option<String>>(0))
        .optional()?
        .flatten();
    let Some(stored) = stored else {
        return Ok(RevisionOrigins::default());
    };
    serde_json::from_str(&stored)
        .map_err(|error| rusqlite::Error::FromSqlConversionFailure(0, Type::Text, Box::new(error)))
}

/// 来源的三列是不是都在。每次打开库都问一次，只看表结构，不读数据。
pub(super) fn has_origin_columns(connection: &Connection) -> Result<bool, rusqlite::Error> {
    connection
        .prepare_cached(
            "SELECT (SELECT COUNT(*) FROM pragma_table_info('metadata')
                     WHERE name IN ('filled_by', 'stale')) = 2
                AND EXISTS (SELECT 1 FROM pragma_table_info('revisions')
                            WHERE name = 'filled_by_json')",
        )?
        .query_row([], |row| row.get(0))
}

/// 给旧库补上来源这几列，已经有的不动。以前的值都是说不清，当成用户填的。
pub(super) fn add_origin_columns(connection: &Connection) -> Result<(), rusqlite::Error> {
    for (table, column, definition) in [
        ("metadata", "filled_by", "TEXT"),
        ("metadata", "stale", "INTEGER NOT NULL DEFAULT 0"),
        ("revisions", "filled_by_json", "TEXT"),
    ] {
        let known: bool = connection
            .prepare("SELECT EXISTS (SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)")?
            .query_row([table, column], |row| row.get(0))?;
        if !known {
            connection.execute(
                &format!("ALTER TABLE {table} ADD COLUMN {column} {definition}"),
                [],
            )?;
        }
    }
    // 等着重读的平时一条也没有，只给它们建索引，同步时不用翻整张表。
    connection.execute(
        "CREATE INDEX IF NOT EXISTS idx_metadata_stale ON metadata(asset_id) WHERE stale = 1",
        [],
    )?;
    Ok(())
}
