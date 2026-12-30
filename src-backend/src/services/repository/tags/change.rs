//! 改名、合并、删除标签的长任务。
//!
//! 先一批一批改素材，每批占一次写锁，两件之间能取消；全改好了才在一个事务里改智能文件夹、标签组、文件夹标签和
//! 动作，让旧名字指向新名字；最后改这台电脑上的监视规则。前后都写进同一件操作，一次撤销全退回去。
//!
//! 取消、断电、有几件没写回来源的，剩下的记在 `tag_changes`，拿它的编号再跑一次只做剩下的。那几行和头一次改动在
//! 同一个事务里写，和最后一次改动一起去掉，断在哪里都接得上：每一步都看现在还写着旧名字的有哪些，不靠做到第几件。

use std::collections::VecDeque;
use std::time::Instant;

use super::names::{known_as, pointing, refuse_busy, unfinished};
use super::query::wanted;
use super::records::{
    action_row, folder_tag_rows, member_id, member_row, put, smart_folder_row, tag_row, tags_row,
    TagRow,
};
use super::step::Renamed;
use super::*;
use crate::services::repository::gather::Locked;
use crate::services::repository::operation::{progress, Item, ItemState, Place, Touched, What};

/// 一批最多几件、最多占着写锁多久，先到为准。
const BATCH: usize = 200;
const SLICE: Duration = Duration::from_millis(150);
/// 两批之间让一让，等着写的才轮得到。
const BREATH: Duration = Duration::from_millis(2);
/// 写进修改历史的来源。
const SOURCE: &str = "tags";
/// 改过的一件途中又被加上旧名字，最多再改几次：有东西一直在写时不会没完没了。
const TRIES: usize = 5;
const UNFINISHED: &str = "还没做完";

/// 跑一次要用的东西。
pub(crate) struct TagChange<'a> {
    pub(crate) state: &'a RepositoryState,
    pub(crate) cancellation: &'a dyn CancellationCheck,
    pub(crate) report: &'a dyn Fn(OperationProgress),
    pub(crate) locked: Locked<'a>,
}

impl TagChange<'_> {
    pub(crate) fn run(&self, request: TagChangeRequest) -> Result<TagChangeResponse, String> {
        let mut job = None;
        loop {
            let mut more = false;
            (self.locked)(&mut || {
                let job = match &mut job {
                    Some(job) => job,
                    None => job.insert(Job::open(self.state, &request)?),
                };
                more = job.step(self.state, self.cancellation)?;
                Ok(())
            })?;
            let Some(job) = &job else {
                return Err("标签的改动没有开始".to_string());
            };
            let total = job.done + job.queue.len();
            (self.report)(progress("tags", "正在改标签", job.done, total));
            if !more {
                return Ok(job.response());
            }
            thread::sleep(BREATH);
        }
    }
}

struct Job {
    repo: RepositoryRecord,
    change_id: String,
    /// 改过东西了，`tag_changes` 里有它。
    stored: bool,
    operation_id: Option<String>,
    from: Vec<String>,
    into: Option<String>,
    /// 并进去的那个本来就有。
    merged: bool,
    renames: Renames,
    sentence: String,
    /// 等着改的素材。
    queue: VecDeque<String>,
    /// 这一次每件试过几次。没改成的不再试，改过的又被加上旧名字就再改。
    tried: HashMap<String, usize>,
    skipped: HashSet<String>,
    /// 做过几件次，报进度用。
    done: usize,
    changed: usize,
    failures: Vec<TagChangeFailure>,
}

