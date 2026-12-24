//! 标题栏右边的文件工具条：排序、布局、缩略图大小、详情、添加，以及最近使用和回收站自己的动作。
//!
//! 排序、布局和添加都是 NanaUI 的 `ActionMenu`，挂在触发器下方、右边对齐，键盘和焦点由框架负责。
//! 「添加」菜单的开合记在 ViewModel 里（提交了导入就收起，Eagle 的复制和剪切在里面展开），另外几个
//! 选一项就收起，开合不进 ViewModel。选中条目以后的动作在列表底部的状态条（`status_bar.rs`）。
//!
//! 常驻：只建一次。各按钮能不能点按字段绑定；只在某种面板出现的工具用 `.visible`（不占布局）。

use nana_ui::icons_tabler::{
    CORNER_DOWN_RIGHT, FILE_PLUS, FOLDER_OPEN, FOLDER_PLUS, LAYOUT_BOARD, LAYOUT_COLLAGE,
    LAYOUT_DASHBOARD, LAYOUT_GRID, LAYOUT_ROWS, LAYOUT_SIDEBAR_RIGHT, LIST, PLUS, ROTATE,
    SORT_ASCENDING, SORT_DESCENDING, TRASH,
};
use nana_ui::runtime::view::{
    AnyView, El, FieldWrite, IntoView, Signal, computed, each, fields, signal, untrack, widget,
};
use nana_ui::runtime::{
    ActionMenu, ActionMenuItem, Activate, AlignSpec, Divider, IconButton, IconGlyph, JustifySpec,
    LengthSpec, NodeStyle, PopoverAlignment, PopoverToggled, RangeField, RangeInput,
    SemanticColorRole, Stack, Toolbar,
};

use super::super::files::{
    DisplayMode, FileContext, FileDialog, FileSort, FilesMessage, SortField, ThumbnailScale,
};
use super::super::kind_view::{ViewItem, ViewMenu};
use super::super::library_fields::library_fields;
use super::super::library_views::ViewBody;
use super::super::sidebar::SidebarMessage;
use super::super::title_bar;
use super::super::workspace::{LibraryCategory, WorkspacePanel};
use super::super::{ShellMessage, ShellViewModel};
use super::file_message;
use super::status_bar::NamedIcon;
use super::style::{self, ButtonLook};
use crate::theme_map::tiers;
use nana_ui_core::{ControlSize, Icon, SpacingStep, TextWeight};

/// 工具条有多宽，各工具才写字。
const LABELLED_ROOM: f32 = 408.0;
/// 工具条有多宽，才放得下大小滑杆。
const SLIDER_ROOM: f32 = 250.0;

/// 工具条上按面板出现的工具和它们能不能点。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Tools {
    /// 最近使用分类里的「清空记录」。`None` 表示这一页不显示。
    clear_recent: Option<ClearRecent>,
    /// 目录视图的「添加」菜单。
    create: Option<CreateTools>,
    /// 回收站的还原所有项目和清空回收站，值是能不能点。
    trash: Option<bool>,
    /// 能不能换排序。`None` 时这一页有自己的顺序，不显示排序。
    sort: Option<bool>,
}

/// 最近使用的清空按钮。处理中写成「清空中...」并且不能再点。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ClearRecent {
    /// 有记录、有仓库、没锁、也没在清空时才能点。
    enabled: bool,
    /// 请求已经发出、结果还没回来。
    clearing: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct CreateTools {
    mutating: bool,
    can_import: bool,
    import_open: bool,
    eagle_open: bool,
}

impl Tools {
    fn create(&self) -> CreateTools {
        self.create.unwrap_or_default()
    }

    /// 「添加」菜单开着：展开了而且能添加。
    fn menu_open(&self) -> bool {
        self.create
            .is_some_and(|create| create.import_open && create.can_import)
    }
}

/// 工具条的常驻信号。
#[derive(Clone, Copy)]
pub(super) struct ToolbarSignals {
    tools: Signal<Tools>,
    sort: Signal<FileSort>,
    sort_fields: Signal<Vec<SortField>>,
    mode: Signal<DisplayMode>,
    /// 只看一种类型时它的视图。
    views: Signal<ViewMenu>,
    scale: Signal<f64>,
    /// 封面视图和时间线只有卡片和列表两种展示方式。
    two_modes: Signal<bool>,
    detail: Signal<bool>,
    /// 标题栏右边放不下字：各工具只留图标。
    compact: Signal<bool>,
    /// 连大小滑杆也放不下。
    narrow: Signal<bool>,
}

