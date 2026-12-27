//! 取用：把素材交到 MomoBako 外面。
//!
//! 复制、拖出、用别的软件打开和导出说的是同一件事：选了哪些（[`Pick`]）、转不转格式、交到哪（[`Exit`] 或者
//! 导出的去处）。找文件、备文件都在这里：本机上有的直接交；压缩包里的、在线的和要另做画面的，先请后端
//! （`services/repository/take`）备到暂存文件夹，好了再交。
//!
//! 每一次交出去先占一个号（[`TakeState::begin`]）。还在备的复制只被新的复制顶掉；还在备的打开和拖出，后面交了别的就
//! 作废，免得过一会儿突然弹出来。写剪贴板前再核对一次号，先点的不会盖掉后点的。
//!
//! - `take/picks.rs`：选中的每一项在哪、有多大、没有本地文件时怎么取；
//! - `take/scope.rs`：要取的是列表里的几项，还是整组；
//! - `take/overview.rs`：选中的合起来看，记着上一次算的；
//! - `take/export.rs`：导出那张卡片的归约，`take/export_view.rs` 是它写什么；
//! - `take/estimate.rs`：导出以后大概多大；
//! - `take/unread.rs`：选中的里面还没读到内容的怎么估、怎么取；
//! - `take/open_with.rs`：平时用什么打开。

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::commands::browsing;
use super::files::FileContext;
use super::status::FailureSource;
use super::{ShellMessage, ShellViewModel};
use crate::backend::services::repository::CANCELLED;
use crate::backend::services::repository::{
    ChosenGroups, GroupsSummary, GroupsSummaryRequest, TakeFailure, TakeItem, TakeRequest,
    TakeResponse, TakeTarget,
};
use crate::clipboard::{self, ClipboardOffer, Turn, Written};
use crate::open_with::SYSTEM_DEFAULT;

mod estimate;
mod export;
mod export_view;
mod open_with;
mod overview;
mod picks;
mod scope;
mod unread;

pub(crate) use export::ExportMessage;
pub(super) use export::{ExportState, close as close_export};
pub(super) use export_view::{ExportView, FormatChoice, preparing_text};
pub(crate) use open_with::OpenMessage;
pub(super) use open_with::{AppRow, OpenState, OpenView, open_label};
use overview::{Memo, ScopeKey};
use picks::{Pick, picks};
use scope::Scope;
pub(crate) use unread::OnlineLookup;
pub(super) use unread::settle as settle_counts;

/// 用系统默认的软件一次最多打开几个。再多多半是点错了，会一下子弹出一屏窗口。
const MOST_WINDOWS: usize = 15;
/// 打开的不是原件时说一句。
const COPY_ONLY: &str = "打开的是临时取出来的一份，在别的软件里改了不会存回资源库";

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
    /// 整组的已经写进剪贴板了。文件都由后端直接写，这里只收没带上的。
    Copied {
        ticket: u64,
        result: Result<CopiedGroups, String>,
    },
    /// 后端收下了，结果随后另外到。
    Queued,
    /// 不等备文件了：详情里正说着的那一次。
    CancelPrepare,
    /// 交给剪贴板或别的软件的结果。
    Delivered {
        what: &'static str,
        result: Result<Written, String>,
    },
    /// 选中的数好了。
    Counted {
        generation: u64,
        result: Result<GroupsSummary, String>,
    },
    Export(ExportMessage),
    OpenWith(OpenMessage),
}

/// 整组复制完，没带上的那些。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CopiedGroups {
    /// 没取到的。
    pub(crate) failed: Vec<TakeFailure>,
    /// 写得怎么样。
    pub(crate) written: Written,
}

/// 交到哪。导出有自己的去处和选项，不在这里。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Exit {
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
        online: Option<OnlineLookup>,
    },
    /// 找到整组的文件，写进剪贴板。`only_paths` 时只写它们在哪。
    CopyGroups {
        ticket: u64,
        turn: Turn,
        request: TakeRequest,
        only_paths: bool,
    },
    /// 导出。
    Export {
        ticket: u64,
        request: TakeRequest,
        online: Option<OnlineLookup>,
    },
    /// 数选中的一共有多少，估导出以后多大。
    Count {
        generation: u64,
        request: GroupsSummaryRequest,
    },
    /// 取消这个号的备文件或导出，还在排队的也算。
    Cancel { ticket: u64 },
    /// `turn` 不是最后一次复制的就不写了。
    Clipboard { turn: Turn, offer: ClipboardOffer },
    /// 列出能打开这种文件的软件。
    ListApps { extension: String },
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
    turn: Turn,
    repo_id: String,
    /// 开始备的时候要另备的那几项是什么样，拖出去的才记。
    stamps: Vec<Stamp>,
}