impl Job {
    /// 拿着写锁核对请求。给了编号的接着上次的做，名字以那时的为准。
    fn open(state: &RepositoryState, request: &TagChangeRequest) -> Result<Self, String> {
        let (repo, connection) = open_repository(state, &request.repo_id)?;
        let library = &repo.library;
        let known = match &request.change_id {
            Some(change_id) => Some(
                unfinished(&connection, library)?
                    .into_iter()
                    .find(|change| change.change_id == *change_id)
                    .ok_or("这次改动已经做完，或者撤销了")?,
            ),
            None => None,
        };
        let stored = known.is_some();
        let mut merged = false;
        let (change_id, operation_id, from, into) = match known {
            Some(change) => (
                change.change_id,
                Some(change.operation_id),
                change.from,
                change.into,
            ),
            None => {
                let (from, mut into) = wanted(&request.from, request.into.as_deref())?;
                // 只差大小写的也是同一个标签：是合并，照已经有的写法；没说要合并就不动手。
                let key = into.as_deref().map(tag_key);
                let key = key.filter(|key| !from.iter().any(|tag| tag_key(tag) == *key));
                if let Some(key) = key {
                    if let Some(known) = known_as(&connection, library, &key)? {
                        if !request.merge {
                            return Err(format!("已经有标签「{known}」，要并过去得说明是合并"));
                        }
                        into = Some(known);
                        merged = true;
                    }
                }
                let names = from.iter().chain(&into).collect::<Vec<_>>();
                refuse_busy(&connection, library, &names, None)?;
                let id = operation::unique_suffix("tag-change");
                (safe_prefix(&id, 32).to_string(), None, from, into)
            }
        };
        Ok(Self {
            sentence: sentence(&from, into.as_deref(), merged),
            merged,
            renames: Renames::new(&from, into.as_deref()),
            repo,
            change_id,
            stored,
            operation_id,
            from,
            into,
            queue: VecDeque::new(),
            tried: HashMap::new(),
            skipped: HashSet::new(),
            done: 0,
            changed: 0,
            failures: Vec::new(),
        })
    }

    fn response(&self) -> TagChangeResponse {
        TagChangeResponse {
            repo_id: self.repo.summary.repo_id.clone(),
            operation_id: self.operation_id.clone(),
            change_id: self.stored.then(|| self.change_id.clone()),
            changed: self.changed,
            failures: self.failures.clone(),
        }
    }

    /// 拿着写锁做一批，返回还有没有。
    fn step(
        &mut self,
        state: &RepositoryState,
        cancellation: &dyn CancellationCheck,
    ) -> Result<bool, String> {
        let (_, connection) = open_repository(state, &self.repo.summary.repo_id)?;
        if self.stored {
            let known = unfinished(&connection, &self.repo.library)?;
            if !known
                .iter()
                .any(|change| change.change_id == self.change_id)
            {
                return Err("这次改动中途撤销了，剩下的没有再做".to_string());
            }
        }
        if self.queue.is_empty() {
            // 改的时候别处又写进来的也要改，所以做完一遍再找一遍。
            for id in self.waiting(&connection)? {
                if self.skipped.contains(&id) {
                    continue;
                }
                if self.tried.get(&id).is_some_and(|tried| *tried >= TRIES) {
                    let (path, _) = asset_place(&connection, &id)?.unwrap_or_default();
                    let error = "旧名字一直有别处写进来".to_string();
                    self.skipped.insert(id.clone());
                    self.fail(id, path, error);
                    continue;
                }
                self.queue.push_back(id);
            }
        }
        if self.queue.is_empty() {
            self.settle(state, &connection)?;
            return Ok(false);
        }
        let mut operation = self.operation(state)?;
        let done = match repository_supports_local_root_access(&self.repo) {
            true => self.change_batch(&mut operation, cancellation),
            false => self.change_mounted(&mut operation, &connection, cancellation),
        };
        if self.stored {
            self.save_failures(&connection)?;
        }
        let finished = operation.finish(Some(UNFINISHED.to_string()))?;
        self.operation_id = finished.or(self.operation_id.take());
        done.map(|()| true)
    }

    /// 还写着旧名字的素材，回收站里的也算。只改大小写时，已经是新写法的不算。
    fn waiting(&self, connection: &Connection) -> Result<Vec<String>, String> {
        let keys = self.from.iter().map(|tag| tag_key(tag));
        let keys = serde_json::json!(keys.collect::<Vec<_>>()).to_string();
        connection
            .prepare_cached(
                "SELECT DISTINCT t.asset_id FROM tags t JOIN assets a ON a.asset_id = t.asset_id
                 WHERE a.repo_id = ?1 AND t.normalized_tag IN (SELECT value FROM json_each(?2))
                   AND t.tag IS NOT ?3
                 ORDER BY t.asset_id",
            )
            .and_then(|mut statement| {
                statement
                    .query_map(params![self.repo.library, keys, self.into], |row| {
                        row.get(0)
                    })?
                    .collect()
            })
            .map_err(db_error)
    }

