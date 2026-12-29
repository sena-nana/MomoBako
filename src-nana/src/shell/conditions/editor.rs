//! 正在改的那一条条件：在搜索框里还是在智能文件夹里、改的是哪一条、有哪些取值可挑。
//!
//! 打开时把整列条件抄一份来改，每改一步就把填好的部分写回去，马上生效；还没填好的只留在这一份里，
//! 收起时没填好就不要了。写回去的和别处后来改出来的不一样时，这一份作废。
//!
//! 可挑的取值和数值的分布由后端数，范围是去掉正在改的这一条以后剩下的条件。只收最近一次的答复。

use serde_json::{Value, json};

use super::super::inspect::InspectEffect;
use super::super::inspect::search::finder;
use super::super::workspace::WorkspacePanel;
use super::super::{ShellMessage, ShellViewModel};
use super::fields::{self, Control};
use super::{Path, items_of};
use crate::backend::services::repository::{
    Condition, EntryScope, FieldCondition, FieldProfile, FieldProfileRequest,
};

/// 取值最多列这么多，再多就让人打字。
pub(crate) const VALUES: usize = 60;

/// 改的是哪里的条件。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    /// 搜索框里的。
    Search,
    /// 这个智能文件夹的。
    Smart(String),
}

/// 有、没有，或者根本没写这个字段。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Wanted {
    Yes,
    No,
    Missing,
}

/// 条件编辑的动作。
#[derive(Clone, Debug)]
pub enum EditorMessage {
    /// 点了一条条件。
    Edit {
        place: Place,
        path: Path,
    },
    /// 再加一条，先挑好字段。
    Add {
        place: Place,
        field: String,
    },
    Close,
    /// 挑或不挑一个取值。
    Toggle(String),
    Want(Wanted),
    SetFrom(String),
    SetTo(String),
    /// 数值和时间的两头打完了。
    CommitRange,
    /// 拖滑块或点了一档，空着的一头不限。
    Range {
        from: Option<f64>,
        to: Option<f64>,
    },
    /// 最近几天。
    Recent(f64),
    SetText(String),
    CommitText,
    /// 和旁边的一条有一个就行。
    Either,
    /// 从「或」里拿出来。
    Also,
    Remove,
    /// 不打开就去掉一条。
    RemoveAt {
        place: Place,
        path: Path,
    },
    Loaded {
        generation: u64,
        result: Result<FieldProfile, String>,
    },
    Retry,
}

/// 编辑状态，同时只改一条。
#[derive(Clone, Debug, Default)]
pub struct EditorState {
    pub(crate) editing: Option<Editing>,
    generation: u64,
}

/// 正在改的一条。
#[derive(Clone, Debug)]
pub(crate) struct Editing {
    pub place: Place,
    /// 抄来改的整列，里面可以有没填好的。
    pub items: Vec<Condition>,
    pub path: Path,
    /// 已经写回去的，填好的部分。
    applied: Vec<Condition>,
    /// 两个输入框里的字：数值和时间的两头。
    pub from: String,
    pub to: String,
    pub text: String,
    /// 打了字还没算数的是哪几个输入框。
    typed: Typed,
    /// 打的字看不懂时的说明。
    pub wrong: String,
    pub profile: Option<FieldProfile>,
    asked: Option<FieldProfileRequest>,
    pub loading: bool,
    pub error: String,
}

/// 哪几个输入框打过字。没打过的一头显示的是四舍五入过的，写回去时用原来的值。
#[derive(Clone, Copy, Debug, Default)]
struct Typed {
    from: bool,
    to: bool,
    text: bool,
}

impl Editing {
    fn new(place: Place, items: Vec<Condition>, applied: Vec<Condition>, path: Path) -> Self {
        let mut editing = Self {
            place,
            items,
            path,
            applied,
            from: String::new(),
            to: String::new(),
            text: String::new(),
            typed: Typed::default(),
            wrong: String::new(),
            profile: None,
            asked: None,
            loading: false,
            error: String::new(),
        };
        editing.show_leaf();
        editing
    }

