//! 插件自带界面的服务调用：取数据、发事件，以及执行和撤销用户确认过的改动。

use nana_ui::RuntimeProgramContext;

use super::task_guard::spawn_service;
use crate::MomoBakoApplication;
use crate::backend::services::plugin_error::{PLUGIN_CALL_FAILED, PluginCallError};
use crate::shell::ShellMessage;
use crate::shell::plugin_ui::{ActionsMessage, PluginUiMessage, UiEffect};

/// 取走插件界面排下的请求，逐个派发。
pub(crate) fn effects(
    app: &mut MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
) {
    for effect in app.shell.plugin_ui.take_effects() {
        dispatch(app, context, effect);
    }
}

fn dispatch(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    effect: UiEffect,
) {
    match effect {
        UiEffect::Call {
            call,
            request,
            cancellation,
        } => {
            let answered =
                |call, result| ShellMessage::PluginUi(PluginUiMessage::Answered { call, result });
            let lost = call.clone();
            let failed = move |message: String| {
                let error = PluginCallError {
                    code: PLUGIN_CALL_FAILED.into(),
                    message,
                };
                answered(lost.clone(), Err(error))
            };
            spawn_service(
                app.services.as_ref(),
                context,
                "插件界面调用",
                failed,
                |services| {
                    let plugin = services.plugin.clone();
                    move || {
                        let result = plugin.call_plugin_ui(*request, &cancellation);
                        answered(call, result)
                    }
                },
            );
        }
        UiEffect::Apply {
            repo_id,
            plugin_id,
            actions,
        } => {
            let finished = |repo_id, result| settled(ActionsMessage::Applied { repo_id, result });
            let lost = repo_id.clone();
            spawn_service(
                app.services.as_ref(),
                context,
                "插件改动执行",
                move |error| finished(lost.clone(), Err(error)),
                |services| {
                    let plugin = services.plugin.clone();
                    move || {
                        let result =
                            plugin.apply_plugin_ui_actions(repo_id.clone(), plugin_id, actions);
                        finished(repo_id, result)
                    }
                },
            );
        }
        UiEffect::Undo { repo_id, done } => {
            let finished = |repo_id, result| settled(ActionsMessage::Undone { repo_id, result });
            let lost = repo_id.clone();
            spawn_service(
                app.services.as_ref(),
                context,
                "插件改动撤销",
                move |error| finished(lost.clone(), Err(error)),
                |services| {
                    let plugin = services.plugin.clone();
                    move || {
                        let result = plugin.undo_plugin_ui_actions(repo_id.clone(), done);
                        finished(repo_id, result)
                    }
                },
            );
        }
    }
}

fn settled(message: ActionsMessage) -> ShellMessage {
    ShellMessage::PluginUi(PluginUiMessage::Actions(message))
}