impl ToolbarSignals {
    /// 在常驻作用域里建信号，初值是这一刻的投影。
    pub(super) fn new(model: &ShellViewModel, ctx: &FileContext) -> Self {
        Self {
            tools: signal(tools(model, ctx)),
            sort: signal(sort(model)),
            sort_fields: signal(sort_fields(model, ctx)),
            views: signal(ViewMenu::of(model)),
            scale: signal(scale(model)),
            mode: signal(mode(model)),
            two_modes: signal(two_modes(model)),
            detail: signal(!model.files.detail_hidden),
            compact: signal(room(model) < LABELLED_ROOM),
            narrow: signal(room(model) < SLIDER_ROOM),
        }
    }

    /// 写入投影，只写变了的。
    pub(super) fn write(&self, model: &ShellViewModel, ctx: &FileContext) {
        self.tools.try_set_if_changed(tools(model, ctx));
        self.sort.try_set_if_changed(sort(model));
        self.sort_fields.try_set_if_changed(sort_fields(model, ctx));
        self.views.try_set_if_changed(ViewMenu::of(model));
        self.scale.try_set_if_changed(scale(model));
        self.mode.try_set_if_changed(mode(model));
        self.two_modes.try_set_if_changed(two_modes(model));
        self.detail.try_set_if_changed(!model.files.detail_hidden);
        self.compact.try_set_if_changed(room(model) < LABELLED_ROOM);
        self.narrow.try_set_if_changed(room(model) < SLIDER_ROOM);
    }
}

fn scale(model: &ShellViewModel) -> f64 {
    f64::from(model.files.thumbnail_scale.get())
}

/// 标题栏里搜索组和窗口按钮之间留给工具条的宽度。搜索组在窗口正中。
fn room(model: &ShellViewModel) -> f32 {
    (model.viewport_width - title_bar::CENTER_WIDTH) / 2.0 - title_bar::CONTROLS_WIDTH
}

/// 现在的排序：库类型视图有自己的一份。
fn sort(model: &ShellViewModel) -> FileSort {
    model
        .library_views
        .sorting()
        .map_or_else(|| model.files.sort.clone(), |(sort, _)| sort)
}

fn two_modes(model: &ShellViewModel) -> bool {
    matches!(
        model.library_views.body(),
        Some(ViewBody::Groups(_) | ViewBody::Timeline)
    )
}

fn mode(model: &ShellViewModel) -> DisplayMode {
    let mode = model.files.layout();
    if two_modes(model) && !mode.is_list() {
        DisplayMode::Grid
    } else {
        mode
    }
}

/// 这种展示方式现在能不能选。
fn offered(two_modes: Signal<bool>, mode: DisplayMode) -> bool {
    matches!(mode, DisplayMode::Grid | DisplayMode::List) || !two_modes.get()
}

/// 排序菜单列哪些字段：每个目录都有的几个，再加这个目录认出的资源库类型声明的。
/// 现在按着的字段一直在里面，换到没有这个字段的目录也看得见、换得掉。
fn sort_fields(model: &ShellViewModel, ctx: &FileContext) -> Vec<SortField> {
    if let Some((_, fields)) = model.library_views.sorting() {
        return fields;
    }
    let library = library_fields(&model.admin.plugins, model.files.listed_rows(ctx));
    let mut fields = SortField::ALL.to_vec();
    fields.extend(library.sorts.into_iter().map(SortField::Metadata));
    if !fields.contains(&model.files.sort.field) {
        fields.push(model.files.sort.field.clone());
    }
    fields
}

