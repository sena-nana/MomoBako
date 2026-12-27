//! 拿来用而不是拿来看的素材：游戏、软件和代码项目。三种用同一页，里面有什么就写什么。
//!
//! 文件由插件打开（清单 `contributes.workReader`），按钮怎么说由资源库类型的清单写（`libraryKind.launch`），
//! 宿主里不按类型名判断。插件只说有哪些能启动的文件，启动要用户点了才做，请求排给 `host_bridge.rs`。
//! - `launch_page/plan.rs`：清单的声明，和现在按下按钮会启动什么；
//! - `launch_page/near.rs`：同组的别的版本、截图和文档是哪个素材；
//! - `launch_page/readme.rs`：把说明拆成一段一段；
//! - `launch_page/look.rs`：两栏要写的投影；
//! - `launch_page/stage.rs`、`launch_page/prose.rs`：左栏的画法；
//! - `launch_page/aside.rs`：右栏的画法。

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use serde_json::Value;

use super::beside::{self, extension};
use super::files::{FileContext, FileRow, FilesMessage, NotePlace, write_fields};
use super::inspect::{PreviewKind, classify};
use super::inspect_metadata_view::current_card_metadata;
use super::inspect_view::list_fact_row;
use super::plugin_ui::UiPlace;
use super::status::FailureSource;
use super::{
    PreviewPixels, ShellMessage, ShellViewModel, files_view, image_view, input, read_page,
};
use crate::backend::app::repository::WorkFile;
use crate::editors::Editor;
use crate::host_api::{HostRequest, LaunchRequest};
use near::Near;
use plan::{Declared, Entry, Target};
use readme::Reading;

mod aside;
mod look;
mod near;
mod plan;
mod prose;
mod readme;
mod stage;

pub(super) use aside::{aside, buttons};
pub(super) use look::{LaunchSignals, subtitle, title};
pub(crate) use readme::decode as readme_text;
pub(super) use stage::page;

/// 选中的编辑器存成 `editor:编号`。
const EDITOR: &str = "editor:";
/// 用户选的启动项。
const ENTRY: &str = "entryPoint";
/// 页面上的图按这么大解，比排版大一倍，高分屏上不糊。
const PICTURE_EDGE: u32 = 1680;
/// 不超过这么大的文件自己去算校验值，再大的等用户点。
const CHECKED_BYTES: u64 = 512 * 1024 * 1024;
/// 说明里最多显示几张图。
const MAX_README_PICTURES: usize = 20;

#[derive(Clone, Debug)]
pub enum LaunchMessage {
    /// 打开了一件，顺带找到装着的编辑器。
    Opened {
        ask: u64,
        path: String,
        result: Result<Arc<WorkFile>, String>,
        editors: Vec<Editor>,
        /// 请求里说了没读到内容时，读回来的那一件。
        content: Option<Result<Box<FileRow>, String>>,
    },
    Retry,
    /// 页面上看第几张截图。
    Show(usize),
    /// 页面上的一张图解好了：PNG data URL 和宽高。
    PictureRead {
        ask: u64,
        path: String,
        result: Result<(String, (u32, u32)), String>,
    },
    /// 全屏要看的截图解好了。
    StageRead {
        ask: u64,
        path: String,
        result: Result<PreviewPixels, String>,
    },
    /// 全屏里看这一张。
    Stage(String),
    TextRead {
        ask: u64,
        result: Result<String, String>,
    },
    /// 展开或收起完整说明。
    Whole,
    /// 把截图都排出来。
    AllPictures,
    Checksum,
    ChecksumRead {
        ask: u64,
        result: Result<String, String>,
    },
    /// 复制校验值或者说明里的一段代码。
    Copy(String),
    /// 按下主按钮。
    Start,
    /// 改成从这一项启动。
    Entry(String),
    /// 改进度。
    State(String),
    /// 打开这一页提到的文件或文件夹，资源库里的路径。
    Open(String),
    OpenSave,
    /// 说明里的链接。
    Link(String),
    /// 启动次数记下了。
    Recorded {
        repo_id: String,
        path: String,
        result: Result<(), String>,
    },
}

