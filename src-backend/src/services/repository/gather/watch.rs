//! 「盯着库外的某个文件夹，有新文件就收进来」的规则。
//!
//! 来源是这台电脑上的路径，所以规则存在本机的登记库里，不跟着资源库走。收进哪个文件夹认编号，改名移动以后照样
//! 管用。收过的按路径、大小、修改时间记住；建规则时已经在那儿的算收过的。
//!
//! - `listen`：后台线程，听系统通知，决定什么时候看哪里；
//! - `worker`：看一遍、等文件写完、收进来；
//! - `scan`：文件夹里哪些要收；
//! - `nesting`：和资源库有没有套在一起；
//! - `take_away`：移走原文件。

use super::*;
use crate::services::local_zone::{day_start, offset_seconds};

mod listen;
mod nesting;
mod scan;
mod take_away;
mod worker;

pub(crate) use listen::start_worker;
pub(in super::super) use nesting::{libraries_changed, watching, Libraries};
#[cfg(test)]
pub(super) use take_away::{settle_left, Whose};
pub(in super::super) use take_away::{take_away, Original};
#[cfg(test)]
pub(super) use worker::Look;
pub(in super::super) use worker::Watching;

use scan::files_in;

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

/// 一个文件上次看到时的样子，和收了没有。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    stamp: Stamp,
    /// 是新收进来的；建规则时已经在那儿的、库里本来就有的不是。
    collected: bool,
    /// 是库里的哪一件。
    asset_id: Option<String>,
    /// 收好了，原文件还没移走。
    leaving: bool,
    /// 收过以后又变，重收了几次。
    rewrites: u32,
    /// 什么时候收的。
    at: String,
}

impl Seen {
    /// 建规则时已经在那儿的。
    fn before(stamp: Stamp) -> Self {
        Self {
            stamp,
            collected: false,
            asset_id: None,
            leaving: false,
            rewrites: 0,
            at: now_rfc3339(),
        }
    }

    /// 收了多久了。时间写坏了、在将来的，当成很久。
    fn age(&self) -> Duration {
        let at = OffsetDateTime::parse(&self.at, &Rfc3339).ok();
        at.and_then(|at| (OffsetDateTime::now_utc() - at).try_into().ok())
            .unwrap_or(Duration::MAX)
    }
}

/// 登记库里的规则和收过的。
struct Ledger(Connection);

/// 资源库在它的位置上。
const IN_PLACE: &str = "repo_id NOT IN (SELECT repo_id FROM displaced_repositories)";

impl Ledger {
    fn open(state: &RepositoryState) -> Result<Self, String> {
        open_registry_connection(&state.registry_path).map(Self)
    }

    fn rules(&self) -> Result<Vec<Rule>, String> {
        rules_where(&self.0, "1")
    }

