//! 库里哪几个文件是同一个的硬链接：分组和成员的登记、核对。

use super::*;

pub(super) fn hardlink_group_id_for(
    repo_id: &LibraryKey,
    content_hash: &str,
    size_bytes: i64,
) -> String {
    format!(
        "hardlink-{}",
        sha256_hex(&[
            repo_id.as_bytes(),
            content_hash.as_bytes(),
            size_bytes.to_string().as_bytes()
        ])
    )
}

pub(super) fn ensure_hardlink_group(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    content_hash: &str,
    size_bytes: i64,
) -> Result<String, rusqlite::Error> {
    let group_id = hardlink_group_id_for(repo_id, content_hash, size_bytes);
    let now = now_rfc3339();
    tx.execute(
        r#"
        INSERT INTO hardlink_groups (group_id, repo_id, content_hash, size_bytes, created_at, updated_at)
        VALUES (?1, ?2, ?3, ?4, ?5, ?5)
        ON CONFLICT(repo_id, content_hash, size_bytes)
        DO UPDATE SET updated_at = excluded.updated_at
        "#,
        params![group_id, repo_id, content_hash, size_bytes, now],
    )?;
    tx.query_row(
        r#"
        SELECT group_id
        FROM hardlink_groups
        WHERE repo_id = ?1 AND content_hash = ?2 AND size_bytes = ?3
        "#,
        params![repo_id, content_hash, size_bytes],
        |row| row.get(0),
    )
}

pub(super) fn upsert_hardlink_member(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    asset_id: &str,
    path: &str,
    content_hash: &str,
    size_bytes: i64,
    link_state: &str,
) -> Result<(), rusqlite::Error> {
    let group_id = ensure_hardlink_group(tx, repo_id, content_hash, size_bytes)?;
    let now = now_rfc3339();
    tx.execute(
        r#"
        INSERT INTO hardlink_members (group_id, repo_id, asset_id, path, link_state, linked_at, verified_at)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)
        ON CONFLICT(repo_id, asset_id)
        DO UPDATE SET
          group_id = excluded.group_id,
          path = excluded.path,
          link_state = excluded.link_state,
          verified_at = excluded.verified_at
        "#,
        params![group_id, repo_id, asset_id, path, link_state, now],
    )?;
    Ok(())
}

/// 核对以后硬链接成员该是什么状态：内容和组里不一样了就是断开。
pub(super) fn verified_member_state(
    expected_hash: &str,
    content_hash: &str,
    current_state: &str,
) -> &'static str {
    if expected_hash != content_hash {
        "broken"
    } else if current_state == "copiedFallback" {
        "copiedFallback"
    } else {
        "linked"
    }
}

pub(super) fn update_hardlink_member_verification(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    asset_id: &str,
    path: &str,
    content_hash: &str,
) -> Result<(), rusqlite::Error> {
    let Some((group_id, expected_hash, current_state)) = tx
        .query_row(
            r#"
            SELECT hm.group_id, hg.content_hash, hm.link_state
            FROM hardlink_members hm
            JOIN hardlink_groups hg ON hg.group_id = hm.group_id
            WHERE hm.repo_id = ?1 AND hm.asset_id = ?2
            "#,
            params![repo_id, asset_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?
    else {
        return Ok(());
    };
    let state = verified_member_state(&expected_hash, content_hash, &current_state);
    tx.execute(
        r#"
        UPDATE hardlink_members
        SET path = ?4, link_state = ?5, verified_at = ?6
        WHERE repo_id = ?1 AND asset_id = ?2 AND group_id = ?3
        "#,
        params![repo_id, asset_id, group_id, path, state, now_rfc3339()],
    )?;
    Ok(())
}

pub(super) fn mark_hardlink_member_missing(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    asset_id: &str,
) -> Result<(), rusqlite::Error> {
    tx.execute(
        r#"
        UPDATE hardlink_members
        SET link_state = 'missing', verified_at = ?3
        WHERE repo_id = ?1 AND asset_id = ?2
        "#,
        params![repo_id, asset_id, now_rfc3339()],
    )?;
    Ok(())
}

pub(super) fn load_hardlink_asset_for_path(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    path: &str,
) -> Result<Option<HardlinkAssetRecord>, rusqlite::Error> {
    let record = tx
        .query_row(
            r#"
            SELECT asset_id, hash, size_bytes
            FROM assets
            WHERE repo_id = ?1 AND path = ?2 AND status != 'deleted'
            "#,
            params![repo_id, path],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            },
        )
        .optional()?;
    Ok(record.and_then(|(asset_id, hash, size_bytes)| {
        hash.filter(|value| is_content_hash(value))
            .map(|content_hash| HardlinkAssetRecord {
                asset_id,
                content_hash,
                size_bytes,
            })
    }))
}
