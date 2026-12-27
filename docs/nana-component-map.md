# NanaUI 组件与宿主对应

本文锁定 `momobako-nana` 当前构建能用的 Nana 组件、和旧 Tauri/Vue 工作台的对应关系，以及还没有现成组件的宿主缺口。稳定 id 以 `src-nana/src/capability.rs` 的 `COMPILED_COMPONENT_IDS` 为准；目录变了，`compiled_catalog_matches_the_locked_product_set` 会失败。

`src-nana/Cargo.toml` 给 `nana-ui` 开 `hosted`、`bundled-fonts`、`components`、`icons-tabler`、`view-macro`、`svg`、`packaged-resources`；系统剪贴板随 `hosted` 提供（`nana_ui::native_shared_clipboard`）。`components` 打开 area-layout、calendar、charts、diagram、diff-view、dock、graph-canvas、image-viewer、paint-script、property-grid、qr-code、reorder-list、rich-text、terminal、timeline；`hosted` 带上 GPU 和 AccessKit 平台适配；`view-macro` 提供结构块容器的 `css!` 和 `#[derive(Store)]`；`packaged-resources` 让程序启动时读发布包的 manifest，并回答 `nana-packager validate --run` 的自检（见 [发布包](./nana-packaging.md)）。没开 `syntax-highlighting`。Nana 修订是 `478b9c4c9323a77dd204791392749284ae81c05b`，不保留本地副本。

## 已编译组件

壳层、导航和列表：`app-shell`、`app-title-bar`、`split-pane`、`workspace`、`dock`、`dock-panel`、`pane-chrome`、`pane-tree`、`sidebar-frame`、`sidebar-section`、`sidebar-row`、`sidebar-footer`、`tree-view`、`tabs`、`list-item`、`reorder-list`。

控件和输入：`button`、`icon-button`、`text-input`、`textarea`、`hosted-textarea`、`checkbox`、`switch`、`range-field`、`select`、`segmented-control`、`dropdown`、`search-dropdown`、`form-field`、`dynamic-form`、`chip`、`interactive-card`、`xy-pad`、`key-capture-layer`、`keymap-layer`。

反馈和浮层：`progress`、`spinner`、`skeleton`、`level-meter`、`status-badge`、`status-dot`、`validation-message`、`toast`、`empty-state`、`dialog`、`confirm-dialog`、`drawer`、`tooltip`、`popover`、`action-menu`、`action-menu-item`、`anchored-action-menu`、`context-menu`、`overlay-host`、`command-palette`。

内容、预览和设置：`text`、`card`、`thumbnail`、`avatar`、`labeled-value`、`image-viewer`、`native-markdown`、`selectable-rich-text`、`gpu-view`、`gpu-texture-view`、`host-surface`、`diff`、`terminal`、`settings`、`settings-collapsible-card`、`appearance-section`、`about-section`。

图表和图：`calendar-heatmap`、`chart`、`diagram-view`、`graph-canvas`、`graph-minimap`、`paint-script`、`qr-code`。

## 产品里用到的组件

只算 `src-nana/src` 里的产品代码，不算测试。产品窗口和验收文档都经 `ShellView::mount` 挂同一棵树，用到的组件相同。

| 组件 | 用在哪里 |
| --- | --- |
| `app-shell`、`app-title-bar`、`workspace` | 骨架、标题栏和工作区（`view_host.rs`、`title_bar.rs`、`render.rs`） |
| `sidebar-frame`、`list-item` | 侧栏外框和侧栏、弹层、对话框里的行（`sidebar_view.rs`、`src-nana/src/shell/sidebar_view/tree.rs`、`src-nana/src/shell/sidebar_view/popover.rs`） |
| `action-menu`、`action-menu-item`、`anchored-action-menu` | 文件页的排序、「新建」和「导入」菜单（`src-nana/src/shell/files_view/toolbar.rs`）；文件和文件夹两种右键菜单是挂在自己 `overlay-host` 下的 `anchored-action-menu`（`context_menu.rs`） |
| `command-palette` | 命令面板（`src-nana/src/shell/command_palette.rs`） |
| `dialog`、`confirm-dialog`、`overlay-host` | 全部对话框（`src-nana/src/shell/view_part_overlay/dialog.rs`） |
| `button`、`icon-button`、`text-input`、`textarea`、`checkbox`、`range-field`、`select` | 各页控件；`textarea` 的类型是 `TextArea` |
| `reorder-list` | 播放集条目（`src-nana/src/shell/player_view/playlist.rs`） |
| `thumbnail` | 文件卡片、预览兜底和播放条封面（`src-nana/src/shell/files_view/cards.rs`、`src-nana/src/shell/inspect_view/body.rs`、`src-nana/src/shell/player_view/bar.rs`） |
| `gpu-texture-view` | 图片预览，纹理槽 `file-preview`（`src-nana/src/shell/inspect_view/body.rs`） |
| `qr-code` | 来源插件扫码登录（`src-nana/src/shell/admin/source_page.rs`） |
| `empty-state`、`labeled-value` | 资源库扩展信息（`inspect_library.rs`）；插件、日志、动作页和任务弹层的空状态；设置页、下载服务和 Office 转换状态卡里的只读键值（`src-nana/src/shell/admin/marks.rs`、`src-nana/src/shell/admin/settings_view.rs`） |
| `settings`（`settings_group`、`settings_row`）、`segmented-control` | 设置页的每张卡和可调的项，主题和圆角样式是分段（`src-nana/src/shell/admin/settings_view.rs`） |
| `status-badge` | 插件状态、依赖和执行结果、日志级别、外部接入的服务状态（`src-nana/src/shell/admin/plugin_card.rs`、`src-nana/src/shell/admin/logs_view.rs`） |
| `card` | 插件卡片、插件设置区里下载服务和 Office 转换的状态卡、导入工具页的目标卡 |
| `switch` | 插件卡片的启用开关、插件布尔设置字段（`src-nana/src/shell/admin_fields.rs`） |
| `chip` | 日志页的级别和来源筛选 |
| `progress`、`spinner` | 任务弹层的进度条（`src-nana/src/shell/admin/view.rs`）；插件、日志和动作页读取中的转圈 |
| `list`、`list-item` | 动作页的动作列表、拓展页的工具导航（`src-nana/src/shell/admin/actions_view.rs`、`src-nana/src/shell/admin/tools.rs`） |
| `validation-message` | 元数据的版本冲突提示（`inspect_metadata_view.rs`） |
| `text` | 文字 |

