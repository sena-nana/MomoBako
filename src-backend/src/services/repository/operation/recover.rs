//! 上次断掉的事怎么收拾。
//!
//! 整理计划停在半路要问用户继续还是退回，这里只补记移到一半的那一步。其余的按状态走完：做到一半的做完，
//! 退到一半的退完。收进来的断在一半时，写成了的留下，没写成的划掉。

use super::super::collections::settle_purges;
use super::*;

/// 打开资源库时收拾上次断掉的。别的进程正在动这个库时由它负责，这里不等。整批次序照 `turn` 隔一会儿让出写锁。
pub(in super::super) fn recover_operations(
    state: &RepositoryState,
    repo_id: &str,
    turn: &dyn WriteHold,
) -> Result<(), String> {
    let (repo, mut connection) = open_repository(state, repo_id)?;
    match OperationLock::try_acquire(&state.root, &repo)? {
        Some(lock) => recover(state, &repo, &lock, &mut connection, Some(turn)),
        None => Ok(()),
    }
}

/// 拿着恢复锁调用。绝大多数时候一件也没有，只查一次表。没有 `turn` 的是正要做别的事的，占着写锁一次收完：
/// 它接着就要改库，不能在这里放别人进来。
pub(super) fn recover(
    state: &RepositoryState,
    repo: &RepositoryRecord,
    lock: &OperationLock,
    connection: &mut Connection,
    turn: Option<&dyn WriteHold>,
) -> Result<(), String> {
    if let Err(error) = settle_purges(connection, repo) {
        purge_unsettled(repo, &error);
    }
    let mut unfinished = find_headers(
        connection,
        "repo_id = ?1 AND state IN ('running', 'undoing') ORDER BY sequence",
        &[&repo.library],
    )
    .map_err(db_error)?;
    // 让出写锁、还要接着做的不是断掉的。
    let going_on = lock.lenders();
    unfinished.retain(|header| !going_on.contains(&header.operation_id));
    if unfinished.is_empty() {
        return Ok(());
    }
    let tx = connection.transaction().map_err(db_error)?;
    settle(&tx, &state.root, repo, &going_on)?;
    tx.commit().map_err(db_error)?;
    let pace = turn.map(Pace::new);
    let rests = pace.as_ref().map(|pace| Rests { state, lock, pace });
    for mut header in unfinished {
        if header.kind == OperationKind::Organize {
            continue;
        }
        if let Err(error) = finish_interrupted(state, repo, connection, &mut header, rests) {
            // 收拾不了的不能挡住别的事，留着下次再试。
            log_operation(
                "error",
                "recoverFailed",
                "上次断掉的一件事没能收拾好。",
                &repo.summary.repo_id,
                serde_json::json!({ "operationId": header.operation_id, "error": error }),
            );
        }
    }
    Ok(())
}

fn finish_interrupted(
    state: &RepositoryState,
    repo: &RepositoryRecord,
    connection: &mut Connection,
    header: &mut Header,
    rests: Option<Rests<'_>>,
) -> Result<(), String> {
    let mut items = load_items(connection, &header.operation_id)?;
    let added = items
        .iter()
        .any(|item| item.is_new_entry() && item.state == ItemState::Pending);
    if added {
        // 收进来的素材要先进索引，才记得下编号。
        state.sync_repository(SyncRequest {
            repo_id: repo.summary.repo_id.clone(),
        })?;
    }
    let direction = match header.state {
        OperationState::Undoing => Direction::Back,
        _ => Direction::Forward,
    };
    let site = Site::new(&state.root, repo)?;
    if direction == Direction::Back {
        let tx = connection.transaction().map_err(db_error)?;
        split_changed_folders(&site, &tx, &mut items)?;
        tx.commit().map_err(db_error)?;
    }
    let mut quiet = |_: usize, _: usize| Ok(());
    let mut runner = Runner::new(
        &site,
        connection,
        &mut items,
        false,
        &NeverCancelled,
        &mut quiet,
    )?;
    // 别的事断掉时文件可能正移到一半，收完以前不让别人进来。
    runner.rests = rests.filter(|_| header.kind == OperationKind::Arrange);
    match direction {
        Direction::Forward => runner.forward()?,
        Direction::Back => runner.back()?,
    }
    if direction == Direction::Forward {
        header.note = interruption_note(&items, added).or(header.note.take());
    }
    undo::conclude(connection, header, &mut items, direction, None)?;
    if undo::needs_sync(&site, &items) {
        state.sync_repository(SyncRequest {
            repo_id: repo.summary.repo_id.clone(),
        })?;
    }
    log_operation(
        "warn",
        "recovered",
        "上次断掉的一件事已经收拾好了。",
        &repo.summary.repo_id,
        serde_json::json!({
            "operationId": header.operation_id, "kind": header.kind, "state": header.state,
        }),
    );
    Ok(())
}

