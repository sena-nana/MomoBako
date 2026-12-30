//! 写素材的唯一入口：`assets`、`metadata`、`tags` 三张表只在这里改。
//!
//! 收成一处，跟着素材变的东西（搜索索引、修改历史、操作记录）才有一个可靠的地方可挂，
//! 不会因为多了一条写入路径就漏掉。别处要写时在这里加一个说得清意思的函数，不直接写 SQL；
//! `writes_go_through_the_store` 会检查。数据库升级时的整表搬数据是例外，它完成后整体重算。

use super::*;

/// 素材表里随文件走的内容。元数据和标签另外写。
pub(super) struct AssetRow<'a> {
    pub(super) asset_id: &'a str,
    pub(super) repo_id: &'a LibraryKey,
    pub(super) path: &'a str,
    pub(super) filename: &'a str,
    pub(super) extension: &'a str,
    pub(super) size_bytes: i64,
    pub(super) modified_at: &'a str,
    pub(super) hash: Option<&'a str>,
    pub(super) status: &'a str,
    pub(super) thumbnail_path: Option<&'a str>,
    pub(super) is_virtual: bool,
    pub(super) provider_id: Option<&'a str>,
    pub(super) provider_item_id: Option<&'a str>,
    pub(super) source_payload: Option<&'a serde_json::Value>,
    pub(super) local_absolute_path: Option<&'a str>,
}

/// 素材的新位置。
pub(super) struct AssetLocation<'a> {
    pub(super) path: &'a str,
    pub(super) filename: &'a str,
    pub(super) extension: &'a str,
    /// 文件自己的修改时间；整个文件夹改名时里面的文件没有动过，留空。
    pub(super) modified_at: Option<&'a str>,
}

/// 新收一件素材，`now` 同时是加入时间。
pub(super) fn insert_asset(
    connection: &Connection,
    row: &AssetRow<'_>,
    now: &str,
) -> Result<(), rusqlite::Error> {
    connection
        .prepare_cached(
            r#"
            INSERT INTO assets (
              asset_id, repo_id, path, filename, extension, size_bytes,
              created_at, modified_at, hash, status, version, updated_at, thumbnail_path,
              is_virtual, provider_id, provider_item_id, source_payload_json, local_absolute_path
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 1, ?7, ?11, ?12, ?13, ?14, ?15, ?16)
            "#,
        )?
        .execute(params![
            row.asset_id,
            row.repo_id,
            row.path,
            row.filename,
            row.extension,
            row.size_bytes,
            now,
            row.modified_at,
            row.hash,
            row.status,
            row.thumbnail_path,
            row.is_virtual,
            row.provider_id,
            row.provider_item_id,
            row.source_payload.map(ToString::to_string),
            row.local_absolute_path,
        ])?;
    Ok(())
}

/// 重新扫描到已有的素材：按编号更新文件本身的内容，路径不变。
pub(super) fn update_scanned_asset(
    connection: &Connection,
    row: &AssetRow<'_>,
    now: &str,
) -> Result<(), rusqlite::Error> {
    connection
        .prepare_cached(
            r#"
            UPDATE assets
            SET filename = ?3, extension = ?4, size_bytes = ?5, modified_at = ?6, hash = ?7,
                status = ?8, missing_since = NULL, updated_at = ?9, thumbnail_path = ?10, is_virtual = ?11,
                provider_id = ?12, provider_item_id = ?13, source_payload_json = ?14,
                local_absolute_path = ?15
            WHERE repo_id = ?1 AND asset_id = ?2
            "#,
        )?
        .execute(params![
            row.repo_id,
            row.asset_id,
            row.filename,
            row.extension,
            row.size_bytes,
            row.modified_at,
            row.hash,
            row.status,
            now,
            row.thumbnail_path,
            row.is_virtual,
            row.provider_id,
            row.provider_item_id,
            row.source_payload.map(ToString::to_string),
            row.local_absolute_path,
        ])?;
    Ok(())
}

/// 浏览在线目录时顺手记下的条目：那条路径上已经有就更新，封面和内容哈希不动。返回素材编号。
pub(super) fn upsert_listed_asset(
    connection: &Connection,
    row: &AssetRow<'_>,
    now: &str,
) -> Result<String, rusqlite::Error> {
    let known = connection
        .prepare_cached(
            "SELECT asset_id, hash, thumbnail_path FROM assets WHERE repo_id = ?1 AND path = ?2",
        )?
        .query_row([row.repo_id.as_str(), row.path], |found| {
            Ok((
                found.get::<_, String>(0)?,
                found.get::<_, Option<String>>(1)?,
                found.get::<_, Option<String>>(2)?,
            ))
        })
        .optional()?;
    let Some((asset_id, hash, thumbnail_path)) = known else {
        insert_asset(connection, row, now)?;
        return Ok(row.asset_id.to_string());
    };
    update_scanned_asset(
        connection,
        &AssetRow {
            asset_id: &asset_id,
            hash: hash.as_deref(),
            thumbnail_path: thumbnail_path.as_deref(),
            ..*row
        },
        now,
    )?;
    Ok(asset_id)
}

