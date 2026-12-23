//! 插件界面交回的候选动作：先查出现在的值做成给用户确认的清单，确认以后执行，执行完能整批撤销。
//!
//! 插件只提建议。改元数据只能写候选能写的字段（评分、标签、注释这些归用户的不行），重命名不改扩展名，
//! 移动只能去已有的文件夹。执行前逐个核对现值，用户确认期间变过的不动。

use super::ui_call::{
    active_asset, asset_not_found, display_name, forbidden_key, is_forbidden_key,
};
use super::ui_repository::{read_repository, UiCallLimit};
use super::*;
use crate::services::plugin_error::*;

/// 一次响应最多几个候选动作。
const MAX_ACTIONS: usize = 200;
const NAME_FIELD: &str = "name";
const DIRECTORY_FIELD: &str = "directory";

/// 插件响应里的一个候选动作。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RawAction {
    pub(super) kind: String,
    asset_id: String,
    #[serde(default)]
    args: serde_json::Value,
}

/// 校验过参数、还没对照现状的动作。
enum Wanted {
    Metadata(serde_json::Map<String, serde_json::Value>),
    Rename(String),
    Move(String),
}

fn invalid(message: String) -> PluginCallError {
    PluginCallError::new(UI_INVALID_RESPONSE, message)
}

/// 把插件交回的动作对照资源库的现状做成清单。素材不在库里、字段不能写时整个响应作废；
/// 本来就是这样的改动去掉。
pub(super) fn plan(
    state: &RepositoryState,
    repo_id: &str,
    raw: Vec<RawAction>,
    limit: &UiCallLimit<'_>,
) -> Result<Vec<PluginUiAction>, PluginCallError> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    if raw.len() > MAX_ACTIONS {
        return Err(invalid(format!(
            "候选动作有 {} 个，上限 {MAX_ACTIONS} 个",
            raw.len()
        )));
    }
    let writable = CandidateFields::load(state).map_err(invalid)?;
    let wanted = raw
        .into_iter()
        .map(|action| Ok((want(&action, &writable)?, action.asset_id)))
        .collect::<Result<Vec<_>, PluginCallError>>()?;
    let planned = read_repository(state, repo_id, limit, |tx| {
        let mut planned = Vec::new();
        for (wanted, asset_id) in &wanted {
            let Some(summary) = active_asset(tx, repo_id, asset_id)? else {
                return Ok(Err(asset_id.clone()));
            };
            let metadata = load_metadata_map_from_transaction(tx, asset_id)?;
            if let Some(action) = compare(wanted, asset_id, &summary, &metadata) {
                planned.push(action);
            }
        }
        Ok(Ok(planned))
    })?;
    planned.map_err(|asset_id| asset_not_found(repo_id, &asset_id))
}

/// 校验一个动作的参数。
fn want(action: &RawAction, writable: &CandidateFields) -> Result<Wanted, PluginCallError> {
    let kind = action.kind.as_str();
    let text = |key: &str| {
        action
            .args
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .ok_or_else(|| invalid(format!("{kind} 要有文字参数 args.{key}")))
    };
    match kind {
        "metadata.update" => {
            let fields = action
                .args
                .get("fields")
                .and_then(serde_json::Value::as_object)
                .filter(|fields| !fields.is_empty())
                .ok_or_else(|| invalid(format!("{kind} 要有 args.fields")))?;
            for (key, value) in fields {
                if !writable.allows(key) || is_forbidden_key(key) || forbidden_key(value).is_some()
                {
                    return Err(invalid(format!("插件不能改字段：{key}")));
                }
            }
            Ok(Wanted::Metadata(fields.clone()))
        }
        "entry.rename" => {
            let name = text("name")?;
            if name.is_empty()
                || matches!(name, "." | "..")
                || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
                || name.contains(char::is_control)
            {
                return Err(invalid(format!("不能用作文件名：{name}")));
            }
            Ok(Wanted::Rename(name.to_string()))
        }
        "entry.move" => normalize_directory_path(text("directory")?)
            .map(Wanted::Move)
            .map_err(invalid),
        _ => Err(invalid(format!("不认识的候选动作：{kind}"))),
    }
}

/// 和现状比，得到要给用户看的改动；没有不同时为空。
fn compare(
    wanted: &Wanted,
    asset_id: &str,
    summary: &AssetSummary,
    metadata: &BTreeMap<String, serde_json::Value>,
) -> Option<PluginUiAction> {
    let changed = |field: &str, before: serde_json::Value, after: serde_json::Value| {
        (before != after).then(|| PluginUiChange {
            field: field.to_string(),
            before,
            after,
        })
    };
    let (kind, changes) = match wanted {
        Wanted::Metadata(fields) => {
            let changes = fields.iter().filter_map(|(key, after)| {
                let before = metadata.get(key).cloned().unwrap_or_default();
                changed(key, before, after.clone())
            });
            (PluginUiActionKind::UpdateMetadata, changes.collect())
        }
        Wanted::Rename(name) => (
            PluginUiActionKind::Rename,
            Vec::from_iter(changed(
                NAME_FIELD,
                serde_json::json!(display_name(&summary.filename, &summary.extension)),
                serde_json::json!(name),
            )),
        ),
        Wanted::Move(directory) => (
            PluginUiActionKind::Move,
            Vec::from_iter(changed(
                DIRECTORY_FIELD,
                serde_json::json!(directory_of(&summary.path)),
                serde_json::json!(directory),
            )),
        ),
    };
    let changes: Vec<PluginUiChange> = changes;
    (!changes.is_empty()).then(|| PluginUiAction {
        kind,
        asset_id: asset_id.to_string(),
        name: display_name(&summary.filename, &summary.extension).to_string(),
        path: summary.path.clone(),
        changes,
    })
}

