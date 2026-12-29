//! 命令表：每条命令的编号、名字、分在哪一栏、默认按键、焦点在哪时能用。
//!
//! 右键菜单、添加菜单、命令面板、快捷键和快捷键页都读这一张表，名字和按键只写在这里。新命令加一行，
//! 再在 `commands.rs` 的 [`Command::messages`] 里写什么时候可用、做什么。
//!
//! 编号存在设置文件里（`settings.rs` 的 `shortcuts`），定了就不改。[`Scope::Global`] 的按键程序不在前台时
//! 也管用，由 `global_keys.rs` 登记给系统。

/// 快捷键页的分栏，也是命令面板里写的分类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Section {
    Gather,
    Take,
    Arrange,
    Go,
    Look,
}

impl Section {
    /// 快捷键页从左到右的三列，每列从上到下是哪几栏。
    pub(crate) const COLUMNS: [&'static [Self]; 3] = [
        &[Self::Gather, Self::Take],
        &[Self::Arrange, Self::Go],
        &[Self::Look],
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Gather => "收进来",
            Self::Take => "拿出去",
            Self::Arrange => "整理",
            Self::Go => "去哪里",
            Self::Look => "怎么看",
        }
    }
}

/// 焦点在哪时按键管用。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scope {
    /// 登记给系统，在别的软件里也能用。
    Global,
    /// 焦点在输入框里也能用。
    Typing,
    /// 焦点不在输入框里就能用。
    App,
    /// 只在文件列表里有意义：焦点落在侧栏、标题栏这些别处时不触发。
    List,
}

/// 表里的一行。
pub(crate) struct Entry {
    pub command: Command,
    /// 存进设置文件的编号。
    pub id: &'static str,
    pub label: &'static str,
    /// 命令面板里也搜得到的别的叫法，空格隔开，界面上不显示。
    pub aliases: &'static str,
    pub section: Section,
    /// 默认按键，第一个写在界面上，后面的是同样管用的别名。
    pub keys: &'static [&'static str],
    pub scope: Scope,
    /// 在快捷键页上列出来，能换键。
    pub listed: bool,
}

const fn entry(
    command: Command,
    id: &'static str,
    label: &'static str,
    section: Section,
    keys: &'static [&'static str],
    scope: Scope,
) -> Entry {
    Entry {
        command,
        id,
        label,
        aliases: "",
        section,
        keys,
        scope,
        listed: true,
    }
}

impl Entry {
    /// 加上别的叫法。
    const fn known_as(self, aliases: &'static str) -> Self {
        Self { aliases, ..self }
    }
}

/// 只在命令面板里找得到、不设按键的命令。
const fn palette_only(command: Command, id: &'static str, label: &'static str) -> Entry {
    Entry {
        listed: false,
        ..entry(command, id, label, Section::Go, &[], Scope::App)
    }
}

/// 一条命令。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Paste,
    Shoot,
    AddFiles,
    CreateFile,
    CreateFolder,
    Copy,
    CopyPaths,
    OpenUsual,
    Export,
    ExportLibrary,
    Undo,
    Redo,
    SelectAll,
    ClearSelection,
    Rename,
    CopyTo,
    MoveEarlier,
    MoveLater,
    PutInCollection,
    Restore,
    Delete,
    Search,
    Filter,
    GoParent,
    Palette,
    GoSettings,
    GoKeys,
    GoAll,
    GoUncategorized,
    GoUntagged,
    GoRecent,
    GoContinue,
    GoTrash,
    GoOperations,
    GoActions,
    GoExtensions,
    GoLogs,
    OpenSelected,
    ShowAdaptive,
    ShowMasonry,
    ShowGrid,
    ShowList,
    ShowTimeline,
    ShowModular,
    EnlargeThumbnails,
    ShrinkThumbnails,
    ToggleSidebar,
    ToggleDetail,
    Refresh,
}