/// 文件改名或换了位置，素材编号不变。路径变了，看路径认资料的插件要重新问，补齐过的不算了。
pub(super) fn relocate_asset(
    connection: &Connection,
    asset_id: &str,
    location: &AssetLocation<'_>,
) -> Result<(), rusqlite::Error> {
    connection
        .prepare_cached(
            r#"
            UPDATE assets
            SET path = ?2, filename = ?3, extension = ?4,
                modified_at = COALESCE(?5, modified_at), updated_at = ?6,
                defaults_from = CASE WHEN path = ?2 THEN defaults_from END
            WHERE asset_id = ?1
            "#,
        )?
        .execute(params![
            asset_id,
            location.path,
            location.filename,
            location.extension,
            location.modified_at,
            now_rfc3339()
        ])?;
    Ok(())
}

/// 只挪记录占着的路径，文件本身没有动。让位和归位用它，不算改过素材。
pub(super) fn park_asset(
    connection: &Connection,
    asset_id: &str,
    path: &str,
) -> Result<(), rusqlite::Error> {
    connection.execute(
        "UPDATE assets SET path = ?2, status = 'deleted' WHERE asset_id = ?1",
        [asset_id, path],
    )?;
    Ok(())
}

/// 在程序里删掉的。记录留着，还原以后标签和历史还能用。
pub(super) fn mark_asset_deleted(
    connection: &Connection,
    asset_id: &str,
    now: &str,
) -> Result<(), rusqlite::Error> {
    connection
        .prepare_cached(
            r#"
            UPDATE assets SET status = 'deleted', missing_since = NULL, updated_at = ?2
            WHERE asset_id = ?1
            "#,
        )?
        .execute([asset_id, now])?;
    Ok(())
}

/// 同步时发现文件不见了。也许是在程序外搬走的，记下时间，过一会儿在别处出现时还认得（`sync_moves`）。
pub(super) fn mark_asset_missing(
    connection: &Connection,
    asset_id: &str,
    now: &str,
) -> Result<(), rusqlite::Error> {
    connection
        .prepare_cached(
            r#"
            UPDATE assets SET status = 'deleted', missing_since = ?2, updated_at = ?2
            WHERE asset_id = ?1
            "#,
        )?
        .execute([asset_id, now])?;
    Ok(())
}

/// 文件确实在 `absolute`：记成删除的改回来，存了绝对路径的跟着换。
pub(super) fn confirm_asset_present(
    connection: &Connection,
    asset_id: &str,
    path: &str,
    absolute: &str,
) -> Result<(), rusqlite::Error> {
    connection.execute(
        r#"
        UPDATE assets
        SET status = CASE status WHEN 'deleted' THEN 'synced' ELSE status END,
            missing_since = NULL,
            local_absolute_path = CASE WHEN local_absolute_path IS NULL THEN NULL ELSE ?3 END
        WHERE asset_id = ?1 AND path = ?2
        "#,
        [asset_id, path, absolute],
    )?;
    Ok(())
}

pub(super) fn set_asset_thumbnail(
    connection: &Connection,
    asset_id: &str,
    thumbnail_path: Option<&str>,
) -> Result<(), rusqlite::Error> {
    connection
        .prepare_cached(
            "UPDATE assets SET thumbnail_path = ?2, updated_at = ?3 WHERE asset_id = ?1",
        )?
        .execute(params![asset_id, thumbnail_path, now_rfc3339()])?;
    Ok(())
}

/// 改过元数据：版本加一，返回新版本。文件本身没动，修改时间不变。
pub(super) fn bump_asset_version(
    connection: &Connection,
    asset_id: &str,
    now: &str,
) -> Result<i64, rusqlite::Error> {
    connection.query_row(
        r#"
        UPDATE assets SET version = version + 1, updated_at = ?2
        WHERE asset_id = ?1 RETURNING version
        "#,
        [asset_id, now],
        |row| row.get(0),
    )
}

