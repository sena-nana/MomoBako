//! 「重复的」：内容一样的并成一份，看着像的并排比。
//!
//! 状态分三块：两份列表（[`state`]）、交出去的合并和标记（[`work`]），以及并排比时的大图（[`large`]）。
//! 看着像的只动画出来的那几张，见 [`drawn`]。
//! 列表由后端算好，这里不重算哪些算重复。合并动文件，走 `FilesEffect::MergeDuplicates`，和移动、删除共用一把锁；
//! 「都留着」「不是一回事」「合成一组」只写记录，走 [`DuplicateEffect`]。
//!
//! 列表在进到这一页、摘要重读、撤销以后重读；还有图没看完时隔一会儿再问一次。列出来以后文件又变了的，后端在合并
//! 前重新核对，没并成的写在那一组里，列表跟着重读。

use crate::backend::services::repository::{
    Closeness, CombineRequest, DuplicateMergeRequest, DuplicateMergeResponse, KeepAllRequest,
    SameFiles, SimilarPictures, SimilarRequest,
};

use super::{ShellMessage, ShellViewModel, WorkspacePanel, inspect_metadata_view};

mod drawn;
mod large;
pub(crate) mod nav;
mod near_view;
mod same_view;
mod state;
pub(crate) mod view;
mod words;
mod work;

pub(crate) use drawn::Drawn;
pub(crate) use large::LARGE_EDGE;
pub(crate) use state::DuplicatesState;
use state::{NearList, Page, SameList};

/// 「重复的」的消息。
#[derive(Clone, Debug)]
pub enum DuplicateMessage {
    /// 去「一样的」。
    ShowSame,
    /// 去「看着像的」。
    ShowNear,
    /// 只列多像的。
    Closeness(Closeness),
    /// 重读（出错后的「重试」）。
    Reload,
    SameLoaded {
        generation: u64,
        took_ms: u64,
        result: Result<SameFiles, String>,
    },
    NearLoaded {
        generation: u64,
        took_ms: u64,
        result: Result<SimilarPictures, String>,
    },
    /// 一样的这一组改留这一份。
    Choose { group: String, asset_id: String },
    /// 一样的这一组并成一份。
    MergeOne(String),
    /// 一样的全部并好。
    MergeAll,
    /// 一样的这一组都留着。
    KeepAll(String),
    /// 比看着像的这一组。
    Compare(String),
    /// 画出来的这几张里留这一张。
    KeepPicture { drawn: Drawn, asset_id: String },
    /// 画出来的这几张合成一组。
    Combine(Drawn),
    /// 画出来的这几张不是一回事。
    Apart(Drawn),
    /// 撤掉刚才的「都留着」「不是一回事」。
    UndoKept,
    /// 这几张露出来了，还没有缩略图，去做。
    WantThumbnails(Vec<BarePicture>),
    Merged {
        request: DuplicateMergeRequest,
        result: Result<DuplicateMergeResponse, String>,
    },
    Kept {
        request: KeepAllRequest,
        result: Result<Option<String>, String>,
    },
    /// 合成一组写完了，成功时带着没写成的原因。
    Combined {
        request: CombineRequest,
        result: Result<Vec<String>, String>,
    },
    /// 一张大图解好了，`content_key` 说是哪一份内容。
    LargeRead {
        content_key: String,
        result: Result<String, String>,
    },
}

/// 还没有缩略图的一张。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BarePicture {
    pub asset_id: String,
    pub path: String,
    pub extension: String,
}

/// 交给服务的事。合并本身走 `FilesEffect::MergeDuplicates`。
#[derive(Clone, Debug)]
pub(crate) enum DuplicateEffect {
    ListSame {
        repo_id: String,
        generation: u64,
    },
    ListNear {
        request: SimilarRequest,
        generation: u64,
    },
    Keep(KeepAllRequest),
    Combine(CombineRequest),
    Large {
        repo_id: String,
        path: String,
        content_key: String,
    },
    /// 换了资源库，后台不用再给上一个读引用。
    Forget {
        repo_id: String,
    },
}

pub(crate) fn duplicate_message(message: DuplicateMessage) -> ShellMessage {
    ShellMessage::Duplicate(message)
}

impl ShellViewModel {
    /// 「重复的」开着时重读：进入这一页、摘要到了、撤完一件以后调。
    pub(super) fn reload_duplicates(&mut self) {
        if !open(self) {
            return;
        }
        if let Some(repo_id) = self.workspace.active_repo_id.clone() {
            self.duplicates.load(&repo_id);
        }
    }
}

/// 「重复的」开着。
fn open(model: &ShellViewModel) -> bool {
    model.workspace.panel == WorkspacePanel::Duplicates
}