    /// 现在能用的：资源库的位置上换成了别的资源库时，它的规则留着不用。
    fn rules_in_place(&self) -> Result<Vec<Rule>, String> {
        rules_where(&self.0, IN_PLACE)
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
            let seen = Seen::before(stamp.clone());
            remember(&transaction, &rule.rule_id, path, &seen).map_err(db_error)?;
        }
        if !rule.move_original {
            // 改成留着以后，以前没能移走的也不移了。
            transaction
                .execute(
                    "UPDATE watch_seen SET leaving = 0 WHERE rule_id = ?1 AND leaving = 1",
                    [&rule.rule_id],
                )
                .map_err(db_error)?;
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

    /// 收过的，连同当时的样子。给了 `path` 就只看它。
    fn seen(&self, rule_id: &str, path: Option<&Path>) -> Result<HashMap<PathBuf, Seen>, String> {
        let only = if path.is_some() { " AND path = ?2" } else { "" };
        let wanted = std::iter::once(rule_id.to_string());
        let wanted = wanted.chain(path.map(|path| path.to_string_lossy().into_owned()));
        self.0
            .prepare_cached(&format!(
                "SELECT path, size_bytes, modified_at, collected, asset_id, leaving, rewrites, seen_at
                 FROM watch_seen WHERE rule_id = ?1{only}"
            ))
            .and_then(|mut statement| {
                statement
                    .query_map(rusqlite::params_from_iter(wanted), |row| {
                        let seen = Seen {
                            stamp: (row.get(1)?, row.get(2)?),
                            collected: row.get(3)?,
                            asset_id: row.get(4)?,
                            leaving: row.get(5)?,
                            rewrites: row.get(6)?,
                            at: row.get(7)?,
                        };
                        Ok((PathBuf::from(row.get::<_, String>(0)?), seen))
                    })?
                    .collect()
            })
            .map_err(db_error)
    }

    /// 原文件移走了，或者用不着移了。
    fn left(&self, rule_id: &str, path: &Path) -> Result<(), String> {
        self.0
            .execute(
                "UPDATE watch_seen SET leaving = 0 WHERE rule_id = ?1 AND path = ?2",
                params![rule_id, path.to_string_lossy()],
            )
            .map(|_| ())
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

fn rules_where(connection: &Connection, condition: &str) -> Result<Vec<Rule>, String> {
    let rows = connection
        .prepare(&format!(
            "SELECT rule_id, repo_id, folder_id, source_path, tags_json, move_original, paused
                 FROM watch_rules WHERE {condition} ORDER BY created_at, rule_id"
        ))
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

fn remember(
    connection: &Connection,
    rule_id: &str,
    path: &Path,
    seen: &Seen,
) -> Result<(), rusqlite::Error> {
    connection
        .prepare_cached(
            r#"
            INSERT INTO watch_seen
              (rule_id, path, size_bytes, modified_at, collected, asset_id, leaving, rewrites, seen_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
            ON CONFLICT(rule_id, path) DO UPDATE SET
              size_bytes = excluded.size_bytes, modified_at = excluded.modified_at,
              collected = excluded.collected, asset_id = excluded.asset_id,
              leaving = excluded.leaving, rewrites = excluded.rewrites, seen_at = excluded.seen_at
            "#,
        )?
        .execute(params![
            rule_id,
            path.to_string_lossy(),
            seen.stamp.0,
            seen.stamp.1,
            seen.collected,
            seen.asset_id,
            seen.leaving,
            seen.rewrites,
            seen.at,
        ])
        .map(|_| ())
}

/// 从盯着的文件夹收的一批，跟着进库计划走：断电以后接着放完的，也要记进收过的，不然又收一遍。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(in super::super) struct Notes {
    rule_id: String,
    /// 收好以后还要移走原文件。
    leaving: bool,
    files: Vec<NotedFile>,
}

/// 第几件是哪个文件，收的时候什么样子。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct NotedFile {
    index: usize,
    path: PathBuf,
    stamp: Stamp,
}

impl Notes {
    /// 只留取到了的，没取到的下次还要收。
    pub(super) fn keep(&mut self, taken: &HashSet<usize>) {
        self.files.retain(|file| taken.contains(&file.index));
    }
}

/// 这一批进了库，或者库里本来就有：记进收过的。放好以后又被用户挪走的也算收过。没收成的不记。
pub(super) fn note_collected(
    state: &RepositoryState,
    notes: &Notes,
    response: &GatherResponse,
) -> Result<(), String> {
    let mut ledger = Ledger::open(state)?;
    // 断电以后规则可能已经不要了。
    if !ledger
        .rules()?
        .iter()
        .any(|rule| rule.rule_id == notes.rule_id)
    {
        return Ok(());
    }
    let before = ledger.seen(&notes.rule_id, None)?;
    let failed = |index| response.failed.iter().any(|one| one.index == index);
    let transaction = ledger.0.transaction().map_err(db_error)?;
    for file in notes.files.iter().filter(|file| !failed(file.index)) {
        let known = response
            .duplicates
            .iter()
            .find(|one| one.index == file.index);
        let new = response
            .collected
            .iter()
            .find(|one| one.index == file.index);
        let asset_id = match (known, new) {
            (Some(known), _) => known.asset_id.clone(),
            (None, new) => new.and_then(|new| new.asset_id.clone()),
        };
        let before = before.get(&file.path);
        let seen = Seen {
            stamp: file.stamp.clone(),
            rewrites: before.map_or(0, |seen| seen.rewrites + u32::from(seen.collected)),
            at: now_rfc3339(),
            collected: known.is_none(),
            leaving: notes.leaving && asset_id.is_some(),
            asset_id,
        };
        remember(&transaction, &notes.rule_id, &file.path, &seen).map_err(db_error)?;
    }
    transaction.commit().map_err(db_error)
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
    let libraries = Libraries::load(state)?;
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
            } else if let Some(name) = libraries.nested_with(&rule.source) {
                Some(nested(&name))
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

/// 这个资源库的规则各自加什么标签。
pub(in super::super) fn watch_rule_tags(
    state: &RepositoryState,
    connection: &Connection,
    repo_id: &str,
) -> Result<Vec<(TagWatchRule, Vec<String>)>, String> {
    let rules = Ledger::open(state)?.rules()?.into_iter();
    rules
        .filter(|rule| rule.repo_id == repo_id)
        .map(|rule| {
            let named = TagWatchRule {
                parent_path: folder_of(connection, &rule)?.unwrap_or_default(),
                source_path: rule.source.to_string_lossy().into_owned(),
                rule_id: rule.rule_id,
            };
            Ok((named, rule.tags))
        })
        .collect()
}

/// 一条规则的标签；这台电脑上没有这条规则时是空的。
pub(in super::super) fn tags_of_watch_rule(
    service_root: &Path,
    rule_id: &str,
) -> Result<Option<Vec<String>>, String> {
    Ok(rule_at(service_root, rule_id)?.map(|rule| rule.tags))
}

/// 一条规则盯着哪里。
pub(in super::super) fn watch_rule_source(
    service_root: &Path,
    rule_id: &str,
) -> Result<Option<String>, String> {
    let rule = rule_at(service_root, rule_id)?;
    Ok(rule.map(|rule| rule.source.to_string_lossy().into_owned()))
}

fn rule_at(service_root: &Path, rule_id: &str) -> Result<Option<Rule>, String> {
    let registry = open_registry_connection(&service_root.join(REGISTRY_FILE_NAME))?;
    let rules = rules_where(&registry, "1")?;
    Ok(rules.into_iter().find(|rule| rule.rule_id == rule_id))
}

/// 把一条规则的标签从 `from` 换成 `to`。写的那一刻已经不是 `from` 的不动，别的都不碰。
pub(in super::super) fn set_watch_rule_tags(
    service_root: &Path,
    rule_id: &str,
    from: &[String],
    to: &[String],
) -> Result<(), String> {
    let registry = open_registry_connection(&service_root.join(REGISTRY_FILE_NAME))?;
    let json = |tags: &[String]| serde_json::to_string(tags).map_err(json_error);
    let changed = registry
        .execute(
            "UPDATE watch_rules SET tags_json = ?3 WHERE rule_id = ?1 AND tags_json = ?2",
            params![rule_id, json(from)?, json(to)?],
        )
        .map_err(db_error)?;
    match changed {
        0 => Err("后来又改过，没有动它".to_string()),
        _ => Ok(()),
    }
}

fn nested(library: &str) -> String {
    format!("这个文件夹和资源库「{library}」套在一起，停下不收了")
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
    let rules = ledger.rules_in_place()?;
    let old = match &request.rule_id {
        Some(id) => Some(
            rules
                .iter()
                .find(|rule| rule.rule_id == *id)
                .ok_or("这条规则已经没有了")?,
        ),
        None => None,
    };
    if let Some(name) = Libraries::load(state)?.nested_with(&source) {
        return Err(format!("这个文件夹和资源库「{name}」套在一起，不能盯着它"));
    }
    let others = rules
        .iter()
        .filter(|rule| Some(&rule.rule_id) != request.rule_id.as_ref());
    if others
        .into_iter()
        .any(|rule| rule.source.exists() && overlap(&source, &rule.source))
    {
        return Err("已经有一条规则盯着这个文件夹，或者盯着它里面、外面的".to_string());
    }
    let folder_id = ensure_folder_id(&connection, &repo.library, &parent).map_err(db_error)?;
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
        _ => files_in(&rule.source, &NeverCancelled)?,
    };
    ledger.save(&rule, &already_there)?;
    state.watching.look_again();
    Ok(rule.rule_id)
}

/// 资源库的登记收着一阵又接回来了：它的规则盯着的文件夹，别的启用中的规则也盯着的，它这条先停用，不会收两遍。
pub(in super::super) fn pause_overlapping(
    registry: &Connection,
    repo_id: &str,
) -> Result<(), String> {
    let rules = rules_where(registry, IN_PLACE)?;
    let (back, others) = rules
        .iter()
        .filter(|rule| !rule.paused)
        .partition::<Vec<_>, _>(|rule| rule.repo_id == repo_id);
    for rule in back {
        let Some(other) = others
            .iter()
            .find(|other| overlap(&rule.source, &other.source))
        else {
            continue;
        };
        registry
            .execute(
                "UPDATE watch_rules SET paused = 1 WHERE rule_id = ?1",
                [&rule.rule_id],
            )
            .map_err(db_error)?;
        log(
            "warn",
            "watchPausedOnReturn",
            "接回来的规则盯着的文件夹已经有别的规则在收，先停用。",
            serde_json::json!({
                "ruleId": rule.rule_id,
                "repoId": repo_id,
                "otherRuleId": other.rule_id,
                "source": rule.source.to_string_lossy(),
            }),
        );
    }
    Ok(())
}

/// 两个文件夹是同一个，或者一个在另一个里面。不在了的照写着的比。
fn overlap(one: &Path, other: &Path) -> bool {
    let real = |path: &Path| canonicalize_local_path(path).unwrap_or_else(|_| path.to_path_buf());
    let (one, other) = (real(one), real(other));
    one.starts_with(&other) || other.starts_with(&one)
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