视图层的 `callout`（提示条）和 `tag` / `tag_frame`（不能点的标签）用在设置、插件、日志、动作和拓展页（`src-nana/src/shell/admin/marks.rs`）。目录外的公开类型用到 `SettingsCard`（`inspect_library.rs`、`src-nana/src/shell/inspect_metadata_view/parts.rs`）、`List`（压缩包文件列表，`inspect_library.rs`）和 `Video`（视频预览，纹理槽 `file-preview`，画面由流式播放会话给，`src-nana/src/shell/inspect_view/body/widgets.rs`）。文件列表用视图层的 `each_virtual` 按视口建行（`src-nana/src/shell/files_view/virtual_rows.rs`），不用 `VirtualListLayout`。

其余已编译组件产品里没有用到，包括 `context-menu`、`tree-view`、`sidebar-section`、`sidebar-footer`、`native-markdown`、`selectable-rich-text`、`image-viewer`、`gpu-view`、`settings-collapsible-card`、`appearance-section`。播放条是 `MediaTransportBar`（`player_view/bar*.rs`）；设置页缓存的三格容量、日志卡片和插件页的工作区面板没有对应组件，仍由 `Stack` 和 `Text` 拼成。

## 探针结论

`capability.rs` 的测试锁住下面几条：

- `MediaTransportBar` 能从 `nana_ui::runtime` 构造，事件有播放暂停、提交 seek、拖动开始和结束、音量；它不在 `component_catalog` 里。产品的播放条用它（`src-nana/src/shell/player_view/bar.rs`）：内联、藏起自己的播放钮、设置和全屏，前导槽放循环模式、上一首、播放 / 暂停、下一首和当前队列（`Popover`），第二行放图片停留时长（`RangeField`）和适应 / 填充（`SegmentedControl`）；媒体行和队列行是 `ListItem`。
- `VirtualListLayout` 在 800px 视口、28px 行高、56px overscan 下，一万行的可见窗口少于 100 行。
- `media-transport-bar`、`settings-card`、`settings-row`、`runtime-list` 是没有目录 id 的公开类型（`UNCATALOGUED_PUBLIC_WIDGETS`），进了目录测试会失败。
- 壳层图标目录认得 `lucide-folder`、`lucide-search`、`lucide-settings`、`lucide-file`；`trash`、`player-play` 解析为空，这些图标用 Tabler 常量。

## 旧框架对应