/// 记下打开过，只留最近的 `keep` 条。
pub(super) fn record_asset_access(
    connection: &Connection,
    repo_id: &LibraryKey,
    path: &str,
    at: &str,
    keep: i64,
) -> Result<(), rusqlite::Error> {
    connection.execute(
        r#"
        UPDATE assets SET last_accessed_at = ?3
        WHERE repo_id = ?1 AND path = ?2 AND status != 'deleted'
        "#,
        [repo_id.as_str(), path, at],
    )?;
    connection.execute(
        r#"
        UPDATE assets
        SET last_accessed_at = NULL
        WHERE repo_id = ?1
          AND asset_id NOT IN (
            SELECT asset_id
            FROM assets
            WHERE repo_id = ?1 AND last_accessed_at IS NOT NULL
            ORDER BY last_accessed_at DESC, path COLLATE NOCASE
            LIMIT ?2
          )
          AND last_accessed_at IS NOT NULL
        "#,
        params![repo_id, keep],
    )?;
    Ok(())
}

/// 清空最近使用，返回清了几条。
pub(super) fn clear_asset_access(
    connection: &Connection,
    repo_id: &LibraryKey,
) -> Result<usize, rusqlite::Error> {
    connection.execute(
        "UPDATE assets SET last_accessed_at = NULL WHERE repo_id = ?1 AND last_accessed_at IS NOT NULL",
        [repo_id],
    )
}

/// 用户改了一项元数据：没有就加，有就换掉并把版本加一，来源清空。
/// 写的就是原来的值时来源不变：界面会把整张表单一起存回来，没改过的不能算用户填的。
pub(super) fn put_metadata(
    connection: &Connection,
    asset_id: &str,
    key: &str,
    value: &serde_json::Value,
    at: &str,
) -> Result<(), rusqlite::Error> {
    connection
        .prepare_cached(
            r#"
            INSERT INTO metadata (asset_id, key, value_type, value_json, version, updated_at)
            VALUES (?1, ?2, ?3, ?4, 1, ?5)
            ON CONFLICT(asset_id, key)
            DO UPDATE SET
              filled_by = CASE WHEN metadata.value_json = excluded.value_json
                          THEN metadata.filled_by END,
              stale = metadata.stale AND metadata.value_json = excluded.value_json,
              value_type = excluded.value_type,
              value_json = excluded.value_json,
              version = metadata.version + 1,
              updated_at = excluded.updated_at
            "#,
        )?
        .execute(params![
            asset_id,
            key,
            infer_value_type(value),
            value.to_string(),
            at
        ])?;
    Ok(())
}

/// 插件或宿主 `by` 自动填一项：原来有就换掉，版本加一，记下是谁填的。`by` 空着是替用户写的，原来是谁填的都清掉。
pub(super) fn fill_metadata<'a>(
    connection: &Connection,
    asset_id: &str,
    key: &str,
    value: &serde_json::Value,
    by: impl Into<Option<&'a str>>,
    at: &str,
) -> Result<(), rusqlite::Error> {
    connection
        .prepare_cached(
            r#"
            INSERT INTO metadata
              (asset_id, key, value_type, value_json, version, updated_at, filled_by)
            VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6)
            ON CONFLICT(asset_id, key)
            DO UPDATE SET
              value_type = excluded.value_type,
              value_json = excluded.value_json,
              version = metadata.version + 1,
              updated_at = excluded.updated_at,
              filled_by = excluded.filled_by,
              stale = 0
            "#,
        )?
        .execute(params![
            asset_id,
            key,
            infer_value_type(value),
            value.to_string(),
            at,
            by.into()
        ])?;
    Ok(())
}

/// 种一项默认元数据，已经有的不动。`by` 是填它的插件，宿主给的通用初值没有。
pub(super) fn seed_metadata(
    connection: &Connection,
    asset_id: &str,
    key: &str,
    value: &serde_json::Value,
    by: Option<&str>,
    at: &str,
) -> Result<(), rusqlite::Error> {
    let row = MetadataRow {
        key,
        value,
        at,
        filled_by: by,
        stale: false,
    };
    insert_new_metadata(connection, asset_id, &row)
}

/// 写成当前的默认值，原来有什么都换掉，版本从 1 重新算。
pub(super) fn reset_metadata(
    connection: &Connection,
    asset_id: &str,
    key: &str,
    value: &serde_json::Value,
    by: Option<&str>,
    at: &str,
) -> Result<(), rusqlite::Error> {
    remove_metadata(connection, asset_id, key)?;
    seed_metadata(connection, asset_id, key, value, by, at)
}

/// 元数据的一行，带自己的修改时间和来源。
pub(super) struct MetadataRow<'a> {
    pub(super) key: &'a str,
    pub(super) value: &'a serde_json::Value,
    pub(super) at: &'a str,
    pub(super) filled_by: Option<&'a str>,
    pub(super) stale: bool,
}

