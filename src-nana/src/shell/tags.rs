//! 标签页：资源库里有哪些标签、分成哪几组、各有多少项，改名、换组、换颜色、合并和删除。
//!
//! 这里是状态、读取和「改一个标签的颜色和分组」这类马上做完的事；改名、合并、删除会动很多素材，
//! 是长任务，在 [`change`]。用户打的名字是旧名字时先问，在 [`old_name`]；拖标签在 [`drag`]。
//! 数据和服务见 `docs/api-design.md` 的 Tag API。
//!
//! 打到一半的字按「哪个资源库、改哪个标签的哪一处」记在 [`TagsState::drafts`] 里：点了别处、换了资源库
//! 再回来还在，写的时候也只写给它自己那个标签。

use std::collections::BTreeMap;

use crate::backend::services::repository::{
    ResolvedTag, TagChangePreview, TagChangePreviewRequest, TagChangeRequest, TagChangeResponse,
    TagDescription, TagEditResponse, TagEntry, TagGroupEntry, TagGroupSaveRequest, TagList,
    TagSaveRequest, UnfinishedTagChange,
};

use super::inspect::InspectMessage;
use super::operations;
use super::search_collate::compare_zh;
use super::status::FailureSource;
use super::{ShellMessage, ShellViewModel, WorkspacePanel};
use crate::backend::services::repository::{OperationAction, tag_key};

pub(crate) mod aside;
pub(crate) mod change;
pub(crate) mod change_card;
pub(crate) mod chips;
pub(crate) mod drag;
pub(crate) mod old_name;
pub(crate) mod old_name_view;
pub(crate) mod page;
mod palette;
mod picks;
#[cfg(test)]
mod tests;

/// 「并到别的标签」最多列几个，再多靠打字找。
const MERGE_CHOICES: usize = 8;

/// 一组里的标签怎么排。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TagOrder {
    /// 用得多的在前。
    #[default]
    Used,
    /// 按名字。
    Name,
}

/// 正在改哪一处。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum TagField {
    /// 标签的名字。
    Name,
    /// 并到哪个标签，字是用来找的。
    Merge,
    /// 换到哪一组，字是新组的名字。
    Group,
    Color,
    /// 标签组的名字和颜色，这时说的是组的编号。
    GroupName,
}

/// 哪个标签（或哪个组）的哪一处。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TagEditing {
    pub field: TagField,
    /// 标签的名字；[`TagField::GroupName`] 时是组的编号。
    pub of: String,
}

#[derive(Clone, Debug)]
pub enum TagsMessage {
    /// 出错以后再读一次。
    Reload,
    Loaded {
        generation: u64,
        result: Result<TagList, String>,
    },
    Described {
        repo_id: String,
        name: String,
        result: Result<TagDescription, String>,
    },
    SetOrder(TagOrder),
    /// 点一个标签；已经选着的再点一下就不选了。
    Select(String),
    Edit(TagField, String),
    CloseEdit(TagField, String),
    SetDraft(TagField, String, String),
    /// 打好了：改名、新建组或者改组名。
    Commit(TagField, String),
    /// 照这个标签筛。
    Look(String),
    SetColor(String, String),
    SetGroup(String, String),
    SetGroupColor(String, String),
    DeleteGroup(String),
    /// 不再把这个旧名字换成现在的。
    Keep(String),
    Edited {
        repo_id: String,
        /// 做成以后说的话。
        says: String,
        result: Result<TagEditResponse, String>,
    },
    Change(change::ChangeMessage),
    OldName(old_name::OldNameMessage),
    Drag(drag::DragSample),
}

/// 交给标签服务的事。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum TagsEffect {
    List {
        repo_id: String,
        generation: u64,
    },
    Describe {
        repo_id: String,
        name: String,
    },
    Preview {
        request: TagChangePreviewRequest,
        ask: u64,
    },
    Resolve {
        repo_id: String,
        name: String,
        ask: u64,
    },
    /// 用户就要这个旧名字：先断开，再照 `ask` 那次接着用它。
    KeepTyped {
        repo_id: String,
        name: String,
        ask: u64,
    },
    Edit {
        repo_id: String,
        edit: TagEdit,
        says: String,
    },
    Run(TagChangeRequest),
}

