//! 正在预览的素材在当前列表里的前后几项，和它是第几项。
//!
//! 顺序和列表一样，各种类型混在一起，文件夹不算。从同组列表或播放集打开、不在当前列表里的素材
//! 没有前后项。

use nana_ui::Icon;
use nana_ui::icons_tabler::{DEVICE_TV, MUSIC, PLAYER_PLAY};
use nana_ui_core::SpacingStep;

use crate::shell::field_labels::present_value;
use crate::shell::files::{FileContext, FileRow};
use crate::shell::files_view::PreviewLook;
use crate::shell::inspect::PreviewKind;
use crate::shell::inspect::support::classify;
use crate::shell::library_kind::{LibraryKind, library_kinds};
use crate::shell::media_formats::is_video;
use crate::shell::{ShellViewModel, beside, files_view, launch_page};

use super::{PEEK_MAX, PEEK_SHARE};

/// 一格缩略图的宽，和两格之间的距离。
pub(crate) const CELL_WIDTH: f32 = 64.0;
pub(crate) const CELL_GAP_STEP: SpacingStep = SpacingStep::Xxl;
/// 全屏时那一排放几格。
const CELLS: usize = 10;
/// 后面剩不到这么多项时续读下一页。
const PAGE_AHEAD: usize = 12;

/// 缩略图右下角的小标：不是图片的写明是什么。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Badge {
    Audio,
    Video,
    /// 有编号的一集。
    Series,
}

impl Badge {
    /// `kinds` 是启用的类型。编号看文件自己的字段，从哪种列表打开都一样。
    fn of(row: &FileRow, kinds: &[LibraryKind]) -> Option<Self> {
        let extension = row.extension.as_deref().unwrap_or("");
        if is_video(extension) {
            let numbered = kinds
                .iter()
                .find(|kind| Some(&kind.id) == row.asset_kind.as_ref())
                .and_then(|kind| row.metadata.get(kind.number.as_ref()?))
                .is_some_and(present_value);
            return Some(if numbered { Self::Series } else { Self::Video });
        }
        (classify(extension) == PreviewKind::Media).then_some(Self::Audio)
    }

    pub(crate) fn icon(self) -> Icon {
        match self {
            Self::Audio => MUSIC,
            Self::Video => PLAYER_PLAY,
            Self::Series => DEVICE_TV,
        }
    }
}

/// 那一排里的一格。
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) struct Neighbor {
    pub path: String,
    pub name: String,
    pub look: PreviewLook,
    pub badge: Option<Badge>,
    pub current: bool,
    /// 是同一件素材里的另一张截图，点了不离开这一件。
    pub inner: bool,
}

/// 前后素材的投影：全屏里的一排，和预览页两边露出来的两张。
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::shell) struct StripView {
    pub items: Vec<Neighbor>,
    /// 「5 / 128」；不在当前列表里时为空。
    pub position: String,
    pub previous: Option<Neighbor>,
    pub next: Option<Neighbor>,
    /// 两边露出来的有多高；预览页还没排版时是 0，不画。
    pub peek: f32,
}

impl StripView {
    pub(crate) fn of(model: &ShellViewModel) -> Self {
        if let Some((pictures, index)) = launch_page::strip(model) {
            return Self::inside(model, pictures, index);
        }
        let Some((rows, index)) = listed(model) else {
            return Self::default();
        };
        let kinds = library_kinds(&model.admin.plugins);
        let neighbor = |at: usize| {
            rows.get(at).map(|row| Neighbor {
                path: row.path.clone(),
                name: row.display_title(),
                look: PreviewLook::of(row),
                badge: Badge::of(row, &kinds),
                current: at == index,
                inner: false,
            })
        };
        let start = window_start(index, rows.len(), CELLS);
        Self {
            items: (start..start + CELLS).map_while(neighbor).collect(),
            position: format!("{} / {}", index + 1, total(model, rows.len())),
            previous: index.checked_sub(1).and_then(neighbor),
            next: neighbor(index + 1),
            peek: (model.image_view.page_height * PEEK_SHARE)
                .min(PEEK_MAX)
                .round(),
        }
    }
}

impl StripView {
    /// 全屏看一件游戏的截图时，前后是它别的截图。
    fn inside(model: &ShellViewModel, pictures: &[String], index: usize) -> Self {
        let neighbor = |at: usize| {
            pictures.get(at).map(|path| Neighbor {
                path: path.clone(),
                name: launch_page::picture_name(at),
                look: beside::look(model, path),
                badge: None,
                current: at == index,
                inner: true,
            })
        };
        let start = window_start(index, pictures.len(), CELLS);
        Self {
            items: (start..start + CELLS).map_while(neighbor).collect(),
            position: format!("{} / {}", index + 1, pictures.len()),
            previous: index.checked_sub(1).and_then(neighbor),
            next: neighbor(index + 1),
            peek: 0.0,
        }
    }
}

/// 当前项尽量居中，两头排满。
fn window_start(index: usize, count: usize, cells: usize) -> usize {
    index
        .saturating_sub(cells / 2)
        .min(count.saturating_sub(cells))
}

/// 当前列表里的文件，和正在预览的是第几个。
fn listed(model: &ShellViewModel) -> Option<(Vec<&FileRow>, usize)> {
    if !files_view::previewing(model) {
        return None;
    }
    let path = model.inspect.open_path()?;
    let rows = model
        .files
        .listed_rows(&FileContext::from_model(model))
        .into_iter()
        .filter(|row| row.kind != "directory")
        .collect::<Vec<_>>();
    let index = rows.iter().position(|row| row.path == path)?;
    Some((rows, index))
}

/// 一共几个文件。目录没读完时按它的总数算，减去已经读到的文件夹；分类、智能文件夹和资源库视图
/// 不是目录里的条目，只数列出来的。
fn total(model: &ShellViewModel, files: usize) -> usize {
    let ctx = FileContext::from_model(model);
    if !model.files.has_more || ctx.missing || ctx.is_virtual() || model.files.off_directory(&ctx) {
        return files;
    }
    let folders = model.files.rows.len().saturating_sub(files);
    model.files.total_entries.saturating_sub(folders).max(files)
}

/// 前面或后面第 `step` 个素材的路径。
pub(super) fn adjacent(model: &ShellViewModel, step: i32) -> Option<String> {
    let (rows, index) = listed(model)?;
    let target = index.checked_add_signed(step as isize)?;
    rows.get(target).map(|row| row.path.clone())
}

/// 快看到读回来的末尾，而且还能续读：返回现在有几行。
pub(super) fn wants_more(model: &ShellViewModel) -> Option<usize> {
    let context = FileContext::from_model(model);
    if !model.files.can_load_more(&context) {
        return None;
    }
    let (rows, index) = listed(model)?;
    (rows.len() - index <= PAGE_AHEAD).then_some(model.files.rows.len())
}

#[cfg(test)]
mod tests {
    use super::window_start;

    /// 当前项居中，到两头时不留空格。
    #[test]
    fn the_current_item_stays_in_the_middle() {
        assert_eq!(window_start(0, 128, 9), 0);
        assert_eq!(window_start(4, 128, 9), 0);
        assert_eq!(window_start(60, 128, 9), 56);
        assert_eq!(window_start(127, 128, 9), 119);
        assert_eq!(window_start(2, 3, 9), 0);
    }
}