    pub(crate) fn leaf(&self) -> Option<&FieldCondition> {
        super::leaf(&self.items, &self.path)
    }

    pub(crate) fn control(&self) -> Option<Control> {
        Some(fields::control(self.leaf()?, self.profile.as_ref()))
    }

    pub(crate) fn wanted(&self) -> Wanted {
        let negated = super::negated(&self.items, &self.path);
        match self.leaf().map(|leaf| leaf.op.as_str()) {
            Some("empty") if !negated => Wanted::Missing,
            Some("present") if negated => Wanted::Missing,
            Some("empty") => Wanted::Yes,
            _ if negated => Wanted::No,
            _ => Wanted::Yes,
        }
    }

    /// 输入框换成这一条现在的值。
    fn show_leaf(&mut self) {
        self.typed = Typed::default();
        self.wrong.clear();
        self.from.clear();
        self.to.clear();
        self.text.clear();
        let Some(leaf) = self.leaf().cloned() else {
            return;
        };
        match self.control() {
            Some(Control::Number(unit)) => {
                let (from, to) = fields::bounds(&leaf);
                let number = |value: &Value| {
                    let read = value
                        .as_f64()
                        .or_else(|| value.as_str()?.trim().parse::<f64>().ok());
                    read.map(|value| unit.text(value)).unwrap_or_default()
                };
                (self.from, self.to) = (number(&from), number(&to));
            }
            Some(Control::Time) => {
                let (from, to) = fields::bounds(&leaf);
                let day = |value: &Value| {
                    let text = value.as_str().unwrap_or_default();
                    text.get(..10).unwrap_or(text).to_string()
                };
                (self.from, self.to) = (day(&from), day(&to));
            }
            Some(Control::Text) => {
                self.text = fields::values(&leaf).into_iter().next().unwrap_or_default();
            }
            Some(Control::Values) | None => {}
        }
    }

    fn set_leaf(&mut self, leaf: FieldCondition) {
        super::replace(&mut self.items, &self.path, Condition::Field(leaf));
        self.show_leaf();
    }

    /// 挑或不挑一个取值。原来写的是「没写」时换成从取值里挑。
    fn toggle(&mut self, value: &str) {
        let Some(mut leaf) = self.leaf().cloned() else {
            return;
        };
        let op = fields::choosing_op(&leaf.field);
        let mut values = if leaf.op == op {
            fields::values(&leaf)
        } else {
            Vec::new()
        };
        let same = |other: &String| other.to_lowercase() == value.to_lowercase();
        if values.iter().any(same) {
            values.retain(|other| !same(other));
        } else {
            values.push(value.into());
        }
        leaf.op = op.into();
        leaf.value = values.into();
        self.set_leaf(leaf);
    }

    fn want(&mut self, wanted: Wanted) {
        if self.wanted() == wanted {
            return;
        }
        let Some(mut leaf) = self.leaf().cloned() else {
            return;
        };
        let blank = fields::blank(&leaf.field);
        let unset = matches!(leaf.op.as_str(), "empty" | "present");
        if wanted == Wanted::Missing {
            leaf.op = "empty".into();
            leaf.value = Value::Null;
        } else if unset {
            leaf = blank;
        }
        super::replace(&mut self.items, &self.path, Condition::Field(leaf));
        self.path = super::negate(&mut self.items, &self.path, wanted == Wanted::No);
        self.show_leaf();
    }