/// 马上做完的一次修改。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum TagEdit {
    Save(TagSaveRequest),
    SaveGroup(TagGroupSaveRequest),
    /// 新建一个组，把标签放进去。
    IntoNewGroup {
        group: TagGroupSaveRequest,
        name: String,
    },
    DeleteGroup(String),
    Keep(String),
}

/// 刚做成的一件事：说的话，和撤它用的编号。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Done {
    pub says: String,
    pub operation_id: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct TagsState {
    list: Option<TagList>,
    loading: bool,
    error: String,
    /// 读取的代次：换了资源库、又读了一次以后，先前的结果丢掉。
    generation: u64,
    pub(crate) order: TagOrder,
    selected: Option<String>,
    detail: Option<TagDescription>,
    editing: Option<TagEditing>,
    /// 打到一半的字，键里带着资源库。
    drafts: BTreeMap<(String, TagEditing), String>,
    done: Option<Done>,
    pub(crate) change: change::ChangeState,
    pub(crate) old_name: old_name::OldNameState,
    pub(crate) drag: drag::DragState,
    effects: Vec<TagsEffect>,
}

impl TagsState {
    pub(crate) fn take_effects(&mut self) -> Vec<TagsEffect> {
        std::mem::take(&mut self.effects)
    }

    /// 换了资源库：收掉上一个的内容。正在跑的和打到一半的字都记着是哪个资源库的，留着。
    pub(super) fn clear(&mut self) {
        let old = std::mem::take(self);
        self.generation = old.generation.wrapping_add(1);
        self.order = old.order;
        self.drafts = old.drafts;
        self.effects = old.effects;
        self.change = old.change.left_repository();
        self.old_name = old.old_name.left_repository();
    }

    pub(crate) fn list(&self) -> Option<&TagList> {
        self.list.as_ref()
    }

    /// 一共几个标签，还没读回来时不知道。
    pub(crate) fn count(&self) -> Option<usize> {
        self.list.as_ref().map(|list| list.tags.len())
    }

    pub(crate) fn tag(&self, name: &str) -> Option<&TagEntry> {
        self.list.as_ref()?.tags.iter().find(|tag| tag.name == name)
    }

    /// 和打的字是同一个标签的，照后端的规则比，不分大小写。
    pub(crate) fn same_tag(&self, typed: &str) -> Option<&TagEntry> {
        let key = tag_key(typed);
        let mut tags = self.list.as_ref()?.tags.iter();
        tags.find(|tag| tag_key(&tag.name) == key)
    }

    pub(crate) fn group(&self, group_id: &str) -> Option<&TagGroupEntry> {
        let groups = &self.list.as_ref()?.groups;
        groups.iter().find(|group| group.group_id == group_id)
    }

    pub(crate) fn unfinished(&self) -> &[UnfinishedTagChange] {
        self.list
            .as_ref()
            .map_or(&[], |list| list.unfinished.as_slice())
    }

    pub(crate) fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// 选着的标签用在哪，还没读回来时没有。
    pub(crate) fn detail(&self) -> Option<&TagDescription> {
        let detail = self.detail.as_ref()?;
        (self.selected.as_ref() == Some(&detail.name)).then_some(detail)
    }

    pub(crate) fn editing(&self) -> Option<&TagEditing> {
        self.editing.as_ref()
    }

    pub(crate) fn loading(&self) -> bool {
        self.loading
    }

    pub(crate) fn error(&self) -> &str {
        &self.error
    }

    pub(crate) fn done(&self) -> Option<&Done> {
        self.done.as_ref()
    }

    /// 最近一次读取的代次，场景和测试按它交回结果。
    #[cfg(any(test, feature = "acceptance"))]
    pub(super) fn generation(&self) -> u64 {
        self.generation
    }

