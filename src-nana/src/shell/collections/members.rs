//! 往合集里放、从合集里拿，和选中的这几件各在哪几个合集里。文件一直在原来的文件夹，只记它在哪几个合集里。
//!
//! 选中换了就问一次后端：每个合集里有选中的几件（[`Held`]）。放进和拿出先改手上的数，回来再问一遍。
//! 「放进合集」的弹层（[`Picker`]）点一行就放进去，已经全在里面的点了是拿出来；写个没有的名字是新建一个再放进去。

use std::collections::{BTreeMap, HashSet};

use crate::backend::services::repository::{
    AssetCollection, AssetCollectionsRequest, CollectionMembersRequest, CollectionSaveRequest,
};

use super::super::ShellViewModel;
use super::super::files::{FileContext, ListedVersion};
use super::super::status::FailureSource;
use super::{CollectionEffect, tree, writable_repo};

/// 选中的这几件在哪几个合集里。
#[derive(Clone, Debug, Default)]
pub(crate) struct Held {
    /// 照哪几个文件问的。
    paths: Vec<String>,
    pub(crate) assets: Vec<String>,
    /// 照第几版列表认的。
    rows: Option<ListedVersion>,
    /// 每个合集里有其中几件，没有的不在里面。
    counts: BTreeMap<String, usize>,
    /// 最近一次问的号，和问的时候清单读过几次。
    seq: u64,
    listed: u64,
}

impl Held {
    /// 这个合集里有选中的几件。
    pub(crate) fn count(&self, collection_id: &str) -> usize {
        self.counts.get(collection_id).copied().unwrap_or(0)
    }

    /// 选中的全在里面。
    pub(crate) fn whole(&self, collection_id: &str) -> bool {
        !self.assets.is_empty() && self.count(collection_id) == self.assets.len()
    }
}

/// 「放进合集」的弹层。
#[derive(Clone, Debug, Default)]
pub(crate) struct Picker {
    pub(crate) open: bool,
    pub(crate) text: String,
    /// 用按键打开过几次，输入框跟着拿到焦点。
    pub(crate) focus: u64,
}

#[derive(Clone, Debug)]
pub enum MembersMessage {
    /// 问到了：这几件各在哪几个合集里。
    Held {
        repo_id: String,
        seq: u64,
        result: Result<Vec<AssetCollection>, String>,
    },
    OpenPicker(bool),
    SetText(String),
    /// 点了弹层里的一个合集：没全在里面的放进去，全在的拿出来。
    Toggle(String),
    /// 从这个合集里拿出来。
    TakeOut(String),
    /// 输入框里按了回车。
    Submit,
    /// 用写着的名字新建一个再放进去。
    CreateNamed,
}

pub(super) fn reduce(model: &mut ShellViewModel, message: MembersMessage) {
    match message {
        MembersMessage::Held {
            repo_id,
            seq,
            result,
        } => answered(model, &repo_id, seq, result),
        MembersMessage::OpenPicker(open) => {
            let picker = &mut model.collections.picker;
            picker.open = open;
            picker.text.clear();
            if open {
                picker.focus += 1;
            }
        }
        MembersMessage::SetText(text) => model.collections.picker.text = text,
        MembersMessage::Toggle(id) => toggle(model, &id),
        MembersMessage::TakeOut(id) => {
            let assets = model.collections.held.assets.clone();
            change(model, &id, Vec::new(), assets);
        }
        MembersMessage::Submit => submit(model),
        MembersMessage::CreateNamed => create_named(model),
    }
}

/// 列表里这几个文件各是哪件素材，没登记的（文件夹、压缩包里的）不在里面。
pub(crate) fn assets_of(model: &ShellViewModel, paths: &[String]) -> Vec<String> {
    let ctx = FileContext::from_model(model);
    let paths = paths.iter().map(String::as_str).collect::<HashSet<_>>();
    let rows = model.files.listed_rows(&ctx).into_iter();
    rows.filter(|row| paths.contains(row.path.as_str()))
        .filter_map(|row| row.asset_id.clone())
        .collect()
}

/// 选中换了、或者清单重读过，再问一次。回收站里的不问。
///
/// 每条消息归约完都来这里，所以先比再抄；选中的里认不出素材（选的全是文件夹，或者先选中、行后读到）时，
/// 列表换了一版才再认一遍。
pub(super) fn settle(model: &mut ShellViewModel) {
    let ctx = FileContext::from_model(model);
    let paths = match &model.files.primary {
        _ if ctx.trash => &[],
        Some(primary) if model.files.selected_paths().is_empty() => std::slice::from_ref(primary),
        _ => model.files.selected_paths(),
    };
    let held = &model.collections.held;
    let same = held.paths == paths;
    let version = model.files.listed_version(&ctx);
    let known = !held.assets.is_empty() || held.rows.as_ref() == Some(&version);
    let settled = same && (paths.is_empty() || known);
    if settled && held.listed == model.collections.seq {
        return;
    }
    let assets = if settled {
        held.assets.clone()
    } else {
        assets_of(model, paths)
    };
    let paths = paths.to_vec();
    let state = &mut model.collections;
    let held = &mut state.held;
    if !same {
        held.counts.clear();
        state.picker = Picker {
            focus: state.picker.focus,
            ..Picker::default()
        };
    }
    held.paths = paths;
    held.assets = assets;
    held.rows = Some(version);
    held.listed = state.seq;
    if held.assets.is_empty() {
        return;
    }
    let Some(repo_id) = state.repo_id.clone() else {
        return;
    };
    held.seq += 1;
    let request = AssetCollectionsRequest {
        repo_id,
        asset_ids: held.assets.clone(),
    };
    let seq = held.seq;
    state.effects.push(CollectionEffect::Held(request, seq));
}