    /// 照输入框里的两头写。看不懂时说明白，条件不动；没打过字时也不动，显示的数是四舍五入过的。
    fn commit_range(&mut self) {
        let typed = self.typed;
        if !typed.from && !typed.to {
            return;
        }
        let Some(leaf) = self.leaf().cloned() else {
            return;
        };
        let kept = fields::bounds(&leaf);
        let control = self.control();
        let read = |text: &str, end: bool| match control {
            Some(Control::Number(unit)) => unit.read(text).map(|value| json!(value)),
            _ => fields::read_day(text, end).map(|day| json!(day)),
        };
        let pick = |typed: bool, text: &str, kept: Value, end: bool| {
            if typed { read(text, end) } else { Ok(kept) }
        };
        if !matches!(control, Some(Control::Number(_) | Control::Time)) {
            return;
        }
        let read = pick(typed.from, &self.from, kept.0, false).and_then(|from| {
            let to = pick(typed.to, &self.to, kept.1, true)?;
            Ok(if fields::after(&from, &to) {
                (to, from)
            } else {
                (from, to)
            })
        });
        match read {
            Ok((from, to)) => self.set_leaf(fields::between(&leaf.field, from, to)),
            Err(wrong) => self.wrong = wrong,
        }
    }

    /// 打的字算数。取值太多时从里面挑不到，打出来的字也是一个取值。
    fn commit_text(&mut self) {
        if !self.typed.text {
            return;
        }
        let text = self.text.trim().to_string();
        if self.control() == Some(Control::Values) {
            if !text.is_empty() {
                self.toggle(&text);
            }
        } else if let Some(mut leaf) = self.leaf().cloned() {
            leaf.op = "contains".into();
            leaf.value = json!(text);
            self.set_leaf(leaf);
        }
    }

    /// 收起以前把打了一半的字算上。从取值里挑的不算，那里要按回车。
    fn finish(&mut self) {
        match self.control() {
            Some(Control::Number(_) | Control::Time) => self.commit_range(),
            Some(Control::Text) => self.commit_text(),
            Some(Control::Values) | None => {}
        }
    }

    /// 去掉正在改的这一条以后剩下的条件，它在「或」里时整组都不算。
    fn others(&self) -> Vec<Condition> {
        let mut items = self.items.clone();
        let whole = self.path[..1].to_vec();
        let grouped = matches!(super::at(&items, &whole), Some(Condition::Any(_)));
        super::remove(&mut items, if grouped { &whole } else { &self.path });
        super::prune(&mut items);
        items
    }
}

/// 这里现在写着哪些条件，正在改时连没填好的也有。
pub(crate) fn items(model: &ShellViewModel, place: &Place) -> Vec<Condition> {
    match editing(model, place) {
        Some(editing) => editing.items.clone(),
        None => committed(model, place),
    }
}

/// 正在改这里的哪一条。
pub(crate) fn editing<'a>(model: &'a ShellViewModel, place: &Place) -> Option<&'a Editing> {
    model
        .conditions
        .editing
        .as_ref()
        .filter(|editing| editing.place == *place)
}

/// 已经生效的条件。
fn committed(model: &ShellViewModel, place: &Place) -> Vec<Condition> {
    match place {
        Place::Search => model.inspect.criteria.items.clone(),
        Place::Smart(id) => model
            .sidebar
            .smart_folder(id)
            .map(|folder| items_of(folder.query.condition.clone()))
            .unwrap_or_default(),
    }
}

