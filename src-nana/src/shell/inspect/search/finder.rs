//! 标题栏的搜索框：打字、选建议、把条件收进框里、逐条去掉。
//!
//! 打字只改建议，选一条或回车才成为条件；条件生效以后结果就是文件网格，没有单独的结果页。
//! 「照原文找」有几项由后端回答：停下打字 250 毫秒以后按现有条件加上这几个字问一次，只收最近一次的答复。

use super::super::super::archive_page;
use super::super::super::conditions::editor::{self, EditorMessage, Place};
use super::super::super::conditions::{fields, items_of};
use super::super::super::font_page;
use super::super::super::sidebar::reveal;
use super::super::super::workspace::MainRegion;
use super::super::super::{ShellMessage, ShellViewModel};
use super::super::{InspectEffect, InspectMessage, InspectState};
use super::pills::{self, PillKind};
use super::suggest::{self, Pick};
use crate::backend::services::repository::{Condition, SearchRequest, parse_query};

/// 搜索框的状态。没提交的字不算条件。
#[derive(Clone, Debug, Default)]
pub(crate) struct FinderState {
    pub open: bool,
    pub text: String,
    /// 方向键走到第几条；没打字时一条都不选。
    pub highlighted: Option<usize>,
    /// 照原文找有几项，还没数出来时没有。
    pub count: Option<usize>,
    generation: u64,
    /// 数量是按哪些条件数的，条件变了要重数。
    counted_for: Option<SearchRequest>,
}

/// 搜索框的动作。
#[derive(Clone, Debug)]
pub enum FinderMessage {
    /// 焦点进了搜索框，或者按了快捷键。
    Open,
    /// 打开并展开更多条件；已经展开时收起整个面板。
    OpenMore,
    Close,
    /// 点框里的空处不算收起：连着刚打的字和更多条件照原样打开。
    Reopen {
        text: String,
        more: bool,
    },
    SetText(String),
    /// 在建议里上下走。
    Move(i32),
    /// 回车：选高亮的一条；没打字时回到按条件看的结果。
    Submit,
    /// 点了一条建议。
    Pick(usize),
    Remove(PillKind),
    /// 空着按退格：去掉最后一条条件。
    RemoveLast,
    TextCounted {
        generation: u64,
        result: Result<usize, String>,
    },
}

impl FinderState {
    /// 面板该不该露出来：有资源库时才有可选的东西。
    pub(crate) fn shown(model: &ShellViewModel) -> bool {
        model.inspect.search_ui.finder.open
            && model.workspace.main_region() == MainRegion::HasRepository
    }

    fn set_text(&mut self, text: String) {
        self.highlighted = (!text.trim().is_empty()).then_some(0);
        self.text = text;
        self.count = None;
        // 前面问的都过期了。
        self.generation = self.generation.wrapping_add(1);
    }
}

