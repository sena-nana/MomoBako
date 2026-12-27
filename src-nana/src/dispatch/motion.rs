//! 动图的解码线程：打开文件，跟着播放头一帧一帧解，直到界面不要了。
//!
//! 一段动图一个线程，不占 NanaUI 的任务线程：它要陪着播放一直活着。线程数由 `shell/motion.rs` 管，最多两段。

use std::panic::{AssertUnwindSafe, catch_unwind};

use nana_ui::RuntimeProgramContext;

use crate::MomoBakoApplication;
use crate::backend::services::repository::FileReadRequest;
use crate::shell::ShellMessage;
use crate::shell::motion::session::{GATE, run};
use crate::shell::motion::{MotionMessage, Open, motion_message};

/// 开归约留下的解码线程。
pub(crate) fn effects(
    app: &mut MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
) {
    for open in app.shell.motion.take_opens() {
        let id = open.shared.id;
        let Some(services) = app.services.as_ref() else {
            eprintln!("Nana 领域服务未启动，动图照静态图显示：{}", open.path);
            context.dispatch(motion_message(MotionMessage::Opened { id, info: None }));
            continue;
        };
        let query = services.repository_query.clone();
        let host = context.clone();
        let path = open.path.clone();
        let working = open.shared.work();
        let started = std::thread::Builder::new()
            .name("momobako-motion".into())
            .spawn(move || {
                // 最后才放掉：那时文件已经关上，等着改名、删除的一头可以接着做。
                let _working = working;
                let send = |message| host.dispatch(motion_message(message));
                let work = AssertUnwindSafe(|| play(open, &query, &send));
                if catch_unwind(work).is_err() {
                    eprintln!("Nana 动图解码线程崩溃，照静态图显示：{path}");
                    send(MotionMessage::Opened { id, info: None });
                }
            });
        if let Err(error) = started {
            eprintln!("Nana 动图解码线程起不来，照静态图显示：{error}");
            context.dispatch(motion_message(MotionMessage::Opened { id, info: None }));
        }
    }
}

/// 线程里做的事。
fn play(
    open: Open,
    query: &crate::backend::app::repository::RepositoryQueryService,
    send: &impl Fn(MotionMessage),
) {
    let id = open.shared.id;
    // 线程起来以前界面就不要了，不去开文件。
    if open.shared.closed() {
        return;
    }
    let request = FileReadRequest {
        repo_id: open.repo_id,
        path: open.path.clone(),
    };
    let opened = query.open_animation(request, open.max_edge);
    let mut reader = match opened {
        Ok(Some(reader)) => reader,
        Ok(None) => return send(MotionMessage::Opened { id, info: None }),
        Err(error) => {
            eprintln!("Nana 动图打不开，照静态图显示：{}：{error}", open.path);
            return send(MotionMessage::Opened { id, info: None });
        }
    };
    let info = Some(reader.info().clone());
    send(MotionMessage::Opened { id, info });
    run(&open.shared, reader.as_mut(), &GATE, &open.path, || {
        send(MotionMessage::Arrived { id });
    });
}