    /// 读一遍标签。已经有内容时留着旧的，读回来再换。
    fn load(&mut self, repo_id: &str) {
        self.generation = self.generation.wrapping_add(1);
        self.loading = true;
        self.effects.push(TagsEffect::List {
            repo_id: repo_id.to_string(),
            generation: self.generation,
        });
    }

    fn describe(&mut self, repo_id: &str) {
        if let Some(name) = self.selected.clone() {
            self.effects.push(TagsEffect::Describe {
                repo_id: repo_id.to_string(),
                name,
            });
        }
    }

    /// 选着的换一个，正在改的那一处收起，字留在草稿里。
    fn choose(&mut self, repo_id: &str, name: Option<String>) {
        if self.selected == name {
            return;
        }
        self.selected = name;
        self.detail = None;
        self.editing = None;
        self.describe(repo_id);
    }
}

pub(crate) fn tags_message(message: TagsMessage) -> ShellMessage {
    ShellMessage::Tags(message)
}

impl ShellViewModel {
    /// 重读标签：摘要到了、撤完一件、改完以后调。侧栏的个数也读它，不在标签页也读。
    pub(super) fn reload_tags(&mut self) {
        if let Some(repo_id) = self.workspace.active_repo_id.clone() {
            self.tags.load(&repo_id);
        }
    }
}

/// 草稿的键。没有打开资源库时没有。
fn draft_key(model: &ShellViewModel, field: TagField, of: &str) -> Option<(String, TagEditing)> {
    let repo_id = model.workspace.active_repo_id.clone()?;
    let of = of.to_string();
    Some((repo_id, TagEditing { field, of }))
}

/// 这一处现在该写什么：打到一半的字，没有时改名先写着原来的名字。
pub(crate) fn draft(model: &ShellViewModel, field: TagField, of: &str) -> String {
    let typed = draft_key(model, field, of).and_then(|key| model.tags.drafts.get(&key).cloned());
    typed.unwrap_or_else(|| match field {
        TagField::Name => of.to_string(),
        TagField::GroupName => {
            let group = model.tags.group(of);
            group.map(|group| group.name.clone()).unwrap_or_default()
        }
        TagField::Merge | TagField::Group | TagField::Color => String::new(),
    })
}

fn forget_draft(model: &mut ShellViewModel, field: TagField, of: &str) {
    if let Some(key) = draft_key(model, field, of) {
        model.tags.drafts.remove(&key);
    }
}

