//! 页头那句话里的排序、布局，最近使用和回收站自己的动作，以及标题栏右边的「添加」。
//!
//! 都是 NanaUI 的 `ActionMenu`，键盘和焦点由框架负责。排序和布局的触发器是句子里带下划线的词
//! （`header.rs`），缩略图大小在布局菜单最下面。「添加」菜单的开合记在 ViewModel 里（提交了导入就收起，
//! Eagle 的复制和剪切在里面展开），另外两个选一项就收起，开合不进 ViewModel。
//!
//! 常驻：只建一次。各按钮能不能点按字段绑定；只在某种面板出现的动作用 `.visible`（不占布局）。

use std::sync::Arc;

use nana_ui::icons_tabler::{
    CORNER_DOWN_RIGHT, FILE_PLUS, FOLDER_PLUS, LAYOUT_BOARD, LAYOUT_COLLAGE, LAYOUT_DASHBOARD,
    LAYOUT_GRID, LAYOUT_ROWS, LIST, PLUS,
};
use nana_ui::runtime::view::{
    AnyView, El, FieldWrite, IntoView, Signal, computed, each, fields, signal, untrack, widget,
};
use nana_ui::runtime::{
    ActionMenu, ActionMenuItem, Activate, Divider, IconGlyph, LengthSpec, NodeStyle,
    PopoverAlignment, PopoverToggled, RangeField, RangeInput, SemanticColorRole, Stack,
};

use super::super::collections::{Place, order};
use super::super::commands::{Command, key_text};
use super::super::files::{
    DisplayMode, FileContext, FileDialog, FileSort, FilesMessage, SortField, ThumbnailScale,
};
use super::super::gather::{GatherMessage, gather_message};
use super::super::kind_view::{ViewItem, ViewMenu};
use super::super::library_fields::library_fields;
use super::super::library_views::ViewBody;
use super::super::sidebar::SidebarMessage;
use super::super::view_part_primary::RouteKey;
use super::super::watch::{Editing, WatchMessage, watch_message};
use super::super::workspace::{LibraryCategory, WorkspacePanel};
use super::super::{ShellMessage, ShellViewModel};
use super::file_message;
use super::style::{self, ButtonLook};
use crate::theme_map::tiers;
use nana_ui_core::{ControlSize, Icon, SpacingStep};

/// 工具条上按面板出现的工具和它们能不能点。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Tools {
    /// 最近使用分类里的「清空记录」。`None` 表示这一页不显示。
    clear_recent: Option<ClearRecent>,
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

/// 添加菜单里的几条命令。
const CREATE: [Command; 3] = [
    Command::CreateFile,
    Command::CreateFolder,
    Command::AddFiles,
];

/// 「添加」菜单能不能用、开没开着。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct CreateTools {
    mutating: bool,
    can_import: bool,
    import_open: bool,
    eagle_open: bool,
}

impl CreateTools {
    /// 「添加」菜单开着：展开了而且能添加。
    fn menu_open(&self) -> bool {
        self.import_open && self.can_import
    }
}

/// 句子里的排序、布局和这一页自己的动作。
#[derive(Clone, Copy)]
pub(super) struct ArrangeSignals {
    tools: Signal<Tools>,
    sort: Signal<FileSort>,
    sort_fields: Signal<Vec<SortField>>,
    mode: Signal<DisplayMode>,
    /// 只看一种类型时它的视图。
    views: Signal<ViewMenu>,
    scale: Signal<f64>,
    /// 封面视图和时间线只有卡片和列表两种展示方式。
    two_modes: Signal<bool>,
}

impl ArrangeSignals {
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
    }
}

/// 标题栏右边的「添加」。不在文件列表，或者这一页不能添加时藏着。
#[derive(Clone, Copy)]
pub(in crate::shell) struct AddSignals {
    tools: Signal<Option<CreateTools>>,
    /// 新建文件和新建文件夹现在的按键。
    keys: Signal<[String; 3]>,
}