/// 搜索框的归约。
pub(in crate::shell) fn reduce(model: &mut ShellViewModel, message: FinderMessage) {
    // 开着字表时搜索框是在这款字里找字。
    if font_page::finding(model).is_some() && !font_page::found(model, &message) {
        return;
    }
    // 看着压缩包时是在这个包里找。
    if archive_page::finding(model).is_some() && !archive_page::found(model, &message) {
        return;
    }
    match message {
        FinderMessage::Open => {
            model.inspect.search_ui.finder.open = true;
        }
        FinderMessage::OpenMore => {
            let expanded = FinderState::shown(model) && model.inspect.filter_bar_open;
            if expanded {
                close(model);
            } else {
                model.inspect.search_ui.finder.open = true;
                model.inspect.filter_bar_open = true;
                // 建议让出地方，看不见的不能选。
                model.inspect.search_ui.finder.highlighted = None;
                model.commands.search_focus += 1;
            }
        }
        FinderMessage::Close => close(model),
        FinderMessage::Reopen { text, more } => {
            let finder = &mut model.inspect.search_ui.finder;
            finder.open = true;
            finder.set_text(text);
            if more {
                finder.highlighted = None;
            }
            model.inspect.filter_bar_open = more;
            model.inspect.arm_text_count();
        }
        FinderMessage::SetText(text) => {
            let finder = &mut model.inspect.search_ui.finder;
            finder.open = true;
            finder.set_text(text);
            // 打字是要建议，展开的更多条件先让开。
            if finder.highlighted.is_some() {
                model.inspect.filter_bar_open = false;
            }
            model.inspect.arm_text_count();
        }
        FinderMessage::Move(_) if model.inspect.filter_bar_open => {}
        FinderMessage::Move(step) => {
            let last = suggest::list(model).len().checked_sub(1);
            let finder = &mut model.inspect.search_ui.finder;
            finder.highlighted = match (last, finder.highlighted) {
                (None, _) => None,
                (Some(last), None) => Some(if step > 0 { 0 } else { last }),
                (Some(last), Some(at)) => Some(at.saturating_add_signed(step as isize).min(last)),
            };
        }
        FinderMessage::Submit => submit(model),
        FinderMessage::Pick(index) => pick(model, index),
        FinderMessage::Remove(pill) => remove(model, pill),
        FinderMessage::RemoveLast => {
            if let Some(last) = pills::list(model).pop() {
                remove(model, last.kind);
            }
        }
        FinderMessage::TextCounted { generation, result } => {
            let finder = &mut model.inspect.search_ui.finder;
            if generation != finder.generation {
                eprintln!("Nana 忽略过期的搜索数量");
                return;
            }
            match result {
                Ok(count) => finder.count = Some(count),
                Err(error) => eprintln!("Nana 没数出照原文找有几项：{error}"),
            }
        }
    }
}

/// 收起面板，没提交的字不留。返回原来是不是开着。
pub(in crate::shell) fn hide_panel(model: &mut ShellViewModel) -> bool {
    let finder = &mut model.inspect.search_ui.finder;
    let was_open = std::mem::take(&mut finder.open);
    finder.set_text(String::new());
    model.inspect.filter_bar_open = false;
    was_open
}

/// 收起面板，搜索框也不再等着打字。
fn close(model: &mut ShellViewModel) {
    if hide_panel(model) {
        model.commands.search_blur += 1;
    }
}

fn submit(model: &mut ShellViewModel) {
    let finder = &mut model.inspect.search_ui.finder;
    // 展开更多条件时看不见建议：框里有字就先回到建议，再按一次才选。
    if model.inspect.filter_bar_open && !finder.text.trim().is_empty() {
        model.inspect.filter_bar_open = false;
        finder.highlighted = Some(0);
        return;
    }
    if let Some(index) = finder.highlighted {
        return pick(model, index);
    }
    let resumes = !pills::list(model).is_empty();
    close(model);
    if resumes {
        rerun(model);
    }
}

/// 选第几条建议。没有资源库时没有建议，照原文找，由搜索面板说明还没有资源库。
fn pick(model: &mut ShellViewModel, index: usize) {
    let picked = suggest::list(model)
        .get(index)
        .map(|item| item.pick.clone());
    let typed = model.inspect.search_ui.finder.text.trim().to_string();
    let alone = pills::list(model).is_empty();
    let Some(picked) = picked else {
        eprintln!("Nana 搜索建议已经换了，第 {index} 条不在");
        return;
    };
    close(model);
    let toggle = |field: &str, value| {
        ShellMessage::Inspect(InspectMessage::ToggleValue {
            field: field.into(),
            value,
        })
    };
    match picked {
        Pick::Color(name) => model.reduce(toggle(fields::COLOR, name)),
        Pick::Tag(tag) => model.reduce(toggle(fields::TAGS, tag)),
        Pick::Kind(kind) => model.reduce(toggle(fields::KIND, kind)),
        // 没有别的条件时就是去那个文件夹，有条件时在那个文件夹里找。
        Pick::Folder(path) if alone => model.apply_open_folder(path),
        Pick::Folder(path) => {
            // 选了文件夹就只在那里找，不再是全部资源库。
            model.inspect.search_ui.everywhere = false;
            model.inspect.search_ui.filter.narrow(path);
            rerun(model);
        }
        Pick::Text | Pick::Everywhere => {
            model.inspect.search_ui.everywhere = picked == Pick::Everywhere;
            let typed = items_of(parse_query(&typed));
            model.inspect.criteria.items.extend(typed);
            rerun(model);
        }
    }
}

