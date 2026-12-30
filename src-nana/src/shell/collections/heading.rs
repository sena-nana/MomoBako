//! 标题上直接改的东西：合集的名字，合集和文件夹的说明、图标和颜色。
//!
//! 没存好的字跟着「哪个资源库的哪个地方」一起记（`drafts.rs`），不跟着眼前的页面：离开输入框、回车时存；换了地方、
//! 换了资源库时，归约结束把不是眼前这里的都存掉；关窗口以前也存。所以输入框的消息晚到、焦点没来得及离开，字都不会
//! 丢，也不会写到别的地方上。没存上的留在原来的地方，回去还在。

use crate::backend::services::repository::{CollectionSaveRequest, FolderInfoRequest};

use super::super::ShellViewModel;
use super::super::files::FileContext;
use super::super::workspace::WorkspacePanel;
use super::drafts::{Draft, Drafts, Words};
use super::{CollectionEffect, Done, Place};

/// 标题上正在改什么。
#[derive(Clone, Debug, Default)]
pub struct Heading {
    drafts: Drafts,
    /// 图标和颜色的弹层开着的地方。
    look_open: Option<Place>,
    /// 说明和图标都没有，但是要在标题上改的地方。离开就收起来。
    dressing: Option<Place>,
    /// 上次归约结束时看的是哪里。
    seen: Option<(String, Place)>,
    /// 请视图把焦点放进合集的名字，第几次。
    pub(crate) name_focus: u64,
}

#[derive(Clone, Debug)]
pub enum HeadingMessage {
    SetName(Place, String),
    SetNote(Place, String),
    /// 离开输入框，或者按了回车。
    Commit(Place),
    /// 打开或收起图标和颜色。
    OpenLook(Place, bool),
    /// 选图标或颜色，空文本是去掉。
    SetLook {
        place: Place,
        icon: Option<String>,
        color: Option<String>,
    },
    /// 右键菜单里的「改名」：打开它，焦点放进名字。
    Rename(String),
    /// 右键菜单里的「换图标和颜色」：打开那个地方，弹层开着。
    Dress(Place),
}

impl Heading {
    /// 要删了，改到一半的字不要了。
    pub(super) fn forget(&mut self, place: &Place) {
        self.drafts.forget(place);
    }

    /// 换了资源库：字留着，别的都收起来。
    pub(super) fn drafts_only(&mut self) -> Self {
        Self {
            drafts: std::mem::take(&mut self.drafts),
            ..Self::default()
        }
    }

    /// 有字没存上。
    pub(crate) fn unsaved(&self) -> bool {
        self.drafts.any_failed()
    }

    /// 有字还没存好。
    pub(crate) fn pending(&self) -> bool {
        !self.drafts.is_empty()
    }

    pub(crate) fn look_open(&self, place: &Place) -> bool {
        self.look_open.as_ref() == Some(place)
    }

    pub(crate) fn dressing(&self, place: &Place) -> bool {
        self.dressing.as_ref() == Some(place) || self.look_open(place)
    }
}

/// 眼前是哪个合集或文件夹；回收站、压缩包里、查出来的结果和分类里没有。
pub(crate) fn here(model: &ShellViewModel) -> Option<Place> {
    if let Some(id) = super::shown(model) {
        return Some(Place::Collection(id.to_string()));
    }
    let ctx = FileContext::from_model(model);
    let plain = model.workspace.panel == WorkspacePanel::Files
        && !ctx.trash
        && !ctx.is_virtual()
        && super::super::archive_page::inside(model).is_none()
        && model.library_views.opened().is_none();
    // 最外层是整个资源库，不当成一个文件夹来写说明。
    let path = &model.files.current_path;
    (plain && !path.is_empty()).then(|| Place::Folder(path.clone()))
}

impl super::CollectionsState {
    /// 这个资源库里，这个地方没存好的字。
    fn draft(&self, place: &Place) -> Option<&Words> {
        self.heading.drafts.words(self.repo_id.as_deref()?, place)
    }

    /// 合集名字输入框里的字。
    pub(crate) fn name_text(&self, collection_id: &str) -> String {
        let place = Place::Collection(collection_id.into());
        let draft = self.draft(&place);
        draft
            .and_then(|words| words.name.clone())
            .or_else(|| self.get(collection_id).map(|item| item.name.clone()))
            .unwrap_or_default()
    }

    /// 说明输入框里的字。
    pub(crate) fn note_text(&self, place: &Place) -> String {
        let draft = self.draft(place);
        draft
            .and_then(|words| words.note.clone())
            .or_else(|| self.saved_note(place).map(str::to_string))
            .unwrap_or_default()
    }

    fn saved_note(&self, place: &Place) -> Option<&str> {
        match place {
            Place::Collection(id) => self.get(id)?.note.as_deref(),
            Place::Folder(path) => self.folder(path)?.note.as_deref(),
        }
    }

