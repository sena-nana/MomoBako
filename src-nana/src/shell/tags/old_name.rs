//! 用户打了一个标签名：先问后端它是不是已经并掉、改掉的旧名字。是的话不替用户决定，在输入框下面问是用现在的名字，
//! 还是另建一个（[`super::old_name_view`]）。单件详情、多选和标签页改名都走这里。
//!
//! 打的字按「哪个资源库的哪个素材」或「选中的哪几项」记着（[`OldNameState::typed`]）：点了别处、换了素材、换了资源库再回来都还在，
//! 加好了才清掉。问的时候记着是给谁打的，回来时已经换了素材就仍写给原来那个，写不了就留着字说明白。

use std::collections::BTreeMap;

use super::super::asset_key::{AssetKey, SelectionKey};
use super::super::files::{BatchChange, FileContext};
use super::super::inspect::InspectMessage;
use super::super::status::FailureSource;
use super::super::{ShellMessage, ShellViewModel, files};
use super::change;
use super::{Resolved, TagEditing, TagField, TagsEffect, TagsMessage, tags_message};

/// 名字是给谁打的，也是打到一半的字按什么记。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Place {
    Asset(AssetKey),
    /// 选中的几项，是打字那时候的选择。
    Selection(SelectionKey),
    /// 给这个标签改名。它的字和标签页别处的一起记在 [`super::TagsState::drafts`]。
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

#[derive(Clone, Debug, Default)]
pub(crate) struct OldNameState {
    asked: Option<Asked>,
    asks: u64,
    typed: BTreeMap<Place, String>,
    /// 正在标签片后面给哪几项打标签名。换了选择就收起来，单件详情的在 `inspect/tags.rs`。
    typing: Option<SelectionKey>,
}

impl OldNameState {
    /// 换了资源库：不再问，打的字留着。
    pub(super) fn left_repository(self) -> Self {
        Self {
            asked: None,
            asks: self.asks.wrapping_add(1),
            typed: self.typed,
            typing: None,
        }
    }

    pub(super) fn close(&mut self) {
        self.asked = None;
    }

    /// `place` 那里的字现在是 `text`。和正问着的不一样了，问的就不是它了，晚到的答复不算数。
    /// 三个能打标签名的地方都走这里；在别处打字不算。
    pub(super) fn retyped(&mut self, place: &Place, text: &str) {
        self.asked
            .take_if(|asked| asked.place == *place && asked.typed != text.trim());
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
    let place = model.inspect.current_asset().map(Place::Asset);
    let typed = place.and_then(|place| model.tags.old_name.typed.get(&place));
    typed.cloned().unwrap_or_default()
}

/// 多选时打到一半的标签名。
pub(crate) fn selection_draft(model: &ShellViewModel) -> String {
    let mut typed = model.tags.old_name.typed.iter();
    let typed = typed.find(|(place, _)| match place {
        Place::Selection(selection) => selection.is_current(model),
        _ => false,
    });
    typed.map(|(_, text)| text.clone()).unwrap_or_default()
}

/// 多选时「加标签」是不是点开着。
pub(crate) fn typing_for_selection(model: &ShellViewModel) -> bool {
    let typing = model.tags.old_name.typing.as_ref();
    typing.is_some_and(|selection| selection.is_current(model))
}

/// 点开或收起多选的「加标签」，打的字留着。
pub(crate) fn type_for_selection(model: &mut ShellViewModel, open: bool) {
    model.tags.old_name.typing = SelectionKey::current(model).filter(|_| open);
}

fn write(model: &mut ShellViewModel, place: Option<Place>, text: String) {
    let Some(place) = place else {
        eprintln!("Nana 没有在看的东西，不记打的标签名");
        return;
    };
    let state = &mut model.tags.old_name;
    state.retyped(&place, &text);
    if text.is_empty() {
        state.typed.remove(&place);
    } else {
        state.typed.insert(place, text);
    }
}

pub(crate) fn set_asset_draft(model: &mut ShellViewModel, text: String) {
    let place = model.inspect.current_asset().map(Place::Asset);
    write(model, place, text);
}

pub(crate) fn set_selection_draft(model: &mut ShellViewModel, text: String) {
    let place = SelectionKey::current(model).map(Place::Selection);
    write(model, place, text);
}

/// 给选中的几项打好了。
pub(crate) fn ask_for_selection(model: &mut ShellViewModel, typed: String) {
    match SelectionKey::current(model) {
        Some(selection) => {
            // 答复画在输入框的浮层里，问的时候它得开着。
            type_for_selection(model, true);
            ask(model, Place::Selection(selection), typed);
        }
        None => eprintln!("Nana 没有选中的，不加标签：{typed}"),
    }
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
            if !change::settled_name(model, &tag, &name) {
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
            model.tags.old_name.typed.remove(&Place::Asset(asset));
        }
        Place::Selection(selection) => {
            if !selection.is_current(model) {
                refuse(model, &asked, "选中的换过了，选回那几项再按一次回车");
                return;
            }
            if model.files.batch_busy() {
                refuse(model, &asked, "别的改动还没做完");
                return;
            }
            let ctx = FileContext::from_model(model);
            files::write_batch(model, &ctx, BatchChange::AddTag(name), None);
            model.tags.old_name.typed.remove(&asked.place);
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
        Place::Selection(selection) => selection.is_current(model) && typing_for_selection(model),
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
