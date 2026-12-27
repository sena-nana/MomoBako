//! 收集口在界面里的那一半：各个入口把要收的东西写成一次请求，结果回来以后重读目录，记下「刚收进来」的这一批。
//!
//! 入口有选择文件、从资源管理器或浏览器拖进来、粘贴、截屏、从压缩包里取。它们只写 [`GatherRequest`]，
//! 怎么取、怎么查重、怎么起名都在后端（`docs/api-design.md` 的 Gather API）。一次收集不锁住文件列表，
//! 下载慢的时候照样能改名、能接着收；进度和取消在任务弹层里那一行。
//!
//! 库里已经有的不再收。结果留在收进去的那个文件夹里：说明句接着说一句、能撤，重复的那几件当场改主意。

use std::sync::Arc;

use nana_ui_core::DataTransfer;

use crate::backend::services::repository::{
    DuplicateChoice, GatherItem, GatherMethod, GatherRequest, GatherResponse, GatherSource,
};

use super::files::{self, FileContext, FileDialog};
use super::inspect::search::SearchRow;
use super::operations::{self, OperationMessage};
use super::status::FailureSource;
use super::{ShellMessage, ShellViewModel, archive_page};

mod outcome;
#[cfg(test)]
mod tests;

pub(crate) use outcome::Outcome;

/// 收集的消息。
#[derive(Clone, Debug)]
pub enum GatherMessage {
    /// 收剪贴板里的东西。
    Paste,
    /// 选几个文件收进来。
    PickFiles,
    /// 截一块屏幕收进来。
    Shoot,
    /// 不截了，或者没截成。
    ShotDropped(Option<String>),
    /// 有结果了，带着当时的请求。
    Settled {
        request: GatherRequest,
        result: Result<GatherResponse, String>,
    },
    /// 撤掉刚收进来的这一批。
    Undo,
    /// 库里有了的那几件，换一种做法再来一次。
    Again(DuplicateChoice),
    /// 去看库里已有的那一件。
    ShowKnown,
}

/// 交给后台做的。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum GatherEffect {
    /// 请用户选一块屏幕再收。
    Shoot {
        repo_id: String,
        parent: Option<String>,
    },
    Run(GatherRequest),
    /// 从别的程序拿到的内容，先认出里面有什么再收。
    Unpack {
        repo_id: String,
        parent: Option<String>,
        method: GatherMethod,
        offered: Offered,
    },
}

/// 从剪贴板或拖放里拿到的一份内容，还没认。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Offered {
    pub paths: Vec<String>,
    pub png: Option<Arc<[u8]>>,
    pub html: Option<String>,
    pub uris: Vec<String>,
    pub text: Option<String>,
}

impl Offered {
    /// 读出能用的几种格式。读不出来的记日志，当它没有。
    pub(crate) fn read(transfer: &DataTransfer) -> Self {
        fn kept<T, E: std::fmt::Display>(what: &str, read: Result<Option<T>, E>) -> Option<T> {
            read.unwrap_or_else(|error| {
                eprintln!("Nana 读不出拿到的{what}：{error}");
                None
            })
        }
        let paths = kept("文件", transfer.read_file_paths()).unwrap_or_default();
        Self {
            paths: paths
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect(),
            png: kept("图片", transfer.read_png()),
            html: kept("网页片段", transfer.read_html()),
            uris: kept("地址", transfer.read_uri_list()).unwrap_or_default(),
            text: kept("文字", transfer.read_text()),
        }
    }

    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// 收集的状态。
#[derive(Clone, Debug, Default)]
pub struct GatherState {
    effects: Vec<GatherEffect>,
    /// 正盖着选区的窗口。
    shooting: bool,
    /// 刚收完的这一批。
    outcome: Option<Outcome>,
}

impl GatherState {
    pub(crate) fn take_effects(&mut self) -> Vec<GatherEffect> {
        std::mem::take(&mut self.effects)
    }