fn insert_new_metadata(
    connection: &Connection,
    asset_id: &str,
    row: &MetadataRow<'_>,
) -> Result<(), rusqlite::Error> {
    connection
        .prepare_cached(
            r#"
            INSERT OR IGNORE INTO metadata
              (asset_id, key, value_type, value_json, version, updated_at, filled_by, stale)
            VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6, ?7)
            "#,
        )?
        .execute(params![
            asset_id,
            row.key,
            infer_value_type(row.value),
            row.value.to_string(),
            row.at,
            row.filled_by,
            row.stale
        ])?;
    Ok(())
}

/// 默认元数据补齐到哪里了，见 `sync_unchanged.rs`。不算改过素材。
pub(super) fn note_defaults(
    connection: &Connection,
    asset_id: &str,
    stamp: &str,
) -> Result<(), rusqlite::Error> {
    connection
        .prepare_cached("UPDATE assets SET defaults_from = ?2 WHERE asset_id = ?1")?
        .execute([asset_id, stamp])?;
    Ok(())
}

/// 元数据少了几项，下次同步重新补一遍默认的。
fn forget_defaults(connection: &Connection, asset_id: &str) -> Result<(), rusqlite::Error> {
    connection
        .prepare_cached(
            "UPDATE assets SET defaults_from = NULL
             WHERE asset_id = ?1 AND defaults_from IS NOT NULL",
        )?
        .execute([asset_id])?;
    Ok(())
}

/// 整份换掉元数据，版本从 1 重新算。
pub(super) fn replace_metadata<'a>(
    connection: &Connection,
    asset_id: &str,
    rows: impl IntoIterator<Item = MetadataRow<'a>>,
) -> Result<(), rusqlite::Error> {
    connection.execute("DELETE FROM metadata WHERE asset_id = ?1", [asset_id])?;
    for row in rows {
        insert_new_metadata(connection, asset_id, &row)?;
    }
    forget_defaults(connection, asset_id)
}

/// 文件内容变了：插件填过的都等着重读。来源镜像 `mirror` 每次同步自己会重写，文件名标题和缩略图色板不归重读管
/// （[`can_be_reread`]）。
pub(super) fn mark_metadata_stale(
    connection: &Connection,
    asset_id: &str,
    mirror: &str,
) -> Result<(), rusqlite::Error> {
    connection
        .prepare_cached(
            r#"
            UPDATE metadata SET stale = 1
            WHERE asset_id = ?1 AND filled_by IS NOT NULL AND filled_by NOT IN (?2, ?3)
              AND key != ?4
            "#,
        )?
        .execute([asset_id, mirror, FILENAME_ORIGIN, THUMBNAIL_PALETTE])?;
    Ok(())
}

/// 这一项不用再等重读，值留着。
pub(super) fn keep_stale_metadata(
    connection: &Connection,
    asset_id: &str,
    key: &str,
) -> Result<(), rusqlite::Error> {
    connection
        .prepare_cached("UPDATE metadata SET stale = 0 WHERE asset_id = ?1 AND key = ?2")?
        .execute([asset_id, key])?;
    Ok(())
}

/// `by` 这次只读出一部分：它填的都等着重读，下次同步再问它。
pub(super) fn owe_metadata(
    connection: &Connection,
    asset_id: &str,
    by: &str,
) -> Result<(), rusqlite::Error> {
    connection
        .prepare_cached("UPDATE metadata SET stale = 1 WHERE asset_id = ?1 AND filled_by = ?2")?
        .execute([asset_id, by])?;
    Ok(())
}

/// 刚加上来源一列的旧库：把从没动过的文件名标题认成宿主种的，插件以后读出标题才换得掉。
///
/// 三样都对得上才认：还是第一版、就是现在的文件名、没有一条修订改过标题。撤销和恢复会把版本退回第一版，
/// 但都留着修订。对不上的一律当成用户的。
pub(super) fn claim_seeded_titles(connection: &Connection) -> Result<(), rusqlite::Error> {
    connection.execute(
        r#"
        UPDATE metadata SET filled_by = ?1
        WHERE key = 'title' AND version = 1 AND filled_by IS NULL
          AND CASE WHEN json_valid(value_json) THEN json_extract(value_json, '$') END =
              (SELECT filename FROM assets WHERE assets.asset_id = metadata.asset_id)
          AND NOT EXISTS (
            SELECT 1 FROM revisions
            WHERE revisions.asset_id = metadata.asset_id
              AND CASE WHEN json_valid(before_json) THEN json_extract(before_json, '$.title') END
                  IS NOT
                  CASE WHEN json_valid(after_json) THEN json_extract(after_json, '$.title') END
          )
        "#,
        [FILENAME_ORIGIN],
    )?;
    Ok(())
}