/// 为一次拖出备好的。
#[derive(Clone, Debug)]
struct Kept {
    repo_id: String,
    paths: Vec<String>,
    stamps: Vec<Stamp>,
    files: Vec<String>,
    /// 里面另备的那几个，清掉了就要重新备。
    made: Vec<String>,
}

/// 一项备的时候是什么样：原件（压缩包里的看那个包）的大小和修改时间，和列表里写的。变了就要重新备。
#[derive(Clone, Debug, PartialEq)]
struct Stamp {
    original: Option<(u64, std::time::SystemTime)>,
    bytes: Option<u64>,
    modified: String,
}

/// 取用的界面状态。
#[derive(Clone, Debug, Default)]
pub struct TakeState {
    /// 每次备文件和导出一个号，迟到的结果按号丢掉。
    tickets: u64,
    /// 还在备的，先来的在前。复制最多一次，打开和拖出合起来最多一次。
    preparing: Vec<Preparing>,
    /// 上一次为拖出备好的。松手太早没拖成时，再拖一次不用重备。
    kept: Option<Kept>,
    summary: Memo<export_view::Summary>,
    counted: unread::Counted,
    /// 选中的都是同一种文件时的扩展名，混着时为空。
    kind: Memo<String>,
    pub(super) export: ExportState,
    pub(super) open: OpenState,
    effects: Vec<TakeEffect>,
}

impl TakeState {
    pub(crate) fn take_effects(&mut self) -> Vec<TakeEffect> {
        std::mem::take(&mut self.effects)
    }

    /// 换了资源库：同样的路径已经是别的东西。
    pub(super) fn forget_kept(&mut self) {
        self.kept = None;
    }

    /// 开始新的一次取用，返回这一次写剪贴板用的号。前面还在备的打开和拖出不要了；复制要等的是「粘贴」，
    /// 只有又复制了别的才不要。
    pub(crate) fn begin(&mut self, exit: &Exit) -> Turn {
        let copies = *exit == Exit::Clipboard;
        let (waiting, stopped) = std::mem::take(&mut self.preparing)
            .into_iter()
            .partition(|work| work.exit == Exit::Clipboard && !copies);
        self.preparing = waiting;
        let stopped: Vec<Preparing> = stopped;
        let cancelled = stopped.iter().map(|work| TakeEffect::Cancel {
            ticket: work.ticket,
        });
        self.effects.extend(cancelled);
        match exit {
            Exit::Clipboard => clipboard::claim(),
            _ => Turn::default(),
        }
    }

    /// 这一次备好了或者不等了。不在备的交回空的。
    fn stop_preparing(&mut self, ticket: u64) -> Option<Preparing> {
        let at = self
            .preparing
            .iter()
            .position(|work| work.ticket == ticket)?;
        Some(self.preparing.remove(at))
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
        && if super::files_view::previewing(model) {
            model.inspect.open_path().is_some()
        } else {
            model.library_views.chosen_groups().is_some()
                || !model.files.selected_paths().is_empty()
        }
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
    let mut left = selected.iter().map(String::as_str).collect::<HashSet<_>>();
    let mut paths = model
        .files
        .listed_rows(&ctx)
        .into_iter()
        .filter(|row| left.remove(row.path.as_str()))
        .map(|row| row.path.clone())
        .collect::<Vec<_>>();
    // 列表里没有的接在后面。
    let rest = selected.iter().filter(|path| left.remove(path.as_str()));
    paths.extend(rest.cloned());
    paths
}

/// 选着的整组。预览页开着时取的是正在看的那个文件。
fn chosen_groups(model: &ShellViewModel) -> Option<&Arc<ChosenGroups>> {
    let groups = model.library_views.chosen_groups();
    groups.filter(|_| !super::files_view::previewing(model))
}

/// 现在要取的是哪些的键，算起来比列出来便宜。
fn chosen_key(model: &ShellViewModel) -> ScopeKey<'_> {
    if let Some(groups) = chosen_groups(model) {
        return ScopeKey::groups(model, groups);
    }
    let previewed = super::files_view::previewing(model).then(|| {
        Cow::Owned(
            model
                .inspect
                .open_path()
                .map(str::to_string)
                .into_iter()
                .collect(),
        )
    });
    ScopeKey::of(model, previewed)
}