pub(crate) fn launch_message(message: LaunchMessage) -> ShellMessage {
    ShellMessage::Launch(message)
}

/// 归约留下、交给派发执行的事。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum LaunchEffect {
    Open {
        ask: u64,
        repo_id: String,
        path: String,
        retry: bool,
        /// 列表里还没有它的内容：先按编号读回来，才知道选过哪个启动项。
        unread: Option<UnreadEntry>,
    },
    /// 解一张图。`edge` 有值时缩到这么大、编成 data URL，没有时给全屏用。
    Picture {
        ask: u64,
        repo_id: String,
        path: String,
        edge: Option<u32>,
    },
    Text {
        ask: u64,
        repo_id: String,
        path: String,
    },
    Checksum {
        ask: u64,
        repo_id: String,
        path: String,
    },
    Record {
        repo_id: String,
        path: String,
    },
}

/// 还没读到内容的一件，和正在看的文件夹。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct UnreadEntry {
    pub(crate) folder: String,
    pub(crate) asset_id: String,
}

#[derive(Clone, Debug)]
enum Opening {
    Asked(u64),
    Ready(Arc<WorkFile>),
    Failed(String),
}

/// 页面上的一张图。
#[derive(Clone, Debug, PartialEq)]
enum Picture {
    Asked(u64),
    /// PNG data URL 和宽高。
    Drawn(String, (u32, u32)),
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
enum Checksum {
    Asked(u64),
    Known(String),
    Failed(String),
}

/// 没有打开它的页、在列表里直接点了「打开」的那一件。
#[derive(Clone, Debug)]
struct Direct {
    ask: u64,
    repo_id: String,
    path: String,
    declared: Declared,
    /// 记着的启动项；内容没读到时是原因。
    entry: Result<Option<String>, String>,
}

/// 这一页的状态。
#[derive(Clone, Debug, Default)]
pub struct LaunchState {
    repo_id: String,
    path: String,
    /// 打开时的修改时间；变了要重新打开。
    stamp: String,
    opening: Option<Opening>,
    picture: usize,
    all_pictures: bool,
    pictures: BTreeMap<String, Picture>,
    reading: Option<Reading>,
    text_ask: Option<u64>,
    whole: bool,
    checksum: Option<Checksum>,
    /// 刚启动以后的次数和时间，元数据下次读回来之前先用它。
    launched: Option<(u64, String)>,
    near: Near,
    /// 装着的编辑器，离开也留着。
    editors: Vec<Editor>,
    /// 正等着上全屏的截图。
    stage_ask: Option<u64>,
    /// 舞台上放着哪一张截图。
    staged: Option<String>,
    direct: Option<Direct>,
    asks: u64,
    effects: VecDeque<LaunchEffect>,
}

impl LaunchState {
    pub(crate) fn take_effects(&mut self) -> Vec<LaunchEffect> {
        std::mem::take(&mut self.effects).into()
    }

    fn work(&self) -> Option<&Arc<WorkFile>> {
        match self.opening.as_ref()? {
            Opening::Ready(work) => Some(work),
            Opening::Asked(_) | Opening::Failed(_) => None,
        }
    }

    fn next(&mut self) -> u64 {
        self.asks += 1;
        self.asks
    }

    fn ask(&mut self, retry: bool) {
        let ask = self.next();
        self.effects.push_back(LaunchEffect::Open {
            ask,
            repo_id: self.repo_id.clone(),
            path: self.path.clone(),
            retry,
            unread: None,
        });
        self.opening = Some(Opening::Asked(ask));
    }

