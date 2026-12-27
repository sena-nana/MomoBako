//! 批量重命名的服务调用。

use nana_ui::RuntimeProgramContext;

use crate::MomoBakoApplication;
use crate::backend::services::repository::{ExpectedEntry, FileBatchRenameRequest, FileRenameItem};
use crate::dispatch::task_guard::spawn_service;
use crate::shell::{FilesMessage, RenameMessage, RenameOutcome, ShellMessage};

use super::files_message;

pub(super) fn dispatch_rename_batch(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    repo_id: String,
    items: Vec<(String, String)>,
    expected: Vec<ExpectedEntry>,
) {
    let request = FileBatchRenameRequest {
        repo_id: repo_id.clone(),
        items: items
            .into_iter()
            .map(|(path, new_name)| FileRenameItem { path, new_name })
            .collect(),
        expected,
    };
    let finished = move |result| {
        files_message(FilesMessage::RenameBatch(RenameMessage::Finished {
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
        "批量重命名",
        failed,
        |services| {
            let browser = services.file_browser.clone();
            move || {
                finished(browser.rename_entries(request).map(|response| {
                    RenameOutcome {
                        operation_id: response.operation_id,
                        renamed: response
                            .renamed
                            .into_iter()
                            .map(|item| (item.path, item.new_path))
                            .collect(),
                        failures: response
                            .failures
                            .into_iter()
                            .map(|failure| format!("{}：{}", failure.path, failure.error))
                            .collect(),
                    }
                }))
            }
        },
    );
}
