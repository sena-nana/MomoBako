//! 预览页的页头：一行，返回和标题在左，打开、定位、全屏在右。

use nana_ui::runtime::view::fields::{self, HiddenWhenEmpty};
use nana_ui::runtime::view::{AnyView, IntoView, Signal, untrack, widget};
use nana_ui::runtime::{
    Activate, AlignSpec, Button, LengthSpec, RovingFocusGroup, SemanticColorRole, Stack, Toolbar,
};
use nana_ui::{ButtonKind, Icon, icons_tabler::MAXIMIZE};
use nana_ui_core::{ControlHeight, ControlSize, SpacingStep, TextWeight};

use super::super::super::files::{FileContext, FilesMessage, entry_display_title};
use super::super::super::files_view::style as files_style;
use super::super::super::image_view::{ImageViewMessage, image_message, natural, showing_image};
use super::super::super::input::{InputMessage, resolve_entry_absolute};
use super::super::super::player_view::{bar::display_title, icons};
use super::super::super::{ShellMessage, ShellViewModel};
use super::text;
use crate::theme_map::disabled_paint;
use crate::theme_map::tiers::{self, Edge};

/// 页头的高度。
const HEAD_HEIGHT: f32 = 64.0;
/// 页头按钮的图标。
const ACTION_ICON: f32 = 15.0;

/// 页头：文件名和所在的文件夹，以及几个按钮能不能点、点了去哪。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct HeadView {
    /// 显示标题。目录保留原名，文件只在名称以条目扩展名结尾时去掉。
    pub(super) name: String,
    /// 所在的文件夹名；在资源库最上层时为空。
    pub(super) folder: String,
    /// 没有预览目标：按钮都点不了。
    empty: bool,
    pub(super) can_open: bool,
    pub(super) can_reveal: bool,
    has_repo: bool,
    /// 目标的绝对路径，打开和定位用。
    pub(super) absolute: String,
    /// 目标在仓库里的相对路径，「打开」时记访问用。
    target: String,
    /// 图片才有「全屏」，解出来以后才能点。
    image: bool,
    can_full: bool,
}

pub(super) fn head_view(model: &ShellViewModel) -> HeadView {
    let path = model.inspect.open_path().unwrap_or("").trim().to_string();
    let absolute = resolve_entry_absolute(model, &path);
    let can_open = !path.is_empty() && !absolute.trim().is_empty();
    HeadView {
        name: preview_title(model, &path),
        folder: folder_name(&path),
        empty: path.is_empty(),
        can_open,
        can_reveal: can_open && !FileContext::from_model(model).trash,
        has_repo: model.workspace.active_repository().is_some(),
        absolute,
        target: path,
        image: showing_image(model),
        can_full: natural(model).is_some(),
    }
}

/// 预览页打开、定位现在认的绝对路径。测试用来核对页头和 `resolve_entry_absolute` 是同一条。
#[cfg(test)]
pub(crate) fn preview_open_target(model: &ShellViewModel) -> (bool, bool, String) {
    let head = head_view(model);
    (head.can_open, head.can_reveal, head.absolute)
}

/// 正在预览的这一条的标题。全屏时左上角也写它。
pub(in crate::shell) fn preview_name(model: &ShellViewModel) -> String {
    preview_title(model, model.inspect.open_path().unwrap_or("").trim())
}

/// 页头那一行。
pub(super) fn header(head: Signal<HeadView>) -> AnyView {
    let back = action("返回", icons::ARROW_LEFT, "inspect-back", move || {
        head.with(|view| view.empty)
    })
    .on_cx(|_, _: &Activate, cx| {
        cx.dispatch_program_all(ShellMessage::Files(FilesMessage::ExitPreview));
    });
    let open = action("打开", icons::EYE, "inspect-open", move || {
        head.with(|view| !view.can_open)
    })
    .on_cx(move |_, _: &Activate, cx| {
        let message = head.with_untracked(|view| InputMessage::OpenEntry {
            has_repo: view.has_repo,
            absolute_path: view.absolute.clone(),
            path: view.target.clone(),
        });
        cx.dispatch_program_all(ShellMessage::Input(message));
    });
    let reveal = action("定位", icons::FOLDER_OPEN, "inspect-reveal", move || {
        head.with(|view| !view.can_reveal)
    })
    .on_cx(move |_, _: &Activate, cx| {
        let absolute_path = head.with_untracked(|view| view.absolute.clone());
        cx.dispatch_program_all(ShellMessage::Input(InputMessage::RevealEntry {
            absolute_path,
        }));
    });
    // 「全屏」放在工具栏外面：点过它以后左右方向键切素材，不在按钮之间走。
    let full = action("全屏", MAXIMIZE, "inspect-full", move || {
        head.with(|view| !view.can_full)
    })
    .visible(move || head.with(|view| view.image))
    .on_cx(|_, _: &Activate, cx| {
        cx.dispatch_program_all(image_message(ImageViewMessage::EnterFull));
    });
    let actions = widget(
        Toolbar::new().chrome(false).label("预览操作").style(
            files_style::row(SpacingStep::Lg)
                .align(AlignSpec::Center)
                .grow(0.0)
                .shrink(0.0)
                .node_style(),
        ),
    )
    .roving_focus(RovingFocusGroup::horizontal())
    .key("inspect-preview-actions")
    .children((open, reveal));
    widget(
        Stack::bar(0.0)
            .gap_theme(SpacingStep::Lg)
            .align(AlignSpec::Center)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .height(LengthSpec::Px(HEAD_HEIGHT))
            .grow(0.0)
            .shrink(0.0)
            .with_layout(|layout| tiers::padding(layout, &Edge::X, SpacingStep::Xl)),
    )
    .children((back, titles(head), actions, full))
    .key("inspect-preview-header")
    .into_any()
}