pub(super) fn reduce(model: &mut ShellViewModel, message: TagsMessage) {
    // 换资源库以前的结果由各自的编号和代次挡住；用户点的一定是眼前这个资源库的。
    let repo_id = model.workspace.active_repo_id.clone().unwrap_or_default();
    match message {
        TagsMessage::Reload => model.reload_tags(),
        TagsMessage::Loaded { generation, result } => loaded(model, &repo_id, generation, result),
        TagsMessage::Described {
            repo_id: of,
            name,
            result,
        } => {
            if of != repo_id || model.tags.selected.as_ref() != Some(&name) {
                eprintln!("Nana 读回来时已经不看这个标签了：{name}");
                return;
            }
            match result {
                Ok(detail) => model.tags.detail = Some(detail),
                Err(error) => {
                    let message = format!("读不出「{name}」用在哪：{error}");
                    model.status.fail(FailureSource::Tags, message);
                }
            }
        }
        TagsMessage::SetOrder(order) => model.tags.order = order,
        TagsMessage::Select(name) => {
            let same = model.tags.selected.as_ref() == Some(&name);
            model.tags.choose(&repo_id, (!same).then_some(name));
        }
        TagsMessage::Edit(field, of) => model.tags.editing = Some(TagEditing { field, of }),
        TagsMessage::CloseEdit(field, of) => {
            // 点另一处时那边先打开、这边才报收起，只收自己。
            if model.tags.editing == Some(TagEditing { field, of }) {
                model.tags.editing = None;
                model.tags.old_name.close();
            }
        }
        TagsMessage::SetDraft(field, of, text) => {
            if field == TagField::Name {
                let place = old_name::Place::Rename(of.clone());
                model.tags.old_name.retyped(&place, &text);
            }
            if let Some(key) = draft_key(model, field, &of) {
                model.tags.drafts.insert(key, text);
            }
        }
        TagsMessage::Commit(field, of) => commit(model, field, of),
        TagsMessage::Look(name) => look(model, name),
        TagsMessage::SetColor(name, color) => {
            let request = TagSaveRequest {
                repo_id,
                name: name.clone(),
                color: Some(color),
                ..TagSaveRequest::default()
            };
            let says = format!("刚换了「{name}」的颜色");
            edit(model, TagEdit::Save(request), says);
        }
        TagsMessage::SetGroup(name, group_id) => set_group(model, name, group_id),
        TagsMessage::SetGroupColor(group_id, color) => {
            let request = TagGroupSaveRequest {
                repo_id,
                group_id: Some(group_id.clone()),
                color: Some(color),
                ..TagGroupSaveRequest::default()
            };
            let says = format!("刚换了「{}」组的颜色", group_name(model, &group_id));
            edit(model, TagEdit::SaveGroup(request), says);
        }
        TagsMessage::DeleteGroup(group_id) => {
            let says = format!("刚拆掉「{}」组", group_name(model, &group_id));
            edit(model, TagEdit::DeleteGroup(group_id), says);
        }
        TagsMessage::Keep(name) => {
            let says = format!("以后再收到「{name}」不换了");
            edit(model, TagEdit::Keep(name), says);
        }
        TagsMessage::Edited {
            repo_id: of,
            says,
            result,
        } => edited(model, &of, says, result),
        TagsMessage::Change(message) => change::reduce(model, message),
        TagsMessage::OldName(message) => old_name::reduce(model, message),
        TagsMessage::Drag(sample) => model.tags.drag.note(sample),
    }
}

fn group_name(model: &ShellViewModel, group_id: &str) -> String {
    let group = model.tags.group(group_id);
    group.map(|group| group.name.clone()).unwrap_or_default()
}

/// 读回来了。选着的已经没有了就不选，还在的重读它用在哪。
fn loaded(
    model: &mut ShellViewModel,
    repo_id: &str,
    generation: u64,
    result: Result<TagList, String>,
) {
    let state = &mut model.tags;
    if generation != state.generation {
        eprintln!("Nana 丢掉过期的标签列表：第 {generation} 次读取");
        return;
    }
    state.loading = false;
    match result {
        Ok(list) => {
            state.error.clear();
            let selected = state.selected.as_ref();
            let left = selected.is_some_and(|name| !list.tags.iter().any(|tag| &tag.name == name));
            state.list = Some(list);
            if left {
                state.choose(repo_id, None);
            } else if model.workspace.panel == WorkspacePanel::Tags {
                state.describe(repo_id);
            }
        }
        Err(error) => {
            eprintln!("Nana 读取标签失败：{error}");
            state.error = error;
        }
    }
}