    /// 换了文件或者离开。请求的编号接着数，晚到的结果认不成新的；还没派发的也留着。
    fn close(&mut self) {
        *self = Self {
            asks: self.asks,
            editors: std::mem::take(&mut self.editors),
            direct: self.direct.take(),
            effects: std::mem::take(&mut self.effects),
            ..Self::default()
        };
    }

    /// 现在这张截图。
    fn screenshot(&self) -> Option<&str> {
        let pictures = &self.work()?.info.pictures;
        pictures.get(self.picture).map(String::as_str)
    }

    fn check(&mut self) {
        let ask = self.next();
        self.checksum = Some(Checksum::Asked(ask));
        self.effects.push_back(LaunchEffect::Checksum {
            ask,
            repo_id: self.repo_id.clone(),
            path: self.path.clone(),
        });
    }

    /// 要全屏用的那一张。
    fn want_stage(&mut self, path: String) {
        let ask = self.next();
        self.stage_ask = Some(ask);
        self.effects.push_back(LaunchEffect::Picture {
            ask,
            repo_id: self.repo_id.clone(),
            path,
            edge: None,
        });
    }
}

/// 开着的插件认得的素材类型。
fn opens(model: &ShellViewModel, kind: &str) -> bool {
    let mut plugins = model.admin.plugins.iter().filter(|plugin| plugin.enabled);
    plugins.any(|plugin| {
        let kinds = plugin.contributes.get("workReader");
        let kinds = kinds.and_then(|reader| reader.get("kinds")?.as_array());
        kinds.is_some_and(|kinds| kinds.iter().any(|one| one.as_str() == Some(kind)))
    })
}

/// 单个文件归别的页看：图片、音视频，和别的阅读插件认的扩展名。
fn read_elsewhere(model: &ShellViewModel, extension: &str) -> bool {
    const READERS: [&str; 6] = [
        "archiveReader",
        "pageReader",
        "textReader",
        "fontReader",
        "modelReader",
        "designReader",
    ];
    matches!(classify(extension), PreviewKind::Image | PreviewKind::Media)
        || READERS
            .iter()
            .any(|reader| read_page::declares(model, reader, extension, false))
}

/// 列表里的这一条是拿来启动的：它的类型。
fn row_kind<'a>(model: &ShellViewModel, row: &'a FileRow) -> Option<&'a str> {
    let kind = row.asset_kind.as_deref()?;
    let ours = !row.is_virtual
        && row.kind != "directory"
        && opens(model, kind)
        && (row.work_folder.is_some() || !read_elsewhere(model, extension(&row.path)));
    ours.then_some(kind)
}

/// 正在预览的这一件的类型。先认列表里的，详情还没回来时不闪一下别的页。
fn kind(model: &ShellViewModel) -> Option<&str> {
    let path = model.inspect.open_path()?;
    if let Some(row) = list_fact_row(model, path) {
        return row_kind(model, row);
    }
    let kind = model.inspect.current_asset_kind()?;
    let whole = model.launch.path == path
        && (model.launch.work()).is_some_and(|work| work.folder.is_some());
    (opens(model, kind) && (whole || !read_elsewhere(model, extension(path)))).then_some(kind)
}

/// 正在预览的是游戏、软件或项目，画面归宿主画。
pub(super) fn shown(model: &ShellViewModel) -> bool {
    files_view::previewing(model)
        && model.plugin_ui.surface(&UiPlace::Preview).is_none()
        && kind(model).is_some()
}

/// 有截图才能全屏。
pub(super) fn can_full(model: &ShellViewModel) -> bool {
    shown(model) && model.launch.screenshot().is_some()
}

/// 舞台上正放着一张截图，全屏照看图的办法看它。
pub(super) fn staged(model: &ShellViewModel) -> bool {
    model.launch.staged.is_some() && shown(model)
}