/// 断过以后和原来那句话对不上的地方：少做了几项，或者收进来的文件夹可能不全。
fn interruption_note(items: &[Item], added: bool) -> Option<String> {
    let done = counted(items.iter().filter(|item| !item.came_to_nothing()));
    if done < counted(items.iter()) {
        return Some(format!("中途断过，只做成了 {done} 项"));
    }
    let folder = added && items.iter().any(|item| item.what == What::Folder);
    folder.then(|| "收到一半断过，里面可能不全".to_string())
}

/// 清回收站断掉的没能收拾，留着下次再试，不能挡住别的事。
fn purge_unsettled(repo: &RepositoryRecord, error: &str) {
    log_operation(
        "error",
        "purgeUnsettled",
        "上次清回收站断在半路，这次还没能收拾好。",
        &repo.summary.repo_id,
        serde_json::json!({ "error": error }),
    );
}

/// 同步索引以前先把上次断掉的那一步补记上。
///
/// 移了没记的文件，同步会当成「旧的删了、来了个新的」，标签、播放集就跟不过来了。这里只改库，不动资源库里的
/// 文件。拿不到恢复锁，说明有人正在动，那边自己会记。
pub(in super::super) fn settle_interrupted_steps(
    tx: &Transaction<'_>,
    service_root: &Path,
    repo: &RepositoryRecord,
) -> Result<(), String> {
    if !repository_supports_local_root_access(repo) {
        return Ok(());
    }
    if let Err(error) = settle_purges(tx, repo) {
        purge_unsettled(repo, &error);
    }
    if load_unsettled_items(tx, &repo.library)?.is_empty() {
        return Ok(());
    }
    match OperationLock::try_acquire(service_root, repo)? {
        Some(lock) => settle(tx, service_root, repo, &lock.lenders()),
        None => Ok(()),
    }
}

/// 拿着恢复锁补记，`going_on` 是正要接着做的，不动。有一项补不了只记日志，留着下次再补，不能挡住同步和别的事。
fn settle(
    tx: &Transaction<'_>,
    service_root: &Path,
    repo: &RepositoryRecord,
    going_on: &[String],
) -> Result<(), String> {
    let site = Site::new(service_root, repo)?;
    if !site.is_local() {
        return Ok(());
    }
    for item in load_unsettled_items(tx, &repo.library)? {
        if going_on.contains(&item.operation_id) {
            continue;
        }
        let failed = |error: String| {
            log_operation(
                "error",
                "settleFailed",
                "上次断掉的一步没能补记，留着下次再补。",
                &repo.summary.repo_id,
                serde_json::json!({
                    "operationId": item.operation_id, "position": item.position, "error": error,
                }),
            );
        };
        // 素材记录和这一步的状态要么都改，要么都不改。
        tx.execute_batch("SAVEPOINT settle_step")
            .map_err(db_error)?;
        if let Err(error) = settle_step(tx, &site, &item) {
            tx.execute_batch("ROLLBACK TO settle_step")
                .map_err(db_error)?;
            failed(error);
        }
        tx.execute_batch("RELEASE settle_step").map_err(db_error)?;
    }
    Ok(())
}

/// 补记一步：文件已经在终点的，记进资源库；还没移的不动。
fn settle_step(tx: &Transaction<'_>, site: &Site<'_>, item: &Item) -> Result<(), String> {
    let (Some(before), Some(after)) = (item.before.clone(), item.after.clone()) else {
        return Ok(());
    };
    let (from, to, settled) = if item.state == ItemState::Undoing {
        (after, before, ItemState::Undone)
    } else {
        (before, after, ItemState::Done)
    };
    if site.whereabouts(tx, item, &from, &to)? != Whereabouts::Arrived {
        return Ok(());
    }
    site.record(tx, item, &from, &to)?;
    let mut item = item.clone();
    site.note_returned_folder(tx, &mut item, &from, &to)?;
    item.state = settled;
    item.error = None;
    save_item(tx, &item).map_err(db_error)?;
    log_operation(
        "warn",
        "interruptedStepSettled",
        "上次断在移动以后，已补记文件的新位置。",
        site.library().repo_id(),
        serde_json::json!({ "operationId": item.operation_id, "from": from, "to": to }),
    );
    Ok(())
}