fn answered(
    model: &mut ShellViewModel,
    repo_id: &str,
    seq: u64,
    result: Result<Vec<AssetCollection>, String>,
) {
    let state = &mut model.collections;
    if state.repo_id.as_deref() != Some(repo_id) || state.held.seq != seq {
        eprintln!("Nana 丢掉过期的「在哪几个合集里」：{repo_id} 第 {seq} 次");
        return;
    }
    match result {
        Ok(found) => {
            let counts = found.into_iter();
            let counts = counts.map(|item| (item.collection_id, item.count));
            state.held.counts = counts.collect();
        }
        Err(error) => {
            eprintln!("Nana 读不出选中的在哪几个合集里：{error}");
            let message = format!("没读出选中的在哪几个合集里：{error}");
            model.status.fail(FailureSource::Collections, message);
        }
    }
}

fn toggle(model: &mut ShellViewModel, collection_id: &str) {
    let assets = model.collections.held.assets.clone();
    if model.collections.held.whole(collection_id) {
        change(model, collection_id, Vec::new(), assets);
    } else {
        change(model, collection_id, assets, Vec::new());
    }
}

/// 弹层里列哪几个：没写字时全部、带着缩进，写了字是名字里有它的。
pub(crate) fn listed(model: &ShellViewModel) -> Vec<tree::Placed<'_>> {
    let state = &model.collections;
    let mut rows = state.rows_all();
    let word = state.picker.text.trim().to_lowercase();
    if !word.is_empty() {
        rows.retain(|row| row.item.name.to_lowercase().contains(&word));
        for row in &mut rows {
            row.depth = 1;
        }
    }
    rows
}

/// 写着的名字还没有合集用时，能新建一个。
pub(crate) fn new_name(model: &ShellViewModel) -> Option<String> {
    let name = model.collections.picker.text.trim();
    let mut list = model.collections.list().iter();
    let taken = list.any(|item| item.name == name);
    (!name.is_empty() && !taken).then(|| name.to_string())
}

/// 回车：正好叫这个名字的放进去，再是找到的第一个，都没有就新建。
fn submit(model: &mut ShellViewModel) {
    let name = model.collections.picker.text.trim().to_string();
    if name.is_empty() {
        return;
    }
    let rows = listed(model);
    let exact = rows.iter().find(|row| row.item.name == name);
    let found = exact.or(rows.first());
    let Some(id) = found.map(|row| row.item.collection_id.clone()) else {
        return create_named(model);
    };
    if !model.collections.held.whole(&id) {
        let assets = model.collections.held.assets.clone();
        change(model, &id, assets, Vec::new());
    }
    model.collections.picker.text.clear();
}

fn create_named(model: &mut ShellViewModel) {
    let Some(name) = new_name(model) else {
        eprintln!("Nana 新合集没有名字，或者已经有叫这个的了");
        return;
    };
    let assets = model.collections.held.assets.clone();
    let Some(repo_id) = writable_repo(model, "新建合集") else {
        return;
    };
    let request = CollectionSaveRequest {
        repo_id,
        name: Some(name),
        ..CollectionSaveRequest::default()
    };
    let state = &mut model.collections;
    state.picker.text.clear();
    state
        .effects
        .push(CollectionEffect::Create(request, assets));
}

/// 把这几件放进合集。
pub(crate) fn put(model: &mut ShellViewModel, collection_id: &str, assets: Vec<String>) {
    change(model, collection_id, assets, Vec::new());
}

fn change(model: &mut ShellViewModel, collection_id: &str, add: Vec<String>, remove: Vec<String>) {
    let Some(repo_id) = writable_repo(model, "改合集里有什么") else {
        return;
    };
    if add.is_empty() && remove.is_empty() {
        eprintln!("Nana 没有能放进或拿出合集的素材：{collection_id}");
        return;
    }
    let state = &mut model.collections;
    let held = &mut state.held;
    if held.assets == add {
        held.counts.insert(collection_id.to_string(), add.len());
    } else if held.assets == remove {
        held.counts.remove(collection_id);
    }
    let request = CollectionMembersRequest {
        repo_id,
        collection_id: collection_id.to_string(),
        add,
        remove,
    };
    state.effects.push(CollectionEffect::SetMembers(request));
}

#[cfg(test)]
mod tests;
