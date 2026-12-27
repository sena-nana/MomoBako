//! 这个文件夹自己会做的事：盯着库外的哪个文件夹、有新文件就收进来，以及收进来的都加什么标签。
//!
//! 规则由后端存着、后端收（`docs/api-design.md` 的 Gather API），这里只记正看着的文件夹有哪些规则、正在改哪一处。
//! 都写在页头那句话里（`files_view/watch_sentence.rs`），点一个词在下面改，改完马上存，存好重读一遍。

use crate::backend::services::repository::{FolderTagsRequest, WatchRule, WatchRuleRequest};

use super::files::FileContext;
use super::status::FailureSource;
use super::{ShellMessage, ShellViewModel, archive_page, gather};

/// 正在改句子里的哪一处。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Editing {
    /// 盯着哪里、停没停。
    Source(String),
    /// 盯着收进来的加什么标签。
    Tags(String),
    /// 收进这个文件夹的都加什么标签。
    FolderTags,
}

/// 选中一个文件夹以后盯着它：换掉哪条规则的，空的是新加一条。
type Picking = Option<String>;

#[derive(Clone, Debug)]
pub enum WatchMessage {
    Loaded {
        place: Place,
        result: Result<(Vec<WatchRule>, Vec<String>), String>,
    },
    Edit(Editing),
    Close,
    SetText(String),
    /// 标签写好了。
    CommitTags,
    Pick(Picking),
    SetPaused(String, bool),
    SetMove(String, bool),
    Remove(String),
    /// 存好了，或者没能存的原因。
    Saved(Result<(), String>),
}

/// 哪个资源库的哪个文件夹。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub repo_id: String,
    pub folder: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum WatchEffect {
    Load(Place),
    Save(WatchRuleRequest),
    Remove(String),
    SetFolderTags(FolderTagsRequest),
}

#[derive(Clone, Debug, Default)]
pub struct WatchState {
    /// 下面两样是哪儿的。换了文件夹就重读。
    place: Option<Place>,
    pub(crate) rules: Vec<WatchRule>,
    pub(crate) folder_tags: Vec<String>,
    pub(crate) editing: Option<Editing>,
    pub(crate) draft: String,
    picking: Option<Picking>,
    effects: Vec<WatchEffect>,
}

impl WatchState {
    pub(crate) fn take_effects(&mut self) -> Vec<WatchEffect> {
        std::mem::take(&mut self.effects)
    }

    /// 后台收进来了东西，或者规则变了：重读。
    pub(crate) fn reload(&mut self) {
        if let Some(place) = self.place.clone() {
            self.effects.push(WatchEffect::Load(place));
        }
    }

    #[cfg(any(test, feature = "acceptance"))]
    pub(crate) fn show(&mut self, rules: Vec<WatchRule>, folder_tags: Vec<String>) {
        (self.rules, self.folder_tags) = (rules, folder_tags);
    }

    fn rule(&self, rule_id: &str) -> Option<&WatchRule> {
        self.rules.iter().find(|rule| rule.rule_id == rule_id)
    }

    /// 改一条规则。
    fn change(&mut self, rule_id: &str, change: impl FnOnce(&mut WatchRuleRequest)) {
        let Some(rule) = self.rule(rule_id) else {
            eprintln!("Nana 要改的规则已经没有了：{rule_id}");
            return;
        };
        let mut request = WatchRuleRequest {
            rule_id: Some(rule.rule_id.clone()),
            repo_id: rule.repo_id.clone(),
            parent_path: rule.parent_path.clone(),
            source_path: rule.source_path.clone(),
            tags: rule.tags.clone(),
            move_original: rule.move_original,
            paused: rule.paused,
        };
        change(&mut request);
        self.effects.push(WatchEffect::Save(request));
    }
}

pub(crate) fn watch_message(message: WatchMessage) -> ShellMessage {
    ShellMessage::Watch(message)
}

/// 正看着哪个能收东西的文件夹。
fn place(model: &ShellViewModel) -> Option<Place> {
    let ctx = FileContext::from_model(model);
    if ctx.trash || ctx.is_virtual() || archive_page::inside(model).is_some() {
        return None;
    }
    Some(Place {
        repo_id: model.workspace.active_repo_id.clone()?,
        folder: model.files.current_path.clone(),
    })
}