    /// 取走刚排下的收集：收进哪、本机上的哪些路径。没有时为空。
    #[cfg(test)]
    pub(crate) fn take_paths(&mut self) -> Option<(Option<String>, Vec<String>)> {
        let Some(GatherEffect::Run(request)) = self.take_effects().pop() else {
            return None;
        };
        let paths = request.items.into_iter().map(|item| match item.source {
            GatherSource::Path { path } | GatherSource::Archive { path, .. } => path,
            source => panic!("不是本机上的路径：{source:?}"),
        });
        Some((request.parent_path, paths.collect()))
    }

    #[cfg(test)]
    pub(crate) fn effects(&self) -> &[GatherEffect] {
        &self.effects
    }

    /// 换了资源库：上一批的结果不再显示。
    pub(super) fn clear(&mut self) {
        self.outcome = None;
    }

    /// 正看着这个文件夹时，刚收进来的那一批。
    pub(crate) fn outcome_in(&self, folder: &str) -> Option<&Outcome> {
        self.outcome
            .as_ref()
            .filter(|outcome| outcome.folder == folder)
    }

    /// 这一件是不是刚收进来的。
    pub(crate) fn is_fresh(&self, path: &str) -> bool {
        let outcome = self.outcome.as_ref();
        outcome.is_some_and(|outcome| outcome.fresh.contains(path))
    }

    /// 标着「刚收进来」的是哪一批，没有时为空。
    pub(crate) fn fresh_batch(&self) -> Option<String> {
        self.outcome.as_ref()?.operation_id.clone()
    }

    /// 「库里有了」那张卡片上的小图。
    pub(super) fn covers(&self) -> impl Iterator<Item = String> {
        let known = self.outcome.iter().filter_map(|one| one.known.first());
        known.filter_map(|known| known.thumbnail_path.clone())
    }