fn tools(model: &ShellViewModel, ctx: &FileContext) -> Tools {
    let files = &model.files;
    let recent = model.workspace.panel == WorkspacePanel::Files
        && model.workspace.library_category == LibraryCategory::Recent;
    let clear_recent = recent.then(|| {
        let clearing = model.sidebar.clearing_recent;
        ClearRecent {
            enabled: model.sidebar.counts.recent > 0
                && model.workspace.active_repo_id.is_some()
                && !model.navigation_locked()
                && !clearing,
            clearing,
        }
    });
    let create = (!ctx.trash && !ctx.is_virtual()).then(|| CreateTools {
        mutating: files.mutating,
        can_import: files.can_import(ctx),
        import_open: files.import_open,
        eagle_open: files.eagle_open,
    });
    let trash = ctx.trash.then(|| files.can_empty_trash(ctx));
    // 段落布局按收集的那一天排，没有排序可换。
    let sort = match model.library_views.sorting() {
        _ if mode(model) == DisplayMode::Timeline => None,
        Some((_, fields)) => (!fields.is_empty()).then_some(true),
        None => (ctx.sortable && !ctx.is_virtual()).then(|| files.can_sort(ctx)),
    };
    Tools {
        clear_recent,
        create,
        trash,
        sort,
    }
}

/// 工具条：右对齐，只占一行。只在某种面板出现的工具藏着时不占位。
pub(super) fn toolbar(signals: ToolbarSignals) -> AnyView {
    let tools = signals.tools;
    let trash_look = ButtonLook {
        foreground: SemanticColorRole::Danger,
        ..ButtonLook::TOOLBAR
    };
    let items = (
        sort_menu(signals),
        layout_menu(signals),
        scale_slider(signals),
        clear_button(tools, signals.compact),
        tool_button(
            "还原所有项目",
            ROTATE,
            "file-restore-all",
            ButtonLook::TOOLBAR,
            tools,
            |tools| tools.trash,
            FilesMessage::RestoreAll,
            signals.compact,
        ),
        tool_button(
            "清空回收站",
            TRASH,
            "file-empty-trash",
            trash_look,
            tools,
            |tools| tools.trash,
            FilesMessage::EmptyTrash,
            signals.compact,
        ),
        detail_toggle(signals.detail),
        add_menu(tools, signals.compact),
    );
    // NanaUI 的工具栏：读屏把这一排念成一组。不画工具栏自己的表面，
    // 行里有菜单，方向键留给它们，不做方向键焦点组。
    let row = style::row(SpacingStep::Sm)
        .justify(JustifySpec::End)
        .align(AlignSpec::Center)
        .grow(0.0)
        .shrink(0.0);
    widget(
        Toolbar::new()
            .chrome(false)
            .label("文件工具")
            .style(row.node_style()),
    )
    .children(items)
    .key("file-toolbar")
    .into_any()
}

/// 「清空记录」：有访问记录才能点；请求在途时写成「清空中...」并禁用。
fn clear_button(tools: Signal<Tools>, compact: Signal<bool>) -> AnyView {
    let clearing = move || tools.with(|tools| tools.clear_recent.is_some_and(|item| item.clearing));
    action(
        move || {
            if clearing() {
                "清空中..."
            } else {
                "清空记录"
            }
        },
        TRASH,
        "file-clear-recent",
        ButtonLook::TOOLBAR,
        compact,
        move || tools.with(|tools| tools.clear_recent.map(|item| item.enabled)),
        || ShellMessage::Sidebar(SidebarMessage::ClearRecent),
    )
}

/// 只在某种面板出现的工具按钮：`state` 为 `None` 时藏着，否则是能不能点。
#[allow(clippy::too_many_arguments)]
fn tool_button(
    label: &'static str,
    icon: Icon,
    key: &'static str,
    look: ButtonLook,
    tools: Signal<Tools>,
    state: fn(&Tools) -> Option<bool>,
    message: FilesMessage,
    compact: Signal<bool>,
) -> AnyView {
    action(
        move || label,
        icon,
        key,
        look,
        compact,
        move || tools.with(state),
        move || file_message(message.clone()),
    )
}

