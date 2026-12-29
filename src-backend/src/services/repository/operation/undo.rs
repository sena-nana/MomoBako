//! 撤销和重做。
//!
//! Ctrl+Z 只管用户自己在这个窗口里做的：从最近一件往回，撤过的跳过。每撤一件记下撤销的次序，Ctrl+Y 从最晚撤的
//! 开始重做；中间做了新的事，没重做的就作废（[`store::insert_header`]）。列表里可以撤任何一件，只退当时动过、
//! 后来没再变的，其余逐件说明。

use super::*;

/// 还能用 Ctrl+Z 撤的：没撤过、没有全撤完。停在半路的整理计划也算，撤它就是退回。
const UNDOABLE: &str = "repo_id = ?1 AND actor = 'ui' AND session_id = ?2
     AND undone_sequence IS NULL AND (state = 'done' OR (kind = 'organize' AND state != 'undone'))
     ORDER BY sequence DESC LIMIT 1";
/// 能用 Ctrl+Y 重做的。
const REDOABLE: &str = "repo_id = ?1 AND actor = 'ui' AND session_id = ?2
     AND undone_sequence > 0 ORDER BY undone_sequence DESC LIMIT 1";

/// 有一件事做到一半让出了写锁，这时候不能撤：不知道该撤到哪。
const BUSY: &str = "还有一件事没做完，等它做完再撤销或重做";

pub(super) fn next_in_line(
    connection: &Connection,
    repo_id: &LibraryKey,
    session_id: &str,
    action: OperationAction,
) -> Result<Option<Header>, rusqlite::Error> {
    let condition = match action {
        OperationAction::Undo => UNDOABLE,
        OperationAction::Redo => REDOABLE,
    };
    Ok(find_headers(connection, condition, &[&repo_id, &session_id])?.pop())
}

/// 这个窗口的上一件能撤的、能重做的，动的是不是这个素材。
pub(in super::super) fn load_asset_availability(
    connection: &Connection,
    repo_id: &LibraryKey,
    session_id: &str,
    asset_id: &str,
) -> Result<(bool, bool), rusqlite::Error> {
    let touches = |action| -> Result<bool, rusqlite::Error> {
        let Some(header) = next_in_line(connection, repo_id, session_id, action)? else {
            return Ok(false);
        };
        connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM operation_items WHERE operation_id = ?1 AND target = ?2)",
            params![header.operation_id, asset_id],
            |row| row.get(0),
        )
    };
    Ok((
        touches(OperationAction::Undo)?,
        touches(OperationAction::Redo)?,
    ))
}