    #[cfg(any(test, feature = "acceptance"))]
    pub(crate) fn show(&mut self, outcome: Option<Outcome>) {
        self.outcome = outcome;
    }
}

pub(crate) fn gather_message(message: GatherMessage) -> ShellMessage {
    ShellMessage::Gather(message)
}

/// 本机上的几个路径。
pub(crate) fn path_items(paths: impl IntoIterator<Item = String>) -> Vec<GatherItem> {
    paths
        .into_iter()
        .map(|path| item(GatherSource::Path { path }))
        .collect()
}

/// 只说清楚从哪来的一件。
pub(crate) fn item(source: GatherSource) -> GatherItem {
    GatherItem {
        source,
        name: None,
        metadata: Default::default(),
        tags: Vec::new(),
    }
}

/// 收进 `parent`，最外层是空的。没有资源库或没有东西时不收，返回收没收。
pub(super) fn start(
    model: &mut ShellViewModel,
    parent: Option<String>,
    method: GatherMethod,
    items: Vec<GatherItem>,
) -> bool {
    let Some(repo_id) = model.workspace.active_repo_id.clone() else {
        eprintln!("Nana 没有资源库，收不了东西");
        return false;
    };
    if items.is_empty() {
        return false;
    }
    model.gather.effects.push(GatherEffect::Run(GatherRequest {
        repo_id,
        parent_path: parent,
        method,
        on_duplicate: DuplicateChoice::default(),
        items,
    }));
    true
}

/// 系统选择器（或离屏场景里的路径框）交回的路径。压缩包收里面的东西，别的照原样收。返回收没收。
pub(super) fn picked(model: &mut ShellViewModel, paths: Vec<String>, archive: bool) -> bool {
    if !can_collect(model) {
        eprintln!("Nana 现在看着的地方不能收东西");
        return false;
    }
    let paths = paths
        .into_iter()
        .map(|path| path.trim().to_string())
        .filter(|path| !path.is_empty());
    let parent = files::here(model);
    if archive {
        let items = paths.map(|path| {
            item(GatherSource::Archive {
                path,
                entries: Vec::new(),
            })
        });
        let items = items.collect();
        return start(model, parent, GatherMethod::Archive, items);
    }
    let items = path_items(paths);
    start(model, parent, GatherMethod::Picker, items)
}

/// 离屏场景里的路径框提交了，一行一个路径。
pub(super) fn submit_dialog(model: &mut ShellViewModel) {
    let archive = model.files.dialog == FileDialog::ImportArchive;
    let draft = &model.files.import_draft;
    let paths = draft.split(['\n', '\r', ';']).map(str::to_string);
    let paths = paths.collect();
    if picked(model, paths, archive) {
        model.files.finish_dialog_success();
    }
}

/// 收从别的程序拖来、粘贴来的一份内容。
pub(super) fn unpack(
    model: &mut ShellViewModel,
    parent: Option<String>,
    method: GatherMethod,
    offered: Offered,
) {
    let Some(repo_id) = model.workspace.active_repo_id.clone() else {
        eprintln!("Nana 没有资源库，收不了东西");
        return;
    };
    if offered.is_empty() {
        eprintln!("Nana 拿到的内容是空的");
        return;
    }
    model.gather.effects.push(GatherEffect::Unpack {
        repo_id,
        parent,
        method,
        offered,
    });
}

/// 现在看着的地方能不能收：在一个能写的文件夹里。
pub(super) fn can_collect(model: &ShellViewModel) -> bool {
    model.files.can_collect(&FileContext::from_model(model))
}

/// 归约。
pub(super) fn reduce(model: &mut ShellViewModel, message: GatherMessage) {
    match message {
        GatherMessage::Paste => paste(model),
        GatherMessage::PickFiles => {
            if can_collect(model) {
                model.input.queue_import_files_dialog();
            } else {
                eprintln!("Nana 现在看着的地方不能添加文件");
            }
        }
        GatherMessage::Shoot => shoot(model),
        GatherMessage::ShotDropped(error) => {
            model.gather.shooting = false;
            if let Some(error) = error {
                model
                    .status
                    .fail(FailureSource::Gather, format!("没能截屏：{error}"));
            }
        }
        GatherMessage::Settled { request, result } => settled(model, request, result),
        GatherMessage::Undo => {
            let undone = model.gather.outcome.as_ref();
            let Some(operation_id) = undone.and_then(|outcome| outcome.operation_id.clone()) else {
                eprintln!("Nana 没有可以撤的收集");
                return;
            };
            operations::reduce(model, OperationMessage::UndoGathered(operation_id));
        }
        GatherMessage::Again(choice) => again(model, choice),
        GatherMessage::ShowKnown => {
            let known = model.gather.outcome.as_ref();
            let Some(known) = known.and_then(|outcome| outcome.known.first()).cloned() else {
                eprintln!("Nana 没有库里已有的那一件可看");
                return;
            };
            show_known(model, known);
        }
    }
}

/// 能不能截：系统支持，有资源库，也没有正在截。在别的软件里按的时候不管这边正看着哪里。
pub(super) fn can_shoot(model: &ShellViewModel) -> bool {
    crate::screenshot::SUPPORTED
        && model.workspace.active_repo_id.is_some()
        && !model.gather.shooting
}

/// 截下来的收进正看着的文件夹；正看着的地方收不了东西时收在最外层。
fn shoot(model: &mut ShellViewModel) {
    let Some(repo_id) = model.workspace.active_repo_id.clone() else {
        eprintln!("Nana 没有资源库，截屏没地方收");
        return;
    };
    let parent = can_collect(model).then(|| files::here(model)).flatten();
    model.gather.shooting = true;
    model
        .gather
        .effects
        .push(GatherEffect::Shoot { repo_id, parent });
}

fn paste(model: &mut ShellViewModel) {
    if !can_collect(model) {
        eprintln!("Nana 现在看着的地方不能粘贴进来");
        return;
    }
    let offered = crate::host_bridge::read_clipboard().map(|transfer| Offered::read(&transfer));
    let Some(offered) = offered.filter(|offered| !offered.is_empty()) else {
        let message = "剪贴板里没有能收进来的东西";
        model.status.warn(FailureSource::Gather, message);
        return;
    };
    let parent = files::here(model);
    unpack(model, parent, GatherMethod::Paste, offered);
}

/// 有结果了：重读看着的目录和文件夹树，记下这一批，没收成的说清楚。
fn settled(
    model: &mut ShellViewModel,
    request: GatherRequest,
    result: Result<GatherResponse, String>,
) {
    if request.method == GatherMethod::Screenshot {
        model.gather.shooting = false;
    }
    let from_tool = matches!(request.method, GatherMethod::Picker | GatherMethod::Archive);
    if from_tool {
        super::admin::note_file_import_settled(model, result.is_ok());
    }
    let here = model.workspace.active_repo_id.as_deref() == Some(request.repo_id.as_str());
    let response = match result {
        Ok(response) => response,
        // 取消不是出错，什么都没收进来。
        Err(error) if error.contains("cancelled") => {
            eprintln!("Nana 收集已取消：{error}");
            archive_page::settled(model, &request, Err("已经停下"));
            return;
        }
        Err(error) => {
            if !archive_page::settled(model, &request, Err(&error)) {
                let message = format!("没能收进来：{error}");
                model.status.fail(FailureSource::Gather, message);
            }
            return;
        }
    };
    for failure in &response.failed {
        eprintln!("Nana 有一件没收进来 {}：{}", failure.name, failure.reason);
    }
    let told = archive_page::settled(model, &request, Ok(&response));
    if !told && let Some(message) = outcome::trouble(&response) {
        model.status.fail(FailureSource::Gather, message);
    }
    if !here {
        eprintln!("Nana 收集的结果回来时已经换了资源库：{}", request.repo_id);
        return;
    }
    if response.operation_id.is_some() {
        operations::reread(model, &request.repo_id, true);
        model.reload_operations();
    }
    if !response.collected.is_empty() || !response.duplicates.is_empty() {
        model.gather.outcome = Some(Outcome::new(&request, response));
    }
}

/// 对库里有了的那几件改主意。内容和库里的一样，直接用库里那份，不用再取一遍。
fn again(model: &mut ShellViewModel, choice: DuplicateChoice) {
    let Some(outcome) = &mut model.gather.outcome else {
        eprintln!("Nana 没有要改主意的重复");
        return;
    };
    let items = outcome.known.drain(..).map(|known| known.item).collect();
    let request = GatherRequest {
        on_duplicate: choice,
        items,
        ..outcome.request.clone()
    };
    if request.items.is_empty() {
        eprintln!("Nana 库里有了的那几件已经处理过了");
        return;
    }
    model.gather.effects.push(GatherEffect::Run(request));
}

/// 打开库里已有的那一件：文件夹进到里面，文件看预览。
fn show_known(model: &mut ShellViewModel, known: outcome::Known) {
    let Some(asset_id) = known.asset_id else {
        model.apply_open_folder(known.path);
        return;
    };
    let repo_id = model.workspace.active_repo_id.clone().unwrap_or_default();
    let filename = known.path.rsplit('/').next().unwrap_or(&known.path);
    super::inspect::search::open_hit(
        model,
        SearchRow {
            repo_id,
            asset_id,
            filename: filename.to_string(),
            repo_name: model.repository_name.clone(),
            path: known.path,
            ..SearchRow::default()
        },
    );
}

/// 撤完了：撤的正好是刚收进来的这一批，就不再显示它。
pub(super) fn undone(model: &mut ShellViewModel, operation_id: &str) {
    let outcome = model.gather.outcome.as_ref();
    if outcome.is_some_and(|outcome| outcome.operation_id.as_deref() == Some(operation_id)) {
        model.gather.outcome = None;
    }
}
