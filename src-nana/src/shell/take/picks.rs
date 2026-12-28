//! 选中的每一项：在哪，有多大，本机上没有时怎么取。

use std::collections::{HashMap, HashSet};

use super::super::ShellViewModel;
use super::super::archive_page;
use super::super::entry_actions::{FilePluginDispatch, SourceContext, actions_for};
use super::super::files::{FileContext, FileRow};
use super::super::input::{Filesystem, resolve_entry_absolute};
use super::super::media_formats;
use crate::backend::services::repository::{PluginManifest, TakeDownload};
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
    /// 列表里写的修改时间。
    pub modified: String,
    pub pixels: (u32, u32),
    /// 能直接交出去的本地文件。压缩包里的和在线的没有。
    pub local: Option<String>,
    /// 复制路径时写什么。压缩包里的写那个包。
    pub place: Option<String>,
    /// 来源插件怎么把它下载下来。
    pub download: Option<TakeDownload>,
    pub url: Option<String>,
    pub(super) online: bool,
    pub(super) asset_id: Option<String>,
    /// 内容还没读到，宽高和下载办法都不知道。
    pub(super) unread: bool,
}

impl Pick {
    pub(in crate::shell) fn is_picture(&self) -> bool {
        !self.folder && media_formats::is_picture(&self.extension)
    }

    /// 本机上没有，也没有办法取下来。
    pub(super) fn unreachable(&self) -> bool {
        self.online && self.local.is_none() && self.download.is_none() && !self.unread
    }
}

/// 这些路径各是什么、在哪。列表里没有的（播放队列里的、预览页里的）只知道路径。
pub(in crate::shell) fn picks(model: &ShellViewModel, paths: &[String]) -> Vec<Pick> {
    let ctx = FileContext::from_model(model);
    let rows = rows_of(model, &ctx, paths);
    let context = SourceContext::of(model);
    let mut places = Places::of(model);
    let pick = |path: &String| match rows.get(path.as_str()) {
        Some(row) => {
            let mut pick = described(row);
            places.locate(&mut pick, Some(row));
            if pick.local.is_none() {
                pick.download = download_of(&model.admin.plugins, row, &context);
            }
            pick
        }
        None => {
            let mut pick = bare(path);
            places.locate(&mut pick, None);
            pick
        }
    };
    paths.iter().map(pick).collect()
}

/// 只说各是什么，不找在哪，写说明和估大小用。
pub(super) fn descriptions(model: &ShellViewModel, paths: &[String]) -> Vec<Pick> {
    let ctx = FileContext::from_model(model);
    let rows = rows_of(model, &ctx, paths);
    let pick = |path: &String| {
        rows.get(path.as_str())
            .map_or_else(|| bare(path), |row| described(row))
    };
    paths.iter().map(pick).collect()
}

/// 这些路径在列表里的行。选得多时也只走一遍列表。
fn rows_of<'a>(
    model: &'a ShellViewModel,
    ctx: &FileContext,
    paths: &[String],
) -> HashMap<&'a str, &'a FileRow> {
    let wanted = paths.iter().map(String::as_str).collect::<HashSet<_>>();
    let rows = model.files.listed_rows(ctx).into_iter();
    rows.filter(|row| wanted.contains(row.path.as_str()))
        .map(|row| (row.path.as_str(), row))
        .collect()
}

/// 把条目换成本机上的位置。
struct Places<'a> {
    model: &'a ShellViewModel,
    filesystem: Filesystem,
    /// 列表里没有的要到别处找。同一个包里的文件都落在这个包上，找一次就够。
    found: HashMap<String, String>,
}

impl<'a> Places<'a> {
    fn of(model: &'a ShellViewModel) -> Self {
        Self {
            model,
            filesystem: Filesystem::of(model),
            found: HashMap::new(),
        }
    }

    /// 写上在哪，和能不能直接交出去。
    fn locate(&mut self, pick: &mut Pick, row: Option<&FileRow>) {
        let inside = archive_page::is_inside(&pick.path);
        let place = match row {
            Some(row) if row.work_folder.is_some() => {
                self.filesystem.absolute(&pick.path, false, None)
            }
            Some(row) if !inside => {
                let local = row.local_absolute_path.as_deref();
                self.filesystem.absolute(&pick.path, row.is_virtual, local)
            }
            _ => {
                let model = self.model;
                let outer = archive_page::outer(&pick.path);
                let found = self.found.entry(outer.to_string());
                let place = found.or_insert_with(|| resolve_entry_absolute(model, outer));
                place.clone()
            }
        };
        pick.place = Some(place).filter(|place| !place.is_empty());
        pick.online = pick.place.is_none();
        pick.local = pick.place.clone().filter(|_| !inside);
    }
}

fn bare(path: &str) -> Pick {
    Pick {
        path: path.to_string(),
        listed: path.to_string(),
        name: super::leaf(path).to_string(),
        extension: super::extension_of(path),
        ..Pick::default()
    }
}

fn described(row: &FileRow) -> Pick {
    let whole = row.work_folder.as_ref();
    let path = whole.map_or(&row.path, |folder| &folder.path);
    let folder = whole.is_some() || row.kind == "directory";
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
        modified: row.modified_at.clone(),
        pixels: (row.pixel_width, row.pixel_height),
        asset_id: row.asset_id.clone(),
        unread: row.blank(),
        url: row
            .metadata
            .get("sourceUrl")
            .and_then(|url| url.as_str())
            .map(str::trim)
            .filter(|url| openable_url(url))
            .map(str::to_string),
        ..Pick::default()
    }
}

/// 来源插件声明的「下载到本地」，现在能用的那一个。
pub(super) fn download_of(
    plugins: &[PluginManifest],
    row: &FileRow,
    context: &SourceContext,
) -> Option<TakeDownload> {
    actions_for(plugins, row, context)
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