/// 条件编辑的归约。
pub(in crate::shell) fn reduce(model: &mut ShellViewModel, message: EditorMessage) {
    match message {
        EditorMessage::Edit { place, path } => open(model, place, path),
        EditorMessage::Add { place, field } => add(model, place, &field),
        EditorMessage::Close => {
            finish(model);
            model.conditions.editing = None;
        }
        EditorMessage::RemoveAt { place, path } => {
            finish(model);
            // 位置按界面上列的算，没填好的也占着一个。
            let mut items = items(model, &place);
            model.conditions.editing = None;
            super::remove(&mut items, &path);
            write(model, &place, items);
        }
        EditorMessage::Loaded { generation, result } => note_loaded(model, generation, result),
        // 打了一个字，等打完才算数。
        EditorMessage::SetFrom(text) => change(model, |editing| {
            editing.typed.from = true;
            editing.from = text;
        }),
        EditorMessage::SetTo(text) => change(model, |editing| {
            editing.typed.to = true;
            editing.to = text;
        }),
        EditorMessage::SetText(text) => change(model, |editing| {
            editing.typed.text = true;
            editing.text = text;
        }),
        EditorMessage::Retry => change(model, |editing| editing.asked = None),
        EditorMessage::Toggle(value) => change(model, |editing| editing.toggle(&value)),
        EditorMessage::Want(wanted) => change(model, |editing| editing.want(wanted)),
        // 离开输入框的事件可能在收起以后才到，收起时已经算过了。
        EditorMessage::CommitRange | EditorMessage::CommitText
            if model.conditions.editing.is_none() => {}
        EditorMessage::CommitRange => change(model, Editing::commit_range),
        EditorMessage::Range { from, to } => change(model, |editing| {
            if let Some(leaf) = editing.leaf() {
                let leaf = fields::between(&leaf.field, json!(from), json!(to));
                editing.set_leaf(leaf);
            }
        }),
        EditorMessage::Recent(days) => change(model, |editing| {
            if let Some(mut leaf) = editing.leaf().cloned() {
                leaf.op = "withinDays".into();
                leaf.value = json!(days);
                editing.set_leaf(leaf);
            }
        }),
        EditorMessage::CommitText => change(model, Editing::commit_text),
        EditorMessage::Either => change(model, |editing| {
            if let Some(path) = super::either(&mut editing.items, &editing.path) {
                editing.path = path;
            }
        }),
        EditorMessage::Also => change(model, |editing| {
            editing.path = super::also(&mut editing.items, &editing.path);
        }),
        EditorMessage::Remove => {
            if let Some(mut editing) = model.conditions.editing.take() {
                super::remove(&mut editing.items, &editing.path);
                write(model, &editing.place, editing.items);
            }
        }
    }
}

/// 换到别处以前，正在改的这一条先把打了一半的字算上。
fn finish(model: &mut ShellViewModel) {
    if model.conditions.editing.is_some() {
        change(model, Editing::finish);
    }
}

fn open(model: &mut ShellViewModel, place: Place, path: Path) {
    finish(model);
    // 已经开着的照它里面的次序算，没填好的也占着一个位置。
    let items = items(model, &place);
    let path = super::first_leaf(&items, &path);
    if super::at(&items, &path).is_none() {
        eprintln!("Nana 要改的条件已经不在：{path:?}");
        return;
    }
    model.conditions.editing = None;
    if place == Place::Search {
        finder::hide_panel(model);
    }
    let applied = committed(model, &place);
    model.conditions.editing = Some(Editing::new(place, items, applied, path));
}

fn add(model: &mut ShellViewModel, place: Place, field: &str) {
    if model.workspace.active_repo_id.is_none() {
        eprintln!("Nana 没有打开资源库，不加条件");
        return;
    }
    finish(model);
    model.conditions.editing = None;
    if place == Place::Search {
        finder::hide_panel(model);
    }
    let applied = committed(model, &place);
    let mut items = applied.clone();
    items.push(Condition::Field(fields::blank(field)));
    let path = vec![items.len() - 1];
    model.conditions.editing = Some(Editing::new(place, items, applied, path));
}

/// 改正在编辑的这一条，填好的部分有变化就写回去。
fn change(model: &mut ShellViewModel, change: impl FnOnce(&mut Editing)) {
    let Some(editing) = &mut model.conditions.editing else {
        eprintln!("Nana 没有正在改的条件，不处理这一步");
        return;
    };
    change(editing);
    let mut ready = editing.items.clone();
    super::prune(&mut ready);
    if ready == editing.applied {
        return;
    }
    editing.applied.clone_from(&ready);
    let place = editing.place.clone();
    write(model, &place, ready);
}

