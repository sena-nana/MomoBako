# NanaUI 盘点：哪些是重复造的

2026-12-30 对照 NanaUI 固定版本 `478b9c4c` 读双方源码得出，没有编译或实测；行数是估计，不含测试。NanaUI `main` 比固定版本新 45 个提交，多是修复，没有改变下面的结论。

大框架没有重复：窗口、托盘、标题栏、对话框、菜单、命令面板、虚拟列表、设置行、播放条、纹理槽、主题都已建在 NanaUI 上。重复集中在下面几处。

## 甲、现在就能换，界面不变

| 自己写的 | 换成 | 约删 | 说明 |
| --- | --- | --- | --- |
| 重抄的字段写入器，约 20 个，散在 `field_bind.rs`、`cards/tiles.rs`、`toolbar.rs`、`finder_view.rs`、`dialog.rs` 等 | 控件字段表自动生成的 `fields::…` 和 `fields::FromString` | 170–220 | 注释里「NanaUI 没有」的说法已过时。连样式一起写的（`StyleField`、`ActionDisabled`、`DimmedDisabled`、`FooterLit`）留着；`ButtonTooltip` 先核对写法 |
| 像素上传和预乘：`thumbnail_host.rs`、`frame_host.rs`、`book_host.rs` | `HostTextureRegistry::upload_rgba8`（`SrgbStraight`） | 130–200 | 「没变不上传」的标记和回收账本留着。半透明图暗部要比一次截图 |
| `row_sync.rs` 按键差分，约 25 处调用 | `reconcile_keyed` | 110 | 重复键时整份写入，要核对 |
| 漫画长条自己算可见行：`read_page/strip.rs`、`scroll.rs` | `each_virtual` 的 `row_estimate`、`first_visible`、`scroll_to_inset` | 150–220 | 换全屏、接下一本时要停在原处；读完判定和预取留着 |
| 像素编成 PNG 文字再解回来：`rgba_png_data_url`，约 15 处 | 纹理槽加 `Thumbnail` | 100–150 | 主要是省解码，播放条封面不再占界面线程。每处要有卸载时机 |
| 控制自动隐去：`image_view.rs` 的计时 | `OverlayVisibility`、`OverlayLocks` | 60–80 | |
| 拖动时跟指针的定位：`drag_look.rs` | `drag_overlay_view`、`CursorFollower` | 50–70 | 叠图和插入线的样子留着，不带淡入淡出 |
| 剪贴板变化序号：`clipboard.rs` | `shared_clipboard_change_count` | 10 | 要处理返回「忙」 |
| 日志页整表挂载，最多 500 张卡 | `each_virtual` | 0 | 少建几千个节点 |

## 乙、只改 MomoBako，但要重整

- **计时器**：十来个来源各写 `pass_time`、`due_in`、`tick`，`window_host.rs` 里三张清单要手工对齐，漏一张就不响。改成登记到 `DeadlineCoalescer`，约删 150–250 行。
- **本地偏好文件**：约 8 处各写一套读写，其中 6 处直接覆盖原文件，写到一半断电会坏。收成一个先写临时文件再替换的函数，约删 100–150 行。
- **旧整段播放器**（`wav_player.rs`、`video_preview*`，约 2000 行）：和流式播放重复。等 [真机验收](nana-streaming-acceptance.md) 通过再删。

## 丙、该由 NanaUI 补，补了再删自己的

| 要补的 | 约删 | 说明 |
| --- | --- | --- |
| 拖放目标按滚动位置换算（`drop_target_at`、`drop_target_for_transfer` 拿窗口坐标直接比布局盒） | 250 | 这是 NanaUI 的错误，我们因此自己写了一套命中 |
| 焦点归还：打开者不在了往外找，菜单打开对话框时把打开者交给下一层 | 350–450 | 动键盘行为，按 `nana-shell-view.md` 的表验收 |
| 菜单：侧开子菜单、按内容定宽、滚动和失焦时收起 | 350–400 | |
| 按键：按物理键记、能从文件读回、查冲突 | 200–300 | 现在换会退步 |
| 浮层按需挂载且带退场 | 200–250 | |
| `Progress` 数值过渡 | 150–200 | |
| 缺的字段写入器；窗口按钮的键盘激活；普通节点的滚轮和连击；打开文件和选中文件夹 | 450–500 | 四件小事 |
| 主题档位能直接写 `LayoutStyle` 和单边 | 300 | 调用点多，排最后 |
| `each_virtual` 接受自定坐标的排法 | 500 以上（推断） | 能去掉手工装行、多列多个虚拟列表、`scroll_anchor.rs`。单独立项 |

## 丁、会改界面或行为，要先定

- **没装 3D 插件时的旧预览**（`mesh.rs` 等，570–700 行）：删掉后没装插件就没有 3D 预览。
- **自写 PDF**（`native_preview/pdf*`，1571 行）：收到电子书插件后，没装插件就看不了 PDF。
- **说明文件的画法**（`launch_page/prose.rs`，约 200 行）：换成 `NativeMarkdown` 后引用、代码块、标题样子不同，换来跨段选字和公式。
- **侧栏树、分组头、底栏**（约 300 行）：换成 `SidebarRow`、`SidebarSection`、`SidebarFooter` 后行高、工具显隐不同。

## 戊、看过，不该换

- 瀑布流、拼版、时间线的排法，框选，合集拖动排序（`ReorderList` 没有虚拟化），搜索框里的条件小片。
- 看图缩放（`ImageViewer` 是整窗浮层，没有原始大小和小地图）、动图逐帧、流式解码、音频解码、文字书分页。
- 全局热键、拖出文件、系统媒体键、截屏、用别的程序打开：NanaUI 没有。
- 缩略图回收、侧栏里的状态区、任务失败兜底、命令表和 Escape 分层：业务规则或薄封装。

没有读全：`design_page/`、`archive_page`、`plugin_ui/`、`media_page/menu.rs`。

## 第 4 期新代码照这个写

- 字段写入器先查控件表；像素上传用 `upload_rgba8`，不编 PNG；自动隐去用 `OverlayVisibility`；长列表用 `each_virtual`。
- 小窗用 `WindowRegistry` 和 `WindowDescriptor` 现成的置顶、不进任务栏、不出工作区。
- 裁剪框、放大镜、按声卡校准的时钟、变速不变调，NanaUI 没有，自己写。
