//! 压缩包当文件夹看：双击打开，里面照平常的列表排，返回时回到打开它的地方，还选着它。
//!
//! 包里的条目没有素材，路径写成 `包.zip//文件夹/文件`（`archive_page/place.rs`）。列目录、取文件都由后端请插件做
//! （清单 `contributes.archiveReader`），列表照旧归 `files`，这里管的是包自己：里面有多少、要不要密码、在包里
//! 找什么、取出来放在哪。
//! - `archive_page/entry.rs`：打开、返回，和右栏该写包还是包里的哪一个；
//! - `archive_page/take.rs`：取出来放进资源库，或者交给别的程序；
//! - `archive_page/lock.rs`：输密码的那一页；
//! - `archive_page/aside.rs`：右栏里各卷的清单，和回到包的那一行。

use std::collections::BTreeMap;

use super::files::{FileContext, FileRow};
use super::inspect::search::finder::FinderMessage;
use super::inspect::{self, PreviewKind};
use super::workspace::{LibraryCategory, WorkspacePanel};
use super::{ShellMessage, ShellViewModel, read_page, reduce};
use crate::backend::services::repository::{
    ArchiveBrowseResponse, ArchiveExtractResponse, ArchiveLockState,
};

mod aside;
mod entry;
mod lock;
mod place;
mod take;

pub(super) use aside::{VolumeSignals, Volumes, Whereabouts, volume_list, whereabouts_line};
pub(super) use entry::{enter, pack_row, show_entry, steps_up};
pub(super) use lock::{LockSignals, lock_page};
pub(super) use place::{Step, steps};
pub(crate) use place::{is_inside, outer, whereabouts};
pub(super) use take::{TakeSignals, can_take, hand_out, set_place, take_section, take_to};

/// 密码。调试输出里不写它。
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secret(pub(crate) String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret")
    }
}

/// 列目录的一次请求：看哪里，在里面找什么，是不是接着往下读。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    pub repo_id: String,
    pub path: String,
    pub query: String,
    pub append: bool,
}

#[derive(Clone, Debug)]
pub enum ArchiveMessage {
    /// 列好了，或者停在要密码的那个包。
    Listed {
        asked: Asked,
        result: Result<ArchiveBrowseResponse, String>,
    },
    /// 上一级；在包的最外层时回到打开它的地方。
    Back,
    /// 从预览里去看这个包。
    ShowPack(String),
    SetPassword(Secret),
    RevealPassword,
    Unlock,
    Unlocked {
        archive_path: String,
        result: Result<Option<ArchiveLockState>, String>,
    },
    /// 取出选中的或正在看的，什么都没选时取出整个包。
    Take,
    /// 改放在哪个文件夹。
    ChoosePlace,
    Taken {
        repo_id: String,
        archive_path: String,
        result: Result<ArchiveExtractResponse, String>,
    },
    /// 看看取出来的东西。
    ShowTaken,
    /// 取到临时目录里了，交给别的程序或者拖出去。
    Ready {
        drag: bool,
        result: Result<Vec<String>, String>,
    },
    /// 离开以后有密码的包关了没有。
    Left(Result<(), String>),
}

pub(crate) fn archive_message(message: ArchiveMessage) -> ShellMessage {
    ShellMessage::Archive(message)
}

/// 归约留下、交给派发执行的事。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ArchiveEffect {
    Unlock {
        repo_id: String,
        archive_path: String,
        password: Secret,
    },
    Take {
        repo_id: String,
        archive_path: String,
        /// 包里的位置；空的是整个包。
        entries: Vec<String>,
        target: String,
    },
    HandOut {
        repo_id: String,
        paths: Vec<String>,
        drag: bool,
    },
    /// 离开包了，有密码的关掉。
    Leave,
}

/// 打开的包的概况。
#[derive(Clone, Debug, PartialEq)]
struct Overview {
    archive_path: String,
    locked: Option<ArchiveLockState>,
    file_count: usize,
}

/// 从哪打开的包，返回时回去。
#[derive(Clone, Debug, Default, PartialEq)]
enum Origin {
    #[default]
    Folder,
    Category(LibraryCategory),
    Smart(String),
    /// 按条件找出来的结果。
    Conditions,
}

/// 取完了什么。
#[derive(Clone, Debug, PartialEq)]
struct Taken {
    folder: String,
    count: usize,
    trouble: String,
}

/// 看压缩包的状态。
#[derive(Clone, Debug, Default)]
pub struct ArchiveState {
    /// 正在看的包，不带最后的 `//`；不在包里时是空的。
    at: String,
    /// 正在看的文件夹，换了就不再接着找。
    folder: String,
    origin: Origin,
    /// 正在看的最外面那个包。切到别的面板时还留着。
    entered: String,
    /// 打开过的包自己那一行，从外到里。
    trail: Vec<FileRow>,
    /// 打开过的包分成了哪几卷。
    volumes: BTreeMap<String, Volumes>,
    overview: Option<Overview>,
    /// 在包里找的字。
    query: String,
    password: Secret,
    revealed: bool,
    unlocking: bool,
    /// 打不开时的原因，密码不对不算。
    trouble: String,
    /// 用户改过的放在哪，没改过时照默认的。
    target: Option<String>,
    /// 正在从哪个包里取。
    taking: Option<String>,
    taken: Option<Taken>,
    /// 回去以后要选中的包。
    landing: Option<String>,
    effects: Vec<ArchiveEffect>,
}