/// 18px 文件名（去掉扩展名），后面是所在的文件夹。放不下时各自截断。
fn titles(head: Signal<HeadView>) -> AnyView {
    let current = head.get_untracked();
    let mut name = text(
        &current.name,
        18.0,
        TextWeight::Bold,
        SemanticColorRole::Text,
        18.0 * files_style::LINE_BODY,
    )
    .truncating();
    // 先让文件夹名收窄。
    std::sync::Arc::make_mut(&mut name.style.layout).flex_shrink = Some(1.0);
    let mut folder = text(
        &current.folder,
        13.0,
        TextWeight::Regular,
        SemanticColorRole::Muted,
        13.0 * files_style::LINE_BODY,
    )
    .truncating();
    std::sync::Arc::make_mut(&mut folder.style.layout).flex_shrink = Some(4.0);
    widget(
        files_style::row(SpacingStep::Xl)
            .align(AlignSpec::Center)
            .min_width(LengthSpec::Px(0.0))
            .grow(1.0)
            .shrink(1.0)
            .with_layout(|layout| layout.flex_basis = Some(LengthSpec::Px(0.0))),
    )
    .children((
        widget(name)
            .prop::<String, fields::text::value>(move || head.with(|view| view.name.clone()))
            .key("inspect-preview-name"),
        widget(folder)
            .prop::<String, HiddenWhenEmpty<fields::text::value>>(move || {
                head.with(|view| view.folder.clone())
            })
            .key("inspect-preview-folder"),
    ))
    .key("inspect-preview-titles")
    .into_any()
}

/// 页头按钮：透明底、正文色，图标在字前，悬停铺 bg-hover。左右内边距是按钮自带的控件内边距档。
/// 停用色写在 `interaction.disabled` 里：字和图标在面板底色上按 sRGB 混淡，能不能点只换停用态。
fn action_button(label: &str, icon: Icon) -> Button {
    let mut button = Button::new(label)
        .kind(ButtonKind::Ghost)
        .icon(icon)
        .icon_size(ACTION_ICON)
        .icon_gap(tiers::space_px(SpacingStep::Sm));
    button.style.interaction.disabled =
        disabled_paint(SemanticColorRole::Text, SemanticColorRole::Surface);
    button
        .style
        .set_control_height(Some(ControlHeight::Exact(ControlSize::Medium)));
    let layout = std::sync::Arc::make_mut(&mut button.style.layout);
    tiers::control_height(layout, ControlSize::Medium, true);
    tiers::control_padding_x(layout, nana_ui_core::ControlPadding::Standard);
    layout.width = Some(LengthSpec::Shrink);
    layout.flex_grow = Some(0.0);
    layout.flex_shrink = Some(0.0);
    button
}

/// 页头按钮，能不能点按字段绑定。
fn action(
    label: &str,
    icon: Icon,
    key: &'static str,
    disabled: impl Fn() -> bool + Send + Clone + 'static,
) -> nana_ui::runtime::view::El<Button> {
    widget(action_button(label, icon).disabled(untrack(&disabled)))
        .prop::<bool, fields::button::disabled>(disabled)
        .key(key)
}

/// 路径里文件所在的那一层文件夹。
fn folder_name(path: &str) -> String {
    path.rsplit(['/', '\\'])
        .nth(1)
        .unwrap_or_default()
        .to_string()
}

/// 页头标题。
///
/// 当前列表里的这条优先（目录保留原名，文件只在名称以条目扩展名结尾时去掉）。
/// 列表里没有时，正在播放的播放集里有这条就用它的文件名和扩展名，预览临时插进去的条目不算。
/// 播放集是空的再用打开着的播放集页。都没有时才按路径最后一段去掉扩展名。
fn preview_title(model: &ShellViewModel, path: &str) -> String {
    listed_title(model, path).unwrap_or_else(|| {
        let name = file_name(path);
        display_title(&name, &extension_of(&name))
    })
}

/// 按当前列表、正在播放的播放集、打开着的播放集页的顺序找这条的标题。
fn listed_title(model: &ShellViewModel, path: &str) -> Option<String> {
    if path.is_empty() {
        return None;
    }
    let ctx = FileContext::from_model(model);
    if let Some(row) = model
        .files
        .listed_rows(&ctx)
        .into_iter()
        .find(|row| row.path == path)
    {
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
