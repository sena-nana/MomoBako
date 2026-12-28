//! 播放和阅读进度：单独一张表，不进修改历史，也不增加素材版本。
//!
//! 列表、搜索和筛选读元数据时，把进度叠成几个只读字段（[`overlay_progress`]），
//! 这样「没听完的」「最近打开」和别的字段用同一套条件。

use super::*;

const IN_PROGRESS: &str = "inProgress";
const FINISHED: &str = "finished";
/// 进度表出现以前写在元数据里的收听字段。
const LEGACY_KEYS: [&str; 3] = ["listeningStatus", "listeningProgress", "lastListenedAt"];
/// 读元数据时照进度表改写的其他键。
pub(super) const PROGRESS_KEYS: [&str; 4] = [
    "trackPositionMs",
    "progressStatus",
    "progressPercent",
    "lastOpenedAt",
];
/// 跟着播放走的旧状态，写成库里存的 JSON 原文。别的值（「稍后再听」等）是用户自己选的，以前的进度不能盖住它。
const PLAYBACK_STATUS_JSON: [&str; 5] = [
    "null",
    r#""""#,
    r#""listening""#,
    r#""listened""#,
    r#""unlistened""#,
];
/// 用户选了「从头开始」：没有进度，也不再拿元数据里的旧收听字段当进度。只在表里用，不对外给出。
pub(super) const RESTARTED: &str = "restarted";
/// 到这个百分比就算看完，片尾和版权页不用真的放完。
const FINISHED_PERCENT: f64 = 95.0;

/// 进度表里的一行，连同用户自己选的旧状态现在还算不算数。
pub(super) struct StoredProgress {
    progress: AssetProgress,
    /// 用户自己选的状态（「稍后再听」等）比最近一次播放新：显示它，也不进「继续」。
    own_status: bool,
}

impl StoredProgress {
    /// 现在的进度；标过「从头开始」的没有。
    pub(super) fn current(&self) -> Option<&AssetProgress> {
        (self.progress.status != RESTARTED).then_some(&self.progress)
    }
}

/// 旧的收听状态（JSON 原文）是不是用户自己选的。
fn is_own_status(status_json: &str) -> bool {
    !PLAYBACK_STATUS_JSON.contains(&status_json)
}

/// 最近一次播放是不是在选状态之后。时间读不出来时当作不是，保留用户选的状态。
fn played_after(last_opened_at: &str, status_changed_at: &str) -> bool {
    parse_rfc3339_timestamp(last_opened_at)
        .zip(parse_rfc3339_timestamp(status_changed_at))
        .is_some_and(|(played, chosen)| played > chosen)
}

/// 读这个字段时要一起读的键：叠进度要看文件有没有旧收听字段，评论为空时要用备注顶上。
pub(super) fn related_metadata_keys(key: &str) -> &'static [&'static str] {
    match key {
        key if LEGACY_KEYS.contains(&key) => &LEGACY_KEYS,
        "comment" => &["note"],
        _ => &[],
    }
}

/// 这个元数据字段跟着播放和阅读进度变。
pub(super) fn is_progress_key(key: &str) -> bool {
    PROGRESS_KEYS.contains(&key) || LEGACY_KEYS.contains(&key)
}

/// 记下一次播放或阅读的位置。
pub(super) fn record_progress(
    state: &RepositoryState,
    request: ProgressRecordRequest,
) -> Result<AssetProgress, String> {
    if !request.percent.is_finite() {
        return Err("progress percent must be a number".to_string());
    }
    let (repo, connection) = open(state, &request.repo_id)?;
    ensure_asset(&connection, &repo.library, &request.asset_id)?;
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
    save(&connection, &repo.library, &request.asset_id, &progress).map_err(db_error)?;
    Ok(progress)
}

