//! 把库类型视图的统计、分组和列文件交给资源库查询 ViewModel，结果带着请求的代次回到
//! `shell/library_views.rs`。都只读索引，失败由归约记日志或写在列表里。

use nana_ui::RuntimeProgramContext;

use crate::MomoBakoApplication;
use crate::dispatch::task_guard::spawn_service;
use crate::shell::ShellMessage;
use crate::shell::library_views::{LibraryViewEffect, LibraryViewMessage};

/// 执行视图归约留下的请求。
pub(crate) fn effects(
    app: &mut MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
) {
    for effect in app.shell.library_views.take_effects() {
        match effect {
            LibraryViewEffect::Recognize {
                generation,
                request,
            } => {
                let done = move |result| {
                    ShellMessage::LibraryView(LibraryViewMessage::Recognized { generation, result })
                };
                spawn_service(
                    app.services.as_ref(),
                    context,
                    "统计文件夹内容",
                    move |error| done(Err(error)),
                    |services| {
                        let query = services.repository_query.clone();
                        move || done(query.load_facets(request))
                    },
                );
            }
            LibraryViewEffect::Groups {
                generation,
                request,
            } => {
                let done = move |result| {
                    ShellMessage::LibraryView(LibraryViewMessage::GroupsLoaded {
                        generation,
                        result,
                    })
                };
                spawn_service(
                    app.services.as_ref(),
                    context,
                    "读取分组",
                    move |error| done(Err(error)),
                    |services| {
                        let query = services.repository_query.clone();
                        move || done(query.load_groups(request))
                    },
                );
            }
            LibraryViewEffect::Summarize {
                generation,
                request,
            } => {
                let done = move |result| {
                    ShellMessage::LibraryView(LibraryViewMessage::Summarized { generation, result })
                };
                spawn_service(
                    app.services.as_ref(),
                    context,
                    "数选中的组",
                    move |error| done(Err(error)),
                    |services| {
                        let query = services.repository_query.clone();
                        move || done(query.summarize_groups(request))
                    },
                );
            }
            LibraryViewEffect::Entries {
                generation,
                purpose,
                request,
            } => {
                let done = move |result| {
                    ShellMessage::LibraryView(LibraryViewMessage::EntriesLoaded {
                        generation,
                        purpose: purpose.clone(),
                        result,
                    })
                };
                let failed = done.clone();
                spawn_service(
                    app.services.as_ref(),
                    context,
                    "读取视图里的文件",
                    move |error| failed(Err(error)),
                    |services| {
                        let query = services.repository_query.clone();
                        move || done(query.browse_scope(request))
                    },
                );
            }
        }
    }
}