pub(super) fn remove_metadata(
    connection: &Connection,
    asset_id: &str,
    key: &str,
) -> Result<(), rusqlite::Error> {
    let removed = connection.execute(
        "DELETE FROM metadata WHERE asset_id = ?1 AND key = ?2",
        [asset_id, key],
    )?;
    // 缩略图的色板跟着缩略图来去，不是同步种的。
    if removed == 0 || key == THUMBNAIL_PALETTE {
        return Ok(());
    }
    forget_defaults(connection, asset_id)
}

/// 整份换掉标签。标签的真源是元数据里的 `tagGroups`，这里是展开后的一份。
pub(super) fn replace_tags(
    connection: &Connection,
    asset_id: &str,
    tags: &[String],
) -> Result<(), rusqlite::Error> {
    connection
        .prepare_cached("DELETE FROM tags WHERE asset_id = ?1")?
        .execute([asset_id])?;
    let mut insert = connection.prepare_cached(
        "INSERT OR REPLACE INTO tags (asset_id, tag, normalized_tag) VALUES (?1, ?2, ?3)",
    )?;
    for tag in tags {
        insert.execute([asset_id, tag, &tag.to_lowercase()])?;
    }
    Ok(())
}

/// 把来源报的标签写进索引，也写进元数据里的 `tagGroups`。
pub(super) fn replace_source_tags(
    connection: &Connection,
    asset_id: &str,
    tags: &[String],
    at: &str,
) -> Result<(), rusqlite::Error> {
    replace_tags(connection, asset_id, tags)?;
    adopt_index_tags(connection, asset_id, at)
}

/// 元数据里的标签和索引不是同一批时，照索引的写。只用在标签归来源管的资源库：那里先有索引。
pub(super) fn adopt_index_tags(
    connection: &Connection,
    asset_id: &str,
    at: &str,
) -> Result<(), rusqlite::Error> {
    let indexed = connection
        .prepare_cached("SELECT tag FROM tags WHERE asset_id = ?1 ORDER BY rowid")?
        .query_map([asset_id], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    let known = connection
        .prepare_cached(
            "SELECT value_json FROM metadata WHERE asset_id = ?1 AND key = 'tagGroups'",
        )?
        .query_row([asset_id], |row| row.get::<_, String>(0))
        .optional()?
        .map(|value| parse_json_column(&value))
        .transpose()?;
    let known = metadata_tags_from_tag_groups(known.as_ref());
    if known.iter().collect::<HashSet<_>>() == indexed.iter().collect::<HashSet<_>>() {
        return Ok(());
    }
    let tags = serde_json::json!(indexed);
    put_metadata(connection, asset_id, "tagGroups", &tags, at)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 别处不许直接写这三张表。升级时整表搬数据的和测试造数据的除外。
    #[test]
    fn writes_go_through_the_store() {
        const EXEMPT: [&str; 3] = [
            "asset_store.rs",
            "registry_store/migration.rs",
            "test_support.rs",
        ];
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/services/repository");
        // 压掉空白再找，SQL 换行写也认得出来。
        let writes = |source: &str| {
            let words = source
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase();
            ["assets", "metadata", "tags"].iter().any(|table| {
                ["into", "update", "delete from"].iter().any(|verb| {
                    words
                        .match_indices(&format!("{verb} {table}"))
                        .any(|(at, found)| {
                            !words[at + found.len()..]
                                .starts_with(|next: char| next.is_alphanumeric() || next == '_')
                        })
                })
            })
        };
        let mut pending = vec![root.clone()];
        let mut offenders = Vec::new();
        while let Some(folder) = pending.pop() {
            for entry in fs::read_dir(folder).expect("source folder") {
                let path = entry.expect("source entry").path();
                let name = path
                    .strip_prefix(&root)
                    .expect("inside")
                    .to_string_lossy()
                    .replace('\\', "/");
                if path.is_dir() {
                    pending.push(path);
                } else if name.ends_with(".rs")
                    && !name.contains("tests")
                    && !EXEMPT.contains(&name.as_str())
                {
                    let source = fs::read_to_string(&path).expect("source");
                    let source = source.split("#[cfg(test)]").next().unwrap_or_default();
                    if writes(source) {
                        offenders.push(name);
                    }
                }
            }
        }
        assert!(offenders.is_empty(), "直接写了素材表：{offenders:?}");
    }
}