/// 把一批文件标为已完成，或者清掉进度从头开始。
pub(super) fn mark_progress(
    state: &RepositoryState,
    request: ProgressMarkRequest,
) -> Result<(), String> {
    let (repo, mut connection) = open(state, &request.repo_id)?;
    let transaction = connection.transaction().map_err(db_error)?;
    for asset_id in &request.asset_ids {
        ensure_asset(&transaction, &repo.library, asset_id)?;
        match request.action.as_str() {
            "finished" => {
                let stored = load_stored(&transaction, asset_id).map_err(db_error)?;
                // 选了「稍后再听」以后又标为已完成，后做的算数，所以时间也要更新。
                let opened_at = stored
                    .as_ref()
                    .filter(|stored| !stored.own_status && stored.progress.status != RESTARTED)
                    .map(|stored| stored.progress.last_opened_at.clone());
                let previous = stored.map(|stored| stored.progress);
                let progress = AssetProgress {
                    status: FINISHED.to_string(),
                    percent: 100.0,
                    position_ms: previous.as_ref().and_then(|item| item.duration_ms),
                    duration_ms: previous.as_ref().and_then(|item| item.duration_ms),
                    position_label: None,
                    last_opened_at: opened_at.unwrap_or_else(now_rfc3339),
                };
                save(&transaction, &repo.library, asset_id, &progress).map_err(db_error)?;
            }
            "restart" => {
                // 元数据里的旧收听字段要保留一个版本，不能删；留一行「从头开始」，读的时候据此藏起来。
                let progress = AssetProgress {
                    status: RESTARTED.to_string(),
                    percent: 0.0,
                    position_ms: None,
                    duration_ms: None,
                    position_label: None,
                    last_opened_at: now_rfc3339(),
                };
                save(&transaction, &repo.library, asset_id, &progress).map_err(db_error)?;
            }
            other => return Err(format!("unsupported progress action: {other}")),
        }
    }
    transaction.commit().map_err(db_error)
}

fn open(state: &RepositoryState, repo_id: &str) -> Result<(RepositoryRecord, Connection), String> {
    state.ensure_initialized()?;
    let repo = state.load_repository_record(repo_id)?;
    let connection = state.open_repository_connection(&repo)?;
    Ok((repo, connection))
}