/// 写着字的按钮，放不下时换成只有图标、带悬停提示的按钮。
fn action(
    label: impl Fn() -> &'static str + Send + Copy + 'static,
    icon: Icon,
    key: &'static str,
    look: ButtonLook,
    compact: Signal<bool>,
    state: impl Fn() -> Option<bool> + Send + Copy + 'static,
    message: impl Fn() -> ShellMessage + Send + Clone + 'static,
) -> AnyView {
    let disabled = move || !state().unwrap_or(false);
    let compacted = message.clone();
    let full = widget(style::styled_button(untrack(label), Some(icon), look))
        .visible(move || state().is_some() && !compact.get())
        .prop::<bool, fields::button::disabled>(disabled)
        .prop::<String, fields::button::label>(move || label().to_string())
        .key(key)
        .on_cx(move |_, _: &Activate, cx| cx.dispatch_program_all(message()));
    let mut glyph = IconButton::new(icon, untrack(label))
        .size(ControlSize::Small)
        .with_tooltip(untrack(label));
    glyph.style.set_foreground(Some(look.foreground));
    let small = widget(glyph)
        .visible(move || state().is_some() && compact.get())
        .prop::<bool, fields::icon_button::disabled>(disabled)
        .prop::<String, NamedIcon>(move || label().to_string())
        .key(format!("{key}-icon"))
        .on_cx(move |_, _: &Activate, cx| cx.dispatch_program_all(compacted()));
    (full, small).into_any()
}

/// 排序菜单：触发器写着现在的字段，图标是方向；菜单上半是字段、下半是方向，现在用的打勾。
/// 开合由框架自己管，选一项就收起。
fn sort_menu(signals: ToolbarSignals) -> AnyView {
    let (tools, sort) = (signals.tools, signals.sort);
    let fields = each(
        signals.sort_fields,
        SortField::clone,
        move |field: SortField| {
            let (label, key) = (field.label().to_string(), sort_field_key(&field));
            sort_item(sort, label, key, move |sort| FileSort {
                field: field.clone(),
                ..sort
            })
        },
    );
    let directions = [
        ("升序", "file-sort-asc", false),
        ("降序", "file-sort-desc", true),
    ]
    .into_iter()
    .map(|(label, key, descending)| {
        sort_item(sort, label.into(), key.into(), move |sort| FileSort {
            descending,
            ..sort
        })
    })
    .collect::<Vec<_>>();
    let mut menu = ActionMenu::new()
        .trigger("排序")
        .bare_trigger(true)
        .width(160.0)
        .trigger_style(trigger_style());
    menu.popover.alignment = PopoverAlignment::End;
    let menu = widget(menu)
        .prop::<bool, MenuDisabled>(move || tools.with(|tools| tools.sort != Some(true)))
        .trigger(trigger_content(
            "file-sort-trigger",
            signals.compact,
            move || {
                if sort.with(|sort| sort.descending) {
                    SORT_DESCENDING
                } else {
                    SORT_ASCENDING
                }
            },
            move || sort.with(|sort| sort.field.label().to_string()),
        ))
        .children((fields, widget(Divider::horizontal()), directions))
        .key("file-sort");
    widget(Stack::row(0.0).grow(0.0).shrink(0.0))
        .visible(move || tools.with(|tools| tools.sort.is_some()))
        .children((menu,))
        .key("file-sort-anchor")
        .into_any()
}

fn sort_field_key(field: &SortField) -> String {
    match field {
        SortField::Name => "file-sort-name".into(),
        SortField::ModifiedAt => "file-sort-modified".into(),
        SortField::SizeBytes => "file-sort-size".into(),
        SortField::Extension => "file-sort-extension".into(),
        SortField::Metadata(key) => format!("file-sort-field-{}", style::key_part(key)),
    }
}

/// 排序菜单的一项：`apply` 给出点了以后的排序，和现在一样时打勾。
fn sort_item(
    sort: Signal<FileSort>,
    label: String,
    key: String,
    apply: impl Fn(FileSort) -> FileSort + Send + Clone + 'static,
) -> AnyView {
    let checked = apply.clone();
    widget(ActionMenuItem::new(label))
        .prop::<bool, ItemChecked>(move || sort.with(|sort| checked(sort.clone()) == *sort))
        .key(key)
        .on_cx(move |_, _: &Activate, cx| {
            let next = apply(sort.get_untracked());
            cx.dispatch_program_all(file_message(FilesMessage::SetSort(next)));
        })
        .into_any()
}

/// 菜单项打勾，勾和没勾时的空位由框架画。
struct ItemChecked;

impl FieldWrite<ActionMenuItem, bool> for ItemChecked {
    const FIELD: &'static str = "ActionMenuItem.mark";

    fn write(target: &mut ActionMenuItem, checked: bool) {
        target.mark = ActionMenuItem::new("").check(checked).mark;
    }