/// 后端认这个号的任务编号。
pub(crate) fn task_id(ticket: u64) -> String {
    format!("momobako.take.{ticket}")
}

pub(super) fn reduce(model: &mut ShellViewModel, message: TakeMessage) {
    match message {
        TakeMessage::Copy => hand_chosen(model, Exit::Clipboard),
        TakeMessage::OpenUsual => hand_chosen(model, Exit::Open(None)),
        TakeMessage::CopyPaths => copy_paths(model),
        TakeMessage::Prepared { ticket, result } => prepared(model, ticket, result),
        TakeMessage::Copied { ticket, result } => copied(model, ticket, result),
        TakeMessage::CancelPrepare => {
            let shown = export_view::shown_preparing(model).map(|(work, _)| work.ticket);
            let newest = model.take.preparing.last().map(|work| work.ticket);
            if let Some(ticket) = shown.or(newest) {
                let stopped = model.take.stop_preparing(ticket);
                if stopped.is_some_and(|work| work.exit == Exit::Clipboard) {
                    // 正要写剪贴板的也作废。
                    clipboard::claim();
                }
                model.take.effects.push(TakeEffect::Cancel { ticket });
            }
        }
        TakeMessage::Queued => {}
        TakeMessage::Delivered { what, result } => match result {
            Ok(written) => {
                if let Some(said) = shortfall(&written) {
                    model.status.warn(FailureSource::Host, said);
                }
            }
            Err(error) => fail(model, what, &error),
        },
        TakeMessage::Counted { generation, result } => unread::counted(model, generation, result),
        TakeMessage::Export(message) => export::reduce(model, message),
        TakeMessage::OpenWith(message) => open_with::reduce(model, message),
    }
}

fn hand_chosen(model: &mut ShellViewModel, exit: Exit) {
    if !can_take(model) {
        eprintln!("Nana 现在没有可以取用的东西");
        return;
    }
    if let Some(groups) = chosen_groups(model).cloned() {
        return hand_groups(model, &groups, exit);
    }
    let paths = chosen_paths(model);
    hand(model, &paths, exit);
}

/// 把整组交出去。界面只知道是哪几组，里面的文件由后端现查。
pub(super) fn hand_groups(model: &mut ShellViewModel, groups: &Arc<ChosenGroups>, exit: Exit) {
    match exit {
        Exit::Clipboard => copy_groups(model, groups, false),
        Exit::Drag => {
            if let Some((ticket, _, request)) = prepare_groups(model, groups, exit) {
                let effect = TakeEffect::Prepare {
                    ticket,
                    request,
                    online: None,
                };
                model.take.effects.push(effect);
            }
        }
        Exit::Open(_) => eprintln!("Nana 整组不逐个打开"),
    }
}

fn copy_groups(model: &mut ShellViewModel, groups: &Arc<ChosenGroups>, only_paths: bool) {
    if let Some((ticket, turn, request)) = prepare_groups(model, groups, Exit::Clipboard) {
        model.take.effects.push(TakeEffect::CopyGroups {
            ticket,
            turn,
            request,
            only_paths,
        });
    }
}

/// 占好号，写好请求。
fn prepare_groups(
    model: &mut ShellViewModel,
    groups: &Arc<ChosenGroups>,
    exit: Exit,
) -> Option<(u64, Turn, TakeRequest)> {
    let Some(repo_id) = model.workspace.active_repo_id.clone() else {
        eprintln!("Nana 取用时没有资源库");
        return None;
    };
    model.status.resolve(FailureSource::Host);
    let turn = model.take.begin(&exit);
    let ticket = model.take.ticket();
    let urgent = exit != Exit::Clipboard;
    model.take.preparing.push(Preparing {
        ticket,
        picks: Vec::new(),
        exit,
        turn,
        repo_id: repo_id.clone(),
        stamps: Vec::new(),
    });
    let request = TakeRequest {
        repo_id,
        items: Vec::new(),
        groups: Some((**groups).clone()),
        convert: None,
        picture: false,
        target: TakeTarget::Staging,
        urgent,
    };
    Some((ticket, turn, request))
}

