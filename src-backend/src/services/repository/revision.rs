//! 元数据修改的提交流程：撤销、重做、恢复到某一次修订，以及批量编辑标签和评分。
//!
//! 几条路都走 [`change_metadata`]：一个素材一个事务，改完先写回来源再提交，写回失败就整个退回。

use super::*;

/// 在一个事务里改一个素材的元数据，再把结果写回来源。`change` 或写回失败时事务不提交，元数据不变。
pub(super) fn change_metadata<T>(
    state: &RepositoryState,
    repo: &RepositoryRecord,
    connection: &mut Connection,
    asset_id: &str,
    source: &str,
    change: impl FnOnce(&Transaction<'_>) -> Result<T, String>,
) -> Result<T, String> {
    let repo_id = &repo.summary.repo_id;
    let tx = connection.transaction().map_err(db_error)?;
    let previous = load_metadata_map_from_transaction(&tx, asset_id).map_err(db_error)?;
    let changed = change(&tx)?;
    let current = load_metadata_map_from_transaction(&tx, asset_id).map_err(db_error)?;
    if let Some((path, shared_asset_id)) =
        load_source_asset_writeback_target(&tx, repo_id, asset_id).map_err(db_error)?
    {
        write_backend_asset_metadata(
            &state.root,
            repo,
            Path::new(&repo.summary.path),
            &path,
            shared_asset_id.as_deref(),
            &current,
            &previous,
            source,
        )?;
    }
    tx.commit().map_err(db_error)?;
    Ok(changed)
}

/// 撤销一步：回到游标所指修订之前的快照。
pub(super) fn undo_last_revision(
    state: &RepositoryState,
    request: RevisionActionRequest,
) -> Result<RevisionActionResponse, String> {
    let RevisionActionRequest { repo_id, asset_id } = request;
    apply_revision(state, &repo_id, &asset_id, "undo", |tx| {
        undo_in_transaction(tx, &repo_id, &asset_id, None)
    })
}

/// 在事务里撤销一步。`expected` 给了的时候，要退的必须正是这一次修订，否则不动。
fn undo_in_transaction(
    tx: &Transaction<'_>,
    repo_id: &str,
    asset_id: &str,
    expected: Option<&str>,
) -> Result<(), String> {
    let revision = load_undo_revision(tx, repo_id, asset_id)
        .map_err(db_error)?
        .ok_or_else(|| format!("no previous revision found for asset: {asset_id}"))?;
    if expected.is_some_and(|expected| expected != revision.revision_id) {
        return Err(format!("asset changed after the batch: {asset_id}"));
    }
    apply_revision_state(
        tx,
        repo_id,
        asset_id,
        &revision.before,
        "revision.undo",
        "undo",
    )
    .and_then(|()| move_group_cursors(tx, repo_id, asset_id, &revision, true))
    .map_err(db_error)
}

/// 重做一步：重新应用重做游标所指的修订。
pub(super) fn redo_last_revision(
    state: &RepositoryState,
    request: RevisionActionRequest,
) -> Result<RevisionActionResponse, String> {
    let RevisionActionRequest { repo_id, asset_id } = request;
    apply_revision(state, &repo_id, &asset_id, "redo", |tx| {
        let missing = || format!("no redo revision found for asset: {asset_id}");
        let revision_id = load_revision_cursor(tx, &repo_id, &asset_id)
            .map_err(db_error)?
            .and_then(|cursor| cursor.redo_revision_id)
            .ok_or_else(missing)?;
        let revision = load_revision_by_id(tx, &revision_id)
            .map_err(db_error)?
            .ok_or_else(missing)?;
        apply_revision_state(
            tx,
            &repo_id,
            &asset_id,
            &revision.after,
            "revision.redo",
            "redo",
        )
        .and_then(|()| move_group_cursors(tx, &repo_id, &asset_id, &revision, false))
        .map_err(db_error)
    })
}

/// 恢复到某一次修订之后的样子。这是一次新的修改：可以撤销，之前没重做的分支作废。
pub(super) fn restore_revision(
    state: &RepositoryState,
    request: RevisionRestoreRequest,
) -> Result<RevisionActionResponse, String> {
    let RevisionRestoreRequest {
        repo_id,
        asset_id,
        revision_id,
    } = request;
    apply_revision(state, &repo_id, &asset_id, "restore", |tx| {
        let revision = load_revision_by_id(tx, &revision_id)
            .map_err(db_error)?
            .filter(|revision| revision.asset_id == asset_id)
            .ok_or_else(|| format!("revision not found for asset {asset_id}: {revision_id}"))?;
        apply_revision_state(
            tx,
            &repo_id,
            &asset_id,
            &revision.after,
            "metadata.restored",
            "restore",
        )
        .map_err(db_error)
    })
}

/// 打开资源库，跑一次历史操作，读回新的素材详情。
fn apply_revision(
    state: &RepositoryState,
    repo_id: &str,
    asset_id: &str,
    source: &str,
    change: impl FnOnce(&Transaction<'_>) -> Result<(), String>,
) -> Result<RevisionActionResponse, String> {
    let (repo, mut connection) = open_repository(state, repo_id)?;
    change_metadata(state, &repo, &mut connection, asset_id, source, change)?;
    Ok(RevisionActionResponse {
        outcome: "success".to_string(),
        asset: state.load_asset_detail(repo_id, asset_id)?,
    })
}

pub(super) fn open_repository(
    state: &RepositoryState,
    repo_id: &str,
) -> Result<(RepositoryRecord, Connection), String> {
    state.ensure_initialized()?;
    let repo = state.load_repository_record(repo_id)?;
    let connection = state.open_repository_connection(
        &repo.summary.repo_id,
        &repo.summary.path,
        &repo.backend_record,
    )?;
    Ok((repo, connection))
}

/// 撤销或重做以后移动游标。多归属组共用一条历史：组内每个成员都停在同一步。
///
/// 算法：组内一次修改给每个成员写一条修订，时间和操作相同，所以拿 `revision` 的时间和操作能在别的成员
/// 那里找到对应的那一条，再按各自的历史算上一条或下一条。晚于这次修改才进组的成员没有对应的修订，
/// 它自己的旧历史和组里的现状接不上，游标清空：在它上面不能再撤销，在其他成员上可以。
fn move_group_cursors(
    tx: &Transaction<'_>,
    repo_id: &str,
    asset_id: &str,
    revision: &RevisionEntry,
    undo: bool,
) -> Result<(), rusqlite::Error> {
    for member_id in load_alias_member_asset_ids(tx, repo_id, asset_id)? {
        let counterpart = if member_id == asset_id {
            Some(revision.clone())
        } else {
            load_revision_at(tx, &member_id, &revision.timestamp, &revision.operation)?
        };
        let (current, redo) = match counterpart {
            None => (None, None),
            Some(revision) if undo => (
                load_previous_revision(tx, &revision)?.map(|previous| previous.revision_id),
                Some(revision.revision_id),
            ),
            Some(revision) => {
                let next = load_next_revision(tx, &revision)?.map(|next| next.revision_id);
                (Some(revision.revision_id), next)
            }
        };
        save_revision_cursor(tx, repo_id, &member_id, current.as_deref(), redo.as_deref())?;
    }
    Ok(())
}

/// 批量编辑标签和评分。每个素材单独一个事务、一条修订：一个失败不影响其他的，每个都能单独撤销。
///
/// 在事务里读现在的标签再加减，不需要调用方给版本号。结果和现状一样的素材不写修订。同一个多归属组的
/// 成员只会改到一次，第二个成员看到的已经是改完的样子。
pub(super) fn update_metadata_batch(
    state: &RepositoryState,
    mut request: MetadataBatchRequest,
) -> Result<MetadataBatchResponse, String> {
    if let Some(rating) = request.rating {
        if !(0..=5).contains(&rating) {
            return Err(format!("rating out of range: {rating}"));
        }
    }
    let add_tags = clean_tags(request.add_tags);
    let remove_tags = clean_tags(request.remove_tags)
        .iter()
        .map(|tag| tag.to_lowercase())
        .collect::<HashSet<_>>();
    if request.rating.is_none()
        && !request.adopt_candidates
        && add_tags.is_empty()
        && remove_tags.is_empty()
        && request.patches.is_empty()
        && request.group.is_none()
    {
        return Err("metadata batch has nothing to change".to_string());
    }
    let source = request
        .source
        .unwrap_or_else(|| "desktop.batch".to_string());
    let writable = CandidateFields::load(state)?;
    // 先整批查一遍再动手，不留下只写了一半的一批。
    for (key, value) in request.patches.iter().flat_map(|patch| &patch.metadata) {
        // 候选列表能一起改：用完的候选跟着字段在同一次修订里拿掉，撤销时一起回来。
        let candidates = key == CANDIDATES_KEY && value.is_array();
        if !candidates && (!writable.allows(key) || !has_content(value)) {
            return Err(format!("metadata batch cannot write field: {key}"));
        }
    }
    let (repo, mut connection) = open_repository(state, &request.repo_id)?;
    let group = request
        .group
        .take()
        .map(|change| {
            ManualGroupWrite::resolve(
                &connection,
                &request.repo_id,
                change,
                &mut request.asset_ids,
            )
        })
        .transpose()?;
    let mut response = MetadataBatchResponse {
        repo_id: request.repo_id.clone(),
        updated: Vec::new(),
        unchanged_asset_ids: Vec::new(),
        failures: Vec::new(),
    };
    let mut seen = HashSet::new();
    for asset_id in request.asset_ids {
        if !seen.insert(asset_id.clone()) {
            continue;
        }
        let changed = patch_asset(
            state,
            &repo,
            &mut connection,
            &asset_id,
            &source,
            |current, summary| {
                let mut patch = if request.adopt_candidates {
                    adopted_candidates(current, &summary.filename, &writable)
                } else {
                    BTreeMap::new()
                };
                if let Some(rating) = request.rating {
                    if current.get("rating").and_then(serde_json::Value::as_f64)
                        != Some(rating as f64)
                    {
                        patch.insert("rating".to_string(), serde_json::json!(rating));
                    }
                }
                let tags = metadata_tags_from_tag_groups(current.get("tagGroups"));
                let next = edited_tags(&tags, &add_tags, &remove_tags);
                if next != tags {
                    patch.insert("tagGroups".to_string(), serde_json::json!(next));
                }
                patch.extend(
                    group
                        .as_ref()
                        .and_then(|group| group.patch(&asset_id, current)),
                );
                patch
            },
        );
        response.note(asset_id, changed);
    }
    for MetadataAssetPatch { asset_id, metadata } in request.patches {
        let changed = patch_asset(
            state,
            &repo,
            &mut connection,
            &asset_id,
            &source,
            |current, _| {
                let mut patch = metadata;
                patch.retain(|key, value| current.get(key) != Some(value));
                patch
            },
        );
        response.note(asset_id, changed);
    }
    Ok(response)
}

/// 按现在的元数据算出补丁写进一个素材，返回写下的修订；补丁是空的就什么都不写。
///
/// 交给 `patch` 的元数据里一定有 `tagGroups`：素材上没有时用索引标签补上。
pub(super) fn patch_asset(
    state: &RepositoryState,
    repo: &RepositoryRecord,
    connection: &mut Connection,
    asset_id: &str,
    source: &str,
    patch: impl FnOnce(
        &BTreeMap<String, serde_json::Value>,
        &AssetSummary,
    ) -> BTreeMap<String, serde_json::Value>,
) -> Result<Option<String>, String> {
    let repo_id = &repo.summary.repo_id;
    change_metadata(state, repo, connection, asset_id, source, |tx| {
        let summary = load_asset_summary_from_transaction(tx, repo_id, asset_id)
            .map_err(db_error)?
            .ok_or_else(|| format!("asset not found: {asset_id}"))?;
        let mut current = load_metadata_map_from_transaction(tx, asset_id).map_err(db_error)?;
        if !current.contains_key("tagGroups") {
            let tags = load_tags(tx, asset_id).map_err(db_error)?;
            current.insert("tagGroups".to_string(), serde_json::json!(tags));
        }
        let patch = patch(&current, &summary);
        if patch.is_empty() {
            return Ok(None);
        }
        update_metadata_for_asset_in_transaction(tx, repo_id, asset_id, &patch, source)
            .map_err(db_error)?;
        load_revision_cursor(tx, repo_id, asset_id)
            .map_err(db_error)
            .map(|cursor| cursor.and_then(|cursor| cursor.current_revision_id))
    })
}

impl MetadataBatchResponse {
    /// 记下一个素材的结果。
    pub(super) fn note(&mut self, asset_id: String, changed: Result<Option<String>, String>) {
        match changed {
            Ok(Some(revision_id)) => self.updated.push(MetadataBatchChange {
                asset_id,
                revision_id,
            }),
            Ok(None) => self.unchanged_asset_ids.push(asset_id),
            Err(error) => {
                eprintln!("metadata batch failed for {asset_id}: {error}");
                self.failures.push(MetadataBatchFailure { asset_id, error });
            }
        }
    }
}

/// 撤销一次批量编辑：只退还停在那次修订上的素材，之后又改过的留着，记进 `failures`。
pub(super) fn undo_metadata_batch(
    state: &RepositoryState,
    request: MetadataBatchUndoRequest,
) -> Result<MetadataBatchResponse, String> {
    let (repo, mut connection) = open_repository(state, &request.repo_id)?;
    let mut response = MetadataBatchResponse {
        repo_id: request.repo_id.clone(),
        updated: Vec::new(),
        unchanged_asset_ids: Vec::new(),
        failures: Vec::new(),
    };
    for change in request.changes {
        let asset_id = change.asset_id.clone();
        let undone = change_metadata(state, &repo, &mut connection, &asset_id, "undo", |tx| {
            undo_in_transaction(tx, &request.repo_id, &asset_id, Some(&change.revision_id))
        });
        match undone {
            Ok(()) => response.updated.push(change),
            Err(error) => {
                eprintln!("metadata batch undo failed for {asset_id}: {error}");
                response
                    .failures
                    .push(MetadataBatchFailure { asset_id, error });
            }
        }
    }
    Ok(response)
}

/// 去掉首尾空白、空标签和重复的（不分大小写，留第一个写法）。
fn clean_tags(tags: Vec<String>) -> Vec<String> {
    metadata_tags_from_tag_groups(Some(&serde_json::json!(tags)))
}

/// 去掉 `remove`（小写），再把还没有的 `add` 接在后面。同时在两边的标签留下。
fn edited_tags(tags: &[String], add: &[String], remove: &HashSet<String>) -> Vec<String> {
    let kept = tags
        .iter()
        .filter(|tag| !remove.contains(&tag.to_lowercase()));
    let mut seen = HashSet::new();
    kept.chain(add)
        .filter(|tag| seen.insert(tag.to_lowercase()))
        .cloned()
        .collect()
}