impl AddSignals {
    /// 在常驻作用域里建信号，初值是这一刻的投影。
    pub(in crate::shell) fn new(model: &ShellViewModel) -> Self {
        Self {
            tools: signal(create_tools(model)),
            keys: signal(create_keys(model)),
        }
    }

    /// 写入投影，只写变了的。
    pub(in crate::shell) fn write(&self, model: &ShellViewModel) {
        self.tools.try_set_if_changed(create_tools(model));
        self.keys.try_set_if_changed(create_keys(model));
    }
}

/// 命令表里这两条现在的按键。
fn create_keys(model: &ShellViewModel) -> [String; 3] {
    CREATE.map(|command| key_text(&model.settings, command))
}

fn create_tools(model: &ShellViewModel) -> Option<CreateTools> {
    if RouteKey::of(model) != RouteKey::Files || super::previewing(model) {
        return None;
    }
    let (files, ctx) = (&model.files, FileContext::from_model(model));
    (!ctx.trash && !ctx.is_virtual()).then(|| CreateTools {
        mutating: files.mutating,
        can_import: files.can_import(&ctx),
        import_open: files.import_open,
        eagle_open: files.eagle_open,
    })
}

/// 这一页能不能换排序。
pub(super) fn sortable(model: &ShellViewModel, ctx: &FileContext) -> bool {
    tools(model, ctx).sort.is_some()
}

fn scale(model: &ShellViewModel) -> f64 {
    f64::from(model.files.thumbnail_scale.get())
}

/// 现在的排序：库类型视图和条件的结果各有自己的一份。
pub(super) fn sort(model: &ShellViewModel) -> FileSort {
    model
        .view_sorting()
        .map_or_else(|| shown_order(model), |(sort, _)| sort)
}

/// 目录现在的排序。段落布局有自己的次序，这里写的是换回别的布局以后用的。
fn shown_order(model: &ShellViewModel) -> FileSort {
    let files = &model.files;
    let place = Place::Folder(files.current_path.clone());
    if !files.trash && model.collections.manual(&place) {
        files.order_at(&files.current_path, false)
    } else {
        files.sort.clone()
    }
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
    let manual = order::container(model).is_some();
    let manual = manual.then_some(SortField::Manual);
    if let Some((_, mut fields)) = model.view_sorting() {
        fields.retain(|field| *field != SortField::Manual);
        return manual.into_iter().chain(fields).collect();
    }
    let library = library_fields(&model.admin.plugins, model.files.listed_rows(ctx));
    let mut fields = SortField::ALL.to_vec();
    fields.extend(library.sorts.into_iter().map(SortField::Metadata));
    if !fields.contains(&model.files.sort.field) {
        fields.push(model.files.sort.field.clone());
    }
    manual.into_iter().chain(fields).collect()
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
    let trash = ctx.trash.then(|| files.can_empty_trash(ctx));
    // 段落布局按收集的那一天排，没有排序可换。
    let sort = match model.view_sorting() {
        _ if mode(model) == DisplayMode::Timeline => None,
        Some((_, fields)) => (!fields.is_empty()).then_some(true),
        None => (ctx.sortable && !ctx.is_virtual()).then(|| files.can_sort(ctx)),
    };
    Tools {
        clear_recent,
        trash,
        sort,
    }
}

/// 这一页自己的动作：最近使用的清空记录，回收站的还原和清空。没有时不占位。
pub(super) fn place_actions(signals: ArrangeSignals) -> AnyView {
    let tools = signals.tools;
    let clearing = move || tools.with(|tools| tools.clear_recent.is_some_and(|item| item.clearing));
    let trash = move || tools.with(|tools| tools.trash);
    (
        style::text_action(
            "file-clear-recent",
            move || {
                if clearing() {
                    "清空中..."
                } else {
                    "清空记录"
                }
                .into()
            },
            SemanticColorRole::Accent,
            move || tools.with(|tools| tools.clear_recent.map(|item| item.enabled)),
            || Some(ShellMessage::Sidebar(SidebarMessage::ClearRecent)),
        ),
        style::text_action(
            "file-restore-all",
            || "还原所有项目".into(),
            SemanticColorRole::Accent,
            trash,
            || Some(file_message(FilesMessage::RestoreAll)),
        ),
        style::text_action(
            "file-empty-trash",
            || "清空回收站".into(),
            SemanticColorRole::Danger,
            trash,
            || Some(file_message(FilesMessage::EmptyTrash)),
        ),
    )
        .into_any()
}

