//! 「盯着库外的某个文件夹，有新文件就收进来」的规则。
//!
//! 来源是这台电脑上的路径，所以规则存在本机的登记库里，不跟着资源库走。收进哪个文件夹认编号，改名移动以后照样
//! 管用。收过的按路径、大小、修改时间记住；建规则时已经在那儿的算收过的。
//!
//! 真正盯着、等文件写完、收进来的在 `watch/worker.rs`。

use super::*;
use crate::services::local_zone::{day_start, offset_seconds};

mod worker;
pub(crate) use worker::start_worker;
#[cfg(test)]
pub(super) use worker::take_away;
pub(in super::super) use worker::Watching;

const DAY: i64 = 24 * 60 * 60;

/// 登记库里的一条规则。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Rule {
    rule_id: String,
    repo_id: String,
    /// 收进哪个文件夹，最外层是空的。
    folder_id: String,
    source: PathBuf,
    tags: Vec<String>,
    move_original: bool,
    paused: bool,
}

/// 一个文件现在的样子：大小和修改时间，写法和索引里一样。
type Stamp = (i64, String);

/// 登记库里的规则和收过的。
struct Ledger(Connection);

impl Ledger {
    fn open(state: &RepositoryState) -> Result<Self, String> {
        open_registry_connection(&state.registry_path).map(Self)
    }

