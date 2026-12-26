//! 预览页的标题和动作：左上角的「返回」，右列顶上的几个图标，和右列开头的名字、文件夹。

use nana_ui::Icon;
use nana_ui::icons_tabler::{CHEVRON_LEFT, DOTS, EXTERNAL_LINK, FOLDER, MAXIMIZE};
use nana_ui::runtime::view::fields::{self, HiddenWhenEmpty};
use nana_ui::runtime::view::{AnyView, El, IntoView, Signal, untrack, widget};
use nana_ui::runtime::{
    Activate, AlignSpec, IconButton, JustifySpec, LengthSpec, NodeStyle, PaintContext, Painter,
    SemanticColorRole, Stack,
};
use nana_ui_core::{ControlSize, PositionSpec, SpacingStep};

use super::super::super::archive_page::{self, Whereabouts, whereabouts_line};
use super::super::super::design_page::BoardsView;
use super::super::super::field_bind::StyleField;
use super::super::super::files::{FileContext, FileRow, FilesMessage, entry_display_title};
use super::super::super::files_view::style as files_style;
use super::super::super::files_view::{menu_spot, round};
use super::super::super::image_view::{ImageViewMessage, image_message, natural, showing_image};
use super::super::super::input::{InputMessage, resolve_entry_absolute};
use super::super::super::player_view::bar::display_title;
use super::super::super::{ShellMessage, ShellViewModel};
use super::super::super::{font_page, model_page};
use super::super::circle_path;

/// 「返回」离正文左上角多远：圆心和右列顶上的图标在同一条线上。
const CORNER_X: f32 = 20.0;
pub(super) const CORNER_Y: f32 = 18.0;

/// 文件名和所在的文件夹，以及几个按钮能不能点、点了去哪。
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::shell) struct HeadView {
    /// 显示标题。目录保留原名，文件只在名称以条目扩展名结尾时去掉。
    pub(super) name: String,
    /// 所在的文件夹名；在资源库最上层时为空。
    pub(super) folder: String,
    /// 在压缩包里时，它在包的哪里。
    place: Whereabouts,
    /// 没有预览目标：按钮都点不了。
    empty: bool,
    pub(super) can_open: bool,
    pub(super) can_reveal: bool,
    has_repo: bool,
    /// 目标的绝对路径，打开和定位用。
    pub(super) absolute: String,
    /// 目标在仓库里的相对路径，「打开」时记访问用。
    target: String,
    /// 图片、字体和 3D 模型有「全屏」，解出来以后才能点。
    image: bool,
    can_full: bool,
    /// 在当前列表里，能打开右键菜单。
    listed: bool,
}

pub(super) fn head_view(model: &ShellViewModel) -> HeadView {
    let path = model.inspect.open_path().unwrap_or("").trim().to_string();
    let absolute = resolve_entry_absolute(model, &path);
    let can_open = !path.is_empty() && !absolute.trim().is_empty();
    HeadView {
        name: font_page::name(model)
            .filter(|_| font_page::shown(model))
            .unwrap_or_else(|| preview_title(model, &path)),
        folder: folder_name(&path),
        place: Whereabouts::of(&path),
        empty: path.is_empty(),
        can_open,
        can_reveal: can_open && !FileContext::from_model(model).trash,
        has_repo: model.workspace.active_repository().is_some(),
        absolute,
        image: showing_image(model) || font_page::shown(model) || model_page::shown(model),
        can_full: natural(model).is_some()
            || font_page::can_full(model)
            || model_page::can_full(model),
        listed: listed_row(model, &path).is_some(),
        target: path,
    }
}

/// 预览页打开、定位现在认的绝对路径。测试用来核对它和 `resolve_entry_absolute` 是同一条。
#[cfg(test)]
pub(crate) fn preview_open_target(model: &ShellViewModel) -> (bool, bool, String) {
    let head = head_view(model);
    (head.can_open, head.can_reveal, head.absolute)
}

/// 正在预览的这一条的标题。全屏时左上角也写它。
pub(in crate::shell) fn preview_name(model: &ShellViewModel) -> String {
    preview_title(model, model.inspect.open_path().unwrap_or("").trim())
}