/// 排序菜单：句子里写着现在的字段；菜单上半是字段、下半是方向，现在用的打勾。
/// 开合由框架自己管，选一项就收起。
pub(super) fn sort_menu(signals: ArrangeSignals) -> AnyView {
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
            .into_any()
        },
    );
    // 手动排的没有升降。
    let turns = move || sort.with(|sort| sort.field != SortField::Manual);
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
        .visible(turns)
        .into_any()
    })
    .collect::<Vec<_>>();
    let mut menu = ActionMenu::new()
        .trigger("排序")
        .bare_trigger(true)
        .width(160.0)
        .trigger_style(trigger_style());
    menu.popover.alignment = PopoverAlignment::Start;
    let menu = widget(menu)
        .prop::<bool, MenuDisabled>(move || tools.with(|tools| tools.sort != Some(true)))
        .trigger(word_trigger("file-sort-trigger", move || {
            sort.with(|sort| sort.field.label().to_string())
        }))
        .children((
            fields,
            widget(Divider::horizontal()).visible(turns),
            directions,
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
        SortField::AddedAt => "file-sort-added".into(),
        SortField::Rating => "file-sort-rating".into(),
        SortField::Path => "file-sort-path".into(),
        SortField::Random => "file-sort-random".into(),
        SortField::Manual => "file-sort-manual".into(),
        SortField::Metadata(key) => format!("file-sort-field-{}", style::key_part(key)),
    }
}

/// 排序菜单的一项：`apply` 给出点了以后的排序，和现在一样时打勾。
fn sort_item(
    sort: Signal<FileSort>,
    label: String,
    key: String,
    apply: impl Fn(FileSort) -> FileSort + Send + Clone + 'static,
) -> El<ActionMenuItem> {
    let checked = apply.clone();
    widget(ActionMenuItem::new(label))
        .prop::<bool, ItemChecked>(move || sort.with(|sort| checked(sort.clone()) == *sort))
        .key(key)
        .on_cx(move |_, _: &Activate, cx| {
            let next = apply(sort.get_untracked());
            cx.dispatch_program_all(file_message(FilesMessage::SetSort(next)));
        })
}

/// 菜单项打勾，勾和没勾时的空位由框架画。
pub(in crate::shell) struct ItemChecked;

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

