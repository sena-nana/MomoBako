//! 文件卡片头部的工具条：排序、展示方式、新建、导入，以及最近使用和回收站自己的动作。
//!
//! 排序、新建和导入都是 NanaUI 的 `ActionMenu`，挂在触发器下方、右边对齐，键盘和焦点由框架负责。
//! 导入菜单的开合记在 ViewModel 里（提交了导入就收起，Eagle 的复制和剪切在里面展开），另外两个
//! 选一项就收起，开合不进 ViewModel。选中条目以后的动作在列表底部的状态条（`status_bar.rs`）。
//!
//! 常驻：只建一次。各按钮能不能点按字段绑定；只在某种面板出现的工具用 `.visible`（不占布局）。

use nana_ui::icons_tabler::{
    CHECK, CORNER_DOWN_RIGHT, FILE_PLUS, FOLDER_OPEN, FOLDER_PLUS, LAYOUT_COLLAGE,
    LAYOUT_DASHBOARD, LAYOUT_GRID, LAYOUT_SIDEBAR_RIGHT, LIST, PLUS, ROTATE, SORT_ASCENDING,
    SORT_DESCENDING, TRASH,
};
use nana_ui::runtime::view::{
    AnyView, El, FieldWrite, IntoView, Signal, each, fields, signal, untrack, widget,
};
use nana_ui::runtime::{
    ActionMenu, ActionMenuItem, Activate, AlignSpec, Divider, IconButton, IconGlyph, JustifySpec,
    LengthSpec, NodeStyle, PopoverAlignment, PopoverToggled, SemanticColorRole, Stack, ToolGroup,
    ToolGroupMode, Toolbar,
};

use super::super::files::{
    DisplayMode, FileContext, FileDialog, FileSort, FilesMessage, SortField,
};
use super::super::library_fields::library_fields;
use super::super::library_views::ViewBody;
use super::super::sidebar::SidebarMessage;
use super::super::workspace::{LibraryCategory, WorkspacePanel};
use super::super::{ShellMessage, ShellViewModel};
use super::style::{self, ButtonLook};
use super::{estimated_list_width, file_message};
use crate::theme_map::tiers;
use nana_ui_core::{ControlSize, Icon, SpacingStep, TextWeight};

/// 列表宽到多少，菜单触发器才写字。
const LABELLED_WIDTH: f32 = 500.0;

/// 工具条上按面板出现的工具和它们能不能点。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Tools {
    /// 最近使用分类里的「清空记录」。`None` 表示这一页不显示。
    clear_recent: Option<ClearRecent>,
    /// 目录视图的「新建」和「导入」。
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
    can_create: bool,
    can_import: bool,
    import_open: bool,
    eagle_open: bool,
}

impl Tools {
    fn create(&self) -> CreateTools {
        self.create.unwrap_or_default()
    }

    /// 导入菜单开着：展开了而且能导入。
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
    /// 封面视图和时间线只有卡片和列表两种展示方式。
    two_modes: Signal<bool>,
    detail: Signal<bool>,
    /// 列表窄：菜单触发器只留图标，展示方式收进排序菜单，工具条和面包屑仍排成一行。
    compact: Signal<bool>,
}

impl ToolbarSignals {
    /// 在常驻作用域里建信号，初值是这一刻的投影。
    pub(super) fn new(model: &ShellViewModel, ctx: &FileContext) -> Self {
        Self {
            tools: signal(tools(model, ctx)),
            sort: signal(sort(model)),
            sort_fields: signal(sort_fields(model, ctx)),
            mode: signal(mode(model)),
            two_modes: signal(two_modes(model)),
            detail: signal(!model.files.detail_hidden),
            compact: signal(compact(model)),
        }
    }