    fn rules(&self) -> Result<Vec<Rule>, String> {
        let rows = self
            .0
            .prepare(
                r#"
                SELECT rule_id, repo_id, folder_id, source_path, tags_json, move_original, paused
                FROM watch_rules ORDER BY created_at, rule_id
                "#,
            )
            .and_then(|mut statement| {
                statement
                    .query_map([], |row| {
                        let tags = row.get::<_, String>(4)?;
                        Ok(Rule {
                            rule_id: row.get(0)?,
                            repo_id: row.get(1)?,
                            folder_id: row.get(2)?,
                            source: PathBuf::from(row.get::<_, String>(3)?),
                            tags: serde_json::from_str(&tags).unwrap_or_default(),
                            move_original: row.get(5)?,
                            paused: row.get(6)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()
            });
        rows.map_err(db_error)
    }

    fn save(&mut self, rule: &Rule, already_there: &[(PathBuf, Stamp)]) -> Result<(), String> {
        let tags = serde_json::to_string(&rule.tags).map_err(json_error)?;
        let transaction = self.0.transaction().map_err(db_error)?;
        transaction
            .execute(
                r#"
                INSERT INTO watch_rules
                  (rule_id, repo_id, folder_id, source_path, tags_json, move_original, paused, created_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                ON CONFLICT(rule_id) DO UPDATE SET
                  folder_id = excluded.folder_id, source_path = excluded.source_path,
                  tags_json = excluded.tags_json, move_original = excluded.move_original,
                  paused = excluded.paused
                "#,
                params![
                    rule.rule_id,
                    rule.repo_id,
                    rule.folder_id,
                    rule.source.to_string_lossy(),
                    tags,
                    rule.move_original,
                    rule.paused,
                    now_rfc3339()
                ],
            )
            .map_err(db_error)?;
        for (path, stamp) in already_there {
            remember(&transaction, &rule.rule_id, path, stamp, false).map_err(db_error)?;
        }
        transaction.commit().map_err(db_error)
    }

    fn delete(&mut self, rule_id: &str) -> Result<(), String> {
        let transaction = self.0.transaction().map_err(db_error)?;
        for table in ["watch_seen", "watch_rules"] {
            transaction
                .execute(
                    &format!("DELETE FROM {table} WHERE rule_id = ?1"),
                    [rule_id],
                )
                .map_err(db_error)?;
        }
        transaction.commit().map_err(db_error)
    }

    /// 收过的，连同当时的样子。
    fn seen(&self, rule_id: &str) -> Result<HashMap<PathBuf, Stamp>, String> {
        self.0
            .prepare("SELECT path, size_bytes, modified_at FROM watch_seen WHERE rule_id = ?1")
            .and_then(|mut statement| {
                statement
                    .query_map([rule_id], |row| {
                        let path = PathBuf::from(row.get::<_, String>(0)?);
                        Ok((path, (row.get(1)?, row.get(2)?)))
                    })?
                    .collect()
            })
            .map_err(db_error)
    }

    fn collected_since(&self, rule_id: &str, since: &str) -> Result<usize, String> {
        self.0
            .query_row(
                "SELECT COUNT(*) FROM watch_seen WHERE rule_id = ?1 AND collected = 1 AND seen_at >= ?2",
                [rule_id, since],
                |row| row.get::<_, i64>(0),
            )
            .map(|count| count as usize)
            .map_err(db_error)
    }
}

fn remember(
    connection: &Connection,
    rule_id: &str,
    path: &Path,
    (size, modified): &Stamp,
    collected: bool,
) -> Result<(), rusqlite::Error> {
    connection
        .prepare_cached(
            r#"
            INSERT INTO watch_seen (rule_id, path, size_bytes, modified_at, collected, seen_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(rule_id, path) DO UPDATE SET
              size_bytes = excluded.size_bytes, modified_at = excluded.modified_at,
              collected = excluded.collected, seen_at = excluded.seen_at
            "#,
        )?
        .execute(params![
            rule_id,
            path.to_string_lossy(),
            size,
            modified,
            collected,
            now_rfc3339()
        ])
        .map(|_| ())
}

/// 文件夹里（连同下级）现在有哪些要收的文件。隐藏的、没下载完的、别的软件的临时文件不算，链接也不跟。
fn files_in(folder: &Path) -> Result<Vec<(PathBuf, Stamp)>, String> {
    let mut files = Vec::new();
    let mut folders = vec![fs::read_dir(folder).map_err(io_error)?];
    while let Some(entries) = folders.pop() {
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if is_passing(&entry.file_name().to_string_lossy()) {
                continue;
            }
            if kind.is_dir() {
                match fs::read_dir(entry.path()) {
                    Ok(inner) => folders.push(inner),
                    Err(error) => log(
                        "warn",
                        "watchReadFailed",
                        "盯着的文件夹里有一处读不了。",
                        serde_json::json!({ "error": error.to_string() }),
                    ),
                }
            } else if kind.is_file() {
                // 列出来以后刚好没了的，下次就看不到了。
                if let Ok(stamp) = operation::file_stamp(&entry.path()) {
                    files.push((entry.path(), stamp));
                }
            }
        }
    }
    files.sort();
    Ok(files)
}

fn is_passing(name: &str) -> bool {
    let name = name.to_lowercase();
    name.starts_with('.')
        || name.starts_with("~$")
        || matches!(name.as_str(), "thumbs.db" | "desktop.ini")
        || [
            ".part",
            ".partial",
            ".crdownload",
            ".download",
            ".tmp",
            ".opdownload",
        ]
        .iter()
        .any(|ending| name.ends_with(ending))
        || is_unlisted_name(&name)
}

/// 今天（本机时区）零点，写成和 [`now_rfc3339`] 一样的 UTC。
fn midnight() -> String {
    let now = OffsetDateTime::now_utc().unix_timestamp();
    let today = (now + offset_seconds(now)).div_euclid(DAY);
    OffsetDateTime::from_unix_timestamp(day_start(today))
        .ok()
        .and_then(|start| start.format(&Rfc3339).ok())
        .unwrap_or_else(now_rfc3339)
}

/// 这个资源库的规则。
pub(in super::super) fn list_watch_rules(
    state: &RepositoryState,
    repo_id: &str,
) -> Result<Vec<WatchRule>, String> {
    let ledger = Ledger::open(state)?;
    let today = midnight();
    let (_, connection) = open_repository(state, repo_id)?;
    let rules = ledger.rules()?.into_iter();
    rules
        .filter(|rule| rule.repo_id == repo_id)
        .map(|rule| {
            let parent = folder_of(&connection, &rule)?;
            let status = state.watching.status(&rule.rule_id);
            let problem = if parent.is_none() {
                Some("要收进去的文件夹不在了".to_string())
            } else if !rule.source.is_dir() {
                Some("盯着的文件夹不在了".to_string())
            } else {
                status.problem
            };
            Ok(WatchRule {
                collected_today: ledger.collected_since(&rule.rule_id, &today)?,
                rule_id: rule.rule_id,
                repo_id: rule.repo_id,
                parent_path: parent.unwrap_or_default(),
                source_path: rule.source.to_string_lossy().into_owned(),
                tags: rule.tags,
                move_original: rule.move_original,
                paused: rule.paused,
                problem,
                other_process: status.other_process,
            })
        })
        .collect()
}

/// 规则收进的文件夹现在在哪；不在了时是空的。
fn folder_of(connection: &Connection, rule: &Rule) -> Result<Option<String>, String> {
    if rule.folder_id.is_empty() {
        return Ok(Some(String::new()));
    }
    connection
        .query_row(
            "SELECT path FROM folder_ids WHERE folder_id = ?1 AND missing_since IS NULL",
            [&rule.folder_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_error)
}

/// 新建或改一条规则。换了文件夹的，那里已经有的算收过的。
pub(in super::super) fn save_watch_rule(
    state: &RepositoryState,
    request: WatchRuleRequest,
) -> Result<String, String> {
    let (repo, connection) = open_repository(state, &request.repo_id)?;
    ensure_repository_supports_local_write_access(&repo, "watching a folder")?;
    let parent = normalize_directory_path(&request.parent_path)?;
    if !resolve_repository_relative_path(Path::new(&repo.summary.path), &parent)?.is_dir() {
        return Err(format!("directory not found: {parent}"));
    }
    let source = PathBuf::from(request.source_path.trim());
    if !source.is_absolute() || !source.is_dir() {
        return Err("找不到要盯着的文件夹".to_string());
    }
    let mut ledger = Ledger::open(state)?;
    let rules = ledger.rules()?;
    let old = match &request.rule_id {
        Some(id) => Some(
            rules
                .iter()
                .find(|rule| rule.rule_id == *id)
                .ok_or("这条规则已经没有了")?,
        ),
        None => None,
    };
    let real = canonicalize_local_path(&source)?;
    let overlaps = |other: &Path| {
        canonicalize_local_path(other)
            .is_ok_and(|other| real.starts_with(&other) || other.starts_with(&real))
    };
    for repository in state.list_repositories_without_asset_counts()? {
        if overlaps(Path::new(&repository.path)) {
            return Err(format!(
                "这个文件夹和资源库「{}」套在一起，不能盯着它",
                repository.name
            ));
        }
    }
    let others = rules
        .iter()
        .filter(|rule| Some(&rule.rule_id) != request.rule_id.as_ref());
    if others.into_iter().any(|rule| overlaps(&rule.source)) {
        return Err("已经有一条规则盯着这个文件夹，或者盯着它里面、外面的".to_string());
    }
    let folder_id = ensure_folder_id(&connection, &request.repo_id, &parent).map_err(db_error)?;
    let rule = Rule {
        rule_id: old.map_or_else(
            || safe_prefix(&operation::unique_suffix("watch"), 32).to_string(),
            |rule| rule.rule_id.clone(),
        ),
        repo_id: request.repo_id,
        folder_id: folder_id.unwrap_or_default(),
        tags: metadata_tags_from_tag_groups(Some(&serde_json::json!(request.tags))),
        move_original: request.move_original,
        paused: request.paused,
        source,
    };
    let already_there = match old {
        Some(old) if old.source == rule.source => Vec::new(),
        _ => files_in(&rule.source)?,
    };
    ledger.save(&rule, &already_there)?;
    state.watching.look_again();
    Ok(rule.rule_id)
}

/// 资源库不在这台电脑上登记了，它的规则跟着没了。
pub(in super::super) fn forget_library(
    state: &RepositoryState,
    repo_id: &str,
) -> Result<(), String> {
    let mut ledger = Ledger::open(state)?;
    for rule in ledger.rules()? {
        if rule.repo_id == repo_id {
            ledger.delete(&rule.rule_id)?;
        }
    }
    state.watching.look_again();
    Ok(())
}

/// 不盯了。收进来的留着，盯着的文件夹不动。
pub(in super::super) fn delete_watch_rule(
    state: &RepositoryState,
    rule_id: &str,
) -> Result<(), String> {
    Ledger::open(state)?.delete(rule_id)?;
    state.watching.look_again();
    Ok(())
}
