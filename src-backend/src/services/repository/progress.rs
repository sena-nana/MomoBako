//! 播放和阅读进度：单独一张表，不进修改历史，也不增加素材版本。
//!
//! 列表、搜索和筛选读元数据时，把进度叠成几个只读字段（[`overlay_progress`]），
//! 这样「没听完的」「最近打开」和别的字段用同一套条件。

use super::*;

const IN_PROGRESS: &str = "inProgress";
const FINISHED: &str = "finished";
/// 进度表出现以前写在元数据里的收听字段。
const LEGACY_KEYS: [&str; 3] = ["listeningStatus", "listeningProgress", "lastListenedAt"];
/// 到这个百分比就算看完，片尾和版权页不用真的放完。
const FINISHED_PERCENT: f64 = 95.0;

/// 记下一次播放或阅读的位置。
pub(super) fn record_progress(
    state: &RepositoryState,
    request: ProgressRecordRequest,
) -> Result<AssetProgress, String> {
    if !request.percent.is_finite() {
        return Err("progress percent must be a number".to_string());
    }
    let connection = open(state, &request.repo_id)?;
    ensure_asset(&connection, &request.repo_id, &request.asset_id)?;
    let finished = request.finished || request.percent >= FINISHED_PERCENT;
    let progress = AssetProgress {
        status: if finished { FINISHED } else { IN_PROGRESS }.to_string(),
        percent: if finished {
            100.0
        } else {
            request.percent.max(0.0)
        },
        position_ms: request.position_ms,
        duration_ms: request.duration_ms,
        position_label: normalize_optional_text(request.position_label),
        last_opened_at: now_rfc3339(),
    };
    save(&connection, &request.repo_id, &request.asset_id, &progress).map_err(db_error)?;
    Ok(progress)
}

/// 把一批文件标为已完成，或者清掉进度从头开始。
pub(super) fn mark_progress(
    state: &RepositoryState,
    request: ProgressMarkRequest,
) -> Result<(), String> {
    let mut connection = open(state, &request.repo_id)?;
    let transaction = connection.transaction().map_err(db_error)?;
    for asset_id in &request.asset_ids {
        ensure_asset(&transaction, &request.repo_id, asset_id)?;
        match request.action.as_str() {
            "finished" => {
                let previous = load_progress(&transaction, asset_id).map_err(db_error)?;
                let progress = AssetProgress {
                    status: FINISHED.to_string(),
                    percent: 100.0,
                    position_ms: previous.as_ref().and_then(|item| item.duration_ms),
                    duration_ms: previous.as_ref().and_then(|item| item.duration_ms),
                    position_label: None,
                    last_opened_at: previous
                        .map(|item| item.last_opened_at)
                        .unwrap_or_else(now_rfc3339),
                };
                save(&transaction, &request.repo_id, asset_id, &progress).map_err(db_error)?;
            }
            "restart" => {
                transaction
                    .execute("DELETE FROM asset_progress WHERE asset_id = ?1", [asset_id])
                    .map_err(db_error)?;
                // 旧版本留在元数据里的收听进度也一起清掉，不然界面还会显示旧的那份。「稍后再听」这类自己选的状态不动。
                transaction
                    .execute(
                        r#"
                        DELETE FROM metadata
                        WHERE asset_id = ?1
                          AND (key IN ('listeningProgress', 'trackPositionMs')
                               OR (key = 'listeningStatus' AND value_json IN ('"listening"', '"listened"')))
                        "#,
                        [asset_id],
                    )
                    .map_err(db_error)?;
            }
            other => return Err(format!("unsupported progress action: {other}")),
        }
    }
    transaction.commit().map_err(db_error)
}

fn open(state: &RepositoryState, repo_id: &str) -> Result<Connection, String> {
    state.ensure_initialized()?;
    let repo = state.load_repository_record(repo_id)?;
    state.open_repository_connection(
        &repo.summary.repo_id,
        &repo.summary.path,
        &repo.backend_record,
    )
}