/// 离下一次问「看完没有」还有多久。没开着时不问，打开时本来就会读。
pub(crate) fn due_in(model: &ShellViewModel) -> Option<u64> {
    model.duplicates.due_in().filter(|_| open(model))
}

/// 走过 `step_ms`，到点就再问一次。
pub(crate) fn tick(model: &mut ShellViewModel, step_ms: u64) {
    if open(model) {
        model.duplicates.tick(step_ms);
    }
}

/// 归约。
pub(super) fn reduce(model: &mut ShellViewModel, message: DuplicateMessage) {
    match message {
        DuplicateMessage::ShowSame => turn(model, Page::Same),
        DuplicateMessage::ShowNear => turn(model, Page::Near),
        DuplicateMessage::Closeness(closeness) => {
            if model.duplicates.set_closeness(closeness) {
                model.reload_duplicates();
            }
        }
        DuplicateMessage::Reload => model.reload_duplicates(),
        DuplicateMessage::SameLoaded {
            generation,
            took_ms,
            result,
        } => {
            let result = result.map(SameList::new);
            let scattered = model.duplicates.same_loaded(generation, took_ms, result);
            work::tell_scattered(model, scattered);
        }
        DuplicateMessage::NearLoaded {
            generation,
            took_ms,
            result,
        } => {
            let result = result.map(NearList::new);
            model.duplicates.near_loaded(generation, took_ms, result);
            large::follow(model);
        }
        DuplicateMessage::Choose { group, asset_id } => {
            // 正在并的照交出去时选的来，这时不能改。
            if !work::blocked(model) {
                model.duplicates.choose(&group, &asset_id);
            }
        }
        DuplicateMessage::MergeOne(group) => work::merge_same(model, Some(&group)),
        DuplicateMessage::MergeAll => work::merge_same(model, None),
        DuplicateMessage::KeepAll(group) => work::keep_same(model, &group),
        DuplicateMessage::Compare(group) => {
            model.duplicates.compare(group);
            large::follow(model);
        }
        DuplicateMessage::KeepPicture { drawn, asset_id } => {
            work::keep_picture(model, &drawn, &asset_id);
        }
        DuplicateMessage::Combine(drawn) => work::combine(model, &drawn),
        DuplicateMessage::Apart(drawn) => work::apart(model, &drawn),
        DuplicateMessage::UndoKept => work::undo_kept(model),
        DuplicateMessage::WantThumbnails(pictures) => {
            let rows = pictures.iter().map(|picture| {
                let entry = inspect_metadata_view::unlisted_entry(
                    &picture.path,
                    &picture.extension,
                    &picture.asset_id,
                );
                super::FileRow::from_entry(&entry)
            });
            let rows = rows.collect();
            model.files.want_thumbnails(rows);
        }
        DuplicateMessage::Merged { request, result } => {
            work::merged(model, request, result);
            large::follow(model);
        }
        DuplicateMessage::Kept { request, result } => {
            work::kept_all(model, request, result);
            large::follow(model);
        }
        DuplicateMessage::Combined { request, result } => {
            work::combined(model, &request, result);
            large::follow(model);
        }
        DuplicateMessage::LargeRead {
            content_key,
            result,
        } => large::read(model, content_key, result),
    }
}

/// 换到另一页。
fn turn(model: &mut ShellViewModel, page: Page) {
    if model.duplicates.turn(page) {
        model.reload_duplicates();
        large::follow(model);
    }
}

/// 页面上要画的缩略图，和文件列表走同一条解码的路，只解露出来的。
pub(super) fn covers(model: &ShellViewModel) -> Vec<String> {
    if open(model) {
        model.duplicates.covers()
    } else {
        Vec::new()
    }
}

/// 后来做好的缩略图写回来。
pub(super) fn note_cover(
    model: &mut ShellViewModel,
    repo_id: &str,
    path: &str,
    cover: Option<&str>,
) {
    if model.workspace.active_repo_id.as_deref() == Some(repo_id) {
        model.duplicates.note_cover(path, cover);
    }
}

/// 撤销或重做动到的记录，不在摘要和目录里的另读。`kinds` 没有时不知道动了什么，都读。
pub(super) fn reread_records(model: &mut ShellViewModel, kinds: Option<&[String]>) {
    let touched = |kind| kinds.is_none_or(|kinds| kinds.iter().any(|item| item == kind));
    if touched("playlistItem") {
        model.sidebar.reload_playlists(None);
    }
    // 撤掉的可能正是它，再撤一次就撤到别的上了。
    model.duplicates.kept = None;
    model.reload_duplicates();
}

#[cfg(test)]
mod tests;