/// 全屏时的截图，和现在是第几张。
pub(super) fn strip(model: &ShellViewModel) -> Option<(&[String], usize)> {
    let staged = model.launch.staged.as_ref().filter(|_| shown(model))?;
    let pictures = &model.launch.work()?.info.pictures;
    let at = pictures.iter().position(|path| path == staged)?;
    Some((pictures, at))
}

/// 一排截图里第几张的名字，读屏和全屏时前后翻的提示都用它。
pub(super) fn picture_name(at: usize) -> String {
    format!("第 {} 张截图", at + 1)
}

/// 去看全屏里前面或后面的截图；没有在全屏看截图时是假的。
pub(super) fn step(model: &mut ShellViewModel, step: i32) -> bool {
    let Some((pictures, at)) = strip(model) else {
        return false;
    };
    let next = at.checked_add_signed(step as isize);
    if let Some(path) = next.and_then(|at| pictures.get(at)).cloned() {
        model.launch.want_stage(path);
    }
    true
}

/// 全屏看现在这张截图：先按原来的大小解，解好了再打开。
pub(super) fn enter_full(model: &mut ShellViewModel) {
    if let Some(path) = model.launch.screenshot().map(str::to_string) {
        model.launch.want_stage(path);
    }
}

/// 右栏已经写了的字段。
pub(super) fn drawn_fields(model: &ShellViewModel) -> Vec<&str> {
    let Some(kind) = kind(model).filter(|_| shown(model)) else {
        return Vec::new();
    };
    let mut plugins = model.admin.plugins.iter().filter(|plugin| plugin.enabled);
    let state = plugins.find_map(|plugin| {
        let library = plugin.contributes.get("libraryKind")?;
        let ours = library.get("id")?.as_str()? == kind;
        ours.then(|| library.get("launch")?.get("state")?.get("field")?.as_str())?
    });
    let mut fields = vec![
        "title",
        "summary",
        "vendor",
        "developer",
        "publisher",
        "version",
        "platform",
        "architecture",
        "requirement",
        "installerType",
        "releaseDate",
        "language",
        "languages",
        "framework",
        "packageManager",
        "license",
        "engine",
        "savePath",
        "launchCount",
        "lastLaunchedAt",
        ENTRY,
    ];
    fields.extend(state);
    fields
}

/// 现在能选的启动项、用的是第几项、按下按钮做什么。
fn choices(model: &ShellViewModel, declared: &Declared) -> (Vec<Entry>, usize, Target) {
    let state = &model.launch;
    let work = state.work();
    let metadata = current_card_metadata(model);
    plan::choices(
        declared,
        &state.path,
        work.and_then(|work| work.folder.as_deref()),
        work.map(|work| &work.info),
        &state.editors,
        metadata.get(ENTRY).and_then(Value::as_str),
    )
}

/// 把要启动的排给宿主。
fn queue(
    model: &mut ShellViewModel,
    asset: (String, String),
    folder: Option<&str>,
    target: Target,
) {
    let folder =
        folder.unwrap_or_else(|| asset.1.rsplit_once('/').map_or("", |(folder, _)| folder));
    let folder = input::resolve_entry_absolute(model, folder);
    let request = match target {
        Target::Folder => {
            if !folder.is_empty() {
                model.input.remember_external(&folder, false);
            }
            return;
        }
        Target::Editor(editor) => {
            let mut arguments = editor.arguments;
            arguments.push(folder.clone());
            LaunchRequest {
                program: editor.program,
                arguments,
                folder,
                asset,
            }
        }
        Target::File(path) => {
            let program = input::resolve_entry_absolute(model, &path);
            let place = std::path::Path::new(&program).parent();
            LaunchRequest {
                folder: place.map_or(folder, |place| place.to_string_lossy().into_owned()),
                arguments: Vec::new(),
                program,
                asset,
            }
        }
    };
    if request.program.is_empty() || request.folder.is_empty() {
        eprintln!("Nana 这件素材不在本机上，启动不了：{}", request.asset.1);
        let message = "文件不在这台电脑上，启动不了";
        model.status.fail(FailureSource::Host, message);
        return;
    }
    model.input.host_requests.push(HostRequest::Launch(request));
}