    /// 写入投影，只写变了的。
    pub(super) fn write(&self, model: &ShellViewModel, ctx: &FileContext) {
        self.tools.try_set_if_changed(tools(model, ctx));
        self.sort.try_set_if_changed(sort(model));
        self.sort_fields.try_set_if_changed(sort_fields(model, ctx));
        self.mode.try_set_if_changed(mode(model));
        self.two_modes.try_set_if_changed(two_modes(model));
        self.detail.try_set_if_changed(!model.files.detail_hidden);
        self.compact.try_set_if_changed(compact(model));
    }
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
    let mode = model.files.display_mode;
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

/// 列表窄到写着字的工具条和面包屑排不进一行。
fn compact(model: &ShellViewModel) -> bool {
    model
        .files
        .list_width
        .unwrap_or_else(|| estimated_list_width(model))
        < LABELLED_WIDTH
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
        can_create: files.can_create(ctx),
        can_import: files.can_import(ctx),
        import_open: files.import_open,
        eagle_open: files.eagle_open,
    });
    let trash = ctx.trash.then(|| files.can_empty_trash(ctx));
    let sort = match model.library_views.sorting() {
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

/// 工具条：右对齐，窄到一行放不下时自己换行。只在某种面板出现的工具藏着时不占位。
pub(super) fn toolbar(signals: ToolbarSignals) -> AnyView {
    let tools = signals.tools;
    let shown = move |pick: fn(&Tools) -> bool| move || tools.with(pick);
    // 有访问记录才能点；请求在途时改成「清空中...」并禁用，图标仍是垃圾桶。
    let clear_label = move || {
        if tools.with(|tools| tools.clear_recent.is_some_and(|item| item.clearing)) {
            "清空中...".to_string()
        } else {
            "清空记录".to_string()
        }
    };
    let clear = widget(style::styled_button(
        clear_label(),
        Some(TRASH),
        ButtonLook::TOOLBAR,
    ))
    .visible(shown(|tools| tools.clear_recent.is_some()))
    .prop::<bool, fields::button::disabled>(move || {
        tools.with(|tools| !tools.clear_recent.is_some_and(|item| item.enabled))
    })
    .prop::<String, fields::button::label>(clear_label)
    .key("file-clear-recent")
    .on_cx(|_, _: &Activate, cx| {
        cx.dispatch_program_all(ShellMessage::Sidebar(SidebarMessage::ClearRecent))
    });
    let trash_look = ButtonLook {
        foreground: SemanticColorRole::Danger,
        ..ButtonLook::TOOLBAR
    };
    let items = (
        sort_menu(signals),
        display_modes(signals),
        detail_toggle(signals.detail),
        clear,
        create_menu(tools, signals.compact),
        import_anchor(tools, signals.compact),
        tool_button(
            "还原所有项目",
            ROTATE,
            "file-restore-all",
            ButtonLook::TOOLBAR,
            tools,
            |tools| tools.trash,
            FilesMessage::RestoreAll,
        ),
        tool_button(
            "清空回收站",
            TRASH,
            "file-empty-trash",
            trash_look,
            tools,
            |tools| tools.trash,
            FilesMessage::EmptyTrash,
        ),
    );
    // NanaUI 的工具栏：读屏把这一排念成一组。父级卡片已经有底，不画工具栏自己的表面，
    // 排法照原来的折行行。行里有菜单，方向键留给它们，不做方向键焦点组。
    let row = style::row(SpacingStep::Sm)
        .wrap(true)
        .justify(JustifySpec::End)
        .align(AlignSpec::Center)
        .grow(0.0)
        .shrink(1.0)
        .min_width(LengthSpec::Px(0.0))
        .with_layout(|layout| tiers::row_gap(layout, SpacingStep::Sm));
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

/// 只在某种面板出现的工具按钮：`state` 为 `None` 时藏着，否则是能不能点。
fn tool_button(
    label: &'static str,
    icon: nana_ui_core::Icon,
    key: &'static str,
    look: ButtonLook,
    tools: Signal<Tools>,
    state: fn(&Tools) -> Option<bool>,
    message: FilesMessage,
) -> AnyView {
    widget(style::styled_button(label, Some(icon), look))
        .visible(move || tools.with(|tools| state(tools).is_some()))
        .prop::<bool, fields::button::disabled>(move || {
            tools.with(|tools| !state(tools).unwrap_or(false))
        })
        .key(key)
        .on_cx(move |_, _: &Activate, cx| cx.dispatch_program_all(file_message(message.clone())))
        .into_any()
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
        .children((
            fields,
            widget(Divider::horizontal()),
            directions,
            mode_items(signals),
        ))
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

/// 菜单项打勾：读屏报成勾选，前面画勾；没勾的留着空位，文字对齐。
struct ItemChecked;

impl FieldWrite<ActionMenuItem, bool> for ItemChecked {
    const FIELD: &'static str = "ActionMenuItem.mark+leading";

    fn write(target: &mut ActionMenuItem, checked: bool) {
        target.mark = ActionMenuItem::new("").check(checked).mark;
        target.leading = checked.then_some(CHECK);
    }

    fn differs(target: &ActionMenuItem, checked: &bool) -> bool {
        target.leading.is_some() != *checked
            || target.mark != ActionMenuItem::new("").check(*checked).mark
    }
}

/// 展示方式和各自的图标。
const MODES: [(DisplayMode, Icon); 4] = [
    (DisplayMode::Adaptive, LAYOUT_COLLAGE),
    (DisplayMode::Masonry, LAYOUT_DASHBOARD),
    (DisplayMode::Grid, LAYOUT_GRID),
    (DisplayMode::List, LIST),
];

/// 列表窄而且有排序菜单时，展示方式收进那个菜单。
fn modes_in_menu(signals: ToolbarSignals) -> impl Fn() -> bool + Send + Copy + 'static {
    move || signals.compact.get() && signals.tools.with(|tools| tools.sort.is_some())
}

/// 收进排序菜单里的展示方式，现在用的打勾。
fn mode_items(signals: ToolbarSignals) -> Vec<AnyView> {
    let folded = modes_in_menu(signals);
    let mode = signals.mode;
    let divider = widget(Divider::horizontal()).visible(folded).into_any();
    let items = MODES.into_iter().map(|(item, _)| {
        widget(ActionMenuItem::new(item.label()))
            .prop::<bool, ItemChecked>(move || mode.with(|mode| *mode == item))
            .visible(move || folded() && offered(signals.two_modes, item))
            .key(format!("file-sort-display-{}", item.storage_value()))
            .on_cx(move |_, _: &Activate, cx| {
                cx.dispatch_program_all(file_message(FilesMessage::SetDisplayMode(item)))
            })
            .into_any()
    });
    std::iter::once(divider).chain(items).collect()
}

/// 展示方式：一组四枚图标，现在用的那一枚按下。
fn display_modes(signals: ToolbarSignals) -> AnyView {
    let mode = signals.mode;
    let folded = modes_in_menu(signals);
    let buttons = MODES
        .into_iter()
        .map(|(item, icon)| {
            widget(
                IconButton::new(icon, item.label())
                    .size(ControlSize::Small)
                    .with_tooltip(item.label()),
            )
            .prop::<bool, ModeSelected>(move || mode.with(|mode| *mode == item))
            .visible(move || offered(signals.two_modes, item))
            .key(format!("file-display-{}", item.storage_value()))
            .on_cx(move |_, _: &Activate, cx| {
                cx.dispatch_program_all(file_message(FilesMessage::SetDisplayMode(item)))
            })
            .into_any()
        })
        .collect::<Vec<_>>();
    widget(
        ToolGroup::new()
            .label("展示方式")
            .mode(ToolGroupMode::Exclusive),
    )
    .visible(move || !folded())
    .children(buttons)
    .key("file-display-mode")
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

/// 「新建」菜单：文件和文件夹，都在当前目录里建，名字在对话框里写。
fn create_menu(tools: Signal<Tools>, compact: Signal<bool>) -> AnyView {
    let mut menu = ActionMenu::new()
        .trigger("新建")
        .bare_trigger(true)
        .width(160.0)
        .trigger_style(trigger_style());
    menu.popover.alignment = PopoverAlignment::End;
    let menu = widget(menu)
        .prop::<bool, MenuDisabled>(move || tools.with(|tools| !tools.create().can_create))
        .trigger(trigger_content(
            "file-create-trigger",
            compact,
            || PLUS,
            || "新建".to_string(),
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
        ))
        .key("file-create");
    widget(Stack::row(0.0).grow(0.0).shrink(0.0))
        .visible(move || tools.with(|tools| tools.create.is_some()))
        .children((menu,))
        .key("file-create-anchor")
        .into_any()
}

/// 「导入」和它的菜单：NanaUI `ActionMenu`。菜单挂在触发器下方、右边对齐，开合、点外面和 Escape 收起、
/// 方向键在条目间走、关上后焦点回到触发器都由框架负责；框架开合时发 [`PopoverToggled`]，这里换成
/// `ImportMenuToggled` 写回 ViewModel，ViewModel 关掉菜单（提交了导入、变更开始）时再经 `open` 写回菜单。
/// 「从 Eagle 导入」点了不收起菜单，只展开下面的复制导入和剪切导入。
fn import_anchor(tools: Signal<Tools>, compact: Signal<bool>) -> AnyView {
    let mut menu = ActionMenu::new()
        .trigger("导入")
        .bare_trigger(true)
        .width(184.0)
        .trigger_style(trigger_style());
    menu.popover.alignment = PopoverAlignment::End;
    let menu = widget(menu)
        .prop::<bool, fields::action_menu::open>(move || tools.with(Tools::menu_open))
        .prop::<bool, MenuDisabled>(move || tools.with(|tools| !tools.create().can_import))
        .trigger(trigger_content(
            "file-import-trigger",
            compact,
            || FOLDER_OPEN,
            || "导入".to_string(),
        ))
        .children((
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
        .key("file-import")
        .on_cx(|_, toggled: &PopoverToggled, cx| {
            cx.dispatch_program_all(file_message(FilesMessage::ImportMenuToggled(toggled.open)))
        });
    widget(Stack::row(0.0).grow(0.0).shrink(0.0))
        .visible(move || tools.with(|tools| tools.create.is_some()))
        .children((menu,))
        .key("file-import-anchor")
        .into_any()
}

/// 菜单触发器上画的内容：图标加文字，和工具条上别的按钮同一个样子。列表窄时不画文字，读屏名不变。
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
