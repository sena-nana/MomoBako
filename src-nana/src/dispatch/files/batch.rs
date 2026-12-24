//! 批量编辑元数据的服务调用。

use nana_ui::RuntimeProgramContext;

use crate::MomoBakoApplication;
use crate::backend::app::RepositoryQueryService;
use crate::backend::services::repository::{
    ManualGroupChange, MetadataAssetPatch, MetadataBatchChange, MetadataBatchRequest,
    MetadataBatchResponse, MetadataBatchUndoRequest, MetadataCandidatesRequest,
};
use crate::dispatch::task_guard::spawn_service;
use crate::shell::{BatchChange, BatchMessage, BatchOutcome, FilesMessage, ShellMessage};

use super::files_message;

pub(super) fn dispatch_batch(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    repo_id: String,
    asset_ids: Vec<String>,
    change: BatchChange,
) {
    let mut request = MetadataBatchRequest {
        repo_id: repo_id.clone(),
        asset_ids,
        rating: None,
        adopt_candidates: false,
        add_tags: Vec::new(),
        remove_tags: Vec::new(),
        patches: Vec::new(),
        group: None,
        source: None,
    };
    match change {
        BatchChange::ReadCandidates => {
            let request = MetadataCandidatesRequest {
                repo_id: repo_id.clone(),
                asset_ids: request.asset_ids,
            };
            run(app, context, repo_id, false, move |query| {
                query.collect_metadata_candidates(request)
            });
            return;
        }
        BatchChange::AdoptCandidates => request.adopt_candidates = true,
        BatchChange::Rating(rating) => request.rating = Some(rating),
        BatchChange::AddTag(tag) => request.add_tags.push(tag),
        BatchChange::RemoveTag(tag) => request.remove_tags.push(tag),
        BatchChange::Group { id, title } => request.group = Some(ManualGroupChange { id, title }),
        BatchChange::Fields(patches) => {
            request.asset_ids.clear();
            request.patches = patches
                .into_iter()
                .map(|(asset_id, metadata)| MetadataAssetPatch { asset_id, metadata })
                .collect();
        }
    }
    run(app, context, repo_id, false, move |query| {
        query.update_metadata_batch(request)
    });
}

pub(super) fn dispatch_undo(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    repo_id: String,
    changes: Vec<(String, String)>,
) {
    let request = MetadataBatchUndoRequest {
        repo_id: repo_id.clone(),
        changes: changes
            .into_iter()
            .map(|(asset_id, revision_id)| MetadataBatchChange {
                asset_id,
                revision_id,
            })
            .collect(),
    };
    run(app, context, repo_id, true, move |query| {
        query.undo_metadata_batch(request)
    });
}

/// 在任务线程里调用，结果交回批量编辑面板。
fn run(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    repo_id: String,
    undo: bool,
    call: impl FnOnce(&RepositoryQueryService) -> Result<MetadataBatchResponse, String> + Send + 'static,
) {
    let finished = move |result| {
        files_message(FilesMessage::Batch(BatchMessage::Finished {
            repo_id: repo_id.clone(),
            undo,
            result,
        }))
    };
    let failed = {
        let finished = finished.clone();
        move |error| finished(Err(error))
    };
    let name = if undo {
        "撤销批量编辑"
    } else {
        "批量编辑"
    };
    spawn_service(app.services.as_ref(), context, name, failed, |services| {
        let query = services.repository_query.clone();
        move || {
            finished(call(&query).map(|response| {
                BatchOutcome {
                    changes: response
                        .updated
                        .into_iter()
                        .map(|change| (change.asset_id, change.revision_id))
                        .collect(),
                    failures: response
                        .failures
                        .into_iter()
                        .map(|failure| failure.error)
                        .collect(),
                }
            }))
        }
    });
}