/// 条件写回它所在的地方，马上重新查。
fn write(model: &mut ShellViewModel, place: &Place, mut items: Vec<Condition>) {
    super::prune(&mut items);
    match place {
        Place::Search => {
            model.inspect.criteria.items = items;
            finder::rerun(model);
        }
        Place::Smart(id) => model.sidebar.set_smart_condition(id, Condition::all(items)),
    }
}

fn note_loaded(model: &mut ShellViewModel, generation: u64, result: Result<FieldProfile, String>) {
    let state = &mut model.conditions;
    let current = generation == state.generation;
    let Some(editing) = state.editing.as_mut().filter(|_| current) else {
        eprintln!("Nana 忽略过期的字段取值");
        return;
    };
    editing.loading = false;
    match result {
        Ok(profile) => {
            let before = editing.control();
            editing.profile = Some(profile);
            // 新加的元数据字段这时才知道它记的是数。
            if editing.control() != before {
                if let Some(leaf) = editing.leaf().filter(|leaf| !fields::complete(leaf)) {
                    let field = leaf.field.clone();
                    if let Some(Control::Number(_)) = editing.control() {
                        editing.set_leaf(fields::between(&field, Value::Null, Value::Null));
                    }
                }
            }
        }
        Err(error) => {
            eprintln!("Nana 读取字段的取值失败：{error}");
            editing.error = error;
        }
    }
}

/// 归约结束：条件在别处变过、或者已经看不到它了就收起；范围变了重新数取值。
pub(in crate::shell) fn settle(model: &mut ShellViewModel) {
    let Some(editing) = &model.conditions.editing else {
        return;
    };
    let visible = match &editing.place {
        Place::Search => true,
        Place::Smart(id) => {
            model.workspace.panel == WorkspacePanel::SmartFolder
                && model.sidebar.active_smart_folder_id.as_ref() == Some(id)
        }
    };
    if !visible
        || model.workspace.active_repo_id.is_none()
        || committed(model, &editing.place) != editing.applied
    {
        model.conditions.editing = None;
        return;
    }
    ask(model);
}

fn ask(model: &mut ShellViewModel) {
    let Some(editing) = &model.conditions.editing else {
        return;
    };
    let (Some(leaf), Some(repo_id)) = (editing.leaf(), model.workspace.active_repo_id.clone())
    else {
        return;
    };
    if matches!(editing.control(), Some(Control::Text | Control::Time)) {
        return;
    }
    let collection_id = match &editing.place {
        Place::Search => model.inspect.searched_collection().map(str::to_string),
        Place::Smart(_) => None,
    };
    let outside = match &editing.place {
        Place::Search => {
            let scope = &model.inspect.search_ui.filter.scope;
            scope
                .folder()
                .map(|folder| Condition::field(fields::FOLDER, "within", folder))
                .into_iter()
                .collect()
        }
        Place::Smart(id) => model.sidebar.inherited_conditions(id),
    };
    let request = FieldProfileRequest {
        scope: EntryScope {
            repo_id,
            condition: Condition::all(outside.into_iter().chain(editing.others())),
            collection_id,
        },
        field: leaf.field.clone(),
        limit: Some(VALUES),
    };
    if editing.asked.as_ref() == Some(&request) {
        return;
    }
    let state = &mut model.conditions;
    state.generation = state.generation.wrapping_add(1);
    let generation = state.generation;
    if let Some(editing) = &mut state.editing {
        let same = editing.asked.as_ref().map(|asked| &asked.field) == Some(&request.field);
        if !same {
            editing.profile = None;
        }
        editing.asked = Some(request.clone());
        editing.loading = true;
        editing.error.clear();
    }
    model.inspect.push_effect(InspectEffect::LoadFieldProfile {
        generation,
        request,
    });
}

pub(crate) fn message(message: EditorMessage) -> ShellMessage {
    ShellMessage::Conditions(message)
}

#[cfg(test)]
mod tests;
