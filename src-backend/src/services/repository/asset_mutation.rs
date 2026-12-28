//! Asset path mutation helpers used by file browser operations.

use super::*;

/// 让出来的旧素材记录放在哪。`.momo` 里的路径不会被当成资源库的文件。
const DISPLACED_PREFIX: &str = ".momo/displaced/";

/// 这条路径上的素材，删掉的也算。
pub(super) fn asset_id_at(
    connection: &Connection,
    repo_id: &LibraryKey,
    path: &str,
) -> Result<Option<String>, rusqlite::Error> {
    connection
        .prepare_cached("SELECT asset_id FROM assets WHERE repo_id = ?1 AND path = ?2")?
        .query_row([repo_id.as_str(), path], |row| row.get(0))
        .optional()
}

/// 让位以后的记录停在哪条路径上。
fn displaced_path(asset_id: &str, path: &str) -> String {
    format!("{DISPLACED_PREFIX}{asset_id}/{path}")
}

/// 文件要搬进 `target_path`：那里可能还留着以前删掉的文件的记录，路径不能重复，先把旧记录挪开。
/// 旧记录不删，标签和历史还在，等位置空出来再放回去（见 [`restore_displaced_record`]）。
pub(super) fn displace_record_at(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    target_path: &str,
) -> Result<(), rusqlite::Error> {
    if let Some(asset_id) = asset_id_at(tx, repo_id, target_path)? {
        let parked = displaced_path(&asset_id, target_path);
        asset_store::park_asset(tx, &asset_id, &parked)?;
    }
    tx.execute(
        "DELETE FROM entry_thumbnails WHERE repo_id = ?1 AND path = ?2 AND kind = 'file'",
        params![repo_id, target_path],
    )?;
    Ok(())
}

/// 文件离开了 `path`：以前从这里挪开的记录放回来，最近的一条优先。
fn restore_displaced_record(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    path: &str,
) -> Result<(), rusqlite::Error> {
    // 写成区间才能用上路径索引，不然每移一个文件都要扫全表。
    let displaced = tx
        .query_row(
            r#"
            SELECT asset_id FROM assets
            WHERE repo_id = ?1 AND path >= ?3 AND path < ?4 AND status = 'deleted'
              AND path = ?3 || asset_id || '/' || ?2
            ORDER BY updated_at DESC LIMIT 1
            "#,
            params![repo_id, path, DISPLACED_PREFIX, ".momo/displaced0"],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    match displaced {
        Some(asset_id) => asset_store::park_asset(tx, &asset_id, path),
        None => Ok(()),
    }
}

/// 文件改名或换位置以后，把它的素材记录、缩略图、硬链接关联和待确认的硬链接都换到新路径。
/// `moved` 是这次整个动了的那个文件或文件夹。
pub(super) fn rename_file_asset_record(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    source_path: &str,
    location: &asset_store::AssetLocation<'_>,
    moved: &str,
) -> Result<(), rusqlite::Error> {
    let target_path = location.path;
    let Some(asset_id) = asset_id_at(tx, repo_id, source_path)? else {
        return Ok(());
    };
    whole_folder::forget_left_folder(tx, &asset_id, source_path, target_path, moved)?;
    if source_path != target_path {
        displace_record_at(tx, repo_id, target_path)?;
    }
    asset_store::relocate_asset(tx, &asset_id, location)?;
    note_neighbours(tx, repo_id, source_path)?;
    note_neighbours(tx, repo_id, target_path)?;

    tx.execute(
        r#"
        UPDATE entry_thumbnails SET path = ?3
        WHERE repo_id = ?1 AND path = ?2 AND kind = 'file'
        "#,
        params![repo_id, source_path, target_path],
    )?;
    tx.execute(
        r#"
        UPDATE hardlink_candidates
        SET new_path = CASE new_path WHEN ?2 THEN ?3 ELSE new_path END,
            existing_path = CASE existing_path WHEN ?2 THEN ?3 ELSE existing_path END
        WHERE repo_id = ?1 AND (new_path = ?2 OR existing_path = ?2)
        "#,
        params![repo_id, source_path, target_path],
    )?;
    if source_path != target_path {
        restore_displaced_record(tx, repo_id, source_path)?;
    }

    tx.execute(
        r#"
        INSERT OR REPLACE INTO events (event_id, repo_id, asset_id, event_type, path, payload_json, created_at)
        SELECT
          ?4,
          repo_id,
          asset_id,
          'asset.renamed',
          ?2,
          ?3,
          ?5
        FROM assets
        WHERE repo_id = ?1 AND path = ?2
        "#,
        params![
            repo_id,
            target_path,
            serde_json::json!({ "sourcePath": source_path }).to_string(),
            format!("evt-asset-renamed-{}", slugify_repo_id(repo_id.as_str(), target_path)),
            now_rfc3339()
        ],
    )?;
    tx.execute(
        r#"
        UPDATE hardlink_members
        SET path = ?3, verified_at = ?4
        WHERE repo_id = ?1
          AND asset_id = (
            SELECT asset_id FROM assets WHERE repo_id = ?1 AND path = ?2 LIMIT 1
          )
        "#,
        params![repo_id, target_path, target_path, now_rfc3339()],
    )?;

    Ok(())
}

/// 整个文件夹改了名或换了位置：里面的素材记录都跟过去，以前从里面删掉的也是。`source_path` 以前删掉过、
/// 又新建了同名的时，跟着旧的那个进了回收站的记录留在原处，放回来还接得上。
pub(super) fn rename_directory_asset_records(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    repo_root: &Path,
    source_path: &str,
    target_path: &str,
) -> Result<(), rusqlite::Error> {
    let mut stmt = tx.prepare(
        r#"
        SELECT asset_id, path, status = 'deleted'
        FROM assets
        WHERE repo_id = ?1 AND (path = ?2 OR (path >= ?3 AND path < ?4))
        "#,
    )?;
    let (from, to) = folders::below(source_path);
    let rows = stmt.query_map([repo_id.as_str(), source_path, &from, &to], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, bool>(2)?,
        ))
    })?;
    let assets = rows.collect::<Result<Vec<_>, _>>()?;
    let now = now_rfc3339();
    let mut trashed = TrashedPlaces::new(repo_id, repo_root);

    for (asset_id, old_path, deleted) in assets {
        if deleted && trashed.went_with(tx, &old_path, source_path)? {
            continue;
        }
        let new_path = format!("{target_path}{}", &old_path[source_path.len()..]);
        let filename = Path::new(&new_path)
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| asset_id.clone());
        let extension = Path::new(&new_path)
            .extension()
            .map(|value| value.to_string_lossy().to_string())
            .unwrap_or_default();
        whole_folder::forget_left_folder(tx, &asset_id, &old_path, &new_path, source_path)?;
        if new_path != old_path {
            // 目标那里可能留着以前删掉的同名文件的记录。
            displace_record_at(tx, repo_id, &new_path)?;
        }

        asset_store::relocate_asset(
            tx,
            &asset_id,
            &asset_store::AssetLocation {
                path: &new_path,
                filename: &filename,
                extension: &extension,
                modified_at: None,
            },
        )?;
        tx.execute(
            r#"
            UPDATE hardlink_members
            SET path = ?3, verified_at = ?4
            WHERE repo_id = ?1 AND asset_id = ?2
            "#,
            params![repo_id, asset_id, new_path, now],
        )?;
        if new_path != old_path {
            restore_displaced_record(tx, repo_id, &old_path)?;
        }
    }

    folders::relocate_folder(tx, repo_id, source_path, target_path, &mut trashed)
}