    /// 标题左边放不放图标：选过图标或颜色的放；合集没写说明时也放，好知道这里能换。正在标题上改的都放。
    pub(crate) fn shows_mark(&self, place: &Place) -> bool {
        let empty = matches!(place, Place::Collection(_)) && self.saved_note(place).is_none();
        self.look(place).chosen() || empty || self.heading.dressing(place)
    }

    /// 标题下面有没有说明那一行：文件夹什么都没写时没有。
    pub(crate) fn shows_note(&self, place: &Place) -> bool {
        matches!(place, Place::Collection(_))
            || self.saved_note(place).is_some()
            || self.draft(place).is_some()
            || self.shows_mark(place)
    }

    /// 把没存的字交出去，先照着写进手上的清单。`again` 时连上次没存上的也再试。
    fn commit(&mut self, again: bool, wanted: impl Fn(&Draft) -> bool) {
        for draft in self.heading.drafts.ready(again, wanted) {
            self.save_words(draft);
        }
    }

    /// 要退出了，没存好的都要在关掉以前写完：交回这几次保存，由调用方等着做。上次没存上的不再试。
    pub(crate) fn words_to_save(&mut self) -> Vec<CollectionEffect> {
        self.heading.drafts.recall();
        let queued = std::mem::take(&mut self.effects);
        self.commit(false, |_| true);
        std::mem::replace(&mut self.effects, queued)
    }

    /// 存一个地方的字，只存变了的。
    fn save_words(&mut self, draft: Draft) {
        let (place, repo_id) = (draft.place.clone(), draft.repo_id.clone());
        let here = self.repo_id.as_deref() == Some(repo_id.as_str());
        // 名字不能是空的，清空了就还是原来的。
        let name = draft.words.name.as_deref().map(str::trim);
        let name = name.filter(|name| !name.is_empty()).map(str::to_string);
        let note = draft.words.note.as_deref();
        let note = note.map(|note| note.trim().to_string());
        let (old_name, old_note) = if here && !draft.unsure {
            let name = match &place {
                Place::Collection(id) => self.get(id).map(|item| item.name.clone()),
                Place::Folder(_) => None,
            };
            let note = self.saved_note(&place).unwrap_or_default().to_string();
            (name, Some(note))
        } else {
            (None, None)
        };
        let words = Words {
            name: name.filter(|name| Some(name) != old_name.as_ref()),
            note: note.filter(|note| Some(note) != old_note.as_ref()),
        };
        self.heading.drafts.sent(&draft, words.clone());
        if words == Words::default() {
            return;
        }
        let Words { name, note } = words.clone();
        let done = Done::Dressed(place.clone(), words);
        if here {
            self.write_words(&place, name.as_deref(), note.as_deref());
        }
        self.effects.push(match place {
            Place::Collection(id) => CollectionEffect::Save(
                CollectionSaveRequest {
                    repo_id,
                    collection_id: Some(id),
                    name,
                    note,
                    ..CollectionSaveRequest::default()
                },
                done,
            ),
            Place::Folder(path) => CollectionEffect::SetFolder(
                FolderInfoRequest {
                    repo_id,
                    path,
                    note,
                    ..FolderInfoRequest::default()
                },
                done,
            ),
        });
    }

    /// 先写进手上的清单，读回来以前也是新的样子。
    fn write_words(&mut self, place: &Place, name: Option<&str>, note: Option<&str>) {
        let filled = |text: &str| (!text.is_empty()).then(|| text.to_string());
        match place {
            Place::Collection(id) => {
                let mut list = self.shelf.collections.iter_mut();
                if let Some(item) = list.find(|item| item.collection_id == *id) {
                    if let Some(name) = name {
                        item.name = name.into();
                    }
                    if let Some(note) = note {
                        item.note = filled(note);
                    }
                }
            }
            Place::Folder(path) => {
                if let Some(note) = note {
                    let info = self.shelf.folders.entry(path.clone()).or_default();
                    info.note = filled(note);
                }
            }
        }
    }

    fn set_look(&mut self, place: Place, icon: Option<String>, color: Option<String>) {
        let Some(repo_id) = self.repo_id.clone() else {
            eprintln!("Nana 没有资源库，图标和颜色没换");
            return;
        };
        let filled = |text: &String| (!text.is_empty()).then(|| text.clone());
        let write = |icon_now: &mut Option<String>, color_now: &mut Option<String>| {
            if let Some(icon) = &icon {
                *icon_now = filled(icon);
            }
            if let Some(color) = &color {
                *color_now = filled(color);
            }
        };
        let done = Done::Dressed(place.clone(), Words::default());
        self.effects.push(match place {
            Place::Collection(id) => {
                let mut list = self.shelf.collections.iter_mut();
                if let Some(item) = list.find(|item| item.collection_id == id) {
                    write(&mut item.icon, &mut item.color);
                }
                CollectionEffect::Save(
                    CollectionSaveRequest {
                        repo_id,
                        collection_id: Some(id),
                        icon,
                        color,
                        ..CollectionSaveRequest::default()
                    },
                    done,
                )
            }
            Place::Folder(path) => {
                let info = self.shelf.folders.entry(path.clone()).or_default();
                write(&mut info.icon, &mut info.color);
                CollectionEffect::SetFolder(
                    FolderInfoRequest {
                        repo_id,
                        path,
                        icon,
                        color,
                        ..FolderInfoRequest::default()
                    },
                    done,
                )
            }
        });
    }
}