    fn differs(target: &ActionMenuItem, checked: &bool) -> bool {
        target.mark != ActionMenuItem::new("").check(*checked).mark
    }
}

/// 展示方式、各自的图标，以及 [`DisplayMode::storage_value`] 作键。同级的三种内容布局在前。
const MODES: [(DisplayMode, Icon); 6] = [
    (DisplayMode::Masonry, LAYOUT_DASHBOARD),
    (DisplayMode::Timeline, LAYOUT_ROWS),
    (DisplayMode::Modular, LAYOUT_BOARD),
    (DisplayMode::Adaptive, LAYOUT_COLLAGE),
    (DisplayMode::Grid, LAYOUT_GRID),
    (DisplayMode::List, LIST),
];

fn mode_icon(mode: DisplayMode) -> Icon {
    MODES
        .into_iter()
        .find(|(item, _)| *item == mode)
        .map_or(LAYOUT_COLLAGE, |(_, icon)| icon)
}

/// 布局菜单：触发器写着现在的布局或视图，菜单里打勾。只看一种类型时分成「通用」和这种类型两组。
fn layout_menu(signals: ToolbarSignals) -> AnyView {
    let (mode, views) = (signals.mode, signals.views);
    let grouped = move || views.with(|views| !views.items.is_empty());
    let mut menu = ActionMenu::new()
        .trigger("布局")
        .bare_trigger(true)
        .width(160.0)
        .trigger_style(trigger_style());
    menu.popover.alignment = PopoverAlignment::End;
    let items = MODES
        .into_iter()
        .map(|(item, _)| {
            widget(ActionMenuItem::new(item.label()))
                .prop::<bool, ItemChecked>(move || {
                    views.with(|views| views.current.is_none()) && mode.with(|mode| *mode == item)
                })
                .visible(move || offered(signals.two_modes, item))
                .key(format!("file-display-{}", item.storage_value()))
                .on_cx(move |_, _: &Activate, cx| {
                    cx.dispatch_program_all(file_message(FilesMessage::SetDisplayMode(item)))
                })
                .into_any()
        })
        .collect::<Vec<_>>();
    widget(menu)
        .trigger(trigger_content(
            "file-display-trigger",
            signals.compact,
            move || mode_icon(mode.get()),
            move || {
                views
                    .with(|views| views.current_label().map(str::to_string))
                    .unwrap_or_else(|| mode.with(|mode| mode.label().to_string()))
            },
        ))
        .children((
            menu_heading("file-display-general", || "通用".into(), grouped),
            items,
            widget(Divider::horizontal()).visible(grouped),
            menu_heading(
                "file-display-kind",
                move || views.with(|views| views.label.clone()),
                grouped,
            ),
            each(
                computed(move || views.with(|views| views.items.clone())),
                ViewItem::clone,
                move |item: ViewItem| view_item(views, item),
            ),
        ))
        .key("file-display-mode")
        .into_any()
}

/// 菜单里一组的标题。
fn menu_heading(
    key: &'static str,
    label: impl Fn() -> String + Send + Copy + 'static,
    shown: impl Fn() -> bool + Send + Copy + 'static,
) -> AnyView {
    widget(tiers::pad_xy(
        Stack::row(0.0),
        SpacingStep::Md,
        SpacingStep::Xs,
    ))
    .visible(shown)
    .children((
        widget(style::small_muted(untrack(label))).prop::<String, fields::text::value>(label),
    ))
    .key(key)
    .into_any()
}

/// 菜单里的一个类型视图。
fn view_item(views: Signal<ViewMenu>, item: ViewItem) -> AnyView {
    let (key, chosen) = (item.key.clone(), item.key.clone());
    widget(ActionMenuItem::new(item.label))
        .prop::<bool, ItemChecked>(move || views.with(|views| views.current.as_ref() == Some(&key)))
        .key(format!("file-view-{}", style::key_part(&item.key)))
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(file_message(FilesMessage::SetView(chosen.clone())))
        })
        .into_any()
}