/// 打好了。改名走长任务，组名和新组马上存。
fn commit(model: &mut ShellViewModel, field: TagField, of: String) {
    let typed = draft(model, field, &of).trim().to_string();
    let repo_id = model.workspace.active_repo_id.clone().unwrap_or_default();
    match field {
        TagField::Name => return change::rename(model, of, typed),
        TagField::Group if !typed.is_empty() => {
            let groups = model.tags.list.iter().flat_map(|list| &list.groups);
            let same = groups.clone().find(|group| group.name == typed);
            if let Some(group_id) = same.map(|group| group.group_id.clone()) {
                set_group(model, of.clone(), group_id);
            } else {
                let group = TagGroupSaveRequest {
                    repo_id,
                    name: Some(typed.clone()),
                    ..TagGroupSaveRequest::default()
                };
                let says = format!("刚把「{of}」放进新的「{typed}」组");
                let name = of.clone();
                edit(model, TagEdit::IntoNewGroup { group, name }, says);
            }
        }
        TagField::GroupName => {
            let before = group_name(model, &of);
            if !typed.is_empty() && typed != before {
                let request = TagGroupSaveRequest {
                    repo_id,
                    group_id: Some(of.clone()),
                    name: Some(typed.clone()),
                    ..TagGroupSaveRequest::default()
                };
                let says = format!("刚把「{before}」组改名叫「{typed}」");
                edit(model, TagEdit::SaveGroup(request), says);
            }
        }
        TagField::Merge => {
            // 回车就是并到最前面那个。
            let first = merge_choices(model, &of)
                .first()
                .map(|tag| tag.name.clone());
            if let Some(into) = first {
                forget_draft(model, field, &of);
                let into = Some(into);
                change::reduce(model, change::ChangeMessage::Ask { from: of, into });
            }
            return;
        }
        TagField::Group | TagField::Color => return,
    }
    forget_draft(model, field, &of);
    if model.tags.editing == Some(TagEditing { field, of }) {
        model.tags.editing = None;
    }
}

/// 能并过去的标签，照打的字找，用得多的在前。
pub(crate) fn merge_choices<'a>(model: &'a ShellViewModel, of: &str) -> Vec<&'a TagEntry> {
    let typed = draft(model, TagField::Merge, of).trim().to_lowercase();
    let tags = model.tags.list.iter().flat_map(|list| &list.tags);
    let mut tags = tags
        .filter(|tag| tag.name != of && tag.name.to_lowercase().contains(&typed))
        .collect::<Vec<_>>();
    sort(&mut tags, TagOrder::Used);
    tags.truncate(MERGE_CHOICES);
    tags
}

/// 照 `order` 排：用得多的在前，一样多按名字。
pub(crate) fn sort(tags: &mut [&TagEntry], order: TagOrder) {
    tags.sort_by(|left, right| {
        let used = match order {
            TagOrder::Used => right.count.cmp(&left.count),
            TagOrder::Name => std::cmp::Ordering::Equal,
        };
        used.then_with(|| compare_zh(&left.name, &right.name))
    });
}

/// 换到另一组；`group_id` 空时拿出来，不属于哪组。
fn set_group(model: &mut ShellViewModel, name: String, group_id: String) {
    let now = model.tags.tag(&name).map(|tag| tag.group_id.clone());
    if now.map(Option::unwrap_or_default).as_ref() == Some(&group_id) {
        model.tags.editing = None;
        return;
    }
    let says = match group_id.is_empty() {
        true => format!("刚把「{name}」从组里拿出来"),
        false => format!("刚把「{name}」放进「{}」组", group_name(model, &group_id)),
    };
    let request = TagSaveRequest {
        repo_id: model.workspace.active_repo_id.clone().unwrap_or_default(),
        name,
        group_id: Some(group_id),
        ..TagSaveRequest::default()
    };
    edit(model, TagEdit::Save(request), says);
}

fn edit(model: &mut ShellViewModel, edit: TagEdit, says: String) {
    let Some(repo_id) = model.workspace.active_repo_id.clone() else {
        eprintln!("Nana 没有打开资源库，不改标签：{edit:?}");
        return;
    };
    if !matches!(
        model.tags.editing,
        Some(TagEditing {
            field: TagField::GroupName,
            ..
        })
    ) {
        model.tags.editing = None;
    }
    model.tags.done = None;
    model.tags.effects.push(TagsEffect::Edit {
        repo_id,
        edit,
        says,
    });
}

