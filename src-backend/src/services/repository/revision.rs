//! 元数据修改的提交流程：恢复到某一次修订，以及批量编辑标签和评分。撤销和重做归操作记录（`operation`）管。
//!
//! 几条路都走 [`change_metadata`]：一个素材一个事务，改完先写回来源再提交，写回失败就整个退回。

use super::*;

/// 用户在桌面上批量编辑时的 `source`，没给时就是它。
const USER_BATCH: &str = "desktop.batch";

/// 在一个事务里改一个素材的元数据，再把结果写回来源。`change` 或写回失败时事务不提交，元数据不变。
pub(super) fn change_metadata<T>(
    service_root: &Path,
    repo: &RepositoryRecord,
    connection: &mut Connection,
    asset_id: &str,
    source: &str,
    change: impl FnOnce(&Transaction<'_>) -> Result<T, String>,
) -> Result<T, String> {
    let repo_id = &repo.library;
    let tx = connection.transaction().map_err(db_error)?;
    if !repository_supports_local_root_access(repo) {
        // 来源的标签以前只写进索引。不补上，改别的字段时写回去的是空的，撤销也找不回来。
        asset_store::adopt_index_tags(&tx, asset_id, &now_rfc3339()).map_err(db_error)?;
    }
    let previous = load_metadata_map_from_transaction(&tx, asset_id).map_err(db_error)?;
    let changed = change(&tx)?;
    let current = load_metadata_map_from_transaction(&tx, asset_id).map_err(db_error)?;
    if let Some((path, shared_asset_id)) =
        load_source_asset_writeback_target(&tx, repo_id, asset_id).map_err(db_error)?
    {
        write_backend_asset_metadata(
            service_root,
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
    let name = asset_name(state, &repo_id, &asset_id)?;
    let mut operation = Operation::begin(
        state,
        &repo_id,
        state.desktop_origin(),
        OperationKind::Metadata,
        move |_| format!("把「{name}」恢复到以前的样子"),
    )?;
    let library = operation.repo().library.clone();
    operation.change_metadata(&asset_id, "restore", |tx| {
        let revision = load_revision_by_id(tx, &revision_id)
            .map_err(db_error)?
            .filter(|revision| revision.asset_id == asset_id)
            .ok_or_else(|| format!("revision not found for asset {asset_id}: {revision_id}"))?;
        let origins = load_revision_origins(tx, &revision_id).map_err(db_error)?;
        // 那以后并过、改过名的标签用现在的名字，旧名字不会跟着回来。
        let mut after = revision.after;
        let renames = tags::pointers(tx, &library).map_err(db_error)?;
        if let Some(tags) = after.get_mut("tagGroups") {
            if let Some(next) = renames.value(tags) {
                *tags = next;
            }
        }
        apply_revision_state(
            tx,
            &library,
            &asset_id,
            &after,
            origins.as_ref().map(|origins| &origins.after),
            "metadata.restored",
            "restore",
        )
        .map_err(db_error)
    })?;
    operation.finish(None)?;
    Ok(RevisionActionResponse {
        outcome: "success".to_string(),
        asset: state.load_asset_detail(&repo_id, &asset_id)?,
    })
}

pub(super) fn open_repository(
    state: &RepositoryState,
    repo_id: &str,
) -> Result<(RepositoryRecord, Connection), String> {
    state.ensure_initialized()?;
    let repo = state.load_repository_record(repo_id)?;
    let connection = state.open_repository_connection(&repo)?;
    Ok((repo, connection))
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
    let add_tags = clean_tags(std::mem::take(&mut request.add_tags));
    let remove_tags = clean_tags(request.remove_tags.clone())
        .iter()
        .map(|tag| tag.to_lowercase())
        .collect::<HashSet<_>>();
    if request.rating.is_none()
        && !request.adopt_candidates
        && add_tags.is_empty()
        && remove_tags.is_empty()
        && request.patches.is_empty()
        && request.group.is_none()
        && request.link.is_none()
    {
        return Err("metadata batch has nothing to change".to_string());
    }
    request.link.as_ref().map_or(Ok(()), link_change::check)?;
    let source = request
        .source
        .take()
        .unwrap_or_else(|| USER_BATCH.to_string());
    let writable = CandidateFields::load(state)?;
    // 先整批查一遍再动手，不留下只写了一半的一批。
    for (key, value) in request.patches.iter().flat_map(|patch| &patch.metadata) {
        // 候选列表能一起改：用完的候选跟着字段在同一次修订里拿掉，撤销时一起回来。
        let candidates = key == CANDIDATES_KEY && value.is_array();
        if !candidates && (!writable.allows(key) || !has_content(value)) {
            return Err(format!("metadata batch cannot write field: {key}"));
        }
    }
    let describe = batch_sentence(&request, &add_tags, &remove_tags);
    let mut operation = Operation::begin(
        state,
        &request.repo_id,
        state.desktop_origin(),
        OperationKind::Metadata,
        describe,
    )?;
    // 用户自己打的旧名字照写，程序写的换成现在的名字。
    let written_tags = if source == USER_BATCH {
        add_tags.clone()
    } else {
        let library = operation.repo().library.clone();
        let renames = tags::pointers(operation.connection(), &library).map_err(db_error)?;
        renames.tags(&add_tags).unwrap_or_else(|| add_tags.clone())
    };
    let group = request
        .group
        .take()
        .map(|change| {
            let library = operation.repo().library.clone();
            ManualGroupWrite::resolve(
                operation.connection(),
                &library,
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
        operation_id: None,
    };
    let mut seen = HashSet::new();
    for asset_id in request.asset_ids {
        if !seen.insert(asset_id.clone()) {
            continue;
        }
        let mut refused = None;
        let changed = operation.patch_asset(&asset_id, &source, |current, summary| {
            let link = request.link.as_ref();
            let link = match link
                .map(|link| link_change::patch(link, current))
                .transpose()
            {
                Ok(link) => link.unwrap_or_default(),
                Err(error) => {
                    refused = Some(error);
                    return BTreeMap::new();
                }
            };
            let mut patch = if request.adopt_candidates {
                adopted_candidates(current, &summary.filename, &writable)
            } else {
                BTreeMap::new()
            };
            if let Some(rating) = request.rating {
                if current.get("rating").and_then(serde_json::Value::as_f64) != Some(rating as f64)
                {
                    patch.insert("rating".to_string(), serde_json::json!(rating));
                }
            }
            let tags = metadata_tags_from_tag_groups(current.get("tagGroups"));
            let next = edited_tags(&tags, &written_tags, &remove_tags);
            if next != tags {
                patch.insert("tagGroups".to_string(), serde_json::json!(next));
            }
            patch.extend(
                group
                    .as_ref()
                    .and_then(|group| group.patch(&asset_id, current)),
            );
            patch.extend(link);
            patch
        });
        response.note(asset_id, refused.map_or(changed, Err));
    }
    for MetadataAssetPatch { asset_id, metadata } in request.patches {
        let changed = operation.patch_asset(&asset_id, &source, |current, _| {
            let mut patch = metadata;
            patch.retain(|key, value| current.get(key) != Some(value));
            patch
        });
        response.note(asset_id, changed);
    }
    response.operation_id = operation.finish(None)?;
    Ok(response)
}

/// 批量编辑在「最近做过的事」里的一句话，参数是改了几个素材。
fn batch_sentence(
    request: &MetadataBatchRequest,
    add_tags: &[String],
    remove_tags: &HashSet<String>,
) -> impl Fn(usize) -> String {
    let tags = |tags: &[String]| {
        tags.iter()
            .map(|tag| format!("「{tag}」"))
            .collect::<String>()
    };
    // 标签比的是小写，说的时候照原来的写法。
    let removed = request
        .remove_tags
        .iter()
        .filter(|tag| remove_tags.contains(&tag.trim().to_lowercase()))
        .map(|tag| tag.trim().to_string())
        .collect::<Vec<_>>();
    let mut parts = Vec::new();
    if !add_tags.is_empty() {
        parts.push(("给", format!("加了标签{}", tags(add_tags))));
    }
    if !removed.is_empty() {
        parts.push(("给", format!("去掉了标签{}", tags(&removed))));
    }
    match request.rating {
        Some(0) => parts.push(("给", "清掉了评分".to_string())),
        Some(rating) => parts.push(("给", format!("打了 {rating} 分"))),
        None => {}
    }
    if request.adopt_candidates || !request.patches.is_empty() {
        parts.push(("给", "补全了信息".to_string()));
    }
    if request.link.is_some() {
        parts.push(("改了", "的来源".to_string()));
    }
    if let Some(group) = &request.group {
        parts.push(match (&group.id, &group.title) {
            (None, Some(title)) => ("把", format!("合成一组「{title}」")),
            (Some(_), Some(title)) if request.asset_ids.is_empty() => {
                ("把", format!("所在的组改名叫「{title}」"))
            }
            (Some(_), Some(title)) => ("把", format!("并进「{title}」")),
            (Some(_), None) => ("把", "所在的组拆开了".to_string()),
            (None, None) => ("把", "拿出了组".to_string()),
        });
    }
    let (verb, what) = match (parts.len(), parts.pop()) {
        (1, Some(part)) => part,
        _ => ("给", "改了信息".to_string()),
    };
    move |count| format!("{verb} {count} 项{what}")
}

/// 按现在的元数据算出补丁写进一个素材，返回写下的修订；补丁是空的就什么都不写。
///
/// 给了 `origins` 时按它记补丁里的字段是谁填的，不给就是用户在改。交给 `patch` 的元数据里一定有 `tagGroups`：素材上没有时用索引标签补上。
pub(super) fn patch_in_transaction(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    asset_id: &str,
    source: &str,
    origins: Option<&Origins>,
    patch: impl FnOnce(
        &BTreeMap<String, serde_json::Value>,
        &AssetSummary,
    ) -> BTreeMap<String, serde_json::Value>,
) -> Result<Option<String>, String> {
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
    match origins {
        Some(origins) => {
            write_metadata_for_asset_in_transaction(tx, repo_id, asset_id, &patch, origins, source)
        }
        None => update_metadata_for_asset_in_transaction(tx, repo_id, asset_id, &patch, source),
    }
    .map_err(db_error)?;
    operation::latest_revision(tx, asset_id)
}

/// 单独一个事务改一个素材，不进操作记录：给只存候选、不算用户改动的地方用。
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
    let repo_id = &repo.library;
    change_metadata(&state.root, repo, connection, asset_id, source, |tx| {
        patch_in_transaction(tx, repo_id, asset_id, source, None, patch)
    })
}

/// 素材给人看的名字：标题，没有时用文件名。
pub(super) fn asset_name(
    state: &RepositoryState,
    repo_id: &str,
    asset_id: &str,
) -> Result<String, String> {
    let (repo, connection) = open_repository(state, repo_id)?;
    connection
        .query_row(
            "SELECT COALESCE(NULLIF(CASE WHEN json_type(title.value_json) = 'text'
                      THEN json_extract(title.value_json, '$') END, ''), a.filename)
             FROM assets a
             LEFT JOIN metadata title ON title.asset_id = a.asset_id AND title.key = 'title'
             WHERE a.repo_id = ?1 AND a.asset_id = ?2",
            params![repo.library, asset_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_error)?
        .ok_or_else(|| format!("asset not found: {asset_id}"))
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
