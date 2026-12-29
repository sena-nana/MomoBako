//! 用户打了一个标签名：先问后端它是不是已经并掉、改掉的旧名字。是的话不替用户决定，在输入框下面问是用现在的名字，
//! 还是另建一个（[`super::old_name_view`]）。单件详情、多选和标签页改名都走这里。
//!
//! 打的字按「哪个资源库的哪个素材」记着（[`OldNameState::typed`]）：点了别处、换了素材、换了资源库再回来都还在，
//! 加好了才清掉。问的时候记着是给谁打的，回来时已经换了素材就仍写给原来那个，写不了就留着字说明白。

use std::collections::BTreeMap;

use super::super::asset_key::AssetKey;
use super::super::files::{BatchChange, FileContext};
use super::super::inspect::InspectMessage;
use super::super::status::FailureSource;
use super::super::{ShellMessage, ShellViewModel, files};
use super::change::{self, ChangeMessage};
use super::{Resolved, TagEditing, TagField, TagsEffect, TagsMessage, tags_message};

/// 名字是给谁打的。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    Asset(AssetKey),
    /// 选中的几项，是打字那时候的选择。
    Selection(Vec<String>),
    /// 给这个标签改名。
    Rename(String),
}

#[derive(Clone, Debug)]
pub enum OldNameMessage {
    Resolved {
        ask: u64,
        result: Resolved,
    },
    /// 用现在的名字。
    UseCurrent,
    /// 另建一个，以后不再换。
    KeepTyped,
    /// 断开了，或者没能断开的原因。
    Kept {
        ask: u64,
        result: Result<(), String>,
    },
    Close,
}

pub(crate) fn old_name_message(message: OldNameMessage) -> ShellMessage {
    tags_message(TagsMessage::OldName(message))
}

/// 问着的一个名字。
#[derive(Clone, Debug)]
pub(crate) struct Asked {
    ask: u64,
    repo_id: String,
    pub place: Place,
    pub typed: String,
    /// 是旧名字时，现在叫什么；还没问回来时没有。
    pub now: Option<String>,
}

/// 单件和多选各有一个输入框，草稿分开记。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum TypedIn {
    Asset(AssetKey),
    Selection(String),
}

#[derive(Clone, Debug, Default)]
pub(crate) struct OldNameState {
    asked: Option<Asked>,
    asks: u64,
    typed: BTreeMap<TypedIn, String>,
}

impl OldNameState {
    /// 换了资源库：不再问，打的字留着。
    pub(super) fn left_repository(self) -> Self {
        Self {
            asked: None,
            asks: self.asks.wrapping_add(1),
            typed: self.typed,
        }
    }

    pub(super) fn close(&mut self) {
        self.asked = None;
    }

    /// 等着用户选的那个名字，还没问回来的不算。
    pub(crate) fn waiting(&self) -> Option<&Asked> {
        self.asked.as_ref().filter(|asked| asked.now.is_some())
    }

    /// 最近一次问的编号，场景和测试按它交回结果。
    #[cfg(any(test, feature = "acceptance"))]
    pub(in crate::shell) fn ask_id(&self) -> u64 {
        self.asks
    }
}

/// 单件详情里打到一半的标签名。
pub(crate) fn asset_draft(model: &ShellViewModel) -> String {
    let asset = model.inspect.current_asset().map(TypedIn::Asset);
    read(model, asset)
}

/// 多选时打到一半的标签名。
pub(crate) fn selection_draft(model: &ShellViewModel) -> String {
    let repo_id = model.workspace.active_repo_id.clone();
    read(model, repo_id.map(TypedIn::Selection))
}

fn read(model: &ShellViewModel, key: Option<TypedIn>) -> String {
    let typed = key.and_then(|key| model.tags.old_name.typed.get(&key));
    typed.cloned().unwrap_or_default()
}

fn write(model: &mut ShellViewModel, key: Option<TypedIn>, text: String) {
    let Some(key) = key else {
        eprintln!("Nana 没有在看的东西，不记打的标签名");
        return;
    };
    let state = &mut model.tags.old_name;
    if let Some(asked) = &state.asked
        && asked.typed != text.trim()
    {
        // 字改了，问的就不是它了。
        state.asked = None;
    }
    if text.is_empty() {
        state.typed.remove(&key);
    } else {
        state.typed.insert(key, text);
    }
}

pub(crate) fn set_asset_draft(model: &mut ShellViewModel, text: String) {
    let asset = model.inspect.current_asset().map(TypedIn::Asset);
    write(model, asset, text);
}

pub(crate) fn set_selection_draft(model: &mut ShellViewModel, text: String) {
    let repo_id = model.workspace.active_repo_id.clone();
    write(model, repo_id.map(TypedIn::Selection), text);
}

/// 打好了，问后端。同一个名字正等着用户选时再按一次回车，就是用现在的名字。
pub(crate) fn ask(model: &mut ShellViewModel, place: Place, typed: String) {
    let typed = typed.trim().to_string();
    let Some(repo_id) = model.workspace.active_repo_id.clone() else {
        eprintln!("Nana 没有打开资源库，不加标签：{typed}");
        return;
    };
    if typed.is_empty() {
        return;
    }
    let state = &mut model.tags.old_name;
    if let Some(asked) = &state.asked
        && asked.place == place
        && asked.typed == typed
    {
        if asked.now.is_some() {
            use_current(model);
        }
        return;
    }
    state.asks = state.asks.wrapping_add(1);
    state.asked = Some(Asked {
        ask: state.asks,
        repo_id: repo_id.clone(),
        place,
        typed: typed.clone(),
        now: None,
    });
    let ask = state.asks;
    model.tags.effects.push(TagsEffect::Resolve {
        repo_id,
        name: typed,
        ask,
    });
}

