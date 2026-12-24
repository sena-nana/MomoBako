//! 文件卡片底部的状态条：左边写条目数或选中数，右边是选中条目能做的事。
//!
//! 常驻、高度固定：选中和取消选择时列表不会上下跳，双击的第二下不会落空。动作和右键菜单里的同名项
//! 走同一条消息、同一套条件；右键菜单还留着打开、定位、缩略图和插件动作这些不常用的。
//! 回收站里的彻底删除要点两次，第一次只把字换成确认。

use nana_ui::icons_tabler::{EYE, FILES, PENCIL, ROTATE, TRASH, X};
use nana_ui::runtime::view::{AnyView, FieldWrite, IntoView, Signal, fields, signal, widget};
use nana_ui::runtime::{
    Activate, AlignSpec, IconButton, JustifySpec, LengthSpec, SemanticColorRole,
};
use nana_ui_core::{ControlSize, Icon, SpacingStep, TextWeight};

use super::super::files::{FileContext, FileDialog, FilesMessage};
use super::super::library_views::{ViewBody, words};
use super::super::workspace::WorkspacePanel;
use super::super::{ShellMessage, ShellViewModel};
use super::estimated_list_width;
use super::file_message;
use super::style::{self, ButtonLook};
use crate::theme_map::tiers::{self, Edge};

/// 列表内容宽到这么多，五个带字的动作和选中数才排得进一行。
const LABELLED_WIDTH: f32 = 500.0;

/// 状态条的投影。动作为 `None` 时不占位，否则是能不能点。
#[derive(Clone, Debug, Default, PartialEq)]
struct StatusView {
    text: String,
    /// 选中的那个文件的路径，只选了一个文件时才有。
    preview: Option<String>,
    rename: Option<bool>,
    copy: Option<bool>,
    restore: Option<bool>,
    delete: Option<bool>,
    /// 删除按钮上的字。
    delete_label: &'static str,
    clear: bool,
    /// 库类型视图没读完整，可以再读一次。
    retry: bool,
    /// 列窄，放不下带字的按钮，只画图标。
    compact: bool,
}

impl StatusView {
    fn project(model: &ShellViewModel) -> Self {
        let ctx = FileContext::from_model(model);
        let files = &model.files;
        let smart = model.workspace.panel == WorkspacePanel::SmartFolder;
        let settled = if smart {
            !model.sidebar.smart_loading
        } else {
            !files.loading && files.error.is_empty()
        };
        if !settled {
            return Self::default();
        }
        let rows = files.listed_rows(&ctx);
        let selected = files.selected_paths();
        if selected.is_empty() {
            let total = files.total_entries.max(rows.len());
            let text = if let Some(text) = library_text(model) {
                text
            } else if !ctx.is_virtual() && total > rows.len() {
                format!("已显示 {} / {total} 项", rows.len())
            } else {
                format!("共 {} 项", rows.len())
            };
            return Self {
                text,
                retry: model.library_views.partial_error().is_some(),
                ..Self::default()
            };
        }
        let single = match selected {
            [path] => rows
                .iter()
                .find(|row| &row.path == path && row.kind == "file"),
            _ => None,
        };
        let editable = !ctx.trash && !ctx.smart_folder;
        Self {
            text: format!("已选 {} 项", selected.len()),
            preview: single.filter(|_| !ctx.trash).map(|row| row.path.clone()),
            rename: editable.then(|| files.can_rename(&ctx)),
            copy: (editable && !ctx.category_virtual).then(|| files.can_transfer(&ctx)),
            restore: ctx.trash.then(|| files.can_restore(&ctx)),
            delete: (!ctx.smart_folder).then(|| files.can_delete(&ctx)),
            delete_label: match (ctx.trash, files.delete_armed()) {
                (false, _) => "删除",
                (true, false) => "彻底删除",
                (true, true) => "确认彻底删除？",
            },
            clear: true,
            retry: false,
            compact: files
                .list_width
                .unwrap_or_else(|| estimated_list_width(model))
                < LABELLED_WIDTH,
        }
    }
}

