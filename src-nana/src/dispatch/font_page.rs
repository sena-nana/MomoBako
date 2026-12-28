//! 字体页要的事：请字体插件打开文件并登记给界面，记下试排方式。

use nana_ui::RuntimeProgramContext;

use crate::MomoBakoApplication;
use crate::backend::services::repository::FileReadRequest;
use crate::dispatch::task_guard::spawn_service;
use crate::shell::ShellMessage;
use crate::shell::font_page::{FontEffect, FontMessage, LoadedFont, font_message, ways_path};

/// 执行归约留下的请求。
pub(crate) fn effects(
    app: &mut MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
) {
    for effect in app.shell.fonts.take_effects() {
        match effect {
            FontEffect::Open {
                ask,
                repo_id,
                path,
                retry,
            } => {
                let name = path.clone();
                let done = move |result| {
                    let path = name.clone();
                    font_message(FontMessage::Opened { ask, path, result })
                };
                let failed = done.clone();
                spawn_service(
                    app.services.as_ref(),
                    context,
                    "打开字体",
                    move |error| failed(Err(error)),
                    |services| {
                        let query = services.repository_query.clone();
                        move || {
                            // 登记几十兆的字体要一会儿，也在任务线程里做。
                            let opened = query.open_font(FileReadRequest { repo_id, path }, retry);
                            done(opened.and_then(LoadedFont::register))
                        }
                    },
                );
            }
            FontEffect::PersistWays => {
                if let Err(error) = app.shell.fonts.ways().save(&ways_path()) {
                    eprintln!("Nana 保存字体试排方式失败：{error}");
                }
            }
        }
    }
}
