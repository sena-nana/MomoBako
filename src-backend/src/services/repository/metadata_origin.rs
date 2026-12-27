//! 元数据每一项是谁填的。
//!
//! `metadata.filled_by` 存插件编号；空着是用户填的或者说不清，宿主自己不动它。文件内容变了以后按它重读
//! （`sync_reread`）。修订把前后两份来源也记下，撤销、重做和恢复才带得回来。

use super::*;

/// 宿主自己从画面里取的：主色、色板和缩略图色板。
pub(super) const HOST_ORIGIN: &str = "momobako.host";

/// 入库时种的文件名标题。插件认出真正的标题时只换掉它；用户自己写成文件名或清空的没有来源，不换。
pub(super) const FILENAME_ORIGIN: &str = "momobako.filename";

/// 这一项的来源会不会重读：缩略图色板跟着缩略图走，文件名标题本来就等着被换掉。
pub(super) fn can_be_reread(key: &str, filled_by: Option<&str>) -> bool {
    key != THUMBNAIL_PALETTE && filled_by.is_some_and(|by| by != FILENAME_ORIGIN)
}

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
        Ok(Self {
            values: load_metadata_map_from_transaction(tx, asset_id)?,
            origins: load_origins(tx, asset_id)?,
        })
    }
}

/// 一个素材每个字段是谁填的。
pub(super) fn load_origins(
    tx: &Transaction<'_>,
    asset_id: &str,
) -> Result<Origins, rusqlite::Error> {
    tx.prepare_cached(
        "SELECT key, filled_by FROM metadata WHERE asset_id = ?1 AND filled_by IS NOT NULL",
    )?
    .query_map([asset_id], |row| Ok((row.get(0)?, row.get(1)?)))?
    .collect()
}

/// 几个素材现有的元数据，给插件看它们读过没有。宿主按文件名种的标题不算，插件看到的标题都是有人写过或读出来过的。
pub(super) fn load_known_metadata(
    connection: &Connection,
    asset_ids: &[String],
) -> Result<BTreeMap<String, BTreeMap<String, serde_json::Value>>, rusqlite::Error> {
    let mut known = load_metadata_maps_for_assets(connection, asset_ids)?;
    let (among, ids) = among("asset_id", Some(asset_ids));
    let mut seeded = connection.prepare(&format!(
        "SELECT asset_id FROM metadata WHERE key = 'title' AND filled_by = ? {among}"
    ))?;
    let params = std::iter::once(FILENAME_ORIGIN).chain(ids.as_deref());
    let mut rows = seeded.query(rusqlite::params_from_iter(params))?;
    while let Some(row) = rows.next()? {
        if let Some(metadata) = known.get_mut(&row.get::<_, String>(0)?) {
            metadata.remove("title");
        }
    }
    Ok(known)
}

/// 修订里存的前后两份来源。
#[derive(Default, Serialize, Deserialize)]
pub(super) struct RevisionOrigins {
    pub(super) before: Origins,
    pub(super) after: Origins,
}

/// 要写下的一条修订。编号由素材和它的新版本拼成。
pub(super) struct NewRevision<'a> {
    pub(super) repo_id: &'a LibraryKey,
    pub(super) asset_id: &'a str,
    pub(super) version: i64,
    pub(super) at: &'a str,
    pub(super) operation: &'a str,
    pub(super) source: &'a str,
}

/// 修订里存的一份元数据。
fn values_json(values: &BTreeMap<String, serde_json::Value>) -> Result<String, rusqlite::Error> {
    serde_json::to_string(values)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))
}

/// 写一条修订：改之前是什么样，改之后是什么样。
pub(super) fn record_revision(
    tx: &Transaction<'_>,
    revision: &NewRevision<'_>,
    before: MetadataState,
    after: MetadataState,
) -> Result<(), rusqlite::Error> {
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
        values_json(&before.values)?,
        values_json(&after.values)?,
        revision.source,
        origins_json(before.origins, after.origins)?,
    ])?;
    Ok(())
}

/// 素材最近一条修订也是同一种自动改动时并进去，只换掉它改之后的样子，不多写一条。返回有没有并成。
pub(super) fn extend_last_revision(
    tx: &Transaction<'_>,
    revision: &NewRevision<'_>,
    after: &MetadataState,
) -> Result<bool, rusqlite::Error> {
    let last = tx
        .prepare_cached(
            "SELECT revision_id, operation FROM revisions WHERE asset_id = ?1
             ORDER BY rowid DESC LIMIT 1",
        )?
        .query_row([revision.asset_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .optional()?;
    let Some((last, _)) = last.filter(|(_, operation)| operation == revision.operation) else {
        return Ok(false);
    };
    let before = load_revision_origins(tx, &last)?.unwrap_or_default().before;
    tx.prepare_cached(
        "UPDATE revisions SET after_json = ?2, timestamp = ?3, filled_by_json = ?4
         WHERE revision_id = ?1",
    )?
    .execute(params![
        last,
        values_json(&after.values)?,
        revision.at,
        origins_json(before, after.origins.clone())?,
    ])?;
    Ok(true)
}

/// 修订的来源一栏。两边都没有时也写，空着的一栏只表示以前没有记。
pub(super) fn origins_json(before: Origins, after: Origins) -> Result<String, rusqlite::Error> {
    serde_json::to_string(&RevisionOrigins { before, after })
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))
}

/// 一条修订记下的来源。以前的修订没有这一栏，交回空。
pub(super) fn load_revision_origins(
    connection: &Connection,
    revision_id: &str,
) -> Result<Option<RevisionOrigins>, rusqlite::Error> {
    let stored = connection
        .prepare_cached("SELECT filled_by_json FROM revisions WHERE revision_id = ?1")?
        .query_row([revision_id], |row| row.get::<_, Option<String>>(0))
        .optional()?
        .flatten();
    stored
        .map(|stored| serde_json::from_str(&stored))
        .transpose()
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

/// 给旧库补上来源这几列，已经有的不动。以前的值都是说不清，当成用户填的；
/// 只有查得出从没动过的文件名标题认成宿主种的。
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
            if column == "filled_by" {
                asset_store::claim_seeded_titles(connection)?;
            }
        }
    }
    // 等着重读的平时一条也没有，只给它们建索引，同步时不用翻整张表。
    connection.execute(
        "CREATE INDEX IF NOT EXISTS idx_metadata_stale ON metadata(asset_id) WHERE stale = 1",
        [],
    )?;
    Ok(())
}