/// 库类型视图的一句话：封面视图和时间线写总数和缺字段的数目，文件列表写文件数。不在视图里时为 `None`。
fn library_text(model: &ShellViewModel) -> Option<String> {
    let views = &model.library_views;
    let (body, view) = (views.body()?, views.view()?);
    let kind = views.kind_id();
    if views.partial_error().is_some() {
        let shown = model.files.category_rows.len();
        let unread = shown < views.rows_total() && !matches!(body, ViewBody::Groups(_));
        return Some(if unread {
            let total = words::files(kind, views.rows_total());
            format!("只读出 {shown} / {total}")
        } else {
            "没能更新，显示的是上次的内容".into()
        });
    }
    Some(match body {
        ViewBody::Loading | ViewBody::Failed(_) => String::new(),
        ViewBody::Groups(groups) => words::footer(view, kind, Some(groups.len()), views.counts()),
        ViewBody::Timeline => words::footer(view, kind, None, views.counts()),
        ViewBody::Files => words::files(kind, views.rows_total()),
    })
}

/// 状态条的常驻信号。
#[derive(Clone, Copy)]
pub(super) struct StatusSignals(Signal<StatusView>);

impl StatusSignals {
    /// 在常驻作用域里建信号，初值是这一刻的投影。
    pub(super) fn new(model: &ShellViewModel) -> Self {
        Self(signal(StatusView::project(model)))
    }

    /// 写入投影，只写变了的。
    pub(super) fn write(&self, model: &ShellViewModel) {
        self.0.try_set_if_changed(StatusView::project(model));
    }
}

/// 状态条：上边一条发丝线，左右和页头对齐。
pub(super) fn status_bar(signals: StatusSignals) -> AnyView {
    let view = signals.0;
    let count = widget(
        style::text(
            view.with_untracked(|view| view.text.clone()),
            12.0,
            TextWeight::Regular,
            SemanticColorRole::Muted,
            18.6,
        )
        .nowrap(true),
    )
    .prop::<String, fields::text::value>(move || view.with(|view| view.text.clone()))
    .key("file-status-count");
    let actions = widget(
        style::row(SpacingStep::Xs)
            .align(AlignSpec::Center)
            .justify(JustifySpec::End)
            // 没有选中时也留出按钮的高，选中以后列表高度不跳。
            .with_layout(|layout| tiers::min_height(layout, ButtonLook::QUIET.height)),
    )
    .children((
        action(
            view,
            |_| "重试",
            ROTATE,
            "library-view-retry",
            |view| view.retry.then_some(true),
            |_| Some(FilesMessage::RetryLibraryView),
        ),
        action(
            view,
            |_| "预览",
            EYE,
            "file-selection-preview",
            |view| view.preview.as_ref().map(|_| true),
            |view| view.preview.clone().map(FilesMessage::OpenRow),
        ),
        action(
            view,
            |_| "还原",
            ROTATE,
            "file-selection-restore",
            |view| view.restore,
            |_| Some(FilesMessage::RestoreSelected),
        ),
        action(
            view,
            |_| "重命名",
            PENCIL,
            "file-selection-rename",
            |view| view.rename,
            |_| Some(FilesMessage::OpenDialog(FileDialog::Rename)),
        ),
        action(
            view,
            |_| "复制到…",
            FILES,
            "file-selection-copy",
            |view| view.copy,
            |_| Some(FilesMessage::OpenDialog(FileDialog::Copy)),
        ),
        delete_action(view),
        action(
            view,
            |_| "取消选择",
            X,
            "file-selection-clear",
            |view| view.clear.then_some(true),
            |_| Some(FilesMessage::ClearSelection),
        ),
    ))
    .key("file-selection-actions");
    let bar = style::row(SpacingStep::Lg)
        .align(AlignSpec::Center)
        .justify(JustifySpec::SpaceBetween)
        .grow(0.0)
        .shrink(0.0)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0))
        .with_layout(|layout| {
            tiers::padding(layout, &Edge::X, SpacingStep::PageTight);
            tiers::padding(layout, &[Edge::Bottom], SpacingStep::Sm);
            tiers::min_height(layout, style::TOOLBAR_HEIGHT);
        });
    widget(style::top_rule(bar, SpacingStep::Sm))
        .children((count, actions))
        .key("file-status-bar")
        .into_any()
}