/// 在列表里点了「打开」：是拿来启动的就照它自己的启动项启动，返回真。
///
/// 要先请插件看看里面有哪些能启动的，所以等一会儿才启动。
pub(super) fn open_directly(model: &mut ShellViewModel, repo_id: &str, path: &str) -> bool {
    if model.inspect.open_path() == Some(path) && shown(model) {
        start(model);
        return true;
    }
    let context = FileContext::from_model(model);
    let rows = model.files.listed_rows(&context);
    let Some(row) = rows.into_iter().find(|row| row.path == path) else {
        return false;
    };
    let Some(kind) = row_kind(model, row) else {
        return false;
    };
    let declared = Declared::of(model, kind);
    let entry = chosen_entry(row);
    let unread = row.asset_id.clone().filter(|_| row.blank());
    let unread = unread.map(|asset_id| UnreadEntry {
        folder: model.files.found_folder().to_string(),
        asset_id,
    });
    let state = &mut model.launch;
    let ask = state.next();
    state.direct = Some(Direct {
        ask,
        repo_id: repo_id.into(),
        path: path.into(),
        declared,
        entry: Ok(entry),
    });
    state.effects.push_back(LaunchEffect::Open {
        ask,
        repo_id: repo_id.into(),
        path: path.into(),
        retry: false,
        unread,
    });
    true
}

/// 素材上记着的启动项。
fn chosen_entry(row: &FileRow) -> Option<String> {
    let entry = row.metadata.get(ENTRY).and_then(Value::as_str);
    entry.map(str::to_string)
}

/// 按下主按钮。还没打开好时先不动，免得启动错了文件。
fn start(model: &mut ShellViewModel) {
    let Some(kind) = kind(model) else {
        return;
    };
    let declared = Declared::of(model, kind);
    if matches!(model.launch.opening, Some(Opening::Asked(_)) | None) {
        eprintln!("Nana 还没看完里面有什么，先不启动：{}", model.launch.path);
        return;
    }
    let (_, _, target) = choices(model, &declared);
    let state = &model.launch;
    let folder = state.work().and_then(|work| work.folder.clone());
    let asset = (state.repo_id.clone(), state.path.clone());
    queue(model, asset, folder.as_deref(), target);
}

/// 宿主启动好了：记一次。
pub(crate) fn started(model: &mut ShellViewModel, (repo_id, path): &(String, String)) {
    model.launch.effects.push_back(LaunchEffect::Record {
        repo_id: repo_id.clone(),
        path: path.clone(),
    });
    model.request_entry_access(repo_id, path);
}

