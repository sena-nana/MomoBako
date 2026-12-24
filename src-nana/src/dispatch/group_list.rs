//! 读正在预览的素材的同组成员，结果带着问的那个素材回到 `shell/group_list.rs`。只读索引，失败由归约记日志。

use nana_ui::RuntimeProgramContext;

use crate::MomoBakoApplication;
use crate::dispatch::task_guard::spawn_service;
use crate::shell::ShellMessage;
use crate::shell::group_list::{GroupMessage, group_message};

/// 执行归约留下的读取。
pub(crate) fn effects(
    app: &mut MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
) {
    for (seq, target) in app.shell.group_list.take_requests() {
        let (repo_id, asset_id) = (target.repo_id.clone(), target.asset_id.clone());
        let done = move |result| {
            group_message(GroupMessage::Loaded {
                seq,
                target: target.clone(),
                result,
            })
        };
        let failed = done.clone();
        spawn_service(
            app.services.as_ref(),
            context,
            "读取同组素材",
            move |error| failed(Err(error)),
            |services| {
                let query = services.repository_query.clone();
                move || done(query.list_group_members(repo_id, asset_id))
            },
        );
    }
}