    /// 接着写原来那件操作；还没有的开一件新的。
    fn operation<'s>(&self, state: &'s RepositoryState) -> Result<Operation<'s>, String> {
        let repo_id = &self.repo.summary.repo_id;
        if let Some(operation_id) = &self.operation_id {
            if let Some(operation) = Operation::reopen(state, repo_id, operation_id)? {
                return Ok(operation);
            }
        }
        let sentence = self.sentence.clone();
        let describe = move |_| sentence.clone();
        let origin = state.desktop_origin();
        let renamed = Renamed {
            from: self.from.clone(),
            into: self.into.clone(),
            merged: self.merged,
        };
        let renamed = serde_json::to_string(&renamed).map_err(json_error)?;
        let operation = Operation::begin(state, repo_id, origin, OperationKind::Tag, describe)?;
        Ok(operation.with_detail(&renamed))
    }

    /// 试过了一件。没有变的（别处已经改好，或者只有索引里写着）和没改成的不再试。
    fn tried(&mut self, id: String, changed: bool) {
        self.done += 1;
        self.changed += usize::from(changed);
        if changed {
            *self.tried.entry(id).or_default() += 1;
        } else {
            self.skipped.insert(id);
        }
    }

    /// 本地的一批在一个事务里改。
    fn change_batch(
        &mut self,
        operation: &mut Operation<'_>,
        cancellation: &dyn CancellationCheck,
    ) -> Result<(), String> {
        let started = Instant::now();
        let ids = self.queue.iter().take(BATCH).cloned().collect::<Vec<_>>();
        let operation_id = operation.id().to_string();
        let (tried, changed) = operation.change_many(&ids, |tx| {
            let mut tried = Vec::new();
            for id in &ids {
                if !tried.is_empty() && (cancellation.is_cancelled() || started.elapsed() > SLICE) {
                    break;
                }
                tried.push(self.rename(tx, id)?);
            }
            let changed = tried.contains(&true);
            if changed {
                self.note(tx, &operation_id)?;
            }
            Ok((tried, changed))
        })?;
        self.stored |= changed;
        for (id, changed) in ids.into_iter().zip(tried) {
            self.queue.pop_front();
            self.tried(id, changed);
        }
        Ok(())
    }

    /// 挂载的一件件来，每件先写回来源，写回去了这边才算改成。
    fn change_mounted(
        &mut self,
        operation: &mut Operation<'_>,
        connection: &Connection,
        cancellation: &dyn CancellationCheck,
    ) -> Result<(), String> {
        let started = Instant::now();
        let mut done = 0;
        while let Some(id) = self.queue.front().cloned() {
            if done > 0 && (cancellation.is_cancelled() || started.elapsed() > SLICE) {
                break;
            }
            done += 1;
            let asset = asset_place(connection, &id)?;
            let changed = self.change_one(operation, connection, &id, &asset);
            let changed = match changed {
                Ok(changed) => changed,
                Err(error) => {
                    let path = asset.map(|(path, _)| path).unwrap_or_default();
                    self.fail(id.clone(), path, error);
                    false
                }
            };
            self.queue.pop_front();
            self.tried(id, changed);
        }
        Ok(())
    }

    /// 改挂载的资源库里的一件，返回改没改。
    fn change_one(
        &mut self,
        operation: &mut Operation<'_>,
        connection: &Connection,
        id: &str,
        asset: &Option<(String, bool)>,
    ) -> Result<bool, String> {
        let metadata = load_metadata_map(connection, id).map_err(db_error)?;
        let mut before = metadata_tags_from_tag_groups(metadata.get("tagGroups"));
        if self.renames.tags(&before).is_none() {
            // 以前的版本只写进索引。
            before = load_tags(connection, id).map_err(db_error)?;
        }
        // 同一件在几个文件夹里，刚才跟着别处那份改过了。
        let Some(after) = self.renames.tags(&before) else {
            return Ok(false);
        };
        let operation_id = operation.id().to_string();
        let note = |tx: &Transaction<'_>| self.note(tx, &operation_id);
        let result = match asset {
            // 来源里已经没有了，只剩这边的记录。
            Some((_, true)) => operation.change_many(&[id.to_string()], |tx| {
                let changed = self.rename(tx, id)?;
                if changed {
                    note(tx)?;
                }
                Ok(changed)
            }),
            _ => operation.change_tags_in_source(id, SOURCE, (&before, &after), note, |tx| {
                self.rename(tx, id)
            }),
        };
        if !self.stored && !matches!(result, Ok(true)) {
            // 只登记过、没有改成，不算开始了。
            self.forget(connection)?;
        }
        self.stored |= matches!(result, Ok(true));
        result
    }

    /// 换掉一件素材上的旧名字，返回改没改。
    fn rename(&self, tx: &Transaction<'_>, asset_id: &str) -> Result<bool, String> {
        let library = &self.repo.library;
        revision::patch_in_transaction(tx, library, asset_id, SOURCE, None, |current, _| {
            let tags = current.get("tagGroups");
            let next = tags.and_then(|tags| self.renames.value(tags));
            next.map(|tags| ("tagGroups".to_string(), tags))
                .into_iter()
                .collect()
        })
        .map(|revision| revision.is_some())
    }

    /// 记下这次改动还没做完，和头一次真的改了什么在同一个事务里。
    fn note(&self, tx: &Transaction<'_>, operation_id: &str) -> Result<(), String> {
        if !self.stored {
            let names = self.from.iter().chain(&self.into).collect::<Vec<_>>();
            refuse_busy(tx, &self.repo.library, &names, Some(&self.change_id))?;
        }
        tx.prepare_cached(
            "INSERT INTO tag_changes (change_id, repo_id, operation_id, from_json, into_name, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(change_id) DO UPDATE SET
               operation_id = excluded.operation_id, updated_at = excluded.updated_at",
        )
        .and_then(|mut statement| {
            statement.execute(params![
                self.change_id,
                self.repo.library,
                operation_id,
                serde_json::json!(self.from).to_string(),
                self.into,
                now_rfc3339()
            ])
        })
        .map(|_| ())
        .map_err(db_error)
    }

    fn save_failures(&self, connection: &Connection) -> Result<(), String> {
        connection
            .execute(
                "UPDATE tag_changes SET failures_json = ?2, updated_at = ?3 WHERE change_id = ?1",
                params![
                    self.change_id,
                    serde_json::to_string(&self.failures).map_err(json_error)?,
                    now_rfc3339()
                ],
            )
            .map(|_| ())
            .map_err(db_error)
    }

    fn forget(&self, connection: &Connection) -> Result<(), String> {
        connection
            .execute(
                "DELETE FROM tag_changes WHERE change_id = ?1",
                [&self.change_id],
            )
            .map(|_| ())
            .map_err(db_error)
    }

    fn fail(&mut self, asset_id: String, path: String, error: String) {
        crate::app_log!(
            "warn",
            "repository.tags",
            "changeFailed",
            "标签有一处没改成，留着可以再试。",
            serde_json::json!({
                "repoId": self.repo.summary.repo_id, "changeId": self.change_id,
                "assetId": asset_id, "path": path, "error": error,
            })
        );
        self.failures.push(TagChangeFailure {
            asset_id,
            path,
            error,
        });
    }

    /// 素材都试过了。有没改成的就停在这里等再试，全成了才改素材以外的。
    fn settle(&mut self, state: &RepositoryState, connection: &Connection) -> Result<(), String> {
        if !self.failures.is_empty() {
            return match self.stored {
                true => self.save_failures(connection),
                false => Ok(()),
            };
        }
        let repo_id = &self.repo.summary.repo_id;
        let mut rules = Vec::new();
        for (rule, tags) in gather::watch_rule_tags(state, connection, repo_id)? {
            if let Some(next) = self.renames.tags(&tags) {
                rules.push((rule, tags, next));
            }
        }
        let mut operation = self.operation(state)?;
        let operation_id = operation.id().to_string();
        let rewritten = operation.change_records_in_source(
            |tx| self.note(tx, &operation_id),
            |tx, touched| {
                self.rewrite(tx, touched)?;
                match rules.is_empty() {
                    true => self.forget(tx),
                    false => self.note(tx, &operation_id),
                }
            },
        );
        match rewritten {
            Ok(()) => self.stored = !rules.is_empty(),
            // 整个事务退回了，素材已经改好，下次只做这一步。
            Err(error) => {
                if !self.stored {
                    self.forget(connection)?;
                }
                self.fail(String::new(), String::new(), error);
            }
        }
        if self.failures.is_empty() && !rules.is_empty() {
            self.change_rules(&mut operation, rules)?;
        }
        if self.stored {
            self.save_failures(connection)?;
        }
        let note = self.stored.then(|| UNFINISHED.to_string());
        let finished = operation.finish(note)?;
        self.operation_id = finished.or(self.operation_id.take());
        Ok(())
    }

    /// 监视规则在本机的登记库里，和前面的提交不到一起，所以一条条登记着改。
    fn change_rules(
        &mut self,
        operation: &mut Operation<'_>,
        rules: Vec<(TagWatchRule, Vec<String>, Vec<String>)>,
    ) -> Result<(), String> {
        let place = |tags: &[String]| {
            Some(Place::Record {
                value: Some(tags_row(tags)),
            })
        };
        let steps = rules.iter().map(|(rule, tags, next)| {
            let target = format!("{}/{}", WATCH_TAGS.name, rule.rule_id);
            Item::new(What::Record, target, place(tags), place(next))
        });
        let done = operation.perform(steps.collect(), &NeverCancelled, &mut |_, _| Ok(()))?;
        let failed = done.iter().zip(&rules).filter_map(|(item, (rule, ..))| {
            let failed = item.state == ItemState::Failed;
            failed.then(|| (rule.source_path.clone(), item.error.clone()))
        });
        for (path, error) in failed.collect::<Vec<_>>() {
            self.fail(String::new(), path, error.unwrap_or_default());
        }
        if self.failures.is_empty() {
            self.forget(operation.connection())?;
            self.stored = false;
        }
        Ok(())
    }

    /// 素材以外写着旧名字的地方。指向最后登记，撤销时它最先退。
    fn rewrite(&self, tx: &Transaction<'_>, touched: &mut Touched<'_>) -> Result<(), String> {
        let library = &self.repo.library;
        for mut folder in load_smart_folders(tx, library).map_err(db_error)? {
            if self.renames.condition(&mut folder.query.condition) {
                let row = smart_folder_row(&folder)?;
                put(
                    tx,
                    touched,
                    &SMART_FOLDER,
                    &folder.smart_folder_id,
                    Some(row),
                )?;
            }
        }
        for (folder_id, tags) in folder_tag_rows(tx, library)? {
            if let Some(next) = self.renames.tags(&tags) {
                let row = (!next.is_empty()).then(|| tags_row(&next));
                put(tx, touched, &FOLDER_TAGS, &folder_id, row)?;
            }
        }
        for mut action in load_repository_actions(tx, library).map_err(db_error)? {
            if self.renames.action(&mut action) {
                let row = action_row(&action);
                put(tx, touched, &ACTION, &action.action_id, Some(row))?;
            }
        }
        self.rewrite_groups(tx, touched)?;
        self.rewrite_names(tx, touched)
    }

    fn rewrite_groups(
        &self,
        tx: &Transaction<'_>,
        touched: &mut Touched<'_>,
    ) -> Result<(), String> {
        let before = load_repository_tag_groups(tx, &self.repo.library).map_err(db_error)?;
        let mut after = before.clone();
        self.renames.groups(&mut after);
        for (before, after) in before.iter().zip(&after) {
            let id = |tag: &str| member_id(&before.tag_group_id, &tag_key(tag));
            for tag in after.tags.iter().filter(|tag| !before.tags.contains(tag)) {
                // 站到头一个改成它的旧名字的位置。
                let mut olds = before.tags.iter();
                let old = olds.find(|old| {
                    let new = self.renames.points_at(old);
                    new.is_some_and(|new| tag_key(&new) == tag_key(tag))
                });
                let old = old.map_or(tag.as_str(), String::as_str);
                let row = (TAG_GROUP_MEMBER.read)(touched.site(), tx, &id(old))?;
                let order = row.as_ref().and_then(|row| row.get("sortOrder"));
                let order = order.and_then(serde_json::Value::as_i64).unwrap_or(0);
                let row = member_row(tag, order);
                put(tx, touched, &TAG_GROUP_MEMBER, &id(tag), Some(row))?;
            }
            for tag in &before.tags {
                if !after.tags.iter().any(|kept| tag_key(kept) == tag_key(tag)) {
                    put(tx, touched, &TAG_GROUP_MEMBER, &id(tag), None)?;
                }
            }
        }
        Ok(())
    }

    /// 旧名字指向新名字，指着旧名字的一起改指过去，新名字自己不再指向别处。
    /// 新名字没有颜色时接着用旧名字的。删掉的不留指向。
    fn rewrite_names(&self, tx: &Transaction<'_>, touched: &mut Touched<'_>) -> Result<(), String> {
        let library = &self.repo.library;
        let olds = self.from.iter().map(|tag| (tag_key(tag), tag));
        let olds = olds.collect::<Vec<_>>();
        let is_old = |key: &str| olds.iter().any(|(old, _)| old == key);
        let into_key = self.into.as_deref().map(tag_key);
        for (key, target) in pointing(tx, library).map_err(db_error)? {
            if !is_old(&tag_key(&target)) || is_old(&key) || into_key.as_ref() == Some(&key) {
                continue;
            }
            let row = tag_row(tx, library, &key)?.unwrap_or_default();
            let row = TagRow {
                merged_into: self.into.clone(),
                ..row
            };
            put(tx, touched, &TAG_INFO, &key, row.into_row())?;
        }
        let mut color = None;
        let mut rows = Vec::new();
        for (key, name) in &olds {
            let known = tag_row(tx, library, key)?.unwrap_or_default();
            if into_key.as_ref() == Some(key) {
                continue;
            }
            color = color.or(known.color);
            let row = TagRow {
                name: name.to_string(),
                color: None,
                merged_into: self.into.clone(),
            };
            rows.push((key, row));
        }
        if let (Some(into), Some(key)) = (&self.into, &into_key) {
            let known = tag_row(tx, library, key)?.unwrap_or_default();
            let row = TagRow {
                name: into.clone(),
                color: known.color.or(color),
                merged_into: None,
            };
            put(tx, touched, &TAG_INFO, key, row.into_row())?;
        }
        for (key, row) in rows {
            put(tx, touched, &TAG_INFO, key, row.into_row())?;
        }
        Ok(())
    }
}

/// 素材在哪，来源里还有没有它（`true` 是已经没有了）。
fn asset_place(connection: &Connection, id: &str) -> Result<Option<(String, bool)>, String> {
    connection
        .prepare_cached("SELECT path, missing_since IS NOT NULL FROM assets WHERE asset_id = ?1")
        .and_then(|mut statement| {
            statement
                .query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))
                .optional()
        })
        .map_err(db_error)
}

/// 「最近做过的事」里的一句。`merged` 是新名字本来就有。
fn sentence(from: &[String], into: Option<&str>, merged: bool) -> String {
    let names = from.iter().map(|tag| format!("「{tag}」"));
    let names = names.collect::<String>();
    match into {
        None => format!("删掉了标签{names}"),
        Some(into) if merged || from.len() > 1 => format!("把标签{names}并进「{into}」"),
        Some(into) => format!("把标签{names}改名叫「{into}」"),
    }
}
