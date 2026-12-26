//! 正在看的素材提到的别的文件：3D 模型的贴图，设计稿的前几稿、导出的图、字体和链接，游戏的截图和说明书。
//!
//! 它们多半不在当前列表里。这里替它们要缩略图、记下画好的，点了就像双击那一行一样打开。各页归约时说要哪些
//! （[`want`]），换了一批以前的就不留。

use std::collections::BTreeMap;

use super::files::{FileContext, FileRow, FilesMessage};
use super::files_view::PreviewLook;
use super::inspect_metadata_view::unlisted_entry;
use super::{ShellPage, ShellViewModel, inspect_view};

/// 资源库里的一个文件。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Beside {
    pub path: String,
    /// 还没同步进来的没有。
    pub asset_id: Option<String>,
    /// 已经知道的缩略图。
    pub cover: Option<String>,
}

/// 现在这一批的缩略图。
#[derive(Clone, Debug, Default)]
pub struct BesideState {
    repo_id: String,
    /// 键是资源库里的路径，还没画好的是空的。
    covers: BTreeMap<String, Option<String>>,
}

/// 换成这一批，没有缩略图的排去生成。
pub(super) fn want(model: &mut ShellViewModel, repo_id: &str, files: &[Beside]) {
    let context = FileContext::from_model(model);
    let listed = model.files.listed_rows(&context);
    let known = |path: &str| {
        let row = listed.iter().find(|row| row.path == path)?;
        row.thumbnail_path.clone()
    };
    let same = model.beside.repo_id == repo_id;
    let mut covers = BTreeMap::new();
    let mut rows = Vec::new();
    for file in files {
        let kept = || model.beside.covers.get(&file.path).filter(|_| same);
        let cover = file.cover.clone().or_else(|| known(&file.path));
        let cover = cover.or_else(|| kept().cloned().flatten());
        if let Some(asset_id) = file.asset_id.as_deref().filter(|_| cover.is_none()) {
            let entry = unlisted_entry(&file.path, extension(&file.path), asset_id);
            rows.push(FileRow::from_entry(&entry));
        }
        covers.insert(file.path.clone(), cover);
    }
    model.beside = BesideState {
        repo_id: repo_id.to_string(),
        covers,
    };
    model.files.want_thumbnails(rows);
}

/// 离开那一页，一个都不要了。
pub(super) fn clear(model: &mut ShellViewModel) {
    model.beside = BesideState::default();
}

/// 后来画好、另选或者清掉的缩略图写回来。
pub(super) fn note_cover(
    model: &mut ShellViewModel,
    repo_id: &str,
    path: &str,
    cover: Option<&str>,
) {
    if model.beside.repo_id != repo_id {
        return;
    }
    if let Some(known) = model.beside.covers.get_mut(path) {
        *known = cover.map(str::to_string);
    }
}

/// 要解码的缩略图。
pub(super) fn covers(model: &ShellViewModel) -> impl Iterator<Item = String> {
    model.beside.covers.values().flatten().cloned()
}

/// 一个文件的缩略图盒，还没画好时是图片图标。
pub(super) fn look(model: &ShellViewModel, path: &str) -> PreviewLook {
    let cover = model.beside.covers.get(path).cloned().flatten();
    let mut look = PreviewLook::default();
    look.texture = cover.clone().filter(|path| model.files.cover_ready(path));
    look.slot = cover;
    look.icon = Some(nana_ui::icons_tabler::PHOTO);
    look
}

/// 打开一个：在当前列表里就像双击那一行，不在时只换预览。
pub(super) fn open(model: &mut ShellViewModel, repo_id: &str, path: &str, asset_id: Option<&str>) {
    let context = FileContext::from_model(model);
    let rows = model.files.listed_rows(&context);
    if rows.iter().any(|row| row.path == path) {
        let next = super::files::reduce(model, FilesMessage::OpenRow(path.to_string()));
        debug_assert!(next.is_none(), "打开文件没有后续消息");
        return;
    }
    let Some(asset_id) = asset_id else {
        eprintln!("Nana 旁边的文件还没有同步进来，打不开：{path}");
        return;
    };
    model.player.disarm_preview_audio();
    model.detail_asks.void();
    model.inspect.open_playlist_item(path, repo_id, asset_id);
    model.files.reveal_explicit_preview(path);
    model.page = ShellPage::SelectedFile;
    inspect_view::seed_preview_facts(model, path);
}

/// 扩展名，没有时是空的。
pub(super) fn extension(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map_or("", |(_, extension)| extension)
}