fn ensure_asset(connection: &Connection, repo_id: &str, asset_id: &str) -> Result<(), String> {
    let exists = connection
        .query_row(
            "SELECT 1 FROM assets WHERE repo_id = ?1 AND asset_id = ?2",
            params![repo_id, asset_id],
            |_| Ok(()),
        )
        .optional()
        .map_err(db_error)?
        .is_some();
    exists
        .then_some(())
        .ok_or_else(|| format!("asset not found: {asset_id}"))
}

fn save(
    connection: &Connection,
    repo_id: &str,
    asset_id: &str,
    progress: &AssetProgress,
) -> Result<(), rusqlite::Error> {
    connection.execute(
        r#"
        INSERT INTO asset_progress (
          asset_id, repo_id, status, percent, position_ms, duration_ms, position_label, last_opened_at
        )
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
        ON CONFLICT(asset_id) DO UPDATE SET
          status = excluded.status,
          percent = excluded.percent,
          position_ms = excluded.position_ms,
          duration_ms = excluded.duration_ms,
          position_label = excluded.position_label,
          last_opened_at = excluded.last_opened_at
        "#,
        params![
            asset_id,
            repo_id,
            progress.status,
            progress.percent,
            progress.position_ms.and_then(|value| i64::try_from(value).ok()),
            progress.duration_ms.and_then(|value| i64::try_from(value).ok()),
            progress.position_label,
            progress.last_opened_at
        ],
    )?;
    Ok(())
}

const COLUMNS: &str =
    "asset_id, status, percent, position_ms, duration_ms, position_label, last_opened_at";

fn read_row(row: &rusqlite::Row<'_>) -> Result<(String, AssetProgress), rusqlite::Error> {
    let milliseconds = |value: Option<i64>| value.and_then(|value| u64::try_from(value).ok());
    Ok((
        row.get(0)?,
        AssetProgress {
            status: row.get(1)?,
            percent: row.get(2)?,
            position_ms: milliseconds(row.get(3)?),
            duration_ms: milliseconds(row.get(4)?),
            position_label: row.get(5)?,
            last_opened_at: row.get(6)?,
        },
    ))
}

pub(super) fn load_progress(
    connection: &Connection,
    asset_id: &str,
) -> Result<Option<AssetProgress>, rusqlite::Error> {
    connection
        .query_row(
            &format!("SELECT {COLUMNS} FROM asset_progress WHERE asset_id = ?1"),
            [asset_id],
            read_row,
        )
        .optional()
        .map(|row| row.map(|(_, progress)| progress))
}

/// 这几个文件的进度，没打开过的不在结果里。
pub(super) fn load_progress_for_assets(
    connection: &Connection,
    asset_ids: &[String],
) -> Result<HashMap<String, AssetProgress>, rusqlite::Error> {
    if asset_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let marks = vec!["?"; asset_ids.len()].join(", ");
    connection
        .prepare(&format!(
            "SELECT {COLUMNS} FROM asset_progress WHERE asset_id IN ({marks})"
        ))?
        .query_map(rusqlite::params_from_iter(asset_ids), read_row)?
        .collect()
}

fn load_all(
    connection: &Connection,
    repo_id: &str,
) -> Result<Vec<(String, AssetProgress)>, rusqlite::Error> {
    connection
        .prepare(&format!(
            "SELECT {COLUMNS} FROM asset_progress WHERE repo_id = ?1"
        ))?
        .query_map([repo_id], read_row)?
        .collect()
}

/// 开始了但没看完的，最近打开的在前。回收站里的不算。
pub(super) fn load_unfinished(
    connection: &Connection,
    repo_id: &str,
) -> Result<Vec<(String, AssetProgress)>, rusqlite::Error> {
    connection
        .prepare(&format!(
            r#"
            SELECT {COLUMNS} FROM asset_progress
            WHERE repo_id = ?1 AND status = '{IN_PROGRESS}' AND percent > 0
              AND asset_id IN (SELECT asset_id FROM assets WHERE repo_id = ?1 AND status != 'deleted')
            ORDER BY last_opened_at DESC, asset_id
            "#
        ))?
        .query_map([repo_id], read_row)?
        .collect()
}

