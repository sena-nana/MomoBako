//! 在后台读一遍正在预览的音频，算出波形交回 `shell/waveform.rs`。只读文件，失败由归约记日志。

use nana_ui::RuntimeProgramContext;

use crate::MomoBakoApplication;
use crate::backend::services::repository::FileReadRequest;
use crate::dispatch::task_guard::spawn_service;
use crate::shell::ShellMessage;
use crate::shell::player::{MediaSource, read_peaks};
use crate::shell::waveform::{BUCKETS, WaveMessage};

/// 执行归约留下的计算。
pub(crate) fn effects(
    app: &mut MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
) {
    let Some(request) = app.shell.waveform.take_request() else {
        return;
    };
    let target = request.target.clone();
    let done = move |result| {
        ShellMessage::Waveform(WaveMessage::Loaded {
            target: target.clone(),
            result,
        })
    };
    let failed = done.clone();
    spawn_service(
        app.services.as_ref(),
        context,
        "音频波形",
        move |error| failed(Err(error)),
        |services| {
            let query = services.repository_query.clone();
            move || {
                let path = request.target.path;
                let extension = path.rsplit_once('.').map_or("", |(_, extension)| extension);
                let source = |local| MediaSource {
                    path: local,
                    extension: extension.to_string(),
                };
                done(
                    query
                        .resolve_file_path(FileReadRequest {
                            repo_id: request.target.repo_id,
                            path: path.clone(),
                        })
                        .and_then(|local| read_peaks(&source(local), BUCKETS, &request.cancel)),
                )
            }
        },
    );
}