pub(super) fn reduce(model: &mut ShellViewModel, message: LaunchMessage) {
    let state = &mut model.launch;
    match message {
        LaunchMessage::Opened {
            ask,
            path,
            result,
            editors,
            content,
        } => {
            if let Some(content) = content {
                note_content(state, ask, content);
            }
            opened(model, ask, &path, result, editors);
        }
        LaunchMessage::Retry => {
            if matches!(state.opening, Some(Opening::Failed(_))) {
                state.ask(true);
            }
        }
        LaunchMessage::Show(at) => state.picture = at,
        LaunchMessage::AllPictures => state.all_pictures = true,
        LaunchMessage::PictureRead { ask, path, result } => {
            if state.pictures.get(&path) != Some(&Picture::Asked(ask)) {
                return;
            }
            let picture = match result {
                Ok((url, size)) => Picture::Drawn(url, size),
                Err(error) => {
                    eprintln!("Nana 这一页的图画不出来 {path}：{error}");
                    Picture::Failed
                }
            };
            state.pictures.insert(path, picture);
        }
        LaunchMessage::Stage(path) => state.want_stage(path),
        LaunchMessage::StageRead { ask, path, result } => stage_read(model, ask, path, result),
        LaunchMessage::TextRead { ask, result } => {
            if state.text_ask != Some(ask) {
                return;
            }
            let readme = state.work().and_then(|work| work.info.readme.clone());
            state.reading = match (result, readme) {
                (Ok(text), Some(readme)) => Some(readme::read(&text, &readme)),
                (Err(error), _) => {
                    eprintln!("Nana 读不了说明：{error}");
                    Some(Reading::default())
                }
                _ => None,
            };
        }
        LaunchMessage::Whole => state.whole = !state.whole,
        LaunchMessage::Checksum => state.check(),
        LaunchMessage::ChecksumRead { ask, result } => {
            if state.checksum != Some(Checksum::Asked(ask)) {
                return;
            }
            state.checksum = Some(match result {
                Ok(sum) => Checksum::Known(sum),
                Err(error) => {
                    eprintln!("Nana 算不出校验值：{error}");
                    Checksum::Failed(error)
                }
            });
        }
        LaunchMessage::Copy(text) => {
            super::take::copy_text(model, text);
        }
        LaunchMessage::Start => start(model),
        LaunchMessage::Entry(entry) => write(model, ENTRY, entry),
        LaunchMessage::State(value) => {
            let field = kind(model).and_then(|kind| Declared::of(model, kind).state);
            if let Some((field, _)) = field {
                write(model, &field, value);
            }
        }
        LaunchMessage::Open(path) => open(model, &path),
        LaunchMessage::OpenSave => open_save(model),
        LaunchMessage::Link(url) => follow(model, &url),
        LaunchMessage::Recorded {
            repo_id,
            path,
            result,
        } => {
            if let Err(error) = result {
                eprintln!("Nana 没有记下这次启动 {path}：{error}");
                return;
            }
            if state.repo_id == repo_id && state.path == path {
                let (count, _) = look::launches(model);
                let now = super::admin::support::now_iso8601();
                model.launch.launched = Some((count + 1, now));
            }
        }
    }
}

/// 等着启动的那件的内容读回来了，按它记着的启动项启动。没读到时不猜，免得启动错了文件。
fn note_content(state: &mut LaunchState, ask: u64, content: Result<Box<FileRow>, String>) {
    let Some(direct) = state.direct.as_mut().filter(|direct| direct.ask == ask) else {
        return;
    };
    direct.entry = content.map(|row| chosen_entry(&row));
}

fn opened(
    model: &mut ShellViewModel,
    ask: u64,
    path: &str,
    result: Result<Arc<WorkFile>, String>,
    editors: Vec<Editor>,
) {
    let state = &mut model.launch;
    state.editors = editors;
    if let Some(direct) = state.direct.take_if(|direct| direct.ask == ask) {
        // 等的时候换了资源库：同样的路径在那边是另一个文件，不能启动。
        let active = model.workspace.active_repository();
        if active.is_none_or(|repo| repo.repo_id != direct.repo_id) {
            eprintln!("Nana 已经换了资源库，不启动 {path}");
            return;
        }
        let entry = match direct.entry {
            Ok(entry) => entry,
            Err(error) => {
                eprintln!("Nana 没读到 {path} 的信息，不启动：{error}");
                let message = format!("没读到这件素材的信息，没有启动：{error}");
                model.status.fail(FailureSource::Host, message);
                return;
            }
        };
        let state = &mut model.launch;
        let work = result
            .inspect_err(|error| eprintln!("Nana 没看出 {path} 里有什么，启动它自己：{error}"))
            .ok();
        let folder = work.as_ref().and_then(|work| work.folder.clone());
        let (_, _, target) = plan::choices(
            &direct.declared,
            &direct.path,
            folder.as_deref(),
            work.as_ref().map(|work| &work.info),
            &state.editors,
            entry.as_deref(),
        );
        queue(
            model,
            (direct.repo_id, direct.path),
            folder.as_deref(),
            target,
        );
        return;
    }
    if !matches!(state.opening, Some(Opening::Asked(id)) if id == ask) {
        eprintln!("Nana 忽略过期的打开结果：{path}");
        return;
    }
    state.opening = Some(match result {
        Ok(work) => Opening::Ready(work),
        Err(reason) => {
            eprintln!("Nana 看不了里面有什么 {path}：{reason}");
            Opening::Failed(reason)
        }
    });
}

