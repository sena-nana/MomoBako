//! 合集，和文件夹的说明、图标、颜色：读回来的清单，侧栏里收起了哪些，正在改的字，以及每一次改动。
//!
//! 都存在后端（`docs/api-design.md` 的「Collections And Order API」）。界面这边只有一份清单：换了资源库、摘要重读过、
//! 自己改过或撤销过就整份重读，结果带着请求的号，过期的不用。改动先照着写进手上的清单，读回来再以后端的为准。
//!
//! 按功能分开：图标和颜色的键（`look.rs`）、嵌套（`tree.rs`）、标题上直接改的名字说明和图标（`heading.rs`）、
//! 没存好的字（`drafts.rs`）、打开着哪一个（`view.rs`）、手动次序（`order.rs`）和它一次一次交给后端的先后（`queue.rs`）、
//! 往里放和往外拿（`members.rs`）。
//! 视图在 `sidebar_view/collections.rs` 和 `files_view/place_heading.rs`。

use std::collections::{BTreeMap, BTreeSet};

use crate::backend::services::repository::{
    AssetCollectionsRequest, Collection, CollectionMembersRequest, CollectionSaveRequest,
    FolderInfo, FolderInfoRequest, OrderChange, SearchSort,
};

use super::status::FailureSource;
use super::{ShellMessage, ShellViewModel, StartupStatus};

mod drafts;
pub(crate) mod heading;
pub(crate) mod look;
pub(crate) mod members;
pub(crate) mod order;
mod queue;
pub(crate) mod tree;
mod view;

pub(crate) use view::shown;

use heading::{Heading, HeadingMessage};
use look::Look;
use members::{Held, MembersMessage, Picker};

/// 说的是哪个地方：一个合集，或者资源库里的一个文件夹（最外层是空路径）。
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Place {
    Collection(String),
    Folder(String),
}

/// 刚在哪个资源库的哪个地方排过、后端还没记好。只有这一处先不重读，别处照常。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Unrecorded {
    pub(crate) repo_id: String,
    pub(crate) place: Place,
}

/// 合集行的右键菜单，坐标是指针按下的位置。
#[derive(Clone, Debug, PartialEq)]
pub struct CollectionMenu {
    pub collection_id: String,
    pub x: f32,
    pub y: f32,
}

/// 一次读回来的东西。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shelf {
    pub collections: Vec<Collection>,
    pub folders: BTreeMap<String, FolderInfo>,
}

/// 改完以后接着做什么。
#[derive(Clone, Debug, PartialEq)]
pub enum Done {
    /// 改了名字、说明或图标。没存上时字留在原处。
    Dressed(Place, drafts::Words),
    /// 放进、拿出过素材，或者删了合集。
    Changed,
}

#[derive(Clone, Debug)]
pub enum CollectionMessage {
    Loaded {
        repo_id: String,
        seq: u64,
        result: Result<Shelf, String>,
    },
    Open(String),
    /// 展开或收起里面的合集。
    Toggle(String),
    OpenMenu(CollectionMenu),
    CloseMenu,
    /// 在这个合集里面新建一个，没有时在最外层。
    Create(Option<String>),
    Delete(String),
    /// 把选中的往后（真）或往前挪一张。
    Nudge(bool),
    Heading(HeadingMessage),
    Members(MembersMessage),
    /// 新建好了：打开它，名字等着改；是为了放 `assets` 建的就放进去，人留在原处。
    Created {
        repo_id: String,
        assets: Vec<String>,
        result: Result<Collection, String>,
    },
    Saved {
        repo_id: String,
        done: Done,
        result: Result<(), String>,
    },
    /// 次序记好了，或者没记成。
    Ordered {
        task_id: String,
        result: Result<(), String>,
    },
}

/// 交给后端的一次读写。
#[derive(Clone, Debug)]
pub(crate) enum CollectionEffect {
    Load {
        repo_id: String,
        seq: u64,
    },
    /// 新建一个合集，回来时交回它的编号，和建好以后要放进去的素材。
    Create(CollectionSaveRequest, Vec<String>),
    /// 这几件在哪几个合集里，和第几次问。
    Held(AssetCollectionsRequest, u64),
    Save(CollectionSaveRequest, Done),
    SetFolder(FolderInfoRequest, Done),
    SetMembers(CollectionMembersRequest),
    /// 改一次次序，用这个编号的后台任务做。
    Order {
        task_id: String,
        change: OrderChange,
    },
    Delete {
        repo_id: String,
        collection_id: String,
    },
}

#[derive(Clone, Debug, Default)]
pub struct CollectionsState {
    /// 清单是哪个资源库的。
    repo_id: Option<String>,
    shelf: Shelf,
    /// 读回来过，没有的合集才算真的没有了。
    loaded: bool,
    /// 最近一次读取的号，和读的时候摘要换过几次。
    seq: u64,
    revision: u64,
    /// 收起了里面的合集。
    folded: BTreeSet<String>,
    pub(crate) menu: Option<CollectionMenu>,
    pub(crate) heading: Heading,
    pub(crate) held: Held,
    pub(crate) picker: Picker,
    /// 换成手动次序以前，条件是按什么排的。
    plain_sort: Vec<SearchSort>,
    pub(crate) queue: queue::Queue,
    effects: Vec<CollectionEffect>,
}