/// 撤销或重做一件事。没有可撤、可重做的时交回空的结果。拿着写锁调用，几千项的中间用 `turn` 让一让。
pub(in super::super) fn apply_operation(
    state: &RepositoryState,
    request: OperationRequest,
    turn: &dyn WriteHold,
    cancellation: &dyn CancellationCheck,
    emit: &mut dyn FnMut(OperationProgress) -> Result<(), String>,
) -> Result<OperationOutcome, String> {
    let (repo, mut connection) = open_repository(state, &request.repo_id)?;
    let lock = OperationLock::acquire(state, &repo)?;
    recover::recover(state, &repo, &lock, &mut connection, Some(turn))?;
    if !lock.lenders().is_empty() {
        return Err(BUSY.to_string());
    }
    let mut outcome = OperationOutcome {
        repo_id: request.repo_id.clone(),
        operation: None,
        changed: 0,
        moved: Vec::new(),
        asset_ids: Vec::new(),
        files_changed: false,
        record_kinds: Vec::new(),
        failures: Vec::new(),
    };
    let header = match &request.operation_id {
        Some(operation_id) => Some(load_header(&connection, &repo.library, operation_id)?),
        None => next_in_line(
            &connection,
            &repo.library,
            &state.session_id,
            request.action,
        )
        .map_err(db_error)?,
    };
    let Some(mut header) = header else {
        return Ok(outcome);
    };
    let mut items = load_items(&connection, &header.operation_id)?;
    let direction = match request.action {
        OperationAction::Undo if header.state == OperationState::Undone => {
            return Err("这件事已经撤销过了".to_string())
        }
        OperationAction::Undo => Direction::Back,
        OperationAction::Redo if !items.iter().any(|item| item.state == ItemState::Undone) => {
            return Err("这件事没有可以重做的".to_string())
        }
        OperationAction::Redo => Direction::Forward,
    };
    let (phase, label) = match request.action {
        OperationAction::Undo => ("undo", "正在撤销"),
        OperationAction::Redo => ("redo", "正在重做"),
    };
    let before = items.iter().map(|item| item.state).collect::<Vec<_>>();
    let pace = Pace::new(turn);
    let rests = Rests {
        state,
        lock: &lock,
        pace: &pace,
    };
    let Walked { done, changed } = run_stored(
        state,
        &repo,
        &mut connection,
        &mut header,
        &mut items,
        direction,
        Some(rests),
        cancellation,
        &mut |done, total| emit(progress(phase, label, done, total)),
    )?;
    drop(lock);
    if changed {
        // 已经记好了，扫描时不用占着写锁。
        let locked = |work: &mut dyn FnMut() -> Result<(), String>| turn.hold(work);
        let mut synced = Ok(());
        turn.outside(&mut || {
            let request = SyncRequest {
                repo_id: request.repo_id.clone(),
            };
            let result = state.sync_repository_in_steps(request, &locked, &NeverCancelled);
            synced = result.map(|_| ());
        })?;
        synced?;
    }
    done?;

    let landed = landed(direction);
    let changed = items
        .iter()
        .enumerate()
        .filter(|(index, now)| now.state == landed && before.get(*index) != Some(&landed))
        .map(|(_, now)| now)
        .collect::<Vec<_>>();
    outcome.changed = counted(changed.iter().copied());
    outcome.files_changed = changed
        .iter()
        .any(|item| !matches!(item.what, What::Metadata | What::Record));
    outcome.record_kinds = changed
        .iter()
        .filter(|item| item.what == What::Record)
        .map(|item| records::split_target(&item.target).0.to_string())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    outcome.asset_ids = changed
        .iter()
        .filter(|item| item.what == What::Metadata)
        .map(|item| item.target.clone())
        .collect();
    outcome.moved = journeys(&items)
        .iter()
        .filter_map(|journey| journey.moved(direction))
        .collect();
    let site = Site::new(&state.root, &repo)?;
    outcome.failures = items
        .iter()
        // 当初就没做成的不算，只说这一次没走成的。
        .filter(|item| match direction {
            Direction::Back => matches!(item.state, ItemState::Done | ItemState::Undoing),
            Direction::Forward => item.state == ItemState::Undone,
        })
        .filter_map(|item| {
            Some(OperationFailure {
                path: summary::shown(&site, &connection, item).ok()?.into_text(),
                error: item.error.clone()?,
            })
        })
        .collect();
    log_operation(
        if outcome.failures.is_empty() {
            "info"
        } else {
            "warn"
        },
        phase,
        "撤销或重做了一件事。",
        &request.repo_id,
        serde_json::json!({
            "operationId": header.operation_id, "changed": outcome.changed,
            "failures": outcome.failures,
        }),
    );
    outcome.operation = Some(summary::summarize(state, &site, &connection, &header)?);
    Ok(outcome)
}

/// 一次进度。
pub(in super::super) fn progress(
    phase: &str,
    label: &str,
    done: usize,
    total: usize,
) -> OperationProgress {
    OperationProgress {
        phase: phase.to_string(),
        label: label.to_string(),
        current: done,
        total,
        percent: done as f32 * 100.0 / total.max(1) as f32,
    }
}