/// 截图解好了，换上看图的舞台；还没全屏时这时候打开。
fn stage_read(
    model: &mut ShellViewModel,
    ask: u64,
    path: String,
    result: Result<PreviewPixels, String>,
) {
    if model.launch.stage_ask != Some(ask) {
        return;
    }
    model.launch.stage_ask = None;
    let pixels = match result {
        Ok(pixels) => pixels,
        Err(error) => {
            eprintln!("Nana 截图全屏打不开 {path}：{error}");
            model
                .status
                .fail(FailureSource::Host, format!("截图打不开：{error}"));
            return;
        }
    };
    let pictures = model.launch.work().map(|work| &work.info.pictures);
    let at = pictures.and_then(|pictures| pictures.iter().position(|one| *one == path));
    model.launch.picture = at.unwrap_or(model.launch.picture);
    model.inspect.preview_token = Some(format!("launch-picture:{path}"));
    model.inspect.preview_pixels = Some(pixels);
    model.launch.staged = Some(path);
    image_view::show_picture(model);
}

/// 改这件素材的一个字段。
fn write(model: &mut ShellViewModel, field: &str, value: String) {
    let Some(asset_id) = model.inspect.current_asset_id().map(str::to_string) else {
        return;
    };
    let fields = BTreeMap::from([(field.to_string(), Value::from(value))]);
    let patches = BTreeMap::from([(asset_id.clone(), fields)]);
    if let Err(error) = write_fields(model, &asset_id, patches, NotePlace::Completion) {
        eprintln!("Nana 没有写进 {field}：{error}");
        model.status.fail(FailureSource::Metadata, error);
    }
}

/// 文件夹去到那个文件夹，文件换成看它。
fn open(model: &mut ShellViewModel, path: &str) {
    let folder = model.launch.work().is_some_and(|work| {
        let mut documents = work.info.documents.iter();
        documents.any(|one| one.path == path && one.count.is_some())
    });
    if folder {
        let next = super::files::reduce(model, FilesMessage::OpenPath(path.to_string()));
        debug_assert!(next.is_none(), "打开文件夹没有后续消息");
        return;
    }
    let repo_id = model.launch.repo_id.clone();
    let known = model.launch.near.assets.get(path).cloned();
    beside::open(model, &repo_id, path, known.as_deref());
}

/// 打开存档的文件夹。插件给的位置只认文件夹，免得借它启动别的程序。
fn open_save(model: &mut ShellViewModel) {
    let save = model.launch.work().and_then(|work| work.info.save.clone());
    let Some(save) = save else {
        return;
    };
    let folder = std::path::Path::new(&save.path);
    // macOS 上的 `.app` 也是文件夹，打开它就是启动。
    let program = folder
        .extension()
        .is_some_and(|kind| kind.eq_ignore_ascii_case("app"));
    if folder.is_dir() && !program {
        model.input.remember_external(&save.path, false);
    } else {
        eprintln!("Nana 存档的文件夹不在：{}", save.path);
        model
            .status
            .fail(FailureSource::Host, "存档的文件夹现在不在");
    }
}