/// 把这几项交出去。本机上都有就直接交，否则先请后端备好。
pub(super) fn hand(model: &mut ShellViewModel, paths: &[String], exit: Exit) {
    let picks = picks(model, paths);
    if picks.is_empty() {
        eprintln!("Nana 没有要交出去的东西");
        return;
    }
    model.status.resolve(FailureSource::Host);
    let turn = model.take.begin(&exit);
    let local = picks
        .iter()
        .map(|pick| pick.local.clone())
        .collect::<Option<Vec<_>>>();
    // 单张图另做一张 PNG，粘进聊天和画图里就是画面。
    let picture =
        exit == Exit::Clipboard && matches!(picks.as_slice(), [pick] if pick.is_picture());
    // 拖得多时逐个看还在不在也要一会儿，请后端看，不在窗口线程上看。
    let crowded = exit == Exit::Drag && picks.len() > crate::drag_out::CHECKED_HERE;
    if let Some(files) = local.filter(|_| !picture && !crowded) {
        deliver(model, &picks, exit, turn, files, None);
        return;
    }
    // 一个也取不到才算失败；只有几个取不到时，别的照样备，取不到的由后端说明。
    if picks.iter().all(Pick::unreachable) {
        let reason = match picks.as_slice() {
            [pick] => format!("「{}」不在这台电脑上，来源也没有下载的办法", pick.name),
            many => format!("这 {} 项都不在这台电脑上，来源也没有下载的办法", many.len()),
        };
        fail(model, exit.trouble(), &reason);
        return;
    }
    let Some(repo_id) = model.workspace.active_repo_id.clone() else {
        eprintln!("Nana 取用时没有资源库");
        return;
    };
    let stamps = match exit {
        Exit::Drag => stamps(&picks),
        _ => Vec::new(),
    };
    if exit == Exit::Drag
        && !stamps.is_empty()
        && let Some(kept) = &model.take.kept
        && (&kept.repo_id, &kept.stamps) == (&repo_id, &stamps)
        && kept.paths == paths
        && kept
            .made
            .iter()
            .all(|file| std::path::Path::new(file).exists())
    {
        let files = kept.files.clone();
        model.input.drag_out(files);
        return;
    }
    let ticket = model.take.ticket();
    let online = OnlineLookup::of(model, &picks);
    let request = TakeRequest {
        repo_id,
        items: items(&picks),
        groups: None,
        convert: None,
        picture,
        target: TakeTarget::Staging,
        urgent: exit != Exit::Clipboard,
    };
    model.take.preparing.push(Preparing {
        ticket,
        picks,
        exit,
        turn,
        repo_id: request.repo_id.clone(),
        stamps,
    });
    model.take.effects.push(TakeEffect::Prepare {
        ticket,
        request,
        online,
    });
}

/// 要另备的那几项现在是什么样，本机上直接有的不用记。同一个包只问一次磁盘。
fn stamps(picks: &[Pick]) -> Vec<Stamp> {
    let mut asked = HashMap::<&str, Option<(u64, std::time::SystemTime)>>::new();
    let stamp = |pick| {
        let Pick {
            place,
            bytes,
            modified,
            ..
        }: &Pick = pick;
        let original = place.as_deref().and_then(|place| {
            *asked.entry(place).or_insert_with(|| {
                let info = std::fs::metadata(place).ok()?;
                Some((info.len(), info.modified().ok()?))
            })
        });
        Stamp {
            original,
            bytes: *bytes,
            modified: modified.clone(),
        }
    };
    let made = picks.iter().filter(|pick| pick.local.is_none());
    made.map(stamp).collect()
}

fn items(picks: &[Pick]) -> Vec<TakeItem> {
    let item = |pick: &Pick| TakeItem {
        path: pick.path.clone(),
        download: pick.download.clone(),
        asset_id: pick.asset_id.clone(),
    };
    picks.iter().map(item).collect()
}

/// 后端备好了。取消了的和被后一次顶掉的不交。
fn prepared(model: &mut ShellViewModel, ticket: u64, result: Result<TakeResponse, String>) {
    let Some(work) = model.take.stop_preparing(ticket) else {
        eprintln!("Nana 这次备文件已经不要了：{ticket}");
        return;
    };
    let Preparing {
        picks,
        exit,
        turn,
        repo_id,
        stamps,
        ..
    } = work;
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
    // 从压缩包里和网上取来的是另一份，在别的软件里存了也回不到资源库。
    let copied = matches!(exit, Exit::Open(_)) && picks.iter().any(|pick| pick.local.is_none());
    let said = [trouble, copied.then(|| COPY_ONLY.to_string())];
    let said = said.into_iter().flatten().collect::<Vec<_>>();
    if !said.is_empty() {
        model.status.warn(FailureSource::Host, said.join("。"));
    }
    let files = response
        .files
        .into_iter()
        .map(|file| file.path)
        .collect::<Vec<_>>();
    // 没有另备的（整组的、本机上都有的），再拖一次重新找就是。
    if response.failed.is_empty() && !stamps.is_empty() {
        let here = picks.iter().filter_map(|pick| pick.local.as_deref());
        let here = here.collect::<HashSet<_>>();
        let made = files.iter().filter(|file| !here.contains(file.as_str()));
        model.take.kept = Some(Kept {
            repo_id,
            paths: picks.iter().map(|pick| pick.listed.clone()).collect(),
            stamps,
            made: made.cloned().collect(),
            files: files.clone(),
        });
    }
    deliver(model, &picks, exit, turn, files, response.picture);
}