/// 继续（`back` 为假）或退回一件停在半路的事，方向由 `back` 按现在的状态定。整理计划用。
pub(in super::super) fn carry_on(
    state: &RepositoryState,
    repo_id: &str,
    operation_id: &str,
    back: impl FnOnce(&Header) -> Result<bool, String>,
    cancellation: &dyn CancellationCheck,
    emit: run::Emit<'_>,
) -> Result<(Header, Vec<Item>, Direction), String> {
    let (repo, mut connection) = open_repository(state, repo_id)?;
    let lock = OperationLock::acquire(state, &repo)?;
    recover::recover(state, &repo, &lock, &mut connection, None)?;
    let mut header = load_header(&connection, &repo.library, operation_id)?;
    let direction = match back(&header)? {
        true => Direction::Back,
        false => Direction::Forward,
    };
    let mut items = load_items(&connection, operation_id)?;
    let Walked { done, changed } = run_stored(
        state,
        &repo,
        &mut connection,
        &mut header,
        &mut items,
        direction,
        None,
        cancellation,
        emit,
    )?;
    if changed {
        state.sync_repository(SyncRequest {
            repo_id: repo_id.to_string(),
        })?;
    }
    done?;
    Ok((header, items, direction))
}

/// 走完一遍的结果。
struct Walked {
    /// 半路停下的原因，记录照样收好了。
    done: Result<(), String>,
    /// 索引要不要重新扫一遍，由调用方扫。
    changed: bool,
}

/// 走一遍、记下结果。
fn run_stored(
    state: &RepositoryState,
    repo: &RepositoryRecord,
    connection: &mut Connection,
    header: &mut Header,
    items: &mut Vec<Item>,
    direction: Direction,
    rests: Option<Rests<'_>>,
    cancellation: &dyn CancellationCheck,
    emit: run::Emit<'_>,
) -> Result<Walked, String> {
    let site = Site::new(&state.root, repo)?;
    let order = header.undone_sequence;
    let newest = newest_sequence(connection)?;
    let done = replay(
        &site,
        connection,
        header,
        items,
        direction,
        rests,
        cancellation,
        emit,
    );
    // 整理计划停在半路要问用户，状态原样留着；别的停在哪算哪，没退的以后还能在列表里撤。
    // 没轮到的不用同步，收尾会把它们改成撤着的，先看。
    let changed = needs_sync(&site, items);
    if done.is_ok() || header.kind != OperationKind::Organize {
        conclude(connection, header, items, direction, order)?;
        let redoable = header.undone_sequence.is_some_and(|order| order > 0);
        if redoable && did_more_since(connection, state, repo, newest)? {
            header.undone_sequence = Some(0);
            save_header(connection, header)?;
        }
    }
    Ok(Walked { done, changed })
}

/// 让出写锁的时候，用户在这个窗口里又做了新的事：撤着的就不能再重做了。
fn did_more_since(
    connection: &Connection,
    state: &RepositoryState,
    repo: &RepositoryRecord,
    newest: i64,
) -> Result<bool, String> {
    connection
        .query_row(
            "SELECT EXISTS (
               SELECT 1 FROM operations
               WHERE repo_id = ?1 AND actor = 'ui' AND session_id = ?2 AND sequence > ?3
             )",
            params![repo.library, state.session_id, newest],
            |row| row.get(0),
        )
        .map_err(db_error)
}

/// 把存着的一件事往前或往回走一遍。先记「正在做」，断了下次才知道该往哪边走。
fn replay(
    site: &Site<'_>,
    connection: &mut Connection,
    header: &mut Header,
    items: &mut Vec<Item>,
    direction: Direction,
    rests: Option<Rests<'_>>,
    cancellation: &dyn CancellationCheck,
    emit: run::Emit<'_>,
) -> Result<(), String> {
    let redo =
        items.iter().any(|item| item.state == ItemState::Undone) && direction == Direction::Forward;
    header.state = match direction {
        Direction::Forward => OperationState::Running,
        Direction::Back => OperationState::Undoing,
    };
    if redo {
        // 开始重做就不再排在「能重做的」里：半路停下以后 Ctrl+Z 退的是它，Ctrl+Y 接着做别的。
        header.undone_sequence = None;
    }
    let tx = connection.transaction().map_err(db_error)?;
    for item in items.iter_mut() {
        let again = redo && item.state == ItemState::Undone;
        if again || (item.error.is_some() && item.state != ItemState::Failed) {
            item.error = None;
            if again {
                item.state = ItemState::Pending;
            }
            save_item(&tx, item).map_err(db_error)?;
        }
    }
    if direction == Direction::Back {
        split_changed_folders(site, &tx, items)?;
    }
    save_header(&tx, header)?;
    tx.commit().map_err(db_error)?;
    let mut runner = Runner::new(site, connection, items, redo, cancellation, emit)?;
    runner.rests = rests;
    match direction {
        Direction::Forward => runner.forward(),
        Direction::Back => runner.back(),
    }
}