/// 归约结束：不是眼前这里的字都存掉，弹层和临时露出来的图标跟着收起。
pub(super) fn settle(model: &mut ShellViewModel) {
    let place = here(model);
    let repo_id = model.workspace.active_repo_id.clone();
    let now = repo_id.zip(place);
    let state = &mut model.collections;
    if state.heading.seen != now {
        state.heading.look_open = None;
        state.heading.dressing = None;
        state.heading.seen = now.clone();
    }
    if state.heading.pending() {
        state.commit(false, |draft| {
            let now = now.as_ref();
            now.is_none_or(|(repo_id, place)| *repo_id != draft.repo_id || *place != draft.place)
        });
    }
}

pub(super) fn reduce(model: &mut ShellViewModel, message: HeadingMessage) {
    match message {
        HeadingMessage::SetName(place, text) => {
            if let Some(words) = draft(model, place) {
                words.name = Some(text);
            }
        }
        HeadingMessage::SetNote(place, text) => {
            if let Some(words) = draft(model, place) {
                words.note = Some(text);
            }
        }
        HeadingMessage::Commit(place) => {
            model.collections.commit(true, |draft| draft.place == place);
        }
        HeadingMessage::OpenLook(place, open) => {
            let heading = &mut model.collections.heading;
            if open {
                heading.dressing = Some(place.clone());
                heading.look_open = Some(place);
            } else if heading.look_open(&place) {
                heading.look_open = None;
            }
        }
        HeadingMessage::SetLook { place, icon, color } => {
            model.collections.set_look(place, icon, color)
        }
        HeadingMessage::Rename(collection_id) => {
            model.collections.menu = None;
            super::view::open(model, &collection_id);
            model.collections.heading.name_focus += 1;
        }
        HeadingMessage::Dress(place) => {
            model.collections.menu = None;
            model.sidebar.folder_menu = None;
            match &place {
                Place::Collection(id) => super::view::open(model, id),
                Place::Folder(path) if here(model).as_ref() != Some(&place) => {
                    model.apply_open_folder(path.clone());
                }
                Place::Folder(_) => {}
            }
            let heading = &mut model.collections.heading;
            // 换地方时归约结束会收起弹层，先记成已经在那里了。
            let repo_id = model.workspace.active_repo_id.clone();
            heading.seen = repo_id.zip(Some(place.clone()));
            heading.dressing = Some(place.clone());
            heading.look_open = Some(place);
        }
    }
}

/// 这个地方叫什么：合集的名字，文件夹的最后一级。没有名字时是空的。
pub(super) fn called(model: &ShellViewModel, place: &Place) -> String {
    match place {
        Place::Collection(id) => {
            let item = model.collections.get(id);
            item.map(|item| item.name.clone()).unwrap_or_default()
        }
        Place::Folder(path) => path.rsplit('/').next().unwrap_or(path).to_string(),
    }
}

/// 正在改的字记在哪。没有资源库时没有。
fn draft(model: &mut ShellViewModel, place: Place) -> Option<&mut Words> {
    let Some(repo_id) = model.collections.repo_id.clone() else {
        eprintln!("Nana 没有资源库，标题上的字没地方存");
        return None;
    };
    let called = called(model, &place);
    let drafts = &mut model.collections.heading.drafts;
    Some(drafts.edit(&repo_id, place, called))
}

/// 名字、说明、图标和颜色存完了：存好的字不用再留，没存上的留着。没存上时交回一句话，说清是哪个地方的什么。
pub(super) fn dressed(
    model: &mut ShellViewModel,
    repo_id: &str,
    (place, words): (&Place, &Words),
    error: Option<&str>,
) -> Option<String> {
    let drafts = &mut model.collections.heading.drafts;
    let Some(error) = error else {
        drafts.saved(repo_id, place, words);
        return None;
    };
    if *words == Words::default() {
        let called = called(model, place);
        return Some(format!("「{called}」的图标没换成：{error}"));
    }
    Some(match drafts.failed(repo_id, place, words) {
        Some(what) => format!("{what}没存上，字还留在那里：{error}"),
        None => format!("名字和说明没存上：{error}"),
    })
}