/// 整组的写进剪贴板了。
fn copied(model: &mut ShellViewModel, ticket: u64, result: Result<CopiedGroups, String>) {
    if model.take.stop_preparing(ticket).is_none() {
        eprintln!("Nana 这次复制已经不要了：{ticket}");
        return;
    }
    let done = match result {
        Ok(done) => done,
        Err(error) if cancelled(&error) => {
            eprintln!("Nana 复制取消了");
            return;
        }
        Err(error) => return fail(model, Exit::Clipboard.trouble(), &error),
    };
    // 后端已经逐个记过。
    let said = [failures(&done.failed), shortfall(&done.written)];
    let said = said.into_iter().flatten().collect::<Vec<_>>();
    if !said.is_empty() {
        model.status.warn(FailureSource::Host, said.join("。"));
    }
}

/// 几个没成，写成一句。
fn failures(failed: &[TakeFailure]) -> Option<String> {
    let first = failed.first()?;
    let name = leaf(&first.path);
    Some(match failed.len() {
        1 => format!("「{name}」没取到：{}", first.reason),
        many => format!("有 {many} 个没取到，「{name}」：{}", first.reason),
    })
}

/// 没写成或者没带全的，写成一句。
fn shortfall(written: &Written) -> Option<String> {
    match written.overtaken {
        true => {
            Some("备好以前在别的软件里又复制过，剪贴板里留着那一份，要这一份就再复制一次".into())
        }
        false => lost_files(&written.lost),
    }
}

/// 交的时候已经不在的文件，写成一句。
pub(crate) fn lost_files(lost: &[String]) -> Option<String> {
    let name = lost.first()?.rsplit(['/', '\\']).next().unwrap_or_default();
    Some(match lost.len() {
        1 => format!("「{name}」不在了，没有带上"),
        many => format!("「{name}」等 {many} 个文件不在了，没有带上"),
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
    turn: Turn,
    files: Vec<String>,
    picture: Option<String>,
) {
    match exit {
        Exit::Clipboard => {
            // 都有网址时文字是网址，否则空着，写的时候填文件在哪。
            let links = picks
                .iter()
                .map(|pick| pick.url.clone())
                .collect::<Option<Vec<_>>>();
            let offer = ClipboardOffer {
                files,
                picture,
                text: links.unwrap_or_default().join("\n"),
            };
            model
                .take
                .effects
                .push(TakeEffect::Clipboard { turn, offer });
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
    if let Some(groups) = chosen_groups(model).cloned() {
        return copy_groups(model, &groups, true);
    }
    let paths = chosen_paths(model);
    let picks = picks(model, &paths);
    let count = picks.len();
    let places = picks.into_iter().filter_map(|pick| pick.place);
    let places = places.collect::<Vec<_>>();
    if places.is_empty() {
        return fail(model, "没复制成", "在线的东西还没有本地路径");
    }
    if places.len() < count {
        let missing = count - places.len();
        let said = format!("有 {missing} 个在线的还没有本地路径，没有带上");
        model.status.warn(FailureSource::Host, said);
    }
    copy_text(model, places.join("\n"));
}

/// 复制一段文字，和复制文件排同一条队：前面还在备的复制作废。
pub(super) fn copy_text(model: &mut ShellViewModel, text: String) {
    let turn = model.take.begin(&Exit::Clipboard);
    let offer = ClipboardOffer {
        text,
        ..ClipboardOffer::default()
    };
    model
        .take
        .effects
        .push(TakeEffect::Clipboard { turn, offer });
}

fn fail(model: &mut ShellViewModel, what: &str, reason: &str) {
    model
        .status
        .fail(FailureSource::Host, format!("{what}：{reason}"));
}

/// 后端任务是被取消的，不是失败。
fn cancelled(error: &str) -> bool {
    error.contains(CANCELLED)
}

pub(super) fn message(message: TakeMessage) -> ShellMessage {
    ShellMessage::Take(message)
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod unread_tests;