pub(crate) fn collection_message(message: CollectionMessage) -> ShellMessage {
    ShellMessage::Collections(message)
}

impl CollectionsState {
    pub(crate) fn take_effects(&mut self) -> Vec<CollectionEffect> {
        std::mem::take(&mut self.effects)
    }

    pub(crate) fn list(&self) -> &[Collection] {
        &self.shelf.collections
    }

    pub(crate) fn get(&self, collection_id: &str) -> Option<&Collection> {
        let mut list = self.shelf.collections.iter();
        list.find(|item| item.collection_id == collection_id)
    }

    /// 文件夹写着什么，都没有时是 `None`。
    pub(crate) fn folder(&self, path: &str) -> Option<&FolderInfo> {
        self.shelf.folders.get(path)
    }

    /// 侧栏里从上到下的合集。
    pub(crate) fn rows(&self) -> Vec<tree::Placed<'_>> {
        tree::placed(&self.shelf.collections, &self.folded)
    }

    /// 全部合集照侧栏的先后，收起来的也在里面。
    pub(crate) fn rows_all(&self) -> Vec<tree::Placed<'_>> {
        tree::placed(&self.shelf.collections, &BTreeSet::new())
    }

    pub(crate) fn folded(&self, collection_id: &str) -> bool {
        self.folded.contains(collection_id)
    }

    /// 这个地方选了什么图标和颜色。
    pub(crate) fn look(&self, place: &Place) -> Look {
        match place {
            Place::Collection(id) => self.get(id).map(|item| Look::of(&item.icon, &item.color)),
            Place::Folder(path) => self
                .folder(path)
                .map(|info| Look::of(&info.icon, &info.color)),
        }
        .unwrap_or_default()
    }

    /// 重读整份清单，手上的先留着。
    pub(crate) fn reload(&mut self) {
        let Some(repo_id) = self.repo_id.clone() else {
            return;
        };
        self.seq += 1;
        self.effects.push(CollectionEffect::Load {
            repo_id,
            seq: self.seq,
        });
    }

    /// 验收场景和测试直接摆上一份清单。
    #[cfg(any(test, feature = "acceptance"))]
    pub(crate) fn show(&mut self, repo_id: &str, shelf: Shelf) {
        self.repo_id = Some(repo_id.into());
        self.shelf = shelf;
        self.loaded = true;
    }

    /// 展开到能看见它。
    fn unfold_to(&mut self, collection_id: &str) {
        for parent in tree::above(&self.shelf.collections, collection_id) {
            self.folded.remove(&parent);
        }
    }
}

/// 归约结束：换了资源库就清掉重读，没存的字先按原来的地方存，没存上的和没记好的次序留着；摘要重读过，数目可能变了，也重读。
pub(super) fn settle(model: &mut ShellViewModel) {
    heading::settle(model);
    let ready = model.workspace.startup.status == StartupStatus::Ready;
    let bound = model.sidebar.bound_repo_id().map(str::to_string);
    let bound = bound.filter(|_| ready && !model.navigation_locked());
    let revision = model.library.revision();
    let state = &mut model.collections;
    if state.repo_id != bound {
        *state = CollectionsState {
            repo_id: bound,
            seq: state.seq,
            revision,
            effects: std::mem::take(&mut state.effects),
            queue: std::mem::take(&mut state.queue),
            heading: state.heading.drafts_only(),
            ..CollectionsState::default()
        };
        state.reload();
    } else if state.revision != revision {
        state.revision = revision;
        state.reload();
    }
    let gone = |menu: &CollectionMenu| state.get(&menu.collection_id).is_none();
    if state.menu.as_ref().is_some_and(gone) {
        state.menu = None;
    }
    order::settle(model);
    members::settle(model);
}

pub(super) fn reduce(model: &mut ShellViewModel, message: CollectionMessage) {
    match message {
        CollectionMessage::Loaded {
            repo_id,
            seq,
            result,
        } => loaded(model, &repo_id, seq, result),
        CollectionMessage::Open(id) => view::open(model, &id),
        CollectionMessage::Toggle(id) => {
            if !model.collections.folded.remove(&id) {
                model.collections.folded.insert(id);
            }
        }
        CollectionMessage::OpenMenu(menu) => {
            if model.navigation_locked() {
                eprintln!("Nana 资源库缺失，不打开合集的菜单");
                return;
            }
            model.collections.menu = Some(menu);
        }
        CollectionMessage::CloseMenu => model.collections.menu = None,
        CollectionMessage::Create(parent) => create(model, parent),
        CollectionMessage::Delete(collection_id) => {
            model.collections.menu = None;
            let Some(repo_id) = writable_repo(model, "删合集") else {
                return;
            };
            let place = Place::Collection(collection_id.clone());
            model.collections.heading.forget(&place);
            model.collections.effects.push(CollectionEffect::Delete {
                repo_id,
                collection_id,
            });
        }
        CollectionMessage::Nudge(forward) => {
            if let Some(slot) = order::step(model, forward) {
                let paths = model.files.selected_paths().to_vec();
                order::arrange(model, &paths, &slot);
            }
        }
        CollectionMessage::Heading(message) => heading::reduce(model, message),
        CollectionMessage::Members(message) => members::reduce(model, message),
        CollectionMessage::Created {
            repo_id,
            assets,
            result,
        } => created(model, &repo_id, assets, result),
        CollectionMessage::Saved {
            repo_id,
            done,
            result,
        } => saved(model, &repo_id, done, result),
        CollectionMessage::Ordered { task_id, result } => queue::recorded(model, &task_id, result),
    }
}