/// 整张表。先后就是快捷键页每一栏和命令面板里的先后。
pub(crate) const TABLE: [Entry; 49] = [
    entry(
        Command::Paste,
        "gather.paste",
        "粘贴进来",
        Section::Gather,
        &["Ctrl+V"],
        Scope::App,
    )
    .known_as("从剪贴板收 粘贴图片 粘贴文件"),
    entry(
        Command::Shoot,
        "gather.screenshot",
        "截一块屏幕",
        Section::Gather,
        &["Alt+Shift+S"],
        Scope::Global,
    )
    .known_as("截屏 截图"),
    entry(
        Command::AddFiles,
        "gather.files",
        "添加文件",
        Section::Gather,
        &["Ctrl+O"],
        Scope::App,
    )
    .known_as("打开 导入文件"),
    entry(
        Command::CreateFile,
        "file.create",
        "新建文件",
        Section::Gather,
        &["Ctrl+N"],
        Scope::App,
    )
    .known_as("创建文件"),
    entry(
        Command::CreateFolder,
        "folder.create",
        "新建文件夹",
        Section::Gather,
        &["Ctrl+Shift+N"],
        Scope::App,
    )
    .known_as("新建目录 创建文件夹"),
    entry(
        Command::Copy,
        "take.copy",
        "复制",
        Section::Take,
        &["Ctrl+C"],
        Scope::List,
    ),
    entry(
        Command::CopyPaths,
        "take.copy-paths",
        "复制文件路径",
        Section::Take,
        &["Ctrl+Shift+C"],
        Scope::List,
    ),
    entry(
        Command::OpenUsual,
        "take.open",
        "用上次的软件打开",
        Section::Take,
        &["Ctrl+Enter"],
        Scope::List,
    )
    .known_as("外部打开 默认软件"),
    entry(
        Command::Export,
        "take.export",
        "导出",
        Section::Take,
        &["Ctrl+E"],
        Scope::List,
    )
    .known_as("转格式 另存为"),
    palette_only(
        Command::ExportLibrary,
        "take.export-library",
        "导出整个资源库",
    )
    .known_as("打包"),
    entry(
        Command::Undo,
        "edit.undo",
        "撤销",
        Section::Arrange,
        &["Ctrl+Z"],
        Scope::App,
    ),
    entry(
        Command::Redo,
        "edit.redo",
        "重做",
        Section::Arrange,
        &["Ctrl+Y", "Ctrl+Shift+Z"],
        Scope::App,
    ),
    entry(
        Command::SelectAll,
        "selection.all",
        "全选",
        Section::Arrange,
        &["Ctrl+A"],
        Scope::List,
    ),
    entry(
        Command::ClearSelection,
        "selection.clear",
        "取消选择",
        Section::Arrange,
        &["Esc"],
        Scope::App,
    )
    .known_as("取消全选"),
    entry(
        Command::Rename,
        "file.rename",
        "改名",
        Section::Arrange,
        &["F2"],
        Scope::List,
    )
    .known_as("重命名 批量重命名"),
    entry(
        Command::CopyTo,
        "file.copy-to",
        "复制到",
        Section::Arrange,
        &[],
        Scope::List,
    )
    .known_as("拷贝"),
    entry(
        Command::MoveEarlier,
        "order.earlier",
        "往前挪",
        Section::Arrange,
        &["Alt+Left"],
        Scope::List,
    )
    .known_as("手动排序 排到前面"),
    entry(
        Command::MoveLater,
        "order.later",
        "往后挪",
        Section::Arrange,
        &["Alt+Right"],
        Scope::List,
    )
    .known_as("手动排序 排到后面"),
    entry(
        Command::PutInCollection,
        "collection.put",
        "放进合集",
        Section::Arrange,
        &["Ctrl+J"],
        Scope::List,
    )
    .known_as("加到合集"),
    entry(
        Command::Restore,
        "file.restore",
        "还原",
        Section::Arrange,
        &[],
        Scope::List,
    ),
    entry(
        Command::Delete,
        "file.delete",
        "删到回收站",
        Section::Arrange,
        &["Delete"],
        Scope::List,
    )
    .known_as("删除 移入回收站 放进回收站"),
    entry(
        Command::Search,
        "go.search",
        "搜索",
        Section::Go,
        &["Ctrl+F"],
        Scope::Typing,
    ),
    entry(
        Command::Filter,
        "go.filter",
        "更多条件",
        Section::Go,
        &["Ctrl+Shift+F"],
        Scope::Typing,
    )
    .known_as("筛选 过滤"),
    entry(
        Command::GoParent,
        "go.parent",
        "上级文件夹",
        Section::Go,
        &["Backspace"],
        Scope::List,
    )
    .known_as("上级目录 返回上一级"),
    entry(
        Command::Palette,
        "go.palette",
        "命令面板",
        Section::Go,
        &["Ctrl+K"],
        Scope::Typing,
    ),
    entry(
        Command::GoSettings,
        "go.settings",
        "设置",
        Section::Go,
        &["Ctrl+,"],
        Scope::Typing,
    )
    .known_as("偏好设置 首选项 选项"),
    palette_only(Command::GoKeys, "go.keys", "快捷键").known_as("按键 键盘"),
    palette_only(Command::GoAll, "go.all", "前往全部"),
    palette_only(Command::GoUncategorized, "go.uncategorized", "前往未分类"),
    palette_only(Command::GoUntagged, "go.untagged", "前往未标签"),
    palette_only(Command::GoRecent, "go.recent", "前往最近使用"),
    palette_only(Command::GoContinue, "go.continue", "前往继续"),
    palette_only(Command::GoTrash, "go.trash", "前往回收站"),
    palette_only(Command::GoOperations, "go.operations", "前往最近做过的事")
        .known_as("历史记录 操作记录"),
    palette_only(Command::GoActions, "go.actions", "前往仓库动作"),
    palette_only(Command::GoExtensions, "go.extensions", "前往拓展").known_as("插件 扩展"),
    palette_only(Command::GoLogs, "go.logs", "前往日志"),
    entry(
        Command::OpenSelected,
        "file.open",
        "打开",
        Section::Look,
        &["Enter"],
        Scope::List,
    ),
    entry(
        Command::ShowAdaptive,
        "view.adaptive",
        "自适应",
        Section::Look,
        &["Ctrl+1"],
        Scope::App,
    ),
    entry(
        Command::ShowMasonry,
        "view.masonry",
        "瀑布流",
        Section::Look,
        &["Ctrl+2"],
        Scope::App,
    ),
    entry(
        Command::ShowGrid,
        "view.grid",
        "网格",
        Section::Look,
        &["Ctrl+3"],
        Scope::App,
    ),
    entry(
        Command::ShowList,
        "view.list",
        "列表",
        Section::Look,
        &["Ctrl+4"],
        Scope::App,
    ),
    entry(
        Command::ShowTimeline,
        "view.timeline",
        "段落",
        Section::Look,
        &["Ctrl+5"],
        Scope::App,
    ),
    entry(
        Command::ShowModular,
        "view.modular",
        "版面",
        Section::Look,
        &["Ctrl+6"],
        Scope::App,
    ),
    entry(
        Command::EnlargeThumbnails,
        "view.enlarge",
        "放大缩略图",
        Section::Look,
        &["Ctrl+="],
        Scope::App,
    ),
    entry(
        Command::ShrinkThumbnails,
        "view.shrink",
        "缩小缩略图",
        Section::Look,
        &["Ctrl+-"],
        Scope::App,
    ),
    entry(
        Command::ToggleSidebar,
        "view.sidebar",
        "显示或隐藏侧栏",
        Section::Look,
        &["Ctrl+B"],
        Scope::Typing,
    ),
    entry(
        Command::ToggleDetail,
        "view.detail",
        "显示或隐藏详情",
        Section::Look,
        &["Ctrl+I"],
        Scope::App,
    ),
    entry(
        Command::Refresh,
        "library.refresh",
        "同步并刷新",
        Section::Look,
        &["F5"],
        Scope::App,
    ),
];

impl Command {
    /// 这条命令在表里的那一行。
    pub(crate) fn entry(self) -> &'static Entry {
        TABLE
            .iter()
            .find(|entry| entry.command == self)
            .expect("每条命令在表里都有一行，见测试 every_command_has_one_row")
    }
}