/// 把进度叠到读出来的元数据上，只给列表、搜索和筛选看，不写回库。
///
/// 元数据里还留着旧的收听字段的文件，同时按旧名字给出，已有的筛选和智能文件夹继续可用。
pub(super) fn overlay_progress(
    metadata: &mut BTreeMap<String, serde_json::Value>,
    progress: &AssetProgress,
) {
    if LEGACY_KEYS.iter().any(|key| metadata.contains_key(*key)) {
        let status = if progress.status == FINISHED {
            "listened"
        } else {
            "listening"
        };
        metadata.insert("listeningStatus".into(), status.into());
        metadata.insert(
            "listeningProgress".into(),
            serde_json::json!(progress.percent.round()),
        );
        metadata.insert(
            "lastListenedAt".into(),
            progress.last_opened_at.clone().into(),
        );
    }
    metadata.insert("progressStatus".into(), progress.status.clone().into());
    metadata.insert(
        "progressPercent".into(),
        serde_json::json!(progress.percent.round()),
    );
    metadata.insert(
        "lastOpenedAt".into(),
        progress.last_opened_at.clone().into(),
    );
}

/// 给整个资源库读出来的元数据叠上进度。
pub(super) fn overlay_progress_maps(
    connection: &Connection,
    repo_id: &str,
    maps: &mut HashMap<String, BTreeMap<String, serde_json::Value>>,
) -> Result<(), rusqlite::Error> {
    for (asset_id, progress) in load_all(connection, repo_id)? {
        overlay_progress(maps.entry(asset_id).or_default(), &progress);
    }
    Ok(())
}

/// 升级时把元数据里的收听进度搬进新表。元数据里的原值不动。
pub(super) fn migrate_listening_progress(connection: &Connection) -> Result<(), rusqlite::Error> {
    let rows = connection
        .prepare(
            r#"
            SELECT a.asset_id, a.repo_id, a.updated_at, m.key, m.value_json
            FROM metadata m
            JOIN assets a ON a.asset_id = m.asset_id
            WHERE m.key IN (
              'listeningStatus', 'listeningProgress', 'lastListenedAt', 'trackPositionMs', 'trackDurationMs'
            )
            "#,
        )?
        .query_map([], |row| {
            Ok((
                (row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?),
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut by_asset = BTreeMap::<_, BTreeMap<String, serde_json::Value>>::new();
    for (asset, key, json) in rows {
        // 一个坏值不该挡住整次升级，跳过它就好。
        match serde_json::from_str(&json) {
            Ok(value) => {
                by_asset.entry(asset).or_default().insert(key, value);
            }
            Err(error) => crate::app_log!(
                "warn",
                "repository.storage",
                "listeningProgressUnreadable",
                "升级时有一条收听进度读不出来，已跳过。",
                serde_json::json!({ "assetId": asset.0, "key": key, "error": error.to_string() })
            ),
        }
    }
    for ((asset_id, repo_id, updated_at), fields) in by_asset {
        let number = |key: &str| {
            fields
                .get(key)
                .and_then(json_value_to_f64)
                .filter(|value| value.is_finite() && *value > 0.0)
        };
        let status = fields
            .get("listeningStatus")
            .and_then(|value| value.as_str());
        let percent = number("listeningProgress").unwrap_or(0.0).min(100.0);
        // 「想听」「搁置」这类没开始听的状态不是进度，留在元数据里。
        let finished = status == Some("listened");
        if !finished && percent <= 0.0 {
            continue;
        }
        let progress = AssetProgress {
            status: if finished { FINISHED } else { IN_PROGRESS }.to_string(),
            percent: if finished { 100.0 } else { percent },
            position_ms: number("trackPositionMs").map(|value| value as u64),
            duration_ms: number("trackDurationMs").map(|value| value as u64),
            position_label: None,
            last_opened_at: fields
                .get("lastListenedAt")
                .and_then(|value| value.as_str())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or(&updated_at)
                .to_string(),
        };
        save(connection, &repo_id, &asset_id, &progress)?;
    }
    Ok(())
}
