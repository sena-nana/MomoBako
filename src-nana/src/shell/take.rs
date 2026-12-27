//! 取用：把素材交到 MomoBako 外面。
//!
//! 复制、拖出、用别的软件打开和导出说的是同一件事：选了哪些（[`Pick`]）、转不转格式、交到哪（[`Exit`] 或者
//! 导出的去处）。找文件、备文件都在这里：本机上有的直接交；压缩包里的、在线的和要另做画面的，先请后端
//! （`services/repository/take`）备到暂存文件夹，好了再交。
//!
//! - `take/picks.rs`：选中的每一项在哪、有多大、没有本地文件时怎么取；
//! - `take/export.rs`：导出那张卡片的归约，`take/export_view.rs` 是它写什么；
//! - `take/estimate.rs`：导出以后大概多大；
//! - `take/open_with.rs`：平时用什么打开。

use super::commands::browsing;
use super::files::FileContext;
use super::status::FailureSource;
use super::{ShellMessage, ShellViewModel};
use crate::backend::services::repository::{TakeItem, TakeRequest, TakeResponse, TakeTarget};
use crate::clipboard::ClipboardOffer;
use crate::open_with::SYSTEM_DEFAULT;

mod estimate;
mod export;
mod export_view;
mod open_with;
mod picks;

pub(crate) use export::ExportMessage;
pub(super) use export::{ExportState, close as close_export};
pub(super) use export_view::{ExportView, FormatChoice, preparing_text};
pub(crate) use open_with::OpenMessage;
pub(super) use open_with::{AppRow, OpenState, OpenView, open_label};
use picks::{Pick, picks};

/// 用系统默认的软件一次最多打开几个。再多多半是点错了，会一下子弹出一屏窗口。
const MOST_WINDOWS: usize = 15;

#[derive(Clone, Debug)]
pub enum TakeMessage {
    /// 复制选中的：文件、单张图的画面，再加网址或路径。
    Copy,
    /// 只复制选中文件的路径。
    CopyPaths,
    /// 用平时的软件打开选中的。
    OpenUsual,
    /// 后端备好了要交出去的文件。
    Prepared {
        ticket: u64,
        result: Result<TakeResponse, String>,
    },
    /// 不等备文件了。
    CancelPrepare,
    /// 交给剪贴板或别的软件的结果。
    Delivered {
        what: &'static str,
        result: Result<(), String>,
    },
    Export(ExportMessage),
    OpenWith(OpenMessage),
}

/// 交到哪。导出有自己的去处和选项，不在这里。
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Exit {
    Clipboard,
    Drag,
    /// 有编号时用这个软件，没有时各用各的平时用的。
    Open(Option<String>),
}