/// 归约结束：换了文件夹就读新的。
pub(super) fn settle(model: &mut ShellViewModel) {
    let place = place(model);
    if model.watch.place == place {
        return;
    }
    model.watch = WatchState {
        place,
        picking: model.watch.picking.take(),
        effects: std::mem::take(&mut model.watch.effects),
        ..WatchState::default()
    };
    model.watch.reload();
}

pub(super) fn reduce(model: &mut ShellViewModel, message: WatchMessage) {
    match message {
        WatchMessage::Loaded { place, result } => {
            if model.watch.place.as_ref() != Some(&place) {
                eprintln!("Nana 读回来时已经换了文件夹：{}", place.folder);
                return;
            }
            match result {
                Ok((rules, tags)) => {
                    let mut rules = rules;
                    rules.retain(|rule| rule.parent_path == place.folder);
                    (model.watch.rules, model.watch.folder_tags) = (rules, tags);
                }
                Err(error) => eprintln!("Nana 读不出这个文件夹的规则：{error}"),
            }
        }
        WatchMessage::Edit(editing) => {
            let tags = match &editing {
                Editing::Source(_) => None,
                Editing::Tags(rule_id) => model.watch.rule(rule_id).map(|rule| rule.tags.clone()),
                Editing::FolderTags => Some(model.watch.folder_tags.clone()),
            }
            .unwrap_or_default();
            model.watch.draft = tags.join("，");
            model.watch.editing = Some(editing);
        }
        WatchMessage::Close => model.watch.editing = None,
        WatchMessage::SetText(text) => model.watch.draft = text,
        WatchMessage::CommitTags => commit_tags(model),
        WatchMessage::Pick(picking) => {
            if !gather::can_collect(model) {
                eprintln!("Nana 现在看着的地方不能收东西");
                return;
            }
            model.watch.editing = None;
            model.watch.picking = Some(picking);
            model.input.queue_watch_dialog();
        }
        WatchMessage::SetPaused(rule_id, paused) => {
            model.watch.change(&rule_id, |rule| rule.paused = paused);
        }
        WatchMessage::SetMove(rule_id, on) => {
            model.watch.change(&rule_id, |rule| rule.move_original = on);
        }
        WatchMessage::Remove(rule_id) => {
            model.watch.editing = None;
            model.watch.effects.push(WatchEffect::Remove(rule_id));
        }
        WatchMessage::Saved(result) => {
            if let Err(error) = result {
                eprintln!("Nana 没能改这个文件夹的规则：{error}");
                let message = format!("没能改好：{error}");
                model.status.fail(FailureSource::Gather, message);
            }
            model.watch.reload();
        }
    }
}

/// 逗号、顿号、分号和换行隔开几个标签。和原来一样就不存。
fn commit_tags(model: &mut ShellViewModel) {
    let tags = model
        .watch
        .draft
        .split([',', '，', '、', ';', '；', '\n'])
        .map(|tag| tag.trim().to_string())
        .filter(|tag| !tag.is_empty())
        .collect::<Vec<_>>();
    match model.watch.editing.take() {
        Some(Editing::Tags(rule_id)) => {
            let same = model.watch.rule(&rule_id).map(|rule| &rule.tags) == Some(&tags);
            if !same {
                model.watch.change(&rule_id, |rule| rule.tags = tags);
            }
        }
        Some(Editing::FolderTags) if model.watch.folder_tags != tags => {
            let Some(place) = model.watch.place.clone() else {
                return;
            };
            let request = FolderTagsRequest {
                repo_id: place.repo_id,
                path: place.folder,
                tags,
            };
            model
                .watch
                .effects
                .push(WatchEffect::SetFolderTags(request));
        }
        _ => {}
    }
}

/// 系统选目录交回来了。取消时没有路径。
pub(super) fn picked(model: &mut ShellViewModel, path: Option<String>) {
    let picking = model.watch.picking.take();
    let (Some(picking), Some(source_path)) = (picking, path) else {
        eprintln!("Nana 取消选择要盯着的文件夹");
        return;
    };
    if let Some(rule_id) = picking {
        model
            .watch
            .change(&rule_id, |rule| rule.source_path = source_path);
        return;
    }
    let Some(place) = model.watch.place.clone() else {
        eprintln!("Nana 选完时已经不在能收东西的文件夹里");
        return;
    };
    model
        .watch
        .effects
        .push(WatchEffect::Save(WatchRuleRequest {
            repo_id: place.repo_id,
            parent_path: place.folder,
            source_path,
            ..WatchRuleRequest::default()
        }));
}

#[cfg(test)]
mod tests;