impl ArchiveState {
    pub(crate) fn take_effects(&mut self) -> Vec<ArchiveEffect> {
        std::mem::take(&mut self.effects)
    }

    fn lock(&self) -> Option<ArchiveLockState> {
        self.overview.as_ref()?.locked
    }
}

/// 正在看的那个文件夹在包里时，它的路径。切到别的面板和分类时不算。
pub(super) fn inside(model: &ShellViewModel) -> Option<&str> {
    let path = &model.files.current_path;
    let on_folder = model.workspace.panel == WorkspacePanel::Files
        && model.workspace.library_category == LibraryCategory::All;
    (on_folder && is_inside(path)).then_some(path)
}

/// 停在要密码的地方。
pub(super) fn locked(model: &ShellViewModel) -> bool {
    inside(model).is_some() && model.archives.lock().is_some()
}

/// 这一行能不能当文件夹打开：插件说能开的格式，不是一页页的书。分卷只看它是不是一套里的。
pub(super) fn opens(model: &ShellViewModel, row: &FileRow) -> bool {
    if row.kind == "directory" || row.is_virtual {
        return false;
    }
    let extension = row.path.rsplit_once('.').map_or("", |(_, end)| end);
    (row.metadata.contains_key("splitSet")
        || read_page::declares(model, "archiveReader", extension, false))
        && !read_page::is_book(model, &row.path, |key| row.metadata.get(key).cloned())
}

/// 看这个文件夹时在里面找什么。正要换到别的文件夹时不找。
pub(crate) fn query_for<'a>(model: &'a ShellViewModel, path: &str) -> &'a str {
    if model.files.current_path == path {
        &model.archives.query
    } else {
        ""
    }
}

/// 在包里时搜索框里的字：只在这个包里找。
pub(super) fn finding(model: &ShellViewModel) -> Option<&str> {
    let looking = inside(model).is_some() && !super::files_view::previewing(model);
    (looking && !locked(model)).then_some(model.archives.query.as_str())
}

/// 在包里时搜索框的动作。返回要不要照平常处理：别的条件在包里用不上，都不出面板。
pub(super) fn found(model: &mut ShellViewModel, message: &FinderMessage) -> bool {
    match message {
        // 早先问的数量，照平常收下。
        FinderMessage::TextCounted { .. } => return true,
        FinderMessage::SetText(words) => find(model, words.clone()),
        FinderMessage::Close if !model.archives.query.is_empty() => find(model, String::new()),
        _ => {}
    }
    false
}

fn find(model: &mut ShellViewModel, words: String) {
    if model.archives.query == words {
        return;
    }
    let path = model.files.current_path.clone();
    let before = std::mem::replace(&mut model.archives.query, words);
    let ctx = FileContext::from_model(model);
    if !model.files.request_browse(&ctx, &path) {
        model.archives.query = before;
    }
}

/// 列表上面那句话里的数量：在包的最外层写整个包有多少，进了文件夹写这一层。
pub(super) fn count_text(model: &ShellViewModel) -> Option<String> {
    let path = inside(model)?;
    if locked(model) {
        return Some(String::new());
    }
    let files = &model.files;
    let total = files.total_entries.max(files.rows.len());
    if !model.archives.query.trim().is_empty() {
        return Some(match total {
            0 => "没找到".into(),
            total => format!("找到 {total} 个"),
        });
    }
    let overview = model.archives.overview.as_ref()?;
    let top = path.ends_with("//");
    let pictures = files.rows.len() == total
        && total > 0
        && files.rows.iter().all(|row| {
            let extension = row.extension.as_deref().unwrap_or_default();
            row.kind != "directory" && inspect::classify(extension) == PreviewKind::Image
        });
    Some(match (pictures, top) {
        (true, _) => format!("{total} 张图"),
        (false, true) => format!("{} 个文件", overview.file_count),
        (false, false) => format!("{total} 项"),
    })
}

pub(super) fn reduce(model: &mut ShellViewModel, message: ArchiveMessage) {
    match message {
        ArchiveMessage::Listed { asked, result } => listed(model, asked, result),
        ArchiveMessage::Back => entry::back(model),
        ArchiveMessage::ShowPack(archive) => aside::show_pack(model, &archive),
        ArchiveMessage::SetPassword(password) => {
            // 又在打字了，上一次的不对先收起来。
            if let Some(lock) = model
                .archives
                .overview
                .as_mut()
                .and_then(|overview| overview.locked.as_mut())
            {
                lock.wrong_password = false;
            }
            model.archives.trouble.clear();
            model.archives.password = password;
        }
        ArchiveMessage::RevealPassword => model.archives.revealed = !model.archives.revealed,
        ArchiveMessage::Unlock => unlock(model),
        ArchiveMessage::Unlocked {
            archive_path,
            result,
        } => unlocked(model, &archive_path, result),
        ArchiveMessage::Take => take::take(model),
        ArchiveMessage::ChoosePlace => take::choose_place(model),
        ArchiveMessage::Taken {
            repo_id,
            archive_path,
            result,
        } => take::taken(model, &repo_id, &archive_path, result),
        ArchiveMessage::ShowTaken => take::show_taken(model),
        ArchiveMessage::Ready { drag, result } => take::ready(model, drag, result),
        ArchiveMessage::Left(Ok(())) => {}
        ArchiveMessage::Left(Err(error)) => eprintln!("Nana 关不了有密码的压缩包：{error}"),
    }
}