/// 说明里的链接：网址交给浏览器，同一个文件夹里的文件换成看它。
fn follow(model: &mut ShellViewModel, url: &str) {
    if crate::host_api::openable_url(url) {
        model.input.remember_external(url, false);
        return;
    }
    let base = model
        .launch
        .work()
        .and_then(|work| work.info.readme.clone());
    let path = base.and_then(|readme| readme::beside(&readme.path, url));
    match path.filter(|path| model.launch.near.assets.contains_key(path)) {
        Some(path) => open(model, &path),
        None => eprintln!("Nana 说明里的链接没有对应的文件：{url}"),
    }
}

/// 归约收尾：换了文件就打开，离开就放掉；接着读说明、解图、算校验值。
pub(super) fn settle(model: &mut ShellViewModel) {
    if !shown(model) {
        if !model.launch.path.is_empty() {
            unstage(model);
            model.launch.close();
            beside::clear(model);
        }
        return;
    }
    let path = model.inspect.open_path().unwrap_or_default().to_string();
    let repo_id = model
        .inspect
        .current_repo_id()
        .or(model.workspace.active_repo_id.as_deref())
        .unwrap_or_default()
        .to_string();
    // 详情读回来以后才知道修改时间，换文件的那一会儿事实还是上一个的。
    let stamp = model
        .inspect
        .current_asset_id()
        .map(|_| model.inspect.facts.modified_at.clone())
        .unwrap_or_default();
    if model.launch.staged.is_some() && !model.image_view.is_full() {
        unstage(model);
    }
    let state = &mut model.launch;
    if state.repo_id != repo_id || state.path != path {
        state.close();
        state.repo_id = repo_id;
        state.path = path;
    }
    if !stamp.is_empty() && state.stamp != stamp {
        if !state.stamp.is_empty() {
            let (repo_id, path) = (state.repo_id.clone(), state.path.clone());
            state.close();
            (state.repo_id, state.path) = (repo_id, path);
        }
        state.stamp = stamp;
    }
    if state.opening.is_none() {
        state.ask(false);
    }
    want_text(state);
    want_picture(state);
    near::settle(model);
    want_checksum(model);
}

/// 不全屏了，舞台上的截图放掉。
fn unstage(model: &mut ShellViewModel) {
    if model.launch.staged.take().is_some() {
        model.inspect.preview_token = None;
        model.inspect.preview_pixels = None;
    }
}

fn want_text(state: &mut LaunchState) {
    if state.text_ask.is_some() {
        return;
    }
    let readme = state.work().and_then(|work| work.info.readme.as_ref());
    let Some(path) = readme.map(|readme| readme.path.clone()) else {
        return;
    };
    let ask = state.next();
    state.text_ask = Some(ask);
    state.effects.push_back(LaunchEffect::Text {
        ask,
        repo_id: state.repo_id.clone(),
        path,
    });
}

/// 一次只解一张：先是现在这张截图，再是说明里的图。
fn want_picture(state: &mut LaunchState) {
    let asked = |picture: &Picture| matches!(picture, Picture::Asked(_));
    if state.pictures.values().any(asked) {
        return;
    }
    let shown = state.screenshot().into_iter();
    let written = state.reading.iter().flat_map(Reading::pictures);
    let next = shown
        .chain(written.take(MAX_README_PICTURES))
        .find(|path| !state.pictures.contains_key(*path))
        .map(str::to_string);
    let Some(path) = next else {
        return;
    };
    let ask = state.next();
    state.pictures.insert(path.clone(), Picture::Asked(ask));
    state.effects.push_back(LaunchEffect::Picture {
        ask,
        repo_id: state.repo_id.clone(),
        path,
        edge: Some(PICTURE_EDGE),
    });
}

/// 单个文件才有校验值可核对，文件夹没有。
fn want_checksum(model: &mut ShellViewModel) {
    let state = &model.launch;
    let single = state.work().is_some_and(|work| work.folder.is_none());
    if single && state.checksum.is_none() && (1..=CHECKED_BYTES).contains(&state.near.bytes) {
        model.launch.check();
    }
}

#[cfg(test)]
mod tests;