| Tauri / Vue | Nana |
| --- | --- |
| `/` 与 `/settings` | 同一个 `RuntimeDocument`。主区按 `RouteKey` 切换路由，设置页是其中一条（`view_part_primary.rs`） |
| `WorkspacePanelKey` | `WorkspacePanel`，和启动、加载错误、缺失仓库、空库（`MainRegion`）正交 |
| 侧栏快捷方式和目录树 | `SidebarFrame` 里的 `ListItem` 行；文件夹树和智能文件夹树是按显示顺序展开的扁平行，用 `keyed(..).each` 建（`src-nana/src/shell/sidebar_view/tree.rs`），不用 `TreeView` |
| composable 分支 | `ShellMessage` 和 `ShellViewModel`，记在逻辑矩阵 |
| `repositoryApi` invoke | `NativeServices` 上的应用服务 |
| 宿主事件 | `HostEvent` / `HostEventSink` |
| 侧栏宽度 220–480，默认 276 | `theme_map::SIDEBAR_MIN_PX` / `SIDEBAR_DEFAULT_PX` / `SIDEBAR_MAX_PX`；工作区资源区的宽度跟着侧栏宽度，收起展开用工作区自己的区域过渡（`render.rs`、`view_host.rs`），宽度存进 `sidebar.json` |
| CSS 变量 | `theme_map::COLOR_ROLES` 指向的 `SemanticPalette` 字段 |
| 对话框（`.modal-overlay`、`.modal-card`） | NanaUI `Dialog` / `ConfirmDialog`，距顶、分区、遮罩和开合动效写在主题配方里（`appearance.rs`） |
| Vue 插件组件 | 已删：插件只剩后端形态（`native-dylib`、`process`、`manifest-only`），清单只声明工具页和播放器类型，页面、预览和播放器都由宿主原生绘制，预览由内置视图按扩展名接手。合同见 [API 设计](./api-design.md)，现状见 [迁移边界](./nana-migration.md) |
| 窗口、对话框、外部打开 | `host_api` 请求和 Nana 平台窗口命令 |

## 主题

颜色角色见 `src-nana/src/theme_map.rs`。`--bg` 对 `background`，`--bg-elev` 对 `surface`，`--text` / `--text-muted` / `--text-faint` 对 `text` / `muted` / `faint`，`--accent*` 对同名 accent 字段，`--ok` / `--warn` / `--err` 对 `success` / `warning` / `danger`，完整对应在 `COLOR_ROLES`。离屏验收检查清屏色等于当前主题的 `background`（`clear_matches_background`）。`theme_map.rs` 的 `shell_buttons_do_not_hardcode_paint_colors` 只扫 `shell/render.rs`，不禁止别的文件写颜色。

字号：页面标题用 Nana `title`（18px）。设计标准的 14px 工作文本对应 Nana `section`，13px 行标签对应 Nana `body`。Nana 默认主题把这两个数字对调了，迁移时按这个角色用，不在控件上再写一个 14。元信息用 `meta`（12px），微型标签用 `hint`（11px）。对应表是 `TYPE_ROLES`。

圆角基数来自设置（0–20，默认 8），`corner_metrics` 换成 xs 到 2xl 六档，2xl 是 `RadiusTier::Xxl`。

间距用 Nana `space` 阶梯。产品侧栏宽度是上面的 220 / 276 / 480，不属于间距阶梯。

## 图标

产品图标有两个来源：

- `nana_ui::icons_tabler` 的常量，侧栏、文件页、菜单等处用。未引用的常量由链接器丢掉。
- 照 Vue 用的 lucide 源 SVG 登记的产品 `IconData`：`src-nana/src/shell/player_view/icons.rs` 给预览、播放条和播放集页，`src-nana/src/shell/admin/icons.rs` 给设置、插件、日志、动作页和任务弹层，形状和 Vue 一致。

不用文字冒充图标。

## 没有现成组件的部分

- 视频画面、PDF 页面和 3D 模型。视频帧解码后放进宿主纹理槽 `file-preview`，由 `Video` 显示；PDF 页和内置预览里的模型软件光栅成 RGBA 帧，预览框把帧编码成 PNG 画出来（`src-nana/src/shell/inspect_view/page.rs`）。3D 模型页用 `nana-ui-viewport3d` 的渲染器画到宿主纹理槽 `model-view`，由 `GpuTextureView` 显示（`src-nana/src/model_host.rs`）；线框是宿主把三角形换成细边画的，尺寸线是盖在上面的自绘。Office 文本和 FBX、BLEND 文件头由内置预览读出（`src-nana/src/shell/inspect/native_preview.rs`）。
- 系统托盘、拖出、窗口几何和系统媒体传输控件。托盘用 NanaUI 的 `install_tray`（`tray.rs`）；取用（复制、拖出、用什么打开、导出）的描述、状态和归约在 `shell/take.rs`，要交出去的本机文件都由它给；剪贴板内容由 `clipboard.rs` 拼成文件列表、PNG 和文字，系统登记的软件由 `open_with.rs` 读（Windows 用 `SHAssocEnumHandlers`，别的平台只有系统默认的）。拖出和媒体控件由宿主用 `drag`、`windows` crate 实现（`drag_out.rs`、`system_media.rs`）；窗口几何用 NanaUI 自带的 `persist_key` 持久化（`window_state.rs` 只给描述符和存储）。系统文件对话框和文件拖入用 Nana 平台的 `WindowCommand::OpenFileDialog` 和 `FileDropEvent`。测试只断言排出的请求和命令，真效果记在 `nana-device-matrix.md`。
- 全局快捷键（程序不在前台时也管用）：没有实现；命令表的 `Scope`（`src-nana/src/shell/commands/table.rs`）留了加这一档的位置。
- 代码高亮：没开 `syntax-highlighting`。文本预览和 Vue `text-preview` 一样显示等宽原文，不着色。
