//! 批量编辑元数据的服务调用。

use crate::MomoBakoApplication;
use crate::backend::app::RepositoryQueryService;
use crate::backend::services::repository::{
    LinkChangePreviewRequest, ManualGroupChange, MetadataAssetPatch, MetadataBatchRequest,
    MetadataBatchResponse, MetadataCandidatesRequest,
};
use crate::dispatch::task_guard::{TaskHost, spawn_service};
use crate::shell::{BatchChange, BatchMessage, BatchOutcome, FilesMessage, SourceEditMessage};

use super::files_message;

pub(super) fn dispatch_batch(
    app: &MomoBakoApplication,
    context: &impl TaskHost,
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
        link: None,
        source: None,
    };
    match change {
        BatchChange::ReadCandidates => {
            let request = MetadataCandidatesRequest {
                repo_id: repo_id.clone(),
                asset_ids: request.asset_ids,
            };
            run(app, context, repo_id, move |query| {
                query.collect_metadata_candidates(request)
            });
            return;
        }
        BatchChange::AdoptCandidates => request.adopt_candidates = true,
        BatchChange::Rating(rating) => request.rating = Some(rating),
        BatchChange::AddTag(tag) => request.add_tags.push(tag),
        BatchChange::Link(link) => request.link = Some(link),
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
    run(app, context, repo_id, move |query| {
        query.update_metadata_batch(request)
    });
}

/// 改来源以前看会改成什么样。
pub(super) fn preview_source(
    app: &MomoBakoApplication,
    context: &impl TaskHost,
    request: LinkChangePreviewRequest,
    ask: u64,
) {
    let finished = move |result| {
        let message = SourceEditMessage::Previewed { ask, result };
        files_message(FilesMessage::SourceEdit(message))
    };
    spawn_service(
        app.services.as_ref(),
        context,
        "看来源会改成什么样",
        move |error| finished(Err(error)),
        |services| {
            let query = services.repository_query.clone();
            move || finished(query.preview_link_change(request))
        },
    );
}

/// 在任务线程里调用，结果交回批量编辑面板。
fn run(
    app: &MomoBakoApplication,
    context: &impl TaskHost,
    repo_id: String,
    call: impl FnOnce(&RepositoryQueryService) -> Result<MetadataBatchResponse, String> + Send + 'static,
) {
    let finished = move |result| {
        files_message(FilesMessage::Batch(BatchMessage::Finished {
            repo_id: repo_id.clone(),
            result,
        }))
    };
    let failed = {
        let finished = finished.clone();
        move |error| finished(Err(error))
    };
    spawn_service(
        app.services.as_ref(),
        context,
        "批量编辑",
        failed,
        |services| {
            let query = services.repository_query.clone();
            move || {
                finished(call(&query).map(|response| {
                    BatchOutcome {
                        operation_id: response.operation_id,
                        changed: response
                            .updated
                            .into_iter()
                            .map(|change| change.asset_id)
                            .collect(),
                        failures: response
                            .failures
                            .into_iter()
                            .map(|failure| failure.error)
                            .collect(),
                    }
                }))
            }
        },
    );
}