/// 一个动作的带字和只有图标的两种按钮，按列宽只显示一种；`state` 为 `None` 时都不占位。
fn action(
    view: Signal<StatusView>,
    label: fn(&StatusView) -> &'static str,
    icon: Icon,
    key: &'static str,
    state: fn(&StatusView) -> Option<bool>,
    message: fn(&StatusView) -> Option<FilesMessage>,
) -> AnyView {
    pair(
        view,
        Look {
            icon,
            key,
            foreground: ButtonLook::QUIET.foreground,
            label,
        },
        state,
        message,
    )
}

/// 删除：危险色，回收站里第一次点只把字换成确认。
fn delete_action(view: Signal<StatusView>) -> AnyView {
    pair(
        view,
        Look {
            icon: TRASH,
            key: "file-selection-delete",
            foreground: SemanticColorRole::Danger,
            label: |view| view.delete_label,
        },
        |view| view.delete,
        |_| Some(FilesMessage::RequestDelete),
    )
}

/// 一个动作画成什么样。
struct Look {
    icon: Icon,
    key: &'static str,
    foreground: SemanticColorRole,
    label: fn(&StatusView) -> &'static str,
}

fn pair(
    view: Signal<StatusView>,
    look: Look,
    state: fn(&StatusView) -> Option<bool>,
    message: fn(&StatusView) -> Option<FilesMessage>,
) -> AnyView {
    let shown = move |compact: bool| {
        move || view.with(|view| view.compact == compact && state(view).is_some())
    };
    let disabled = move || view.with(state) != Some(true);
    let text = move |label: fn(&StatusView) -> &'static str| {
        move || view.with(|view| label(view).to_string())
    };
    let send = move |cx: &mut dyn FnMut(ShellMessage)| {
        if let Some(message) = view.with_untracked(message) {
            cx(file_message(message));
        }
    };
    let button = ButtonLook {
        foreground: look.foreground,
        ..ButtonLook::QUIET
    };
    let labelled = widget(style::styled_button("", Some(look.icon), button))
        .prop::<String, fields::button::label>(text(look.label))
        .prop::<bool, fields::button::disabled>(disabled)
        .visible(shown(false))
        .key(look.key)
        .on_cx(move |_, _: &Activate, cx| send(&mut |message| cx.dispatch_program_all(message)));
    let mut icon = IconButton::new(look.icon, "")
        .size(ControlSize::Small)
        .colors_from_style();
    icon.style.set_foreground(Some(look.foreground));
    // 悬停底和停用色同带字的那枚。
    icon.style.interaction = style::styled_button("", None, button).style.interaction;
    let icon = widget(icon)
        .prop::<String, NamedIcon>(text(look.label))
        .prop::<bool, fields::icon_button::disabled>(disabled)
        .visible(shown(true))
        .key(format!("{}-icon", look.key))
        .on_cx(move |_, _: &Activate, cx| send(&mut |message| cx.dispatch_program_all(message)));
    widget(style::row(SpacingStep::Xs))
        .visible(move || view.with(|view| state(view).is_some()))
        .children((labelled, icon))
        .key(format!("{}-slot", look.key))
        .into_any()
}

/// 图标按钮的无障碍名和悬停提示，两处写同一句。
pub(super) struct NamedIcon;

impl FieldWrite<IconButton, String> for NamedIcon {
    const FIELD: &'static str = "IconButton.label";

    fn write(target: &mut IconButton, label: String) {
        let named = IconButton::new(target.icon, label.clone()).with_tooltip(label);
        target.label = named.label;
        target.tooltip = named.tooltip;
    }

    fn differs(target: &IconButton, label: &String) -> bool {
        *target.label != **label
    }
}
