//! 撤销、重做，以及「最近做过的事」。
//!
//! Ctrl+Z 只管用户自己在这个窗口里做的：从最近一件往回，撤过的跳过。每撤一件记下撤销的次序，Ctrl+Y 从最晚撤的
//! 开始重做；中间做了新的事，没重做的就作废（[`store::insert_header`]）。列表里可以撤任何一件，只退当时动过、
//! 后来没再变的，其余逐件说明。

use super::*;

/// 列表最多给这么多件。
const LISTED: i64 = 300;
/// 一行最多几张缩略图。
const SAMPLES: usize = 3;

/// 还能用 Ctrl+Z 撤的：没撤过、没有全撤完。停在半路的整理计划也算，撤它就是退回。
const UNDOABLE: &str = "repo_id = ?1 AND actor = 'ui' AND session_id = ?2
     AND undone_sequence IS NULL AND (state = 'done' OR (kind = 'organize' AND state != 'undone'))
     ORDER BY sequence DESC LIMIT 1";
/// 能用 Ctrl+Y 重做的。
const REDOABLE: &str = "repo_id = ?1 AND actor = 'ui' AND session_id = ?2
     AND undone_sequence > 0 ORDER BY undone_sequence DESC LIMIT 1";

fn next_in_line(
    connection: &Connection,
    repo_id: &str,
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
    repo_id: &str,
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

/// Ctrl+Z、Ctrl+Y 接下来会动哪一件，不动手。界面按它决定要不要先放开正在用的文件。
pub(in super::super) fn peek_operation(
    state: &RepositoryState,
    repo_id: &str,
    action: OperationAction,
) -> Result<Option<OperationSummary>, String> {
    let (repo, connection) = open_repository(state, repo_id)?;
    let Some(header) =
        next_in_line(&connection, repo_id, &state.session_id, action).map_err(db_error)?
    else {
        return Ok(None);
    };
    let items = load_items(&connection, &header.operation_id)?;
    let site = Site::new(&state.root, &repo)?;
    summarize(state, &site, &connection, &header, &items).map(Some)
}

/// 撤销或重做一件事。没有可撤、可重做的时交回空的结果。
pub(in super::super) fn apply_operation(
    state: &RepositoryState,
    request: OperationRequest,
    cancellation: &dyn CancellationCheck,
    emit: &mut dyn FnMut(OperationProgress) -> Result<(), String>,
) -> Result<OperationOutcome, String> {
    let (repo, mut connection) = open_repository(state, &request.repo_id)?;
    let _lock = OperationLock::acquire(state, &repo)?;
    recover::recover(state, &repo, &mut connection)?;
    let mut outcome = OperationOutcome {
        repo_id: request.repo_id.clone(),
        operation: None,
        changed: 0,
        moved: Vec::new(),
        asset_ids: Vec::new(),
        files_changed: false,
        failures: Vec::new(),
    };
    let header = match &request.operation_id {
        Some(operation_id) => Some(load_header(&connection, &request.repo_id, operation_id)?),
        None => next_in_line(
            &connection,
            &request.repo_id,
            &state.session_id,
            request.action,
        )
        .map_err(db_error)?,
    };
    let Some(mut header) = header else {
        return Ok(outcome);
    };
    if is_alive(&header.operation_id) {
        return Err("这件事还没做完，等它做完再撤".to_string());
    }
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
    let before = items.clone();
    run_stored(
        state,
        &repo,
        &mut connection,
        &mut header,
        &mut items,
        direction,
        cancellation,
        &mut |done, total| emit(progress(phase, label, done, total)),
    )?;

    let landed = landed(direction);
    let changed = items
        .iter()
        .zip(&before)
        .filter(|(now, before)| now.state == landed && before.state != landed)
        .map(|(now, _)| now)
        .collect::<Vec<_>>();
    outcome.changed = counted(changed.iter().copied());
    outcome.files_changed = changed.iter().any(|item| item.what != What::Metadata);
    outcome.asset_ids = changed
        .iter()
        .filter(|item| item.what == What::Metadata)
        .map(|item| item.target.clone())
        .collect();
    outcome.moved = journeys(&items)
        .iter()
        .filter_map(|journey| journey.moved(direction))
        .collect();
    outcome.failures = items
        .iter()
        // 当初就没做成的不算，只说这一次没走成的。
        .filter(|item| match direction {
            Direction::Back => matches!(item.state, ItemState::Done | ItemState::Undoing),
            Direction::Forward => item.state == ItemState::Undone,
        })
        .filter_map(|item| {
            Some(OperationFailure {
                path: shown_path(&connection, item).ok()?,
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
    outcome.operation = Some(summarize(
        state,
        &Site::new(&state.root, &repo)?,
        &connection,
        &header,
        &items,
    )?);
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
    let _lock = OperationLock::acquire(state, &repo)?;
    recover::recover(state, &repo, &mut connection)?;
    let mut header = load_header(&connection, repo_id, operation_id)?;
    let direction = match back(&header)? {
        true => Direction::Back,
        false => Direction::Forward,
    };
    let mut items = load_items(&connection, operation_id)?;
    run_stored(
        state,
        &repo,
        &mut connection,
        &mut header,
        &mut items,
        direction,
        cancellation,
        emit,
    )?;
    Ok((header, items, direction))
}

/// 走一遍、记下结果、需要时同步索引。
fn run_stored(
    state: &RepositoryState,
    repo: &RepositoryRecord,
    connection: &mut Connection,
    header: &mut Header,
    items: &mut [Item],
    direction: Direction,
    cancellation: &dyn CancellationCheck,
    emit: run::Emit<'_>,
) -> Result<(), String> {
    let site = Site::new(&state.root, repo)?;
    let done = replay(
        &site,
        connection,
        header,
        items,
        direction,
        cancellation,
        emit,
    );
    // 整理计划停在半路要问用户，状态原样留着；别的停在哪算哪，没退的以后还能在列表里撤。
    if done.is_ok() || header.kind != OperationKind::Organize {
        conclude(connection, header, items, direction)?;
    }
    if needs_sync(&site, items) {
        state.sync_repository(SyncRequest {
            repo_id: header.repo_id.clone(),
        })?;
    }
    done
}

/// 把存着的一件事往前或往回走一遍。先记「正在做」，断了下次才知道该往哪边走。
fn replay(
    site: &Site<'_>,
    connection: &mut Connection,
    header: &mut Header,
    items: &mut [Item],
    direction: Direction,
    cancellation: &dyn CancellationCheck,
    emit: run::Emit<'_>,
) -> Result<(), String> {
    let redo =
        items.iter().any(|item| item.state == ItemState::Undone) && direction == Direction::Forward;
    header.state = match direction {
        Direction::Forward => OperationState::Running,
        Direction::Back => OperationState::Undoing,
    };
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
    save_header(&tx, header)?;
    tx.commit().map_err(db_error)?;
    let mut runner = Runner::new(site, connection, items, redo, cancellation, emit)?;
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

/// 走完以后这件事算什么状态，在撤销、重做的次序里排在哪。
pub(super) fn conclude(
    connection: &Connection,
    header: &mut Header,
    items: &[Item],
    direction: Direction,
) -> Result<(), String> {
    // 重做取消时没轮到的还是撤着的。
    if direction == Direction::Forward {
        for item in items.iter().filter(|item| item.state == ItemState::Pending) {
            let mut item = item.clone();
            item.state = ItemState::Undone;
            save_item(connection, &item).map_err(db_error)?;
        }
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
    header.undone_sequence = match direction {
        Direction::Forward if left => None,
        Direction::Back if undone => Some(next_undone_sequence(connection)?),
        _ => Some(0),
    };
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
                What::Metadata => false,
            }
    })
}

/// 给人看的路径。元数据那一项要查素材现在在哪。
fn shown_path(connection: &Connection, item: &Item) -> Result<String, String> {
    if item.what != What::Metadata {
        return Ok(item.shown_path().to_string());
    }
    connection
        .query_row(
            "SELECT path FROM assets WHERE asset_id = ?1",
            [&item.target],
            |row| row.get(0),
        )
        .map_err(db_error)
}

/// 「最近做过的事」，新的在前。全部撤销了的不在里面。
pub(in super::super) fn list_operations(
    state: &RepositoryState,
    repo_id: &str,
) -> Result<Vec<OperationSummary>, String> {
    let (repo, connection) = open_repository(state, repo_id)?;
    let site = Site::new(&state.root, &repo)?;
    find_headers(
        &connection,
        "repo_id = ?1 AND (state = 'done' OR (kind = 'organize' AND state != 'undone'))
         ORDER BY sequence DESC LIMIT ?2",
        &[&repo_id, &LISTED],
    )
    .map_err(db_error)?
    .iter()
    .map(|header| {
        let items = load_items(&connection, &header.operation_id)?;
        summarize(state, &site, &connection, header, &items)
    })
    .collect()
}

fn summarize(
    state: &RepositoryState,
    site: &Site<'_>,
    connection: &Connection,
    header: &Header,
    items: &[Item],
) -> Result<OperationSummary, String> {
    // 只有空文件夹时它自己算一项，否则路上建的不算。
    let only_folders = items.iter().all(|item| item.what == What::EmptyFolder);
    let shown = items
        .iter()
        .filter(|item| only_folders || (item.what != What::EmptyFolder && !item.borrows_name()))
        .collect::<Vec<_>>();
    let standing = shown
        .iter()
        .filter(|item| matches!(item.state, ItemState::Done | ItemState::Undoing))
        .collect::<Vec<_>>();
    let gone = standing
        .iter()
        .filter(
            |item| matches!(&item.after, Some(place @ Place::Trash { .. }) if !site.holds(place)),
        )
        .count();
    let mut notes = Vec::from_iter(header.note.clone());
    if gone > 0 && gone == standing.len() {
        notes.push(GONE_FOR_GOOD.to_string());
    } else if gone > 0 {
        notes.push(format!("其中 {gone} 项{GONE_FOR_GOOD}"));
    }
    // 彻底删掉的上面已经说了。
    let stuck = standing
        .iter()
        .filter_map(|item| item.error.as_deref())
        .filter(|error| *error != GONE_FOR_GOOD)
        .collect::<Vec<_>>();
    if let Some(error) = stuck.first() {
        notes.push(format!("{} 项没有退回：{error}", stuck.len()));
    }
    let mut samples = Vec::new();
    let mut seen = HashSet::new();
    for item in &shown {
        if samples.len() == SAMPLES {
            break;
        }
        let path = shown_path(connection, item)?;
        if seen.insert(path.clone()) {
            samples.push(OperationSample {
                path,
                is_folder: matches!(item.what, What::Folder | What::EmptyFolder),
                thumbnail_path: None,
            });
        }
    }
    attach_thumbnails(state, site, connection, &mut samples)?;
    Ok(OperationSummary {
        repo_id: header.repo_id.clone(),
        operation_id: header.operation_id.clone(),
        kind: header.kind,
        actor: header.actor.clone(),
        own: header.actor == Origin::UI
            && header.session_id.as_deref() == Some(state.session_id.as_str()),
        summary: header.summary.clone(),
        note: (!notes.is_empty()).then(|| notes.join("，")),
        state: header.state,
        can_undo: standing.len() > gone
            || matches!(
                header.state,
                OperationState::Running | OperationState::Undoing
            ),
        // 没做成的不算动过。
        total: counted(items.iter().filter(|item| !item.came_to_nothing())),
        samples,
        created_at: header.created_at.clone(),
    })
}

/// 素材自己的缩略图，有自定义封面的用封面。
fn attach_thumbnails(
    state: &RepositoryState,
    site: &Site<'_>,
    connection: &Connection,
    samples: &mut [OperationSample],
) -> Result<(), String> {
    let entries = samples
        .iter()
        .map(|sample| {
            let kind = if sample.is_folder {
                "directory"
            } else {
                "file"
            };
            (sample.path.clone(), kind.to_string())
        })
        .collect::<Vec<_>>();
    let covers = normalize_entry_thumbnail_map(
        connection,
        &site.repo,
        &state.repository_thumbnail_root(&site.repo)?,
        load_entry_thumbnail_map_for_paths(connection, site.repo_id(), &entries)
            .map_err(db_error)?,
    )?;
    for (sample, entry) in samples.iter_mut().zip(&entries) {
        sample.thumbnail_path = match covers.get(entry) {
            Some(cover) => Some(cover.path.clone()),
            None => connection
                .query_row(
                    "SELECT thumbnail_path FROM assets WHERE repo_id = ?1 AND path = ?2",
                    params![site.repo_id(), sample.path],
                    |row| row.get::<_, Option<String>>(0),
                )
                .optional()
                .map_err(db_error)?
                .flatten(),
        };
    }
    Ok(())
}