impl Exit {
    /// 失败时开头怎么说。
    fn trouble(&self) -> &'static str {
        match self {
            Self::Clipboard => "没复制成",
            Self::Drag => "没拖出去",
            Self::Open(_) => "没打开",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum TakeEffect {
    /// 请后端备文件。
    Prepare {
        ticket: u64,
        request: TakeRequest,
    },
    /// 导出。
    Export {
        ticket: u64,
        request: TakeRequest,
    },
    /// 取消正在备的或正在导出的，`phase` 见 `TakeProgress`。
    Cancel {
        phase: &'static str,
    },
    Clipboard(ClipboardOffer),
    /// 列出能打开这种文件的软件。
    ListApps {
        extension: String,
    },
    Open {
        app: String,
        extension: String,
        files: Vec<String>,
    },
}

/// 正在备的这一次。
#[derive(Clone, Debug)]
struct Preparing {
    ticket: u64,
    picks: Vec<Pick>,
    exit: Exit,
}

/// 取用的界面状态。
#[derive(Clone, Debug, Default)]
pub struct TakeState {
    /// 每次备文件和导出一个号，迟到的结果按号丢掉。
    tickets: u64,
    preparing: Option<Preparing>,
    /// 上一次为拖出备好的：选的是哪些、文件在哪。松手太早没拖成时，再拖一次不用重备。
    kept: Option<(Vec<String>, Vec<String>)>,
    pub(super) export: ExportState,
    pub(super) open: OpenState,
    effects: Vec<TakeEffect>,
}

impl TakeState {
    pub(crate) fn take_effects(&mut self) -> Vec<TakeEffect> {
        std::mem::take(&mut self.effects)
    }

    /// 取消落空了：导出的按钮恢复可点，可以再取消一次。
    pub(crate) fn note_cancel_missed(&mut self, phase: &str) {
        if phase == "export" {
            self.export.note_cancel_missed();
        }
    }

    fn ticket(&mut self) -> u64 {
        self.tickets += 1;
        self.tickets
    }
}

/// 命令和菜单现在能不能取用选中的：看着列表或预览页，选了东西，不在回收站里。
pub(super) fn can_take(model: &ShellViewModel) -> bool {
    !FileContext::from_model(model).trash
        && (browsing(model) || super::files_view::previewing(model))
        && !chosen_paths(model).is_empty()
}

/// 要取的是哪些：预览页开着时是正在看的，否则是选中的，按列表里的先后。
pub(super) fn chosen_paths(model: &ShellViewModel) -> Vec<String> {
    if super::files_view::previewing(model) {
        return model
            .inspect
            .open_path()
            .map(str::to_string)
            .into_iter()
            .collect();
    }
    let ctx = FileContext::from_model(model);
    let selected = model.files.selected_paths();
    let mut paths = model
        .files
        .listed_rows(&ctx)
        .into_iter()
        .filter(|row| selected.contains(&row.path))
        .map(|row| row.path.clone())
        .collect::<Vec<_>>();
    for path in selected {
        if !paths.contains(path) {
            paths.push(path.clone());
        }
    }
    paths
}

pub(super) fn reduce(model: &mut ShellViewModel, message: TakeMessage) {
    match message {
        TakeMessage::Copy => hand_chosen(model, Exit::Clipboard),
        TakeMessage::OpenUsual => hand_chosen(model, Exit::Open(None)),
        TakeMessage::CopyPaths => copy_paths(model),
        TakeMessage::Prepared { ticket, result } => prepared(model, ticket, result),
        TakeMessage::CancelPrepare => {
            if model.take.preparing.take().is_some() {
                model
                    .take
                    .effects
                    .push(TakeEffect::Cancel { phase: "stage" });
            }
        }
        TakeMessage::Delivered { what, result } => {
            if let Err(error) = result {
                fail(model, what, &error);
            }
        }
        TakeMessage::Export(message) => export::reduce(model, message),
        TakeMessage::OpenWith(message) => open_with::reduce(model, message),
    }
}

fn hand_chosen(model: &mut ShellViewModel, exit: Exit) {
    if !can_take(model) {
        eprintln!("Nana 现在没有可以取用的东西");
        return;
    }
    let paths = chosen_paths(model);
    hand(model, &paths, exit);
}

/// 把这几项交出去。本机上都有就直接交，否则先请后端备好。
pub(super) fn hand(model: &mut ShellViewModel, paths: &[String], exit: Exit) {
    let picks = picks(model, paths);
    if picks.is_empty() {
        eprintln!("Nana 没有要交出去的东西");
        return;
    }
    model.status.resolve(FailureSource::Host);
    if exit == Exit::Drag
        && let Some((kept, files)) = &model.take.kept
        && kept == paths
        && files.iter().all(|file| std::path::Path::new(file).exists())
    {
        let files = files.clone();
        model.input.drag_out(files);
        return;
    }
    let local = picks
        .iter()
        .map(|pick| pick.local.clone())
        .collect::<Option<Vec<_>>>();
    // 单张图另做一张 PNG，粘进聊天和画图里就是画面。
    let picture =
        exit == Exit::Clipboard && matches!(picks.as_slice(), [pick] if pick.is_picture());
    if let Some(files) = local.filter(|_| !picture) {
        deliver(model, &picks, exit, files, None);
        return;
    }
    if let Some(pick) = picks.iter().find(|pick| pick.unreachable()) {
        let reason = format!("「{}」不在这台电脑上，来源也没有下载的办法", pick.name);
        fail(model, exit.trouble(), &reason);
        return;
    }
    let Some(repo_id) = model.workspace.active_repo_id.clone() else {
        eprintln!("Nana 取用时没有资源库");
        return;
    };
    if model.take.preparing.is_some() {
        // 后一次顶掉前一次：等的是新要的这些。
        model
            .take
            .effects
            .push(TakeEffect::Cancel { phase: "stage" });
    }
    let ticket = model.take.ticket();
    let request = TakeRequest {
        repo_id,
        items: items(&picks),
        convert: None,
        picture,
        target: TakeTarget::Staging,
    };
    model.take.preparing = Some(Preparing {
        ticket,
        picks,
        exit,
    });
    model
        .take
        .effects
        .push(TakeEffect::Prepare { ticket, request });
}

fn items(picks: &[Pick]) -> Vec<TakeItem> {
    let item = |pick: &Pick| TakeItem {
        path: pick.path.clone(),
        download: pick.download.clone(),
    };
    picks.iter().map(item).collect()
}

/// 后端备好了。取消了的和被后一次顶掉的不交。
fn prepared(model: &mut ShellViewModel, ticket: u64, result: Result<TakeResponse, String>) {
    if model.take.preparing.as_ref().map(|work| work.ticket) != Some(ticket) {
        eprintln!("Nana 这次备文件已经不要了：{ticket}");
        return;
    }
    let Some(Preparing { picks, exit, .. }) = model.take.preparing.take() else {
        return;
    };
    let response = match result {
        Ok(response) => response,
        Err(error) if cancelled(&error) => {
            eprintln!("Nana 备文件取消了");
            return;
        }
        Err(error) => return fail(model, exit.trouble(), &error),
    };
    for failed in &response.failed {
        eprintln!("Nana 没能备好 {}：{}", failed.path, failed.reason);
    }
    let trouble = failures(&response.failed);
    if response.files.is_empty() {
        let reason = trouble.unwrap_or_else(|| "没有可以交出去的文件".into());
        return fail(model, exit.trouble(), &reason);
    }
    if let Some(trouble) = trouble {
        model.status.warn(FailureSource::Host, trouble);
    }
    let files = response
        .files
        .into_iter()
        .map(|file| file.path)
        .collect::<Vec<_>>();
    if exit == Exit::Drag && response.failed.is_empty() {
        let paths = picks.iter().map(|pick| pick.listed.clone()).collect();
        model.take.kept = Some((paths, files.clone()));
    }
    deliver(model, &picks, exit, files, response.picture);
}

/// 几个没成，写成一句。
fn failures(failed: &[crate::backend::services::repository::TakeFailure]) -> Option<String> {
    let first = failed.first()?;
    let name = leaf(&first.path);
    Some(match failed.len() {
        1 => format!("「{name}」没取到：{}", first.reason),
        many => format!("有 {many} 个没取到，「{name}」：{}", first.reason),
    })
}

fn leaf(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// 文件已经在本机上了，交给去处。
fn deliver(
    model: &mut ShellViewModel,
    picks: &[Pick],
    exit: Exit,
    files: Vec<String>,
    picture: Option<String>,
) {
    match exit {
        Exit::Clipboard => {
            // 都有网址时文字是网址，否则是文件在哪。
            let links = picks
                .iter()
                .map(|pick| pick.url.clone())
                .collect::<Option<Vec<_>>>();
            let text = links.unwrap_or_else(|| files.clone()).join("\n");
            model
                .take
                .effects
                .push(TakeEffect::Clipboard(ClipboardOffer {
                    files,
                    picture,
                    text,
                }));
        }
        Exit::Drag => model.input.drag_out(files),
        Exit::Open(app) => open_files(model, app, files),
    }
}

/// 打开：各种文件用各自平时的软件，同一个软件的一次交过去。
pub(super) fn open_files(model: &mut ShellViewModel, app: Option<String>, files: Vec<String>) {
    let mut groups = Vec::<(String, String, Vec<String>)>::new();
    for file in files {
        let extension = extension_of(&file);
        let app = app.clone().unwrap_or_else(|| {
            let usual = model.settings.open_with.get(&extension);
            usual.map_or_else(|| SYSTEM_DEFAULT.to_string(), |app| app.id.clone())
        });
        match groups.iter_mut().find(|(known, ..)| *known == app) {
            Some((.., files)) => files.push(file),
            None => groups.push((app, extension, vec![file])),
        }
    }
    for (app, extension, files) in groups {
        if app != SYSTEM_DEFAULT {
            model.take.effects.push(TakeEffect::Open {
                app,
                extension,
                files,
            });
        } else if files.len() > MOST_WINDOWS {
            let reason = format!("系统默认的软件一次最多打开 {MOST_WINDOWS} 个，少选几个再试");
            fail(model, "没打开", &reason);
        } else {
            for file in files {
                model.input.remember_external(&file, false);
            }
        }
    }
}

/// 小写、不带点的扩展名，没有时为空。
fn extension_of(path: &str) -> String {
    std::path::Path::new(path)
        .extension()
        .map(|extension| extension.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

fn copy_paths(model: &mut ShellViewModel) {
    if !can_take(model) {
        eprintln!("Nana 现在没有可以复制路径的东西");
        return;
    }
    let paths = chosen_paths(model);
    let places = picks(model, &paths)
        .into_iter()
        .filter_map(|pick| pick.place)
        .collect::<Vec<_>>();
    if places.is_empty() {
        return fail(model, "没复制成", "在线的东西还没有本地路径");
    }
    model
        .take
        .effects
        .push(TakeEffect::Clipboard(ClipboardOffer {
            text: places.join("\n"),
            ..ClipboardOffer::default()
        }));
}

fn fail(model: &mut ShellViewModel, what: &str, reason: &str) {
    model
        .status
        .fail(FailureSource::Host, format!("{what}：{reason}"));
}

/// 后端任务是被取消的，不是失败。
fn cancelled(error: &str) -> bool {
    error.contains("repository operation cancelled")
}

pub(super) fn message(message: TakeMessage) -> ShellMessage {
    ShellMessage::Take(message)
}

#[cfg(test)]
mod tests;