fn directory_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(directory, _)| directory)
}

/// 执行用户确认过的动作，一个失败不影响其他的。
pub(in super::super) fn apply(
    state: &RepositoryState,
    repo_id: &str,
    plugin_id: &str,
    actions: Vec<PluginUiAction>,
) -> Result<PluginUiActionsResult, String> {
    let source = format!("plugin-ui:{plugin_id}");
    let mut result = PluginUiActionsResult::default();
    for action in actions {
        let applied = match action.kind {
            PluginUiActionKind::UpdateMetadata => {
                update_metadata(state, repo_id, &source, &action).map(Some)
            }
            PluginUiActionKind::Rename | PluginUiActionKind::Move => {
                relocate(state, repo_id, &action).map(|()| None)
            }
        };
        result.note(action, applied);
    }
    Ok(result)
}

/// 从后往前撤销。之后又改过的素材不动，写进 `failures`。
pub(in super::super) fn undo(
    state: &RepositoryState,
    repo_id: &str,
    done: Vec<PluginUiDone>,
) -> Result<PluginUiActionsResult, String> {
    let mut result = PluginUiActionsResult::default();
    for PluginUiDone {
        action,
        revision_id,
    } in done.into_iter().rev()
    {
        let undone = match &revision_id {
            Some(revision_id) => state
                .undo_metadata_batch(MetadataBatchUndoRequest {
                    repo_id: repo_id.to_string(),
                    changes: vec![MetadataBatchChange {
                        asset_id: action.asset_id.clone(),
                        revision_id: revision_id.clone(),
                    }],
                })
                .and_then(|response| match response.failures.into_iter().next() {
                    Some(failure) => Err(failure.error),
                    None => Ok(()),
                }),
            None => relocate(state, repo_id, &reversed(&action)),
        };
        result.note(action, undone.map(|()| revision_id));
    }
    Ok(result)
}

impl PluginUiActionsResult {
    fn note(&mut self, action: PluginUiAction, outcome: Result<Option<String>, String>) {
        match outcome {
            Ok(revision_id) => self.done.push(PluginUiDone {
                action,
                revision_id,
            }),
            Err(error) => {
                crate::app_log!(
                    "warn",
                    "plugin.runtime",
                    "uiActionFailed",
                    "插件界面的候选动作没有做成。",
                    serde_json::json!({
                        "kind": action.kind,
                        "assetId": action.asset_id,
                        "error": error,
                    })
                );
                self.failures.push(format!("{}：{error}", action.name));
            }
        }
    }
}

fn reversed(action: &PluginUiAction) -> PluginUiAction {
    let mut back = action.clone();
    for change in &mut back.changes {
        std::mem::swap(&mut change.before, &mut change.after);
    }
    back
}

/// 写元数据，返回写下的修订。有一个字段和确认时看到的不一样就都不写。
fn update_metadata(
    state: &RepositoryState,
    repo_id: &str,
    source: &str,
    action: &PluginUiAction,
) -> Result<String, String> {
    let (repo, mut connection) = open_repository(state, repo_id)?;
    let writable = CandidateFields::load(state)?;
    if let Some(change) = action
        .changes
        .iter()
        .find(|change| !writable.allows(&change.field))
    {
        return Err(format!("插件不能改字段：{}", change.field));
    }
    let mut stale = false;
    let revision = patch_asset(
        state,
        &repo,
        &mut connection,
        &action.asset_id,
        source,
        |current, _| {
            stale = action.changes.iter().any(|change| {
                current
                    .get(&change.field)
                    .unwrap_or(&serde_json::Value::Null)
                    != &change.before
            });
            if stale {
                return BTreeMap::new();
            }
            let changes = action.changes.iter();
            changes
                .map(|change| (change.field.clone(), change.after.clone()))
                .collect()
        },
    )?;
    match revision {
        Some(revision) => Ok(revision),
        None if stale => Err("确认以后又改过，没有动它".to_string()),
        None => Err("没有写下修订".to_string()),
    }
}

/// 重命名或移动一个文件。路径按素材编号现查，同一批里先改名再移动也找得到。
fn relocate(state: &RepositoryState, repo_id: &str, action: &PluginUiAction) -> Result<(), String> {
    let summary = {
        let (_, mut connection) = open_repository(state, repo_id)?;
        let tx = connection.transaction().map_err(db_error)?;
        active_asset(&tx, repo_id, &action.asset_id)
            .map_err(db_error)?
            .ok_or("素材已经不在资源库里")?
    };
    let [change] = action.changes.as_slice() else {
        return Err("重命名和移动只能有一处改动".to_string());
    };
    let after = change.after.as_str().unwrap_or_default().to_string();
    let renaming = action.kind == PluginUiActionKind::Rename;
    let current = if renaming {
        display_name(&summary.filename, &summary.extension)
    } else {
        directory_of(&summary.path)
    };
    if change.before.as_str() != Some(current) {
        return Err("确认以后又改过，没有动它".to_string());
    }
    if !renaming {
        return state
            .move_entries_cancellable(
                FileMoveRequest {
                    repo_id: repo_id.to_string(),
                    source_paths: vec![summary.path],
                    parent_path: after,
                },
                &NeverCancelled,
            )
            .map(|_| ());
    }
    // 扩展名照原来的写法接回去。
    let extension = &summary.filename[current.len().min(summary.filename.len())..];
    let response = state.rename_entries(FileBatchRenameRequest {
        repo_id: repo_id.to_string(),
        items: vec![FileRenameItem {
            path: summary.path,
            new_name: format!("{after}{extension}"),
        }],
    })?;
    match response.failures.into_iter().next() {
        Some(failure) => Err(failure.error),
        None => Ok(()),
    }
}