pub(super) fn reduce(model: &mut ShellViewModel, message: OldNameMessage) {
    match message {
        OldNameMessage::Resolved { ask, result } => resolved(model, ask, result),
        OldNameMessage::UseCurrent => use_current(model),
        OldNameMessage::KeepTyped => {
            let state = &model.tags.old_name;
            let Some(asked) = state.waiting().cloned() else {
                eprintln!("Nana 已经不在问旧名字了");
                return;
            };
            model.tags.effects.push(TagsEffect::KeepTyped {
                repo_id: asked.repo_id,
                name: asked.typed,
                ask: asked.ask,
            });
        }
        OldNameMessage::Kept { ask, result } => {
            let Some(asked) = take(model, ask) else {
                return;
            };
            match result {
                Ok(()) => {
                    let typed = asked.typed.clone();
                    accept(model, asked, typed);
                    model.reload_tags();
                }
                Err(error) => refuse(model, &asked, &error),
            }
        }
        OldNameMessage::Close => model.tags.old_name.close(),
    }
}

/// 取走第 `ask` 次问的；换了资源库或者又问了别的时没有。
fn take(model: &mut ShellViewModel, ask: u64) -> Option<Asked> {
    let state = &mut model.tags.old_name;
    let asked = state.asked.take_if(|asked| asked.ask == ask);
    if asked.is_none() {
        eprintln!("Nana 丢掉过期的标签名答复：第 {ask} 次");
    }
    asked
}

fn resolved(model: &mut ShellViewModel, ask: u64, result: Resolved) {
    let Some(mut asked) = take(model, ask) else {
        return;
    };
    match result {
        Ok(name) => match name.merged_into {
            None => {
                let typed = asked.typed.clone();
                accept(model, asked, typed);
            }
            now => {
                asked.now = now;
                model.tags.old_name.asked = Some(asked);
            }
        },
        Err(error) => refuse(model, &asked, &error),
    }
}

/// 没能问到：打的字还在输入框里，说一声。
fn refuse(model: &mut ShellViewModel, asked: &Asked, error: &str) {
    let message = format!("「{}」没加上：{error}", asked.typed);
    model.status.fail(FailureSource::Tags, message);
}

fn use_current(model: &mut ShellViewModel) {
    let Some(asked) = model
        .tags
        .old_name
        .asked
        .take_if(|asked| asked.now.is_some())
    else {
        eprintln!("Nana 已经不在问旧名字了");
        return;
    };
    let now = asked.now.clone().unwrap_or_default();
    accept(model, asked, now);
}

/// 名字定了，写给打字时的那个对象。
fn accept(model: &mut ShellViewModel, asked: Asked, name: String) {
    match asked.place.clone() {
        Place::Rename(tag) => {
            // 现在的名字已经有了，改名就是并过去，让用户看过再动。
            if model.tags.tag(&name).is_some() {
                let message = ChangeMessage::Ask {
                    from: tag,
                    into: Some(name),
                };
                change::reduce(model, message);
            } else {
                change::rename_to(model, tag, name);
            }
        }
        Place::Asset(asset) => {
            let current = model.inspect.current_asset().as_ref() == Some(&asset);
            if current && model.inspect.held() {
                refuse(model, &asked, "正在写整组，写完再加");
                return;
            }
            if current {
                model.reduce(ShellMessage::Inspect(InspectMessage::AddTag(name)));
            } else {
                // 问的工夫里点了别的素材，照样写给原来那个。
                let ctx = FileContext::from_model(model);
                let single = Some(asset.asset_id.clone());
                if model.files.batch_busy() {
                    refuse(model, &asked, "别的改动还没做完");
                    return;
                }
                files::write_batch(model, &ctx, BatchChange::AddTag(name), single);
            }
            model.tags.old_name.typed.remove(&TypedIn::Asset(asset));
        }
        Place::Selection(selected) => {
            if model.files.selected_paths() != selected.as_slice() {
                refuse(model, &asked, "选中的换过了，再按一次回车");
                return;
            }
            if model.files.batch_busy() {
                refuse(model, &asked, "别的改动还没做完");
                return;
            }
            let ctx = FileContext::from_model(model);
            files::write_batch(model, &ctx, BatchChange::AddTag(name), None);
            let key = TypedIn::Selection(asked.repo_id);
            model.tags.old_name.typed.remove(&key);
        }
    }
}

/// 归约结束：问的那个对象已经不在眼前了，浮层收起来，打的字留着。还没问回来的等它回来。
pub(super) fn settle(model: &mut ShellViewModel) {
    let Some(asked) = model.tags.old_name.waiting() else {
        return;
    };
    let here = match &asked.place {
        Place::Asset(asset) => {
            model.inspect.current_asset().as_ref() == Some(asset) && model.inspect.tag_menu_open()
        }
        Place::Selection(selected) => model.files.selected_paths() == selected.as_slice(),
        Place::Rename(tag) => {
            let editing = TagEditing {
                field: TagField::Name,
                of: tag.clone(),
            };
            model.tags.editing.as_ref() == Some(&editing)
        }
    };
    if !here {
        model.tags.old_name.close();
    }
}

/// 测试里替后端答复正问着的名字：不是旧名字，照打的加。
#[cfg(test)]
pub(in crate::shell) fn answer_new(model: &mut ShellViewModel) {
    let Some(asked) = model.tags.old_name.asked.clone() else {
        return;
    };
    let result = Ok(super::ResolvedTag {
        name: asked.typed,
        merged_into: None,
    });
    let ask = asked.ask;
    model.reduce(old_name_message(OldNameMessage::Resolved { ask, result }));
}
