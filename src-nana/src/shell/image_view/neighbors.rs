//! 正在预览的素材在当前列表里的前后几项，和它是第几项。
//!
//! 顺序和列表一样，各种类型混在一起，文件夹不算。从同组列表或播放集打开、不在当前列表里的素材
//! 没有前后项。

use nana_ui::Icon;
use nana_ui::icons_tabler::{DEVICE_TV, MUSIC, PLAYER_PLAY};
use nana_ui_core::SpacingStep;

use crate::shell::files::{FileContext, FileRow};
use crate::shell::files_view::PreviewLook;
use crate::shell::inspect::PreviewKind;
use crate::shell::inspect::support::{classify, is_video_extension};
use crate::shell::{ShellViewModel, files_view};
use crate::theme_map::tiers;

/// 一格缩略图的宽，和两格之间的距离。
pub(crate) const CELL_WIDTH: f32 = 64.0;
pub(crate) const CELL_GAP_STEP: SpacingStep = SpacingStep::Xxl;
const CELL_GAP: f32 = tiers::space_px(CELL_GAP_STEP);
/// 还不知道那一排有多宽时放几格；全屏时也放这么多。
const DEFAULT_CELLS: usize = 10;
/// 后面剩不到这么多项时续读下一页。
const PAGE_AHEAD: usize = 12;

/// 缩略图右下角的小标：不是图片的写明是什么。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Badge {
    Audio,
    Video,
    Series,
}

impl Badge {
    fn of(row: &FileRow) -> Option<Self> {
        let extension = row.extension.as_deref().unwrap_or("");
        if row.asset_kind.as_deref() == Some("anime") {
            return Some(Self::Series);
        }
        if is_video_extension(extension) {
            return Some(Self::Video);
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
}

/// 前后素材的投影。
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::shell) struct StripView {
    pub items: Vec<Neighbor>,
    /// 「5 / 128」；不在当前列表里时为空。
    pub position: String,
    pub previous: bool,
    pub next: bool,
}

impl StripView {
    /// 预览页里按那一排的宽放，全屏时放固定几格。
    pub(crate) fn of(model: &ShellViewModel) -> Self {
        let Some((rows, index)) = listed(model) else {
            return Self::default();
        };
        let state = &model.image_view;
        let cells = if state.full || state.strip_width <= 0.0 {
            DEFAULT_CELLS
        } else {
            (((state.strip_width + CELL_GAP) / (CELL_WIDTH + CELL_GAP)) as usize).max(1)
        };
        let start = window_start(index, rows.len(), cells);
        let items = rows
            .iter()
            .enumerate()
            .skip(start)
            .take(cells)
            .map(|(at, row)| Neighbor {
                path: row.path.clone(),
                name: row.display_title(),
                look: PreviewLook::of(row),
                badge: Badge::of(row),
                current: at == index,
            })
            .collect();
        Self {
            items,
            position: format!("{} / {}", index + 1, total(model, rows.len())),
            previous: index > 0,
            next: index + 1 < rows.len(),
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
