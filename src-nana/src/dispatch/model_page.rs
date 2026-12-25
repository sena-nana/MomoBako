//! 模型页要的事：请模型插件打开文件并读成网格，记下怎么看。

use nana_ui::RuntimeProgramContext;

use crate::MomoBakoApplication;
use crate::backend::services::repository::FileReadRequest;
use crate::dispatch::task_guard::spawn_service;
use crate::model_view::LoadedModel;
use crate::shell::ShellMessage;
use crate::shell::model_page::{ModelEffect, ModelMessage, model_message, ways_path};

/// 执行归约留下的请求。
pub(crate) fn effects(
    app: &mut MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
) {
    for effect in app.shell.models.take_effects() {
        match effect {
            ModelEffect::Open {
                ask,
                repo_id,
                path,
                retry,
            } => {
                let name = path.clone();
                let done = move |result| {
                    let path = name.clone();
                    model_message(ModelMessage::Opened { ask, path, result })
                };
                let failed = done.clone();
                spawn_service(
                    app.services.as_ref(),
                    context,
                    "打开 3D 模型",
                    move |error| failed(Err(error)),
                    |services| {
                        let query = services.repository_query.clone();
                        move || {
                            // 读一百多万个面要一会儿，也在任务线程里做。
                            let opened = query.open_model(FileReadRequest { repo_id, path }, retry);
                            done(opened.and_then(LoadedModel::read))
                        }
                    },
                );
            }
            ModelEffect::PersistWays => {
                if let Err(error) = app.shell.models.ways().save(&ways_path()) {
                    eprintln!("Nana 保存 3D 模型的看法失败：{error}");
                }
            }
        }
    }
}