/// 左上角的「返回」：压在正文左边留出来的空里，窄窗口整页滚动时也留在原处。
pub(super) fn back(head: Signal<HeadView>, boards: Signal<BoardsView>) -> AnyView {
    let button = round(CHEVRON_LEFT, "返回", ControlSize::Large)
        .prop::<bool, fields::icon_button::disabled>(move || head.with(|view| view.empty))
        .key("inspect-back")
        .on_cx(|_, _: &Activate, cx| {
            cx.dispatch_program_all(ShellMessage::Files(FilesMessage::ExitPreview));
        });
    let place = Stack::row(0.0).with_layout(|layout| {
        layout.position = PositionSpec::Absolute;
        layout.offset_left = Some(LengthSpec::Px(CORNER_X));
        layout.offset_top = Some(LengthSpec::Px(CORNER_Y));
        layout.z_index = Some(2);
    });
    // 压在灰底上时垫一个圆底。
    let disc = move || {
        let spread = boards.with(BoardsView::is_spread);
        let row = Stack::row(0.0);
        if spread {
            row.painter(Plate).node_style()
        } else {
            row.node_style()
        }
    };
    let disc = widget(Stack::row(0.0).style(untrack(disc)))
        .prop::<NodeStyle, StyleField>(disc)
        .children((button,));
    widget(place).children((disc,)).into_any()
}

/// 图标钮下面的一块圆底。
#[derive(Debug)]
struct Plate;

impl Painter for Plate {
    fn paint(&self, cx: &mut PaintContext<'_>) {
        cx.fill_path(&circle_path(cx.bounds()), SemanticColorRole::Background);
        cx.draw_default();
    }

    fn paint_key(&self) -> u64 {
        1
    }
}

/// 右列顶上靠右的几个图标：全屏、用别的程序打开、更多。
pub(super) fn actions(head: Signal<HeadView>) -> AnyView {
    let full = action(MAXIMIZE, "全屏", "inspect-full", move || {
        head.with(|view| !view.can_full)
    })
    .visible(move || head.with(|view| view.image))
    .on_cx(|_, _: &Activate, cx| {
        cx.dispatch_program_all(image_message(ImageViewMessage::EnterFull));
    });
    let open = open_action(head);
    widget(
        files_style::row(SpacingStep::Xs)
            .align(AlignSpec::Center)
            .justify(JustifySpec::End)
            .width(LengthSpec::Fill)
            .grow(0.0)
            .shrink(0.0),
    )
    .children((full, open, file_actions(head)))
    .key("inspect-preview-actions")
    .into_any()
}

/// 「用别的程序打开」。
fn open_action(head: Signal<HeadView>) -> El<IconButton> {
    action(
        EXTERNAL_LINK,
        "用别的程序打开",
        "inspect-open",
        move || head.with(|view| !view.can_open),
    )
    .on_cx(move |_, _: &Activate, cx| {
        let message = head.with_untracked(|view| InputMessage::OpenEntry {
            has_repo: view.has_repo,
            absolute_path: view.absolute.clone(),
            path: view.target.clone(),
        });
        cx.dispatch_program_all(ShellMessage::Input(message));
    })
}

/// 这个文件的菜单；不在当前列表里（从播放集打开）时没有菜单可开，换成「在文件夹里显示」。
pub(in crate::shell) fn file_actions(head: Signal<HeadView>) -> AnyView {
    let reveal = action(
        FOLDER,
        "在文件夹里显示",
        "inspect-reveal",
        move || head.with(|view| !view.can_reveal),
    )
    .visible(move || head.with(|view| !view.listed))
    .on_cx(move |_, _: &Activate, cx| {
        let absolute_path = head.with_untracked(|view| view.absolute.clone());
        cx.dispatch_program_all(ShellMessage::Input(InputMessage::RevealEntry {
            absolute_path,
        }));
    });
    let more = action(DOTS, "更多", "inspect-menu", || false)
        .visible(move || head.with(|view| view.listed))
        .on_cx(move |_, _: &Activate, cx| {
            let (x, y) = menu_spot();
            let path = head.with_untracked(|view| view.target.clone());
            cx.dispatch_program_all(ShellMessage::Files(FilesMessage::OpenEntryMenu {
                path,
                x,
                y,
            }));
        });
    widget(
        files_style::row(SpacingStep::Xs)
            .align(AlignSpec::Center)
            .grow(0.0)
            .shrink(0.0),
    )
    .children((reveal, more))
    .into_any()
}