/// 去掉一层文件夹时，里面每一项从哪到哪。上一级有一个同名的就都不动。
pub(super) fn contents_to_parent(
    repo_root: &Path,
    source_path: &str,
) -> Result<Vec<(String, String)>, String> {
    let source = resolve_repository_relative_path(repo_root, source_path)?;
    if !source.is_dir() {
        return Err(format!("directory not found: {source_path}"));
    }
    let parent = parent_relative_path(source_path);
    let mut moves = Vec::new();
    for entry in fs::read_dir(&source).map_err(io_error)? {
        let name = entry
            .map_err(io_error)?
            .file_name()
            .to_string_lossy()
            .to_string();
        if is_internal_repository_dir(&name) {
            continue;
        }
        let target = join_relative_path(&parent, &name);
        if repo_root.join(&target).exists() {
            // 库里看不到它，得说明白是哪一个挡住了。
            if is_unlisted_name(&name) {
                return Err(format!(
                    "上一级已经有「{name}」。它不收进资源库，请先在系统的文件管理器里处理。"
                ));
            }
            return Err(format!("target already exists: {target}"));
        }
        moves.push((join_relative_path(source_path, &name), target));
    }
    Ok(moves)
}

pub(super) fn mark_file_asset_deleted(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    path: &str,
) -> Result<(), rusqlite::Error> {
    if let Some(asset_id) = asset_id_at(tx, repo_id, path)? {
        asset_store::mark_asset_deleted(tx, &asset_id, &now_rfc3339())?;
        mark_hardlink_member_missing(tx, repo_id, &asset_id)?;
        note_neighbours(tx, repo_id, path)?;
    }
    Ok(())
}

pub(super) fn mark_directory_assets_deleted(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    path: &str,
) -> Result<(), rusqlite::Error> {
    let (from, to) = folders::below(path);
    let mut stmt = tx.prepare(
        r#"
        SELECT asset_id
        FROM assets
        WHERE repo_id = ?1 AND (path = ?2 OR (path >= ?3 AND path < ?4))
        "#,
    )?;
    let asset_rows = stmt.query_map([repo_id.as_str(), path, &from, &to], |row| {
        row.get::<_, String>(0)
    })?;
    let asset_ids = asset_rows.collect::<Result<Vec<_>, _>>()?;
    let now = now_rfc3339();
    for asset_id in asset_ids {
        asset_store::mark_asset_deleted(tx, &asset_id, &now)?;
        mark_hardlink_member_missing(tx, repo_id, &asset_id)?;
    }
    Ok(())
}
