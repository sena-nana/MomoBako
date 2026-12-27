//! 插件界面交回的候选动作：先查出现在的值做成给用户确认的清单，确认以后执行，执行完能整件撤销。
//!
//! 插件只提建议。改元数据只能写候选能写的字段（评分、标签、注释这些归用户的不行），重命名不改扩展名，
//! 移动只能去已有的文件夹。执行前逐个核对现值，用户确认期间变过的不动。

use super::ui_call::{
    active_asset, asset_not_found, display_name, forbidden_key, is_forbidden_key,
};
use super::ui_relocate::{directory_of, move_asset, rename_assets, Place};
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
    let planned = read_repository(state, repo_id, limit, |tx, library| {
        let mut planned = Vec::new();
        for (wanted, asset_id) in &wanted {
            let Some(summary) = active_asset(tx, library, asset_id)? else {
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
            // 扩展名由宿主接回去，这里只看插件写的这一段。
            if name.is_empty() || matches!(name, "." | "..") {
                return Err(invalid(format!("不能用作文件名：{name}")));
            }
            if let Some(problem) = entry_name_problem(&format!("{name}.x")) {
                return Err(invalid(format!("不能用作文件名：{name}。{problem}")));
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

/// 执行用户确认过的动作，一个失败不影响其他的。整批登记成一件事，一起撤销。
///
/// 算法：挨着的改名合成一次批量改名，集数顺延、互换名字这些互相占着名字的也能改成；其余一步一步做。
/// 非本地资源库改路径以后素材会换编号，所以每走一步记下素材现在的编号和路径，同一素材的下一步用新的。
pub(in super::super) fn apply(
    state: &RepositoryState,
    repo_id: &str,
    plugin_id: &str,
    actions: Vec<PluginUiAction>,
) -> Result<PluginUiActionsResult, String> {
    let source = format!("plugin-ui:{plugin_id}");
    let plugin = plugin_catalog(&state.root)
        .manifest(plugin_id)
        .map_or_else(|| plugin_id.to_string(), |manifest| manifest.name.clone());
    let mut operation = Operation::begin(
        state,
        repo_id,
        state.desktop_origin(),
        OperationKind::Plugin,
        move |count| format!("用「{plugin}」改了 {count} 项"),
    )?;
    let mut result = PluginUiActionsResult::default();
    // 动作里的素材编号 → 现在的位置。
    let mut places = BTreeMap::<String, Place>::new();
    let mut actions = actions.into_iter().peekable();
    while let Some(first) = actions.next() {
        let kind = first.kind;
        let mut group = vec![first];
        while kind == PluginUiActionKind::Rename {
            let next = actions.next_if(|next| {
                next.kind == kind && group.iter().all(|action| action.asset_id != next.asset_id)
            });
            match next {
                Some(next) => group.push(next),
                None => break,
            }
        }
        let at = group
            .iter()
            .map(|action| {
                places.get(&action.asset_id).cloned().unwrap_or(Place {
                    asset_id: action.asset_id.clone(),
                    path: action.path.clone(),
                })
            })
            .collect::<Vec<_>>();
        let steps = at
            .iter()
            .zip(&group)
            .map(|(place, action)| (place, action.changes.as_slice()))
            .collect::<Vec<_>>();
        let outcomes = match kind {
            PluginUiActionKind::UpdateMetadata => steps
                .iter()
                .map(|(place, changes)| {
                    update_metadata(&mut operation, &source, &place.asset_id, changes)
                        .map(|()| (*place).clone())
                })
                .collect::<Vec<_>>(),
            PluginUiActionKind::Move => steps
                .iter()
                .map(|(place, changes)| move_asset(&mut operation, repo_id, place, changes))
                .collect(),
            PluginUiActionKind::Rename => rename_assets(&mut operation, repo_id, &steps),
        };
        for (action, outcome) in group.into_iter().zip(outcomes) {
            if let Ok(place) = &outcome {
                places.insert(action.asset_id.clone(), place.clone());
            }
            result.note(action, outcome);
        }
    }
    result.operation_id = operation.finish(None)?;
    Ok(result)
}

impl PluginUiActionsResult {
    fn note(&mut self, action: PluginUiAction, outcome: Result<Place, String>) {
        match outcome {
            Ok(place) => self.done.push(PluginUiDone {
                action,
                asset_id: place.asset_id,
                path: place.path,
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

/// 写元数据。有一个字段和确认时看到的不一样就都不写。
fn update_metadata(
    operation: &mut Operation<'_>,
    source: &str,
    asset_id: &str,
    changes: &[PluginUiChange],
) -> Result<(), String> {
    let writable = CandidateFields::load(operation.state())?;
    if let Some(change) = changes
        .iter()
        .find(|change| !writable.allows(&change.field))
    {
        return Err(format!("插件不能改字段：{}", change.field));
    }
    let mut stale = false;
    let revision = operation.patch_asset(asset_id, source, |current, _| {
        stale = changes.iter().any(|change| {
            current
                .get(&change.field)
                .unwrap_or(&serde_json::Value::Null)
                != &change.before
        });
        if stale {
            return BTreeMap::new();
        }
        changes
            .iter()
            .map(|change| (change.field.clone(), change.after.clone()))
            .collect()
    })?;
    match revision {
        Some(_) => Ok(()),
        None if stale => Err("确认以后又改过，没有动它".to_string()),
        None => Err("没有写下修订".to_string()),
    }
}
