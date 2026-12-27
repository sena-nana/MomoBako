//! 读写「盯着库外的文件夹」和「收进来就加标签」的规则。

use nana_ui::RuntimeProgramContext;

use super::task_guard::spawn_service;
use crate::MomoBakoApplication;
use crate::shell::ShellMessage;
use crate::shell::watch::{WatchEffect, WatchMessage, watch_message};

/// 取走排下的读写，逐个派发。
pub(crate) fn effects(
    app: &mut MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
) {
    for effect in app.shell.watch.take_effects() {
        dispatch(app, context, effect);
    }
}

fn dispatch(
    app: &MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
    effect: WatchEffect,
) {
    let asked = effect.clone();
    let failed = move |error| {
        watch_message(match &asked {
            WatchEffect::Load(place) => WatchMessage::Loaded {
                place: place.clone(),
                result: Err(error),
            },
            _ => WatchMessage::Saved(Err(error)),
        })
    };
    spawn_service(
        app.services.as_ref(),
        context,
        "文件夹规则",
        failed,
        |services| {
            let browser = services.file_browser.clone();
            move || {
                let saved = match effect {
                    WatchEffect::Load(place) => {
                        let rules = browser.list_watch_rules(&place.repo_id);
                        let tags = browser.folder_tags(&place.repo_id, &place.folder);
                        let result = rules.and_then(|rules| Ok((rules, tags?)));
                        return watch_message(WatchMessage::Loaded { place, result });
                    }
                    WatchEffect::Save(request) => browser.save_watch_rule(request).map(drop),
                    WatchEffect::Remove(rule_id) => browser.delete_watch_rule(&rule_id),
                    WatchEffect::SetFolderTags(request) => {
                        browser.set_folder_tags(request).map(drop)
                    }
                };
                watch_message(WatchMessage::Saved(saved))
            }
        },
    );
}