/// 缩略图大小滑杆。列表模式没有大小可调，窗口窄时收起，用 Ctrl+= 和 Ctrl+-。
fn scale_slider(signals: ToolbarSignals) -> AnyView {
    let scale = signals.scale;
    let mut range = RangeField::new(
        scale.get_untracked(),
        f64::from(ThumbnailScale::MIN),
        f64::from(ThumbnailScale::MAX),
        0.05,
    )
    .label("缩略图大小")
    .show_label(false)
    .show_value(false);
    {
        let layout = std::sync::Arc::make_mut(&mut range.style.layout);
        layout.width = Some(LengthSpec::Px(84.0));
        layout.min_width = Some(LengthSpec::Px(84.0));
        layout.height = Some(LengthSpec::Px(16.0));
    }
    let slider = widget(range)
        .prop::<f64, fields::slider::value>(scale)
        .key("file-thumbnail-scale")
        .on_cx(|_, event: &RangeInput, cx| {
            let next = ThumbnailScale::new(event.value as f32);
            cx.dispatch_program_all(file_message(FilesMessage::SetThumbnailScale(next)));
        });
    widget(
        Stack::row(0.0)
            .width(LengthSpec::Px(84.0))
            .grow(0.0)
            .shrink(0.0),
    )
    .visible(move || !signals.narrow.get() && signals.mode.with(|mode| !mode.is_list()))
    .children((slider,))
    .into_any()
}

/// 图标按钮是不是按下的样子。
struct ModeSelected;

impl FieldWrite<IconButton, bool> for ModeSelected {
    const FIELD: &'static str = "IconButton.selected";

    fn write(target: &mut IconButton, selected: bool) {
        target.selected = selected;
    }

    fn differs(target: &IconButton, selected: &bool) -> bool {
        target.selected != *selected
    }
}

/// 右侧详情的开关，开着时按下。
fn detail_toggle(shown: Signal<bool>) -> AnyView {
    widget(
        IconButton::new(LAYOUT_SIDEBAR_RIGHT, "详情")
            .size(ControlSize::Small)
            .with_tooltip("显示或隐藏详情（Ctrl+I）"),
    )
    .prop::<bool, ModeSelected>(shown)
    .key("file-detail-toggle")
    .on_cx(|_, _: &Activate, cx| cx.dispatch_program_all(file_message(FilesMessage::ToggleDetail)))
    .into_any()
}

/// 「添加」和它的菜单：上半是新建，下半是导入。NanaUI `ActionMenu`，挂在触发器下方、右边对齐，开合、点外面
/// 和 Escape 收起、方向键在条目间走、关上后焦点回到触发器都由框架负责；框架开合时发 [`PopoverToggled`]，
/// 这里换成 `ImportMenuToggled` 写回 ViewModel，ViewModel 关掉菜单（提交了导入、变更开始）时再经 `open`
/// 写回菜单。「从 Eagle 导入」点了不收起菜单，只展开下面的复制导入和剪切导入。
fn add_menu(tools: Signal<Tools>, compact: Signal<bool>) -> AnyView {
    let mut menu = ActionMenu::new()
        .trigger("添加")
        .bare_trigger(true)
        .width(184.0)
        .trigger_style(trigger_style());
    menu.popover.alignment = PopoverAlignment::End;
    let menu = widget(menu)
        .prop::<bool, fields::action_menu::open>(move || tools.with(Tools::menu_open))
        .prop::<bool, MenuDisabled>(move || tools.with(|tools| !tools.create().can_import))
        .trigger(trigger_content(
            "file-add-trigger",
            compact,
            || PLUS,
            || "添加".to_string(),
        ))
        .children((
            menu_item(
                ActionMenuItem::new("新建文件").leading(FILE_PLUS),
                "file-create-file",
                tools,
                FilesMessage::OpenDialog(FileDialog::CreateFile),
            ),
            menu_item(
                ActionMenuItem::new("新建文件夹").leading(FOLDER_PLUS),
                "file-create-folder",
                tools,
                FilesMessage::CreateFolderHere,
            ),
            widget(Divider::horizontal()),
            menu_item(
                ActionMenuItem::new("从文件夹导入"),
                "file-import-folder",
                tools,
                FilesMessage::OpenDialog(FileDialog::Import),
            ),
            menu_item(
                ActionMenuItem::new("从 ZIP 导入"),
                "file-import-zip",
                tools,
                FilesMessage::OpenDialog(FileDialog::ImportArchive),
            ),
            menu_item(
                ActionMenuItem::new("从 Eagle 导入").keep_open(true),
                "file-import-eagle",
                tools,
                FilesMessage::ToggleEagleImport,
            ),
            eagle_item(tools, "复制导入", "file-import-eagle-copy", "copy"),
            eagle_item(tools, "剪切导入", "file-import-eagle-move", "move"),
        ))
        .key("file-add")
        .on_cx(|_, toggled: &PopoverToggled, cx| {
            cx.dispatch_program_all(file_message(FilesMessage::ImportMenuToggled(toggled.open)))
        });
    widget(Stack::row(0.0).grow(0.0).shrink(0.0))
        .visible(move || tools.with(|tools| tools.create.is_some()))
        .children((menu,))
        .key("file-add-anchor")
        .into_any()
}