/// 列好的一页交给文件列表。边打字边找时，比框里的字早问的不要。
fn listed(model: &mut ShellViewModel, asked: Asked, result: Result<ArchiveBrowseResponse, String>) {
    let Asked {
        repo_id,
        path,
        query,
        append,
    } = asked;
    if query != query_for(model, &path) {
        eprintln!("Nana 忽略在包里找的过期结果：{path}");
        return;
    }
    let (overview, snapshot) = match result {
        Ok(response) => (
            Some(Overview {
                archive_path: response.archive_path,
                locked: response.locked,
                file_count: response.file_count,
            }),
            Ok(response.snapshot),
        ),
        Err(error) => (None, Err(error)),
    };
    // 打不开时也停在这个包上写出原因，不把原来的文件夹盖成错误。
    if snapshot.is_err() && !append && !model.files.land_failed(&repo_id, &path) {
        eprintln!("Nana 忽略打不开压缩包的过期结果：{path}");
        return;
    }
    let adopt = if append {
        ShellMessage::FilePageLoaded
    } else {
        ShellMessage::FileBrowserLoaded
    };
    reduce::dispatch(model, adopt(snapshot));
    if model.files.current_path == path {
        model.archives.overview = overview;
    }
}

fn unlock(model: &mut ShellViewModel) {
    let Some(repo_id) = model.workspace.active_repo_id.clone() else {
        eprintln!("Nana 解开压缩包时没有资源库");
        return;
    };
    let locked = locked(model);
    let state = &mut model.archives;
    let Some(overview) = state.overview.as_ref().filter(|_| locked) else {
        return;
    };
    if state.unlocking || state.password.0.is_empty() {
        return;
    }
    state.unlocking = true;
    state.trouble.clear();
    state.effects.push(ArchiveEffect::Unlock {
        repo_id,
        archive_path: overview.archive_path.clone(),
        password: state.password.clone(),
    });
}

/// 密码试过了。对了就重列这个文件夹，密码跟着忘掉。
fn unlocked(
    model: &mut ShellViewModel,
    archive_path: &str,
    result: Result<Option<ArchiveLockState>, String>,
) {
    let state = &mut model.archives;
    if state.at != archive_path {
        eprintln!("Nana 输密码的结果回来时已经离开了：{archive_path}");
        // 这时才打开的，照离开那样关掉，不留着密码。
        if result == Ok(None) {
            state.effects.push(ArchiveEffect::Leave);
        }
        return;
    }
    state.unlocking = false;
    match result {
        Ok(None) => {
            state.password = Secret::default();
            state.revealed = false;
            let path = model.files.current_path.clone();
            let ctx = FileContext::from_model(model);
            model.files.request_browse(&ctx, &path);
        }
        Ok(Some(lock)) => {
            if let Some(overview) = state.overview.as_mut() {
                overview.locked = Some(lock);
            }
        }
        Err(error) => {
            eprintln!("Nana 解不开压缩包 {archive_path}：{error}");
            state.trouble = error;
        }
    }
}

/// 归约收尾：换了包或离开包时把上一个的收掉，右栏跟到该写的那一个，选中刚看完的包。
pub(super) fn settle(model: &mut ShellViewModel) {
    let folder = inside(model).unwrap_or_default().to_string();
    let at = place::split(&folder).map_or("", |(archive, _)| archive);
    let state = &mut model.archives;
    if state.folder != folder {
        state.query.clear();
        state.folder.clone_from(&folder);
    }
    if state.at != at {
        state.at = at.to_string();
        state.password = Secret::default();
        state.revealed = false;
        state.unlocking = false;
        state.trouble.clear();
        state.target = None;
        state.taken = None;
    }
    // 只留还套着现在这个包的。切到别的面板再回来时目录没变，留着。
    let still = place::split(&model.files.current_path).map_or("", |(archive, _)| archive);
    // 正在打开的那个还没列出来，先不收。
    if !model.files.loading {
        model
            .archives
            .trail
            .retain(|row| still == row.path || still.starts_with(&format!("{}//", row.path)));
        let outer = place::outer(still);
        if model.archives.entered != outer {
            let before = std::mem::replace(&mut model.archives.entered, outer.to_string());
            if !before.is_empty() {
                model.archives.effects.push(ArchiveEffect::Leave);
            }
        }
    }
    if folder.is_empty() {
        entry::open_previewed(model);
        entry::land(model);
    } else {
        entry::show_pack(model);
    }
}

#[cfg(test)]
mod tests;