fn remove(model: &mut ShellViewModel, pill: PillKind) {
    match pill {
        PillKind::Folder => {
            model.inspect.search_ui.filter.narrow(String::new());
            rerun(model);
        }
        PillKind::Item(index) => editor::reduce(
            model,
            EditorMessage::RemoveAt {
                place: Place::Search,
                path: vec![index],
            },
        ),
    }
}

/// 条件换了以后重新看结果。
pub(in crate::shell) fn rerun(model: &mut ShellViewModel) {
    model.inspect.search_ui.reveal_panel = true;
    model.reduce(ShellMessage::Inspect(InspectMessage::RunSearch));
}

impl InspectState {
    /// 框里有字时条件或范围变了：数好的和正在数的都不算了，重新等着数。
    fn recount_typed(&mut self, active_repo: Option<&str>) {
        if self.search_ui.finder.text.trim().is_empty() {
            self.search_ui.finder.counted_for = None;
            return;
        }
        let request = self.local_request(active_repo);
        let finder = &mut self.search_ui.finder;
        if finder.counted_for.as_ref() == Some(&request) {
            return;
        }
        if finder.counted_for.replace(request).is_some() {
            finder.count = None;
            finder.generation = finder.generation.wrapping_add(1);
            self.arm_text_count();
        }
    }

    /// 停下打字的延时到了：按现有条件加上正在打的字问一次数量。照原文找是在当前资源库里找，
    /// 眼前正看着全部资源库的结果时也这样数。
    pub(in crate::shell::inspect) fn count_typed(&mut self, active_repo: Option<&str>) {
        let finder = &self.search_ui.finder;
        if finder.text.trim().is_empty() || active_repo.is_none() {
            return;
        }
        let generation = finder.generation;
        let typed = parse_query(&finder.text);
        let mut request = self.local_request(active_repo);
        let condition = std::mem::take(&mut request.query.condition);
        request.query.condition =
            Condition::all(items_of(condition).into_iter().chain(items_of(typed)));
        self.effects.push(InspectEffect::CountText {
            generation,
            request,
        });
    }
}

/// 归约结束：离开按条件看的结果去了别处，条件就不留了；打开一条命中不算离开。
pub(super) fn settle(model: &mut ShellViewModel) {
    let viewing = conditions_on_screen(model);
    let on_files = model.workspace.panel == super::super::super::workspace::WorkspacePanel::Files;
    let search = &mut model.inspect.search_ui;
    let was = std::mem::replace(&mut search.viewing, viewing);
    let for_hit = std::mem::take(&mut search.opened_hit);
    // 正看着一条命中，或者正在换到它那个资源库。
    search.at_hit = !viewing && (search.at_hit || for_hit);
    let left_hit = search.at_hit && !on_files;
    if (was && !viewing && !for_hit) || left_hit {
        model.inspect.forget_conditions();
    }
    let repo_id = model.workspace.active_repo_id.clone();
    model.inspect.recount_typed(repo_id.as_deref());
}

/// 眼前是按条件找出来的结果。
pub(super) fn conditions_on_screen(model: &ShellViewModel) -> bool {
    use super::super::super::workspace::WorkspacePanel;
    match model.workspace.panel {
        WorkspacePanel::Search => true,
        WorkspacePanel::SmartFolder => model.sidebar.filter_view().is_some(),
        _ => false,
    }
}

/// 换了文件夹以后按新的范围重看。在全部资源库里找的时候没有范围，不用重看。
pub(super) fn follow_scope(model: &mut ShellViewModel) {
    if model.inspect.search_ui.everywhere {
        return;
    }
    let repo_id = model.workspace.active_repo_id.clone();
    model.inspect.run_search(repo_id.as_deref());
    reveal(model);
}

#[cfg(test)]
mod tests;