/// 能改的资源库。没打开或者缺失时记一笔。
fn writable_repo(model: &ShellViewModel, what: &str) -> Option<String> {
    let repo_id = model.collections.repo_id.clone();
    if repo_id.is_none() || model.navigation_locked() {
        eprintln!("Nana 现在不能{what}：没有能用的资源库");
        return None;
    }
    repo_id
}

fn loaded(model: &mut ShellViewModel, repo_id: &str, seq: u64, result: Result<Shelf, String>) {
    let state = &mut model.collections;
    if state.repo_id.as_deref() != Some(repo_id) || state.seq != seq {
        eprintln!("Nana 丢掉过期的合集清单：{repo_id} 第 {seq} 次");
        return;
    }
    match result {
        Ok(shelf) => {
            state.shelf = shelf;
            state.loaded = true;
            state.keep_pending_order();
            view::leave_missing(model);
        }
        Err(error) => {
            eprintln!("Nana 读不出合集和文件夹说明：{error}");
            let message = format!("合集和文件夹说明没读出来：{error}");
            model.status.fail(FailureSource::Collections, message);
        }
    }
}

/// 新建一个空的，名字先用没占过的，建好以后打开它等着改名。
fn create(model: &mut ShellViewModel, parent: Option<String>) {
    model.collections.menu = None;
    let Some(repo_id) = writable_repo(model, "新建合集") else {
        return;
    };
    let name = tree::free_name(model.collections.list(), parent.as_deref());
    let request = CollectionSaveRequest {
        repo_id,
        parent_id: parent,
        name: Some(name),
        ..CollectionSaveRequest::default()
    };
    model
        .collections
        .effects
        .push(CollectionEffect::Create(request, Vec::new()));
}

/// 建好了：先放进手上的清单再打开，读回来以前也认得它。
fn created(
    model: &mut ShellViewModel,
    repo_id: &str,
    assets: Vec<String>,
    result: Result<Collection, String>,
) {
    let made = match result {
        Ok(made) => made,
        Err(error) => {
            eprintln!("Nana 合集没建成：{error}");
            let message = format!("合集没建成：{error}");
            model.status.fail(FailureSource::Collections, message);
            return;
        }
    };
    let state = &mut model.collections;
    if state.repo_id.as_deref() != Some(repo_id) {
        eprintln!("Nana 合集建好时已经换了资源库：{repo_id}");
        return;
    }
    let collection_id = made.collection_id.clone();
    state.shelf.collections.push(made);
    state.reload();
    if !assets.is_empty() {
        return members::put(model, &collection_id, assets);
    }
    view::open(model, &collection_id);
    model.collections.heading.name_focus += 1;
}

/// 改了这几类记录以后，手上的清单要重读。
pub(super) fn follows(record_kinds: &[String]) -> bool {
    let ours = [
        "collection",
        "collectionMembers",
        "placement",
        "placementOrder",
        "folderInfo",
    ];
    record_kinds
        .iter()
        .any(|kind| ours.contains(&kind.as_str()))
}

/// 存好了，或者没能存。不管成没成都重读一遍，手上先写进去的以后端为准。
fn saved(model: &mut ShellViewModel, repo_id: &str, done: Done, result: Result<(), String>) {
    let error = result.err();
    if let Some(error) = &error {
        eprintln!("Nana 合集或文件夹说明没改成：{error}");
    }
    let said = match &done {
        Done::Dressed(place, words) => {
            heading::dressed(model, repo_id, (place, words), error.as_deref())
        }
        Done::Changed => error.as_ref().map(|error| format!("没能改好：{error}")),
    };
    if let Some(message) = said {
        model.status.fail(FailureSource::Collections, message);
    }
    if model.collections.repo_id.as_deref() != Some(repo_id) {
        eprintln!("Nana 合集改好时已经换了资源库：{repo_id}");
        return;
    }
    // 正看着的那个的名单可能变了。
    if error.is_none() && done == Done::Changed && shown(model).is_some() {
        order::relist(model);
    }
    model.collections.reload();
}

#[cfg(test)]
mod tests;