/// 菜单触发器上画的内容：图标加文字，和工具条上别的按钮同一个样子。放不下时不画文字，读屏名不变。
fn trigger_content(
    key: &'static str,
    compact: Signal<bool>,
    icon: impl Fn() -> Icon + Send + Copy + 'static,
    label: impl Fn() -> String + Send + Copy + 'static,
) -> AnyView {
    widget(style::row(ButtonLook::TOOLBAR.gap).align(AlignSpec::Center))
        .children((
            widget(
                IconGlyph::new(untrack(icon))
                    .size(ButtonLook::TOOLBAR.icon_size)
                    .role(SemanticColorRole::Text),
            )
            .prop::<Icon, GlyphIcon>(icon),
            widget(
                style::text(
                    untrack(label),
                    14.0,
                    TextWeight::Medium,
                    SemanticColorRole::Text,
                    21.7,
                )
                .nowrap(true),
            )
            .prop::<String, fields::text::value>(label)
            .visible(move || compact.with(|compact| !compact)),
        ))
        .key(key)
        .into_any()
}

/// 触发器的尺寸和圆角照工具条按钮，悬停 `--bg-hover`。
fn trigger_style() -> NodeStyle {
    style::styled_button("", Some(FOLDER_OPEN), ButtonLook::TOOLBAR).style
}

/// 触发器的图标。
struct GlyphIcon;

impl FieldWrite<IconGlyph, Icon> for GlyphIcon {
    const FIELD: &'static str = "IconGlyph.icon";

    fn write(target: &mut IconGlyph, icon: Icon) {
        target.icon = icon;
    }

    fn differs(target: &IconGlyph, icon: &Icon) -> bool {
        target.icon != *icon
    }
}

/// 菜单能不能打开：当前视图不能导入时禁用触发器。
struct MenuDisabled;

impl FieldWrite<ActionMenu, bool> for MenuDisabled {
    const FIELD: &'static str = "ActionMenu.disabled";

    fn write(target: &mut ActionMenu, disabled: bool) {
        *target = std::mem::take(target).disabled(disabled);
    }

    fn differs(target: &ActionMenu, disabled: &bool) -> bool {
        target.disabled != *disabled
    }
}

/// 导入菜单的一项。变更进行中时禁用；点下时按当时的状态再判断一次，禁用时不发消息。
/// `item` 带着文字、图标和点了收不收起菜单。
fn menu_item(
    item: ActionMenuItem,
    key: &'static str,
    tools: Signal<Tools>,
    message: FilesMessage,
) -> El<ActionMenuItem> {
    widget(item)
        .prop::<bool, fields::action_menu_item::disabled>(move || {
            tools.with(|tools| tools.create().mutating)
        })
        .key(key)
        .on_cx(move |_, _: &Activate, cx| {
            if tools.with_untracked(|tools| !tools.create().mutating) {
                cx.dispatch_program_all(file_message(message.clone()));
            }
        })
}

/// Eagle 的复制导入或剪切导入：「从 Eagle 导入」展开时才出现，前面的拐角图标表示它们属于上一项。
fn eagle_item(
    tools: Signal<Tools>,
    label: &'static str,
    key: &'static str,
    mode: &'static str,
) -> AnyView {
    menu_item(
        ActionMenuItem::new(label).leading(CORNER_DOWN_RIGHT),
        key,
        tools,
        FilesMessage::OpenEagle(mode.into()),
    )
    .visible(move || tools.with(|tools| tools.create().eagle_open))
    .into_any()
}