/// 布局菜单：触发器写着现在的布局或视图，菜单里打勾。只看一种类型时分成「通用」和这种类型两组。
pub(super) fn layout_menu(signals: ArrangeSignals) -> AnyView {
    let (mode, views) = (signals.mode, signals.views);
    let grouped = move || views.with(|views| !views.items.is_empty());
    let mut menu = ActionMenu::new()
        .trigger("布局")
        .bare_trigger(true)
        .width(160.0)
        .trigger_style(trigger_style());
    menu.popover.alignment = PopoverAlignment::Start;
    let items = MODES
        .into_iter()
        .map(|(item, icon)| {
            widget(ActionMenuItem::new(item.label()).leading(icon))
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
        .trigger(word_trigger("file-display-trigger", move || {
            views
                .with(|views| views.current_label().map(str::to_string))
                .unwrap_or_else(|| mode.with(|mode| mode.label().to_string()))
        }))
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
            scale_row(signals),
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

/// 布局菜单最下面的缩略图大小。列表没有大小可调，不出现。也可以用 Ctrl+= 和 Ctrl+-。
fn scale_row(signals: ArrangeSignals) -> AnyView {
    let scale = signals.scale;
    let sized = move || signals.mode.with(|mode| !mode.is_list());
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
        layout.width = Some(LengthSpec::Fill);
        layout.min_width = Some(LengthSpec::Px(0.0));
        layout.height = Some(LengthSpec::Px(16.0));
    }
    let slider = widget(range)
        .prop::<f64, fields::slider::value>(scale)
        .key("file-thumbnail-scale")
        .on_cx(|_, event: &RangeInput, cx| {
            let next = ThumbnailScale::new(event.value as f32);
            cx.dispatch_program_all(file_message(FilesMessage::SetThumbnailScale(next)));
        });
    let frame = tiers::pad_xy(
        style::column(SpacingStep::Xs).width(LengthSpec::Fill),
        SpacingStep::Md,
        SpacingStep::Sm,
    );
    (
        widget(Divider::horizontal()).visible(sized),
        widget(frame)
            .visible(sized)
            .children((widget(style::small_muted("缩略图大小")), slider))
            .key("file-thumbnail-scale-row"),
    )
        .into_any()
}

/// 标题栏右边的加号和它的菜单：上半是新建，下半是导入。NanaUI `ActionMenu`，挂在触发器下方、右边对齐，开合、点外面
/// 和 Escape 收起、方向键在条目间走、关上后焦点回到触发器都由框架负责；框架开合时发 [`PopoverToggled`]，
/// 这里换成 `ImportMenuToggled` 写回 ViewModel，ViewModel 关掉菜单（提交了导入、变更开始）时再经 `open`
/// 写回菜单。「从 Eagle 导入」点了不收起菜单，只展开下面的复制导入和剪切导入。
pub(in crate::shell) fn add_menu(signals: AddSignals) -> AnyView {
    let AddSignals { tools, keys } = signals;
    let hint = move |index: usize| {
        let text = keys.with(|keys| keys[index].clone());
        (!text.is_empty()).then(|| Arc::from(text))
    };
    let mut menu = ActionMenu::new()
        .trigger("添加")
        .bare_trigger(true)
        .width(184.0)
        .trigger_style(add_style());
    menu.popover.alignment = PopoverAlignment::End;
    let menu = widget(menu)
        .prop::<bool, fields::action_menu::open>(move || {
            tools.with(|tools| tools.is_some_and(|tools| tools.menu_open()))
        })
        .prop::<bool, MenuDisabled>(move || {
            tools.with(|tools| !tools.unwrap_or_default().can_import)
        })
        .trigger(
            widget(
                IconGlyph::new(PLUS)
                    .size(ADD_ICON)
                    .role(SemanticColorRole::Text),
            )
            .key("file-add-trigger"),
        )
        .children((
            menu_item(
                ActionMenuItem::new(CREATE[2].entry().label),
                "file-add-files",
                tools,
                || gather_message(GatherMessage::PickFiles),
            )
            .prop::<Option<Arc<str>>, MenuHint>(move || hint(2)),
            menu_item(
                ActionMenuItem::new(CREATE[0].entry().label).leading(FILE_PLUS),
                "file-create-file",
                tools,
                || file_message(FilesMessage::OpenDialog(FileDialog::CreateFile)),
            )
            .prop::<Option<Arc<str>>, MenuHint>(move || hint(0)),
            menu_item(
                ActionMenuItem::new(CREATE[1].entry().label).leading(FOLDER_PLUS),
                "file-create-folder",
                tools,
                || file_message(FilesMessage::CreateFolderHere),
            )
            .prop::<Option<Arc<str>>, MenuHint>(move || hint(1)),
            widget(Divider::horizontal()),
            menu_item(
                ActionMenuItem::new("从文件夹导入"),
                "file-import-folder",
                tools,
                || file_message(FilesMessage::OpenDialog(FileDialog::Import)),
            ),
            menu_item(
                ActionMenuItem::new("从 ZIP 导入"),
                "file-import-zip",
                tools,
                || file_message(FilesMessage::OpenDialog(FileDialog::ImportArchive)),
            ),
            menu_item(
                ActionMenuItem::new("从 Eagle 导入").keep_open(true),
                "file-import-eagle",
                tools,
                || file_message(FilesMessage::ToggleEagleImport),
            ),
            eagle_item(tools, "复制导入", "file-import-eagle-copy", "copy"),
            eagle_item(tools, "剪切导入", "file-import-eagle-move", "move"),
            widget(Divider::horizontal()),
            menu_item(
                ActionMenuItem::new("盯着一个文件夹"),
                "file-watch-folder",
                tools,
                || watch_message(WatchMessage::Pick(None)),
            ),
            menu_item(
                ActionMenuItem::new("收进来就加标签"),
                "file-folder-tags",
                tools,
                || watch_message(WatchMessage::Edit(Editing::FolderTags)),
            ),
        ))
        .key("file-add")
        .on_cx(|_, toggled: &PopoverToggled, cx| {
            cx.dispatch_program_all(file_message(FilesMessage::ImportMenuToggled(toggled.open)))
        });
    widget(Stack::row(0.0).grow(0.0).shrink(0.0))
        .visible(move || tools.with(Option::is_some))
        .children((menu,))
        .key("file-add-anchor")
        .into_any()
}

/// 句子里打开菜单的词：正文色，下面一条细线。
pub(in crate::shell) fn word_trigger(
    key: &'static str,
    label: impl Fn() -> String + Send + Copy + 'static,
) -> AnyView {
    widget(style::underlined())
        .children((widget(style::body(untrack(label)).nowrap(true))
            .prop::<String, fields::text::value>(label),))
        .key(key)
        .into_any()
}

/// 触发器和字一样高，不留内边距；悬停时垫一点底。
pub(in crate::shell) fn trigger_style() -> NodeStyle {
    let mut style = style::word_button("").style;
    // 触发器里放的是自己的字，细线由那一格画。
    style.painter = None;
    style
}

/// 触发器里放的比字高时用：盒子正好这么高，不留内边距，弹层贴着它的下沿。
pub(in crate::shell) fn tall_trigger_style(height: style::Height) -> NodeStyle {
    let mut style = trigger_style();
    let layout = Arc::make_mut(&mut style.layout);
    tiers::no_padding(layout);
    tiers::height(layout, height);
    style
}

/// 加号图标 18px。主题没有图标尺寸档，照写像素。
const ADD_ICON: f32 = 18.0;

/// 加号和标题栏别的图标按钮一样是小号控件见方。
fn add_style() -> NodeStyle {
    let look = ButtonLook {
        height: style::Height::Control(ControlSize::Small),
        padding_x: style::Inset::Step(SpacingStep::Xs),
        ..ButtonLook::TOOLBAR
    };
    style::styled_button("", None, look).style
}

/// 菜单能不能打开：当前视图不能导入时禁用触发器。
struct MenuDisabled;

/// 菜单项右边的按键。
struct MenuHint;

impl FieldWrite<ActionMenuItem, Option<Arc<str>>> for MenuHint {
    const FIELD: &'static str = "ActionMenuItem.hint";

    fn write(target: &mut ActionMenuItem, hint: Option<Arc<str>>) {
        target.hint = hint;
    }

    fn differs(target: &ActionMenuItem, hint: &Option<Arc<str>>) -> bool {
        target.hint != *hint
    }
}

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
    tools: Signal<Option<CreateTools>>,
    message: impl Fn() -> ShellMessage + Send + 'static,
) -> El<ActionMenuItem> {
    widget(item)
        .prop::<bool, fields::action_menu_item::disabled>(move || {
            tools.with(|tools| tools.unwrap_or_default().mutating)
        })
        .key(key)
        .on_cx(move |_, _: &Activate, cx| {
            if tools.with_untracked(|tools| !tools.unwrap_or_default().mutating) {
                cx.dispatch_program_all(message());
            }
        })
}

/// Eagle 的复制导入或剪切导入：「从 Eagle 导入」展开时才出现，前面的拐角图标表示它们属于上一项。
fn eagle_item(
    tools: Signal<Option<CreateTools>>,
    label: &'static str,
    key: &'static str,
    mode: &'static str,
) -> AnyView {
    menu_item(
        ActionMenuItem::new(label).leading(CORNER_DOWN_RIGHT),
        key,
        tools,
        move || file_message(FilesMessage::OpenEagle(mode.into())),
    )
    .visible(move || tools.with(|tools| tools.unwrap_or_default().eagle_open))
    .into_any()
}