fn ensure_asset(
    connection: &Connection,
    repo_id: &LibraryKey,
    asset_id: &str,
) -> Result<(), String> {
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
    repo_id: &LibraryKey,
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

/// 读进度时把旧的收听状态和它的修改时间一起带出来，好判断哪个更新。
const SELECT_PROGRESS: &str = r#"
    SELECT progress.asset_id, progress.status, progress.percent, progress.position_ms,
           progress.duration_ms, progress.position_label, progress.last_opened_at,
           chosen.value_json, chosen.updated_at
    FROM asset_progress progress
    LEFT JOIN metadata chosen
      ON chosen.asset_id = progress.asset_id AND chosen.key = 'listeningStatus'
"#;

fn read_row(row: &rusqlite::Row<'_>) -> Result<(String, StoredProgress), rusqlite::Error> {
    let milliseconds = |value: Option<i64>| value.and_then(|value| u64::try_from(value).ok());
    let progress = AssetProgress {
        status: row.get(1)?,
        percent: row.get(2)?,
        position_ms: milliseconds(row.get(3)?),
        duration_ms: milliseconds(row.get(4)?),
        position_label: row.get(5)?,
        last_opened_at: row.get(6)?,
    };
    let chosen = row
        .get::<_, Option<String>>(7)?
        .zip(row.get::<_, Option<String>>(8)?);
    let own_status = chosen.is_some_and(|(status, changed_at)| {
        is_own_status(&status)
            // 「从头开始」不是播放，盖不住用户选的状态。
            && (progress.status == RESTARTED || !played_after(&progress.last_opened_at, &changed_at))
    });
    Ok((
        row.get(0)?,
        StoredProgress {
            progress,
            own_status,
        },
    ))
}

fn load_stored(
    connection: &Connection,
    asset_id: &str,
) -> Result<Option<StoredProgress>, rusqlite::Error> {
    connection
        .query_row(
            &format!("{SELECT_PROGRESS} WHERE progress.asset_id = ?1"),
            [asset_id],
            read_row,
        )
        .optional()
        .map(|row| row.map(|(_, stored)| stored))
}

/// 一批文件的进度，没打开过和选了「从头开始」的不在里面。
pub(super) fn load_shown_progress(
    connection: &Connection,
    asset_ids: &[String],
) -> Result<HashMap<String, AssetProgress>, rusqlite::Error> {
    Ok(load_progress_for_assets(connection, asset_ids)?
        .into_iter()
        .map(|(asset_id, stored)| (asset_id, stored.progress))
        .collect())
}

/// 一个文件的进度。没打开过和选了「从头开始」的都是 `None`。
pub(super) fn load_progress(
    connection: &Connection,
    asset_id: &str,
) -> Result<Option<AssetProgress>, rusqlite::Error> {
    Ok(load_stored(connection, asset_id)?
        .map(|stored| stored.progress)
        .filter(|progress| progress.status != RESTARTED))
}

/// 这几个文件在进度表里的行，只用来叠进度：里面有「从头开始」的行。没打开过的不在结果里。
pub(super) fn load_progress_for_assets(
    connection: &Connection,
    asset_ids: &[String],
) -> Result<HashMap<String, StoredProgress>, rusqlite::Error> {
    if asset_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let (among, ids) = among("progress.asset_id", Some(asset_ids));
    connection
        .prepare(&format!("{SELECT_PROGRESS} WHERE 1 {among}"))?
        .query_map(rusqlite::params_from_iter(ids), read_row)?
        .collect()
}

/// 整个资源库在进度表里的行，只用来叠进度：里面有「从头开始」的行。
pub(super) fn load_all(
    connection: &Connection,
    repo_id: &LibraryKey,
) -> Result<HashMap<String, StoredProgress>, rusqlite::Error> {
    connection
        .prepare(&format!("{SELECT_PROGRESS} WHERE progress.repo_id = ?1"))?
        .query_map([repo_id], read_row)?
        .collect()
}

/// 开始了但没看完的，最近打开的在前，最多 `limit` 个。
///
/// 回收站里的不算；用户在最近一次播放之后又标成「稍后再听」这类状态的也不算。
/// 有的旧记录只有位置、算不出百分比，照样列出。
pub(super) fn load_unfinished(
    connection: &Connection,
    repo_id: &LibraryKey,
    limit: usize,
) -> Result<Vec<(String, AssetProgress)>, rusqlite::Error> {
    let mut statement = connection.prepare(&format!(
        r#"
        {SELECT_PROGRESS}
        WHERE progress.repo_id = ?1 AND progress.status = '{IN_PROGRESS}'
          AND (progress.percent > 0 OR progress.position_ms > 0)
          AND progress.asset_id IN (SELECT asset_id FROM assets WHERE repo_id = ?1 AND status != 'deleted')
        ORDER BY progress.last_opened_at DESC, progress.asset_id
        "#
    ))?;
    let rows = statement.query_map([repo_id], read_row)?;
    rows.filter(|row| !matches!(row, Ok((_, stored)) if stored.own_status))
        .take(limit)
        .map(|row| row.map(|(asset_id, stored)| (asset_id, stored.progress)))
        .collect()
}

/// 把进度叠到读出来的元数据上，只给列表、搜索和筛选看，不写回库。
///
/// 元数据里还留着旧的收听字段的文件，同时按旧名字给出，已有的筛选和智能文件夹继续可用。用户自己选的状态
/// （「稍后再听」等）和播放比，后发生的算数。选了「从头开始」的，把旧字段里的进度藏起来。
pub(super) fn overlay_progress(
    metadata: &mut BTreeMap<String, serde_json::Value>,
    stored: &StoredProgress,
) {
    let StoredProgress {
        progress,
        own_status,
    } = stored;
    if progress.status == RESTARTED {
        metadata.retain(|key, _| match key.as_str() {
            "listeningStatus" => *own_status,
            "listeningProgress" | "lastListenedAt" | "trackPositionMs" => false,
            _ => true,
        });
        return;
    }
    if metadata.contains_key("trackPositionMs") {
        match progress.position_ms {
            Some(position) => metadata.insert("trackPositionMs".into(), position.into()),
            None => metadata.remove("trackPositionMs"),
        };
    }
    if LEGACY_KEYS.iter().any(|key| metadata.contains_key(*key)) {
        if !own_status {
            let status = if progress.status == FINISHED {
                "listened"
            } else {
                "listening"
            };
            metadata.insert("listeningStatus".into(), status.into());
        }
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

/// 整个资源库在进度表里的行，或者只要 `only` 里那些素材的。
pub(super) fn load_stored_progress(
    connection: &Connection,
    repo_id: &LibraryKey,
    only: Option<&[String]>,
) -> Result<HashMap<String, StoredProgress>, rusqlite::Error> {
    match only {
        Some(ids) => load_progress_for_assets(connection, ids),
        None => load_all(connection, repo_id),
    }
}

/// 给整个资源库（或 `only` 里那些素材）读出来的元数据叠上进度。
pub(super) fn overlay_progress_maps(
    connection: &Connection,
    repo_id: &LibraryKey,
    only: Option<&[String]>,
    maps: &mut HashMap<String, BTreeMap<String, serde_json::Value>>,
) -> Result<(), rusqlite::Error> {
    for (asset_id, progress) in load_stored_progress(connection, repo_id, only)? {
        overlay_progress(maps.entry(asset_id).or_default(), &progress);
    }
    Ok(())
}

/// 给一个素材的元数据叠上进度，没有进度时原样不动。
pub(super) fn overlay_asset_progress(
    connection: &Connection,
    asset_id: &str,
    metadata: &mut BTreeMap<String, serde_json::Value>,
) -> Result<(), rusqlite::Error> {
    let rows = load_progress_for_assets(connection, &[asset_id.to_string()])?;
    if let Some(progress) = rows.get(asset_id) {
        overlay_progress(metadata, progress);
    }
    Ok(())
}

/// 详情里的元数据条目：旧收听字段换成现在的进度，藏起来的去掉。不添新条目，进度另有 `progress` 字段。
pub(super) fn overlay_progress_entries(
    connection: &Connection,
    asset_id: &str,
    entries: &mut Vec<MetadataEntry>,
) -> Result<(), rusqlite::Error> {
    let mut metadata = entries
        .iter()
        .map(|entry| (entry.key.clone(), entry.value.clone()))
        .collect();
    overlay_asset_progress(connection, asset_id, &mut metadata)?;
    entries.retain_mut(|entry| match metadata.remove(&entry.key) {
        Some(value) => {
            entry.value = value;
            true
        }
        None => false,
    });
    Ok(())
}

/// 升级时把元数据里的收听进度搬进新表。元数据里的原值不动。
///
/// 旧数据可能只有位置没有百分比，有总长就现算一个；到 [`FINISHED_PERCENT`] 的按已完成搬。
/// 「稍后再听」这类自己选的状态留在元数据里，只搬位置：旧数据里的播放都算在选状态之前，所以不进「继续」。
pub(super) fn migrate_listening_progress(connection: &Connection) -> Result<(), rusqlite::Error> {
    let rows = connection
        .prepare(
            r#"
            SELECT a.asset_id, a.repo_id, a.updated_at, m.key, m.value_json, m.updated_at
            FROM metadata m
            JOIN assets a ON a.asset_id = m.asset_id
            WHERE m.key IN (
              'listeningStatus', 'listeningProgress', 'lastListenedAt', 'trackPositionMs', 'trackDurationMs'
            )
            "#,
        )?
        .query_map([], |row| {
            Ok((
                (row.get::<_, String>(0)?, row.get::<_, LibraryId>(1)?, row.get::<_, String>(2)?),
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut chosen_at = HashMap::new();
    let mut by_asset = BTreeMap::<_, BTreeMap<String, serde_json::Value>>::new();
    for (asset, key, json, changed_at) in rows {
        if key == "listeningStatus" && is_own_status(&json) {
            chosen_at.insert(asset.0.clone(), changed_at);
        }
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
        let (position, duration) = (number("trackPositionMs"), number("trackDurationMs"));
        let percent = number("listeningProgress")
            .or_else(|| Some(position? / duration? * 100.0))
            .unwrap_or(0.0)
            .min(100.0);
        let finished = status == Some("listened") || percent >= FINISHED_PERCENT;
        if !finished && percent <= 0.0 && position.is_none() {
            continue;
        }
        let last_opened_at = fields
            .get("lastListenedAt")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(&updated_at);
        // 没记收听时间时用的是素材修改时间，可能比选状态还晚，要压回去。
        let last_opened_at = chosen_at
            .get(&asset_id)
            .filter(|changed_at| played_after(last_opened_at, changed_at))
            .map_or(last_opened_at, String::as_str);
        let progress = AssetProgress {
            status: if finished { FINISHED } else { IN_PROGRESS }.to_string(),
            percent: if finished { 100.0 } else { percent },
            position_ms: position.map(|value| value as u64),
            duration_ms: duration.map(|value| value as u64),
            position_label: None,
            last_opened_at: last_opened_at.to_string(),
        };
        save(
            connection,
            &LibraryKey::unregistered(repo_id),
            &asset_id,
            &progress,
        )?;
    }
    Ok(())
}