fn edited(
    model: &mut ShellViewModel,
    repo_id: &str,
    says: String,
    result: Result<TagEditResponse, String>,
) {
    if model.workspace.active_repo_id.as_deref() != Some(repo_id) {
        eprintln!("Nana 改标签的结果回来时已经换了资源库：{repo_id}，{result:?}");
        return;
    }
    match result {
        // 什么都没变时没有编号，也不用说。
        Ok(response) => {
            let operation_id = response.operation_id;
            model.tags.done = operation_id.map(|operation_id| Done {
                says,
                operation_id: Some(operation_id),
            });
        }
        Err(error) => {
            let message = format!("没能改好标签：{error}");
            model.status.fail(FailureSource::Tags, message);
        }
    }
    model.reload_tags();
}

/// 照这个标签筛，别的条件都去掉：看的就是用着它的那些。
fn look(model: &mut ShellViewModel, name: String) {
    let ui = &mut model.inspect.search_ui;
    ui.everywhere = false;
    ui.filter.narrow(String::new());
    model.inspect.criteria.items.clear();
    model.reduce(ShellMessage::Inspect(InspectMessage::ToggleValue {
        field: super::conditions::fields::TAGS.into(),
        value: name,
    }));
}

/// 撤一件标签上的事。现在不行时写进状态区。
fn undo(model: &mut ShellViewModel, operation_id: String) {
    let started = operations::start(
        model,
        OperationAction::Undo,
        operation_id,
        false,
        Default::default(),
    );
    if let Err(error) = started {
        eprintln!("Nana 现在不能撤销标签的修改：{error}");
        model.status.warn(FailureSource::Operation, error);
    }
}

/// 撤完或重做完了：说着它的那句话收掉，标签重读。
pub(super) fn undone(model: &mut ShellViewModel, operation_id: &str) {
    let told = model.tags.done.as_ref();
    if told.is_some_and(|done| done.operation_id.as_deref() == Some(operation_id)) {
        model.tags.done = None;
    }
}

/// 改名、合并、删除和撤销会连带改掉别处的记录：照 `kinds` 重读看得见的那些；`None` 是不知道动了哪些，都读。
pub(super) fn reread_records(model: &mut ShellViewModel, repo_id: &str, kinds: Option<&[String]>) {
    let has = |wanted: &[&str]| {
        kinds.is_none_or(|kinds| kinds.iter().any(|kind| wanted.contains(&kind.as_str())))
    };
    if has(&["tagInfo", "tagGroup", "tagGroupMember"]) {
        model.reload_tags();
    }
    if has(&["smartFolder"]) {
        model.sidebar.reload_smart_folders(repo_id);
        model.sidebar.requery_quietly();
    }
    if has(&["folderTags", "watchTags"]) {
        model.watch.reload();
    }
    if has(&["action"]) {
        model.admin.queue_actions(Some(repo_id.to_string()));
    }
}

/// 归约结束：进了这一页而还没有内容就读，别的程序改标签改完了也重读。
pub(super) fn settle(model: &mut ShellViewModel) {
    change::follow_task(model);
    old_name::settle(model);
    let state = &model.tags;
    let shown = model.workspace.panel == WorkspacePanel::Tags;
    let unread = state.list.is_none() && !state.loading && state.error.is_empty();
    if shown && unread && model.workspace.content_loaded() {
        model.reload_tags();
    }
}

/// 这一页要画的缩略图，和文件列表走同一条解码的路。
pub(super) fn covers(model: &ShellViewModel) -> Vec<String> {
    if model.workspace.panel != WorkspacePanel::Tags {
        return Vec::new();
    }
    let samples = model.tags.detail().into_iter();
    let samples = samples.flat_map(|detail| &detail.used.samples);
    let failed = change::failed_assets(model).filter_map(|asset| asset.thumbnail_path.clone());
    samples
        .filter_map(|sample| sample.thumbnail_path.clone())
        .chain(failed)
        .collect()
}

/// 用户打的名字解析好了没有，见 [`old_name`]。
pub(crate) type Resolved = Result<ResolvedTag, String>;
/// 动手以前看会改掉什么。
pub(crate) type Previewed = Result<TagChangePreview, String>;
/// 长任务的结果。
pub(crate) type Changed = Result<TagChangeResponse, String>;