/// 朝这个方向走完的一项停在什么状态。
fn landed(direction: Direction) -> ItemState {
    match direction {
        Direction::Forward => ItemState::Done,
        Direction::Back => ItemState::Undone,
    }
}

/// 走完以后这件事算什么状态，在撤销、重做的次序里排在哪。`order` 是重做以前排在哪：一项也没重做成时排回去，
/// 等挡着的让开还能再重做；都彻底没了的不排。
pub(super) fn conclude(
    connection: &Connection,
    header: &mut Header,
    items: &mut [Item],
    direction: Direction,
    order: Option<i64>,
) -> Result<(), String> {
    // 重做取消时没轮到的还是撤着的。
    if direction == Direction::Forward {
        let waiting = items.iter_mut();
        for item in waiting.filter(|item| item.state == ItemState::Pending) {
            item.state = ItemState::Undone;
            save_item(connection, item).map_err(db_error)?;
        }
    }
    if items.iter().any(Item::is_stuck) {
        // 有一步移了却没能记下，照磁盘补记以前不算完，下次打开时接着收。
        return save_header(connection, header);
    }
    let own_folders = !items.iter().any(Item::is_entry);
    // 路上顺手建的文件夹里还有别的东西，留着不影响这件事算撤完了。
    let left = items.iter().any(|item| {
        matches!(item.state, ItemState::Done | ItemState::Undoing)
            && (own_folders || item.what != What::EmptyFolder || item.after.is_none())
    });
    let undone = items.iter().any(|item| item.state == ItemState::Undone);
    header.state = if left {
        OperationState::Done
    } else {
        OperationState::Undone
    };
    // 回收站里已经没了的再试也没有用，排回去只会挡住后面的。
    let hopeless = [GONE_FOR_GOOD, LEFT_TRASH];
    let worth_retrying = items.iter().any(|item| {
        item.state == ItemState::Undone
            && (own_folders || item.what != What::EmptyFolder)
            && !item
                .error
                .as_deref()
                .is_some_and(|error| hopeless.contains(&error))
    });
    header.undone_sequence = match direction {
        Direction::Forward if left => None,
        Direction::Forward if !worth_retrying => Some(0),
        Direction::Back if undone => Some(next_undone_sequence(connection)?),
        Direction::Forward => order.or(Some(0)),
        Direction::Back => Some(0),
    };
    // 标签改到一半就撤的，剩下的不再做，也就不能重做：重做只会改回一半。
    if direction == Direction::Back
        && undone
        && tags::forget_change_of(connection, &header.operation_id)?
    {
        header.undone_sequence = Some(0);
        header.note = None;
    }
    if direction == Direction::Forward && !left && !undone {
        // 断在登记以后，一项也没做成，不用留着。
        return delete_operation(connection, &header.operation_id).map_err(db_error);
    }
    save_header(connection, header)
}

/// 动过整个文件夹、没有索引过的文件、从回收站回来的或远端来源的，索引要重新扫一遍才对得上。
pub(super) fn needs_sync(site: &Site<'_>, items: &[Item]) -> bool {
    items.iter().any(|item| {
        matches!(item.state, ItemState::Done | ItemState::Undone)
            && match item.what {
                What::File => {
                    let origin = match item.state {
                        ItemState::Done => &item.before,
                        _ => &item.after,
                    };
                    let came_back = matches!(origin, Some(Place::Trash { .. }));
                    !site.is_local() || item.target.is_empty() || came_back
                }
                What::Folder => true,
                What::EmptyFolder => !site.is_local(),
                What::Metadata | What::Record => false,
            }
    })
}
