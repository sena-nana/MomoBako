//! 选中的每一项：在哪，有多大，本机上没有时怎么取。

use super::super::ShellViewModel;
use super::super::archive_page;
use super::super::entry_actions::{FilePluginDispatch, SourceContext, actions_for};
use super::super::files::{FileContext, FileRow};
use super::super::input::resolve_entry_absolute;
use super::super::media_formats;
use crate::backend::services::repository::TakeDownload;
use crate::host_api::openable_url;

/// 一项要取的东西。
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::shell) struct Pick {
    /// 在资源库里的路径。代表整个文件夹的是那个文件夹。
    pub path: String,
    /// 列表里那一行的路径。
    pub listed: String,
    pub name: String,
    /// 小写、不带点。
    pub extension: String,
    pub folder: bool,
    /// 文件夹没有大小。
    pub bytes: Option<u64>,
    pub pixels: (u32, u32),
    /// 能直接交出去的本地文件。压缩包里的和在线的没有。
    pub local: Option<String>,
    /// 复制路径时写什么。压缩包里的写那个包。
    pub place: Option<String>,
    /// 来源插件怎么把它下载下来。
    pub download: Option<TakeDownload>,
    pub url: Option<String>,
    pub(super) online: bool,
}

impl Pick {
    pub(in crate::shell) fn is_picture(&self) -> bool {
        !self.folder && media_formats::is_picture(&self.extension)
    }

    /// 本机上没有，也没有办法取下来。
    pub(super) fn unreachable(&self) -> bool {
        self.online && self.local.is_none() && self.download.is_none()
    }
}

/// 这些路径各是什么。列表里没有的（播放队列里的、预览页里的）只知道路径。
pub(in crate::shell) fn picks(model: &ShellViewModel, paths: &[String]) -> Vec<Pick> {
    let ctx = FileContext::from_model(model);
    let rows = model.files.listed_rows(&ctx);
    let context = SourceContext::of(model);
    paths
        .iter()
        .map(|path| {
            let row = rows.iter().find(|row| &row.path == path);
            match row {
                Some(row) => of_row(model, row, &context),
                None => bare(model, path),
            }
        })
        .collect()
}

/// 本机上的位置和能不能直接交出去。
fn located(model: &ShellViewModel, path: &str) -> (Option<String>, Option<String>) {
    let place = Some(resolve_entry_absolute(model, path)).filter(|place| !place.is_empty());
    let local = place.clone().filter(|_| !archive_page::is_inside(path));
    (place, local)
}

fn bare(model: &ShellViewModel, path: &str) -> Pick {
    let (place, local) = located(model, path);
    Pick {
        path: path.to_string(),
        listed: path.to_string(),
        name: super::leaf(path).to_string(),
        extension: super::extension_of(path),
        online: place.is_none(),
        local,
        place,
        ..Pick::default()
    }
}

fn of_row(model: &ShellViewModel, row: &FileRow, context: &SourceContext) -> Pick {
    let whole = row.work_folder.as_ref();
    let path = whole.map_or(&row.path, |folder| &folder.path);
    let folder = whole.is_some() || row.kind == "directory";
    let (place, local) = located(model, path);
    let download = local
        .is_none()
        .then(|| download_of(model, row, context))
        .flatten();
    Pick {
        path: path.clone(),
        listed: row.path.clone(),
        name: row.display_title(),
        extension: row
            .extension
            .as_deref()
            .map(|extension| extension.trim_start_matches('.').to_lowercase())
            .filter(|_| !folder)
            .unwrap_or_default(),
        folder,
        bytes: (!folder)
            .then(|| u64::try_from(row.size_bytes).ok())
            .flatten()
            .filter(|bytes| *bytes > 0),
        pixels: (row.pixel_width, row.pixel_height),
        online: place.is_none(),
        local,
        place,
        download,
        url: row
            .metadata
            .get("sourceUrl")
            .and_then(|url| url.as_str())
            .map(str::trim)
            .filter(|url| openable_url(url))
            .map(str::to_string),
    }
}

/// 来源插件声明的「下载到本地」，现在能用的那一个。
fn download_of(
    model: &ShellViewModel,
    row: &FileRow,
    context: &SourceContext,
) -> Option<TakeDownload> {
    actions_for(&model.admin.plugins, row, context)
        .into_iter()
        .filter(|action| action.unavailable.is_none())
        .find_map(|action| match action.dispatch {
            FilePluginDispatch::AskFolder {
                plugin_id,
                method,
                payload,
                ..
            } => Some(TakeDownload {
                plugin_id,
                method,
                payload,
            }),
            _ => None,
        })
}