/// 右列开头：18px 文件名（去掉扩展名），下面是所在的文件夹。
pub(super) fn titles(head: Signal<HeadView>) -> AnyView {
    widget(
        files_style::column(SpacingStep::Xs)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children((
        widget(files_style::heading(""))
            .prop::<String, fields::text::value>(move || head.with(|view| view.name.clone()))
            .key("inspect-preview-name"),
        widget(files_style::subline(""))
            .prop::<String, HiddenWhenEmpty<fields::text::value>>(move || {
                head.with(|view| match view.place.is_empty() {
                    true => view.folder.clone(),
                    false => String::new(),
                })
            })
            .key("inspect-preview-folder"),
        whereabouts_line(move || head.with(|view| view.place.clone())),
    ))
    .key("inspect-preview-titles")
    .into_any()
}

/// 右列顶上的一个图标，能不能点按字段绑定。
fn action(
    icon: Icon,
    label: &'static str,
    key: &'static str,
    disabled: impl Fn() -> bool + Send + Clone + 'static,
) -> El<IconButton> {
    round(icon, label, ControlSize::Large)
        .prop::<bool, fields::icon_button::disabled>(disabled)
        .key(key)
}

/// 正在预览的这一条所在的文件夹。
pub(in crate::shell) fn preview_folder(model: &ShellViewModel) -> String {
    folder_name(model.inspect.open_path().unwrap_or("").trim())
}

/// 路径里文件所在的那一层文件夹。
fn folder_name(path: &str) -> String {
    if let Some(place) = archive_page::whereabouts(path) {
        return place;
    }
    path.rsplit(['/', '\\'])
        .nth(1)
        .unwrap_or_default()
        .to_string()
}

/// 标题。
///
/// 当前列表里的这条优先（目录保留原名，文件只在名称以条目扩展名结尾时去掉）。
/// 列表里没有时，正在播放的播放集里有这条就用它的文件名和扩展名，预览临时插进去的条目不算。
/// 播放集是空的再用打开着的播放集页。都没有时才按路径最后一段去掉扩展名。
pub(in crate::shell) fn preview_title(model: &ShellViewModel, path: &str) -> String {
    listed_title(model, path).unwrap_or_else(|| {
        let name = file_name(path);
        display_title(&name, &extension_of(&name))
    })
}

/// 当前列表里的这一条。
fn listed_row<'a>(model: &'a ShellViewModel, path: &str) -> Option<&'a FileRow> {
    model
        .files
        .listed_rows(&FileContext::from_model(model))
        .into_iter()
        .find(|row| row.path == path)
}

/// 按当前列表、正在播放的播放集、打开着的播放集页的顺序找这条的标题。
fn listed_title(model: &ShellViewModel, path: &str) -> Option<String> {
    if path.is_empty() {
        return None;
    }
    if let Some(row) = listed_row(model, path) {
        return Some(row.display_title());
    }
    playlist_preview_name(model, path)
        .map(|(name, extension)| entry_display_title("file", &name, Some(extension.as_str())))
}

/// 播放集里的文件名和扩展名。正在播放的队列里有非临时条目时只认这份，认不到就不去翻打开着的那一页。
fn playlist_preview_name(model: &ShellViewModel, path: &str) -> Option<(String, String)> {
    let persistent: Vec<_> = model
        .player
        .queue
        .iter()
        .filter(|item| !item.transient)
        .collect();
    if !persistent.is_empty() {
        return persistent
            .into_iter()
            .find(|item| item.path == path)
            .map(|item| (item.filename.clone(), item.extension.clone()));
    }
    model.player.listed.as_ref().and_then(|detail| {
        detail
            .items
            .iter()
            .find(|item| item.path == path)
            .map(|item| (item.filename.clone(), item.extension.clone()))
    })
}

fn file_name(path: &str) -> String {
    path.rsplit(['/', '\\'])
        .next()
        .filter(|part| !part.is_empty())
        .unwrap_or(path)
        .to_string()
}

fn extension_of(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, ext)| ext.to_string())
        .unwrap_or_default()
}
