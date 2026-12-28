# NanaUI 原生迁移边界

迁移已经完成：桌面端是 NanaUI 原生界面（`src-nana/`），原来的 Vue/Tauri 界面（`src/`、`src-tauri/`）和插件前端都已删掉，Vue/Tauri 源码最后一次出现在提交 `1948ed9`。本文写原生端现在的入口、渲染和验收路径、服务边界、已经接通的能力、还没做或要靠设备验证的部分，以及怎么验证。壳层视图的结构在 [壳层绑定式视图](./nana-shell-view.md)，组件目录在 [组件对应](./nana-component-map.md)，行为和外观上的约定在 [行为和外观约定](./nana-behavior.md)。和 Vue 界面的逐条对照已归档在 [Nana 与 Vue 对照](./archive/nana-vue-parity.md) 和 [逻辑矩阵](./archive/nana-logic-matrix.md)。

## 入口和运行

- 原生入口是 crate `momobako-nana`：`src-nana/src/main.rs` 调 `momobako_nana::run()`（`src-nana/src/lib.rs`）。
- NanaUI 固定在提交 `478b9c4c9323a77dd204791392749284ae81c05b`。`src-nana/Cargo.toml` 的 `nana-ui`、`nana-ui-core`、`nana-ui-platform`、`nana-svg-raster` 和开发依赖 `nana-ui-devtools` 都按这个 `rev` 从 Git 取。仓库里没有 NanaUI 副本，根 `Cargo.toml` 也没有 `[patch]`。

在仓库根目录运行：

```text
yarn plugins:build && yarn plugins:package   # 第一次运行前：构建并打包随附插件
cargo run -p momobako-nana                   # 原生窗口
```

原生窗口读写的本地文件。位置由 `src-nana/src/app_paths.rs` 按 NanaUI 的应用路径定：下表是开发时（从 `target/` 运行）的位置，和以前一样；开发时的 `<serviceRoot>` 是当前目录下的 `.service-data`。安装版的 `<serviceRoot>` 是 `<data>/service-data`，便携版是 `<根>/data/service-data`；两者都落在应用数据、配置和缓存目录，便携版全在 `<根>/data`，见 [Nana 发布包](./nana-packaging.md#数据写在哪)。

| 内容 | 开发时的位置 | 代码 |
| --- | --- | --- |
| 领域服务数据 | 当前目录下的 `.service-data` | `src-nana/src/app_paths.rs`、`src-backend/src/services/runtime/mod.rs` |
| 应用设置 | `%LOCALAPPDATA%\MomoBako\settings.json`，没有这个变量时依次退到 `%APPDATA%`、当前目录 | `src-nana/src/settings.rs` |
| 侧栏、展示方式、圆角 | 设置文件旁的 `sidebar.json`、`file-display.json`、`corners.json` | `workspace.rs`、`src-nana/src/shell/files/display.rs`、`src-nana/src/shell/admin/support.rs` |
| 上次打开的资源库 | 设置文件旁的 `last-repository.json`（键同 Vue 本地存储 `momobako.lastActiveRepositoryId`） | `src-nana/src/shell/workspace/remember.rs` |
| 播放设置、播放会话、播放器偏好 | 设置文件旁的 `playback-settings.json`、`playback-sessions.json`、`playlist-player-preferences.json` | `src-nana/src/shell/player/support.rs` |
| 旧的 ASMR 播放列表 | 设置文件旁的 `asmr-playlist.json`；读资源库的播放集时把属于它的条目并进播放集「ASMR 播放列表」，全部转完后删掉，留一份 `.bak`（Vue 存在本地存储里的不迁移） | `src-nana/src/dispatch/legacy_asmr_playlist.rs` |
| 主窗口位置、尺寸和最大化 | 应用数据目录下 NanaUI 的文件存储（`com.momobako.desktop/local-storage.bin`，键 `main`）；旧版的 `nana-main-window-state.json` 第一次启动时搬进来后删掉 | `src-nana/src/window_state.rs` |
| 随附插件 | 读插件打包输出 `External/Plugins/.packages`，同步进服务目录的 `plugins/builtin` | `src-nana/src/plugin_host.rs` |

## 渲染和验收路径

- 产品窗口：`run()` 用 `NanaApplication::builder(..).run::<RuntimeApplication<MomoBakoApplication>>(..)`。`MomoBakoApplication` 实现 `ApplicationState`：`initialize` 启动领域服务，读应用设置和本地偏好；`build` 在窗口文档里挂常驻壳层（`ShellView::mount`，挂之前照 Vue 的 `lang="zh-CN"` 声明文档语言），提交读资源库列表的任务，建托盘；`update` 先做服务派发，再归约、执行副作用、同步视图；`prepare` 每帧推进计时器、进度条填充和播放时钟，派发预取和目录请求，上传预览和缩略图纹理。宿主时钟（`frame_clock.rs`）分两条用：计时器（搜索和自动保存的延时、缩略图和下一页的空闲预取、仓库操作行的爬升和收起、外部拖放停在文件夹上的展开）不要帧，`update`、`input_event`、`wake` 和 `prepare` 开头都把上次同步以来流逝的时间交给它们，归约里武装的计时器从那一刻起算；`next_wakeup` 报最早的到期时刻，NanaUI 到点调 `wake` 触发，界面要跟着变时才画一帧。动效（进度条填充、播放时钟和图片停留）按帧走，步长是两帧之间的时间，上一帧没要连续帧时从 0 起算、不封顶；填充过渡、侧栏收起展开、对话框退场、指针手势或播放还在走时按 30 帧要帧。别的动效都交给 NanaUI：转圈和不确定进度由 `Spinner`、`Progress` 自己画，侧栏收起展开是工作区的区域过渡（`WorkspaceMutation::SetRegionCollapsed`），底部入口的淡入淡出是样式表的 `transition`，按 NanaUI 自己的动画时钟推进、要帧。减少动态效果跟文档上下文的 `AppContext::reduced_motion()`（NanaUI 建文档和系统设置变了时自己写进去）：NanaUI 的过渡这时直接到终点，侧栏收起展开和进度条填充也照它直接到位。界面进 `RuntimeDocument`，NanaUI 把它提交成 `UiScene`，由 `SceneWgpuPainter` 画到宿主 Surface。
- 离屏和测试不开窗口：`acceptance_document_for_model`（`lib.rs`）新建一份 `RuntimeDocument`，用 `mount_shell` 挂壳层（和产品窗口一样走 `ShellView::mount`），再交给 `nana-ui-devtools` 的 `RuntimeAgentSession` 布局、出图、读无障碍树和点击。这条路径不启动领域服务和网络服务，验收场景的服务应答由场景按夹具送回（`src-nana/src/shell/acceptance/base_scene.rs`）。
- 离屏结果不替代 Windows 真窗口、拖放、IME、托盘、UIA/AccessKit 和发布包的验收，见 [设备矩阵](./nana-device-matrix.md)。

## 壳层视图同步

`ShellViewModel` 是唯一状态源。数据流是 `ShellMessage → reduce → 服务副作用 → ShellView::sync`（`src-nana/src/shell/view_host.rs`）。

- 骨架（AppShell、标题栏、工作区、浮层层）只挂一次。内容分侧栏、主区、浮层三块，都常驻，同步只写信号和 Store。主区按 `RouteKey` 切换路由分支，分支在进入路由时建一次。
- 还会整块换的只有浮层：按 `OverlayIdentity` 换块。
- 对话框都是 NanaUI `Dialog` / `ConfirmDialog`（`src-nana/src/shell/view_part_overlay/dialog.rs`），常驻在浮层层下，靠 `open` 开合，换下的放完退场才卸。距顶、最高、圆角、分区、遮罩和开合动效由主题配方给出（`src-nana/src/appearance.rs`）。
- `reduce` 和 `mark_surface_dirty` 都把 `ShellViewModel::revision` 加一。`prepare` 看到版本或工作台排法变了才整体同步；指针手势进行中、只有填充过渡、底栏悬停或播放推进的帧只写热信号（`hot.rs`）。

分块、路由、浮层会话、全局状态区和把一块区域改成常驻的步骤见 [壳层绑定式视图](./nana-shell-view.md)。

## 服务和宿主事件

- 领域代码在 `src-backend`（crate `momobako-backend`，含领域服务 `services` 和应用服务层 `app`）。Nana 宿主和 Eagle 来源插件（`External/Plugins/source-eagle-library`）都依赖它，领域代码不依赖界面框架。
- `NativeServices::start`（`src-nana/src/services.rs`）在 `app_paths.rs` 定下的服务目录启动一份 `RepositoryRuntime`（`start_at`），日志器起来以后由 `plugin_host.rs` 同步随附插件、设置外部程序目录、加载插件并装上插件宿主，再把资源库查询、文件浏览、交互、管理、插件、系统和 Mutsuki 任务这些应用服务（`momobako_backend::app`）都绑在它上面。壳层只经这些应用服务调领域。启动失败时窗口进错误页（`initialize`），`NativeServices` 销毁时关掉 Runtime 的辅助进程。
- 归约留下的副作用由派发层 `src-nana/src/dispatch/`（每个表面一个子模块，入口都叫 `effects`）交给领域服务，结果作为 `ShellMessage` 回到归约。NanaUI 的任务工作线程在 `catch_unwind` 里跑任务：任务 panic 时线程不退出，但这个任务的结果消息丢掉、只记一条 `host.task_panicked` 故障，等着结果的状态收不到交回。所以所有派发点都经 `src-nana/src/dispatch/task_guard.rs` 的 `spawn` / `spawn_service` 排任务，每个派发点只交代做什么和失败时交回什么：任务 panic 时在任务里接住、记进标准错误和系统日志（`taskPanicked`），任务排不进去（队列满、宿主停了）或服务没起来时当场经事件循环送回，三种都按失败交回，等着结果的状态（首屏启动、读取中、处理中、对话框的处理中）照常收尾（设置包和播放器类型失败照样进工作区，首屏启动前四步失败停在启动页给「重试」）。失败消息经事件循环到达，排在正在归约的这条消息之后。测试 `task_guard::tests::every_task_goes_through_the_guard` 扫描源码，直接调 `run_task` 的只能是 `dispatch/task_guard.rs` 自己。缩略图解码在任务里逐张接住 panic，一张解不开不连累同一批的别的。
- 宿主事件边界在 `src-backend/src/services/host_events.rs`：`HostEvent`（日志记录、资源库结构更新）和 `HostEventSink`。Nana 用 `host_event_channel` 接收，`NativeServices::pump_host_events` 在独立线程里把事件转成 `ShellMessage::Host`。插件经 SDK 写的日志随这次插件调用的结果交回，后端收下结果时写进系统日志（`src-backend/src/services/plugin_events.rs`），和别的日志一样经日志记录事件进日志页。Mutsuki 任务运行时只存快照、不发变化通知，`NativeServices::watch_tasks` 另起一个线程每 250 ms 读一次（`src-nana/src/task_watch.rs`），排队、运行和取消中的任务有变化才发 `ShellMessage::TaskProgressLoaded`，服务销毁时线程退出。日志合并、启动日志和结构更新后的静默重读见逻辑矩阵的「宿主事件」。
- 宿主请求在 `src-nana/src/host_api.rs`。外部打开和目录揭示（`OpenExternal`）、拖出和最小化到托盘（`HostInputRequest`）由 `host_bridge::perform` 执行，每次执行都清空队列；目录揭示交给 NanaUI 的 `reveal_in_file_manager`（文件在所在文件夹里选中，文件夹直接打开，路径不存在时报「路径不存在」），不再自己拼 `explorer /select,`；关闭确认是浮层里的确认框，只看 `InputState::pending_close`，不经宿主请求；窗口最小化、最大化和关闭经 `host_api::WindowCommand` 换成 Nana 平台命令。系统文件对话框直接排成 Nana 平台的 `WindowCommand::OpenFileDialog`，编号在 `src-nana/src/shell/input/support.rs`。

## 已经接通的能力

下文的「Windows 非测试构建」指 `cfg(all(windows, not(test)))`：只有单元测试构建（`cfg(test)`）不开声卡、不注册系统媒体会话。代码路径都在 `src-nana/src/shell/` 下，另有说明的除外。

- **启动**：四步依次读资源库列表、同步仓库（`PROTOCOL_REPOSITORY_SYNC`）、读仓库摘要、读首屏目录；缺失仓库和空列表不进同步。照 Vue 先打开上次打开的资源库（`last-repository.json`），它不在列表里时打开第一项；读完摘要（缺失仓库是选中时）记住这次的仓库，列表空了清掉。失败停在当前步，保留已完成的步骤，给「重试」；读完首屏目录（空库、缺失仓库是选定以后）照 Vue `await loadSettingsData()` 停在第 4 步「加载应用配置、插件设置和首屏辅助数据。」，等设置包和插件列表到了以后读的播放器类型都回来（失败也算）才进工作区，进来时来源动作、库类型快捷方式和新建播放集都已可用；等的这段外面来的结构更新照常静默刷新。启动页显示最近 8 条加载日志，条目和明细照 Vue `emitStartupLog`。侧栏在同步以后（读到摘要时）才绑定仓库、读目录树。完整同步过的资源库（`RepositorySummary.synced`）跳过第 2 步，先显示上次的内容，读完首屏目录再在后台同步：状态区写「正在同步仓库状态」，同步结果说有变化才静默重读，失败写进状态区，换走时取消（`src-nana/src/shell/workspace/quiet_sync.rs`，换仓库也一样）；新建、导入、附加、重定位和手动刷新照旧先同步。见 `src-nana/src/shell/workspace/launch.rs`（启动流程）、`src-nana/src/shell/workspace/startup.rs`（步骤条和加载日志）、`route_startup.rs`；工作台状态和主区在 `workspace.rs`，缺失仓库的动作和删除资源库对话框在 `src-nana/src/shell/workspace/missing.rs`。
- **换仓库和刷新**：照 Vue `selectRepository` / `loadRepositories`（`src-nana/src/shell/workspace/switch.rs`、`workspace_flow.rs`）。
  - 换到别的仓库（切换列表、附加或新建资源库成功、删除当前仓库后选下一个、搜索命中在别的仓库、刷新后当前仓库已不在列表里）：回到启动页、收起侧栏，从「切换资源库」走「扫描资源库文件 → 读取仓库摘要 → 读取首屏目录」；不写首屏启动日志、不重读设置包；目标缺失时直接进缺失页。失败停在启动页给「重试」，重试是完整的首屏启动。上一个仓库的条目、选择、预览、搜索和侧栏内容在活动仓库变了的那次归约里清掉。
  - 同一个仓库（来源动作完成后的刷新、缺失页「刷新」、切换列表选当前仓库、重定向成功）：先同步，再读摘要、重读当前目录（读失败退回根目录），侧栏在后台重读；整轮状态区写「正在同步仓库状态」，失败写进状态区，不回启动页。从刷新进来时先重读资源库列表。
- **侧栏**：仓库切换弹层（切换、添加资源库、删除当前资源库），仓库头是 NanaUI `Popover` 的触发器：点击、Enter 或空格打开切换列表，Tab 进到列表、上下键在项之间走，点外面、Escape 和再点仓库头收起，收起后焦点回到仓库头（提交中点外面和 Escape 不收起），见 `src-nana/src/shell/sidebar_view/popover.rs`；快捷方式（全部、未分类、未标签、最近使用、继续、回收站）带计数，「继续」没有未完成的条目时不写数字，预览、播放和「打开」记下访问以后「最近使用」的计数当场更新、「清空记录」当场归零（`library.rs`、`src-nana/src/dispatch/library.rs`），以及快捷访问；文件夹树和智能文件夹树是按显示顺序展开的扁平行，文件夹悬停 450 ms 打开；文件夹行的右键菜单（打开、新建子文件夹、重命名、删除；菜单键和 Shift+F10 也能打开，焦点落在首项，和文件右键菜单同一份实现 `context_menu.rs`）；文件夹新建、重命名、删除，智能文件夹新建、编辑、删除（新建以后打开它，编辑以后重查正在看的，删掉正在看的回到文件面板；文件页头写正在看的智能文件夹名和结果摘要，`src-nana/src/shell/sidebar/smart_flow.rs`），播放集新建、打开、播放、删除（新建对话框的类型和「播放」能不能点看读回的播放器类型）；「刷新文件夹树」同步整个仓库再重读（`tree_sync.rs`、`src-nana/src/dispatch/sync.rs`）；顶部的全局状态区显示没有就近显示的失败、读取中和同步进度（`status.rs`）；折叠和宽度（220–480，默认 276）写进 `sidebar.json`；启动和换仓库绑定侧栏时照 Vue 在后台读仓库动作和硬链接候选，有仓库动作时多一个「动作」入口，有没确认的硬链接候选时弹出确认。见 `sidebar*.rs`、`view_part_sidebar.rs`。
- **文件**：文件页用 `each_virtual` 按视口建行，还没有缩略图的本地文件浏览时逐条请后端生成（`src-nana/src/shell/files/ensure.rs`），缩略图只解码挂着的、纹理只登记一次（上传前按线性光预乘 alpha），滚出视口的超过 240 张按最近最少使用回收（`thumbnail_host.rs`、`thumbnail_cache.rs`），瀑布流、段落、版面、自适应、网格、列表六种布局和缩略图大小写进 `file-display.json`。单击选中，Shift 单击从锚点选一段，Ctrl / Meta 单击切换（Vue `selectionModeFromEvent`；修饰键由宿主在输入路由完以后记下，`window_host::note_modifiers`），右侧详情跟着主选中项看元数据；双击或右键「预览」进预览页。工具栏有「建文件」和导入（文件夹、ZIP、Eagle 复制或剪切），回收站里有「还原所有项目」「清空回收站」；工具栏「导入」是菜单按钮，ArrowDown / ArrowUp 打开导入菜单、焦点落在首项或末项；右键菜单（卡片上的菜单键和 Shift+F10 也能打开，焦点落在首项）有预览、打开、定位、还原、复制到、加入播放列表、缩略图（刷新、自定义）、重命名、删除和来源插件的条目动作（`entry_actions.rs`：清理缓存、重新获取播放资源和下载带本地缓存目录 `managedCacheRoot`；下载分到本地和到其他资源库，到本地时目录里已有的同名文件插件保留、不覆盖并报出条数，到其他资源库先选目标资源库、下载完导入并同步目标（目标里已有的同名文件保留、跳过并报出条数；插件写在宿主给这次下载新建的暂存目录里，导入完清掉，导入失败时留着并在日志里写明位置），`src-nana/src/shell/admin/source_target.rs`、`src-nana/src/dispatch/download.rs`；插件报告部分条目失败时状态区写失败的条数、每一条的原因写进系统日志，`src-nana/src/shell/admin/source_download.rs`；来源认证或本地缓存不可用时禁用并写原因）；条目可以拖进文件夹移动，可以框选（按下时按着 Ctrl / Meta 并进原来的选择）；有硬链接候选时弹出确认。仓库导出并进了取用（`shell/take.rs`）：选中的和整个资源库都能导到文件夹或 ZIP，Git 推送和加密压缩包没有保留。见 `route_files.rs`、`files_*.rs`。
- **预览**：预览页按扩展名分派（`src-nana/src/shell/inspect/support.rs`）。图片按 EXIF 方向摆正，SVG 由 NanaUI 带着的 resvg 画成最长边 2048 的位图，任一边超过 8192 时按比例缩到以内（`thumbs.rs`），在产品窗口里经宿主纹理槽 `file-preview` 用 `GpuTextureView` 显示（视频用 `Video`）；文本和 Markdown 都按等宽原文显示前 768 KiB；WAV 用自有解析（整数 PCM 8/16/24/32 位、浮点和扩展格式），MP3、FLAC、Ogg、Opus、M4A、AAC、AIFF、MKA 用 symphonia（Windows 上 M4A、AAC、Opus、MKA 先用媒体基础），Windows 上 WMA 和其余视频容器用媒体基础（`src-nana/src/shell/inspect/support/video_preview/mf.rs`），未压缩和 MJPEG 的 AVI 用纯 Rust（`src-nana/src/shell/inspect/support/video_preview/avi.rs`），样本统一换成 16 位、三个以上声道下混成立体声（`src-nana/src/shell/audio_decode/pcm.rs`），视频画面进同一个纹理槽；音视频边读边解（`src-nana/src/shell/player/stream.rs`，见[架构](./architecture.md#streaming-playback)），打不开时才整段解进内存，那时有上限（视频画面长边 320、约前 5–7 秒，只有音轨时 1 GiB），到上限时播放条第二行写「只解出前 m:ss（全长 m:ss），之后的部分暂不能播放」；压缩包不在预览页里打开，当文件夹翻（`src-nana/src/shell/archive_page.rs`），由插件列目录和取文件；PDF 按页树数页、画每页内容流里的文字或扫描页的图片、可翻页，画不出来的页也能翻过去（渲染器以后换）；Office 的 Open XML 和 OLE 文件抽文本；OBJ、glTF、GLB、STL、3MF、VRM 能取出三角形时软件光栅、可旋转缩放，FBX、BLEND 只报文件头（`native_preview*.rs`）。PDF 页、模型光栅和图片幻灯片的帧编码成 PNG 画进预览框（`src-nana/src/shell/inspect_view/page.rs`、`src-nana/src/shell/inspect_view/body.rs`），不上传宿主纹理；`file-preview` 只在预览框这一帧画它时上传（预览页开着、画的是图片或视频画面，`inspect_preview_body::wants_preview_texture`），单击只选中时预览页藏着，不传。读不出、解不开时就近写原因：音频写在作品页（`src-nana/src/shell/work_page.rs`）当前那一轨里，别的写在预览框里。网易云这类来源资源库里的在线单曲（`is_virtual`，本地没有文件）先经 Mutsuki 协议 `momobako.playback.prepare` 让来源插件把音频准备到本地缓存，再读交回的本地文件解码（`src-nana/src/dispatch/playback_source.rs`、`playback_prep.rs`）：准备中写「正在读取…」，失败写来源的原话并给「重试」，结果按代次丢弃。单击只在右侧详情里看元数据，不读预览内容、不准备播放源。预览读好以后照 Vue 记访问。
- **元数据**：右侧详情和预览页共用一块元数据编辑：注释、链接、评分和标签可以改，自定义字段只读显示；草稿变脏 260 ms 后自动保存（`update_asset_metadata`，带 `expected_version`，只写改过的字段，按原始类型），换选和回到目录前先存上一份，画面上没有保存按钮；版本冲突时保留本地草稿，给「采用服务器版本」；保存读回的素材换进文件行，改了标签时静默重读仓库摘要。标签菜单是挂在标签片末尾「+」上的 NanaUI `Popover`，列仓库的标签分组和整个资源库用过的标签。元数据上面依次是类型插件画的信息块（`contributes.ui` 的 `inspector`，画过的字段不再列成自定义行）和「补全」：选来源、填编号点「查找」，或读取文件信息、导入 JSON，候选存进当前文件的 `providerCandidates`，「写入信息」按原类型写回，「用作封面」存成缩略图；来源按素材类型匹配插件。成组素材的预览页下方有同组列表，带进度和缺集（音频是作品页的曲目）；ASMR 文件在列表上另有一行摘要。见 `src-nana/src/shell/files_view/detail.rs`、`inspect_metadata_*.rs`、`completion*.rs`、`group_list*.rs`、`plugin_ui/blocks.rs`。
- **搜索**：标题栏搜索框打字出建议，选了才成为条件（`finder_view.rs`、`inspect/search/finder.rs`）；条件的结果是文件网格，停下打字 250 ms 后数一次照原文找有几项；格式、形状和高级条件在同一个浮层的「更多条件」里，插件登记的库类型快捷方式（ASMR 等）也在那里（`inspect_shortcuts.rs`）；在全部资源库里找时调 `search_assets`，结果列在搜索面板（`route_search.rs`），点结果回到文件页并选中。
- **播放**：播放条和预览共用一份 `PlaybackSessionState`，预览里解得开的音视频接管播放条（`src-nana/src/shell/player/preview.rs`）；声音、画面和时钟都在流式会话里，Windows 非测试构建经 WASAPI 出声；流式会话打不开时退回旧的内存游标和 winmm（`src-nana/src/shell/player/wav_player.rs`）；注册系统媒体传输控件（`system_media.rs`）。侧栏绑定仓库时读播放集列表，新建、删除以后换上返回的整份列表，侧栏和播放器共用这一份（`apply_playlist_list`）：播放器据此读成员索引（文件右键「加入播放列表」），存下的会话所在的播放集在列表里、播放器类型也认得时读它的详情来恢复；新建以后照 Vue 接着点开它；右键加入、移出或按路径加入以后重读播放集列表和成员索引，点开的那张有条目进出时一并刷新（`src-nana/src/shell/player/reduce.rs`）。点开侧栏的播放集进播放集页，条目用 `each(..).container(ReorderList)` 建，可以拖动排序、移除，双击行从这一条播放；当前项只读、只解这一条（`src-nana/src/shell/player/clip.rs`、`src-nana/src/dispatch/player.rs`），在线条目先准备播放源，切曲、停止、换仓库按代次丢弃晚到的结果，准备失败时次行写原因、「播放」可点重试；图片幻灯片有停留时长和适应 / 填充。会话写进 `playback-sessions.json`。见 `player*.rs`、`route_playlists.rs`。
- **继续**：影片和所有音频的播放位置经 `record_progress` 写进进度表，不再写元数据（`playback_progress.rs`、`src-nana/src/dispatch/progress.rs`）；开始播放、进度每走 5 秒或每隔 15 秒、暂停和放完时写，到 95% 算完成，同一个文件一次只有一次写入在途，写失败记系统日志、不打断播放。打开没完成的文件，或者在播放列表里点名播放它，从上次的位置接着放；已完成的从头放，自动切曲和上一首、下一首也从头放。侧栏「继续」页列出没完成的条目，按扩展名分影片、音频和书，右键可以标为已完成或从头开始（`continue_list.rs`、`route_continue.rs`）。从上次位置接着放时，播放条或作品页当前那一轨里写「上次停在 m:ss，已接着播放」。没有 EPUB 阅读界面，书的进度只能来自已有数据，「继续读」走现有的打开方式。
- **设置**：侧栏「设置」和缺失仓库的「打开来源设置」都进设置页（`ShellMessage::OpenSettings`、`admin::open_settings_page`），后者照 Vue `?plugin=` 展开来源插件的设置。设置页有音频播放、外观（主题、圆角，改了立即生效）、仓库服务、外部素材接入（「连着的程序」的入口，见 `shell/clients.rs`）、插件管理、缓存和 API 设计。主题有暗色、浅色和跟随系统（默认）三档，写进 `settings.json`：同一时刻只写一次，晚到的保存和读取结果不盖掉刚改的值（`settings::SettingsSync`）；圆角写进 `corners.json`。在设置页上选面板（底栏「拓展」「日志」、侧栏「动作」、标题栏搜索）离开设置页。见 `route_settings.rs`、`src-nana/src/shell/admin/settings_view.rs`。
- **插件**：首屏启动第 4 步照 Vue `loadSettingsData` 读一次设置包（插件、钩子记录、缓存、API 设计和外部连接），读回来以前停在启动页；打开设置页、插件面板「刷新」时再读；插件列表换新以后重读播放器类型（`list_playlist_players`），新建播放集的类型、播放器贡献和插件类型的播放集能不能播都从这里来。插件管理面板（设置页和拓展页都有）分组和搜索，能启停、从压缩包安装（编号 2 的文件对话框）、确认后删除、编辑和重置清单声明的设置字段（单行字段回车或失焦保存，JSON 字段失焦保存）、打开插件目录（打开了才提示已打开）；来源插件的扫码登录画二维码（`src-nana/src/shell/admin/source_page.rs`）。拓展页的 API Playground、文件导入、Eagle 导入是原生页面。见 `src-nana/src/shell/admin/plugin_card.rs`、`src-nana/src/shell/admin/plugins_view.rs`、`src-nana/src/shell/admin/tools.rs`、`src-nana/src/shell/admin/tool_native.rs`、`src-nana/src/shell/admin/api/view.rs`。
- **日志**：日志页按级别、来源和关键字筛选，可以暂停追踪、清空；页面主体和日志列表都能滚，列表在筛选下面分走面板剩下的高度、最矮 72（有意小于 Vue 的 360，矮窗口里追踪时最新一条不用滚页面就看得到），窗口放得下时只有列表滚（`route_admin.rs`、`src-nana/src/shell/admin/logs_view.rs`）。日志、拓展和动作面板没有资源库时也能进（Vue 的这几个面板不要求仓库，没有筛选栏）。每次切到日志面板照 Vue 读最近 200 条历史日志（读的时候手上没有日志就写「正在加载系统日志」），之后经宿主事件合并新记录。
- **任务**：侧栏底部的「任务」是 NanaUI `Popover` 的触发器，打开任务弹层（面板在 `src-nana/src/shell/admin/view.rs`），列出当前的仓库操作和宿主观察到的运行中任务（排队、运行和取消中，结束就拿掉；Vue 只列仓库操作）。后台任务按协议写中文标题（同步资源库、准备播放、生成缩略图……），仓库操作那一行已经表示的任务（加载资源库的同步、复制文件的复制……）不再单列；「任务」右上角的计数是去重以后的行数。弹层里没有取消按钮，Vue 的 `TaskPopover.vue` 也没有；点弹层外面、头部的关闭按钮和 Escape 都关掉它，开合和焦点归还由框架负责。
  - 仓库操作只有一个槽位（`repo_operation.rs`，Vue `operationProgress`）：最后开始的操作占着它，旧操作的更新和完成不再生效；等待时每 220 ms 往上爬到 88，完成停在 100% 再过 180 ms 收起，失败立即收起。
  - 每一行进度条的宽度照 Vue `.progress-bar__fill` 按 0.18 s 过渡到新值，减少动态效果时直接跳到新值（`progress_fill.rs` 的 `ProgressFills::set_rows`）。NanaUI 的 `Progress` 收到新值直接画到新值，`El::animate` 和样式表的 `transition` 又只作用在节点自己的透明度、变换、像素宽高和颜色上，填充不是单独的节点，所以这一段过渡留在壳层里。
  - 出这一行的操作：加载资源库（换仓库、刷新）、挂载资源库、创建资源库、重定向资源库、刷新文件树、来源下载，复制、移动、导入、ZIP 和 Eagle 导入、多选删除和还原，以及非静默的读目录（「读取目录」「读取回收站」「读取文件树」：回收站和快捷访问、刷新时重读目录、仓库动作完成后的重读、搜索命中所在目录）。点文件夹、双击进入和面包屑在 Vue 里是静默读取，不出。见 `operation_row_tests.rs`、`workspace_switch_tests.rs`。
- **键盘和焦点**：弹层和菜单都是 NanaUI 原生控件：「导入」是 `ActionMenu`，仓库头、「任务」和标签菜单是 `Popover`，Enter 或空格打开，收起后框架把焦点还给触发器；文件卡片和文件夹行上的菜单键和 Shift+F10 打开右键菜单（`AnchoredActionMenu`），焦点落在首项。菜单项首尾相接，Enter 执行，Escape 关掉。对话框、弹层和菜单关掉以后按同一条规则交还焦点（`focus_return.rs`）：回到打开它的控件；它随菜单、弹层收起了，回到菜单、弹层的主人（文件条目、文件夹行、仓库头、「导入」）；被删掉了，回到它那一片里选中的项或第一个能聚焦的控件；自己弹出来的硬链接确认回到文件列表里的条目。对话框在刷新时才关上，每帧画完以后（`presented`）补还。各对话框和弹层还到哪见 [壳层绑定式视图](./nana-shell-view.md) 的「焦点归还」。
- **宿主操作**：标题栏的最小化、最大化、关闭；关闭行为按设置确认、退出或最小化到托盘（`src-nana/src/window_host.rs`）；托盘用 NanaUI 的 `install_tray`，选中的菜单项经菜单激活队列转成壳层消息（`src-nana/src/tray.rs`）；主窗口几何由 NanaUI 持久化，下次启动建窗前恢复；打开和定位启动系统程序；拖出文件在 Windows 上用 `drag` crate（`src-nana/src/drag_out.rs`）；剪贴板读写系统剪贴板（`src-nana/src/clipboard.rs`）；文件区和空库页接收系统文件拖入（`input::accept_file_drops`）；Escape 由运行时交给激活的对话框，其余按 `escape_layer` 关最上面一层。

## 还没做或要靠设备验证的部分

### 接线缺口

归约和服务派发已经写好、但产品界面触发不到的路径，以及 Vue 有、Nana 还没接上的反馈：目前没有。

### 设备验证和其它

- **IME**：输入法组合期间延后重挂和换块（`ShellPart::composing`），由单测覆盖；真窗口里的中文输入法没有验收。
- **真窗口**：窗口几何恢复、关闭行为和托盘在真窗口里的效果没有验收；测试只断言排出的窗口命令和宿主请求，不开真窗口。
- **拖放**：拖入的放置决定由输入归约测试覆盖，拖出调用系统拖放；和资源管理器之间的真实拖放没有验收。
- **托盘**：Windows 是通知区图标，macOS 是菜单栏图标，Linux 走 StatusNotifierItem；桌面不支持或其它平台没有托盘，最小化到托盘按失败报出；点击和菜单没有在真窗口里验收。
- **流式播放**：媒体基础按路径解码、WASAPI 出声和换设备只在 Windows 上有，要过的项目见[流式播放真机验收](./nana-streaming-acceptance.md)。
- **旧的内存播放器出声**：暂停后继续、播放中改音量的出声位置和音量，测试只核对游标交给声卡的起点帧和音量（测试构建不开声卡）；多声道下混、24 位和浮点 WAV 在真声卡上的效果没有验收。媒体基础的音轨读取和截断说明有测试走真实的源读取器（WAV、AVI 当容器），m4a、mp4 这些真实容器没有验收；本机没有 Ogg 的字节流处理程序时 Opus 解不开。
- **UIA/AccessKit**：`hosted` 带 AccessKit 平台适配器；测试只读 NanaUI 自己的无障碍树，读屏器看到的结果没有验收。
- **发布包**：发布流程（`.github/workflows/release.yml`）改用 NanaUI 的 `nana-packager` 打 `momobako-nana`，不再调用 tauri-action：dist 配置编主程序，打安装版布局和便携版两个 zip，各自 `validate`，便携版再跑 `validate --run --tamper-suite`，发到草稿 Release。本地用 `yarn nana:build`、`yarn nana:package`，见 [Nana 发布包](./nana-packaging.md)。没有安装程序（NanaUI 还没有安装包后端）和代码签名；没在干净的 Windows 上验收：没装 VC++ 运行库时能不能启动、解压到只读目录（例如 `Program Files`）以后数据是不是都落在用户目录。CI（`ci.yml`）分开跑 `yarn test:backend`、`yarn verify`、插件 build/package、`yarn nana:build` 和 `yarn nana:package --dry-run`，另有一个 Linux 任务跑桌面端单测；不执行完整发布打包。
- **全局快捷键**：没有实现。删掉的 Vue 和 Tauri 端（提交 `1948ed9` 的 `src/`、`src-tauri/src`）也没有注册全局快捷键，宿主请求里不留占位变体。
- **插件不带界面**：插件前端（设置页、工具页、预览、播放器的 Vue 组件）已经删掉，插件只剩后端形态，见 [API 设计](./api-design.md) 的 Plugin API。插件设置只画清单 `contributes.settings.fields` 声明的字段；工具页来自清单的 `contributes.toolPages`，三个内置页面画原生页面，宿主没有的工具页只画页头和「MomoBako 没有这个工具页：插件只能打开内置的工具页，不能自带页面。」（`src-nana/src/shell/admin/tools.rs`）；预览由内置视图按扩展名绘制（`native_preview::builtin_view`），认不出的扩展名照 Vue 没有预览插件时一样只画缩略图或类型图标；只有播放器贡献、扩展名又不是音视频或图片的条目写「暂不支持播放 {扩展名} 文件」（`src-nana/src/shell/player/clip.rs`）。
- **NanaUI 版本**：11 月 20 日的 main。从 10 月的版本升上来时，按 NanaUI 的新语义改过三处：绝对定位按最近的定位祖先和它的内边距盒算（NanaUI #200），所以盖在行和卡片上的点击层、角标、浮层的容器都写明 `position: relative`；无障碍树的 `bounds` 改成相对父节点，测试找点击位置用 `project_accessibility_in_viewport`；主区外框以借用（`WorkspaceRegionSlot::borrowed`）放进工作区，侧栏折叠时挪出来，写回自己的样式。

逐项的设备验收要求见 [设备矩阵](./nana-device-matrix.md)。

## 怎么验证

| 命令 | 覆盖 |
| --- | --- |
| `cargo test -p momobako-nana` | 全部单测（状态机、投影、`view_harness` 的增量同步和新挂对照）和 `src-nana/tests/` 下的四个集成测试 |
| `yarn test:nana:offscreen` | 离屏验收证据，等于 `cargo test -p momobako-nana --test offscreen_acceptance -- --nocapture` 再存日志，见 [离屏验收证据](./nana-offscreen-evidence.md) |
| `cargo test -p momobako-nana --test live_visual`、`--test live_surfaces` | 实况视图的布局、点击和输入 |
| `NANA_SCENES=… NANA_SIZES=… NANA_THEMES=… cargo test -p momobako-nana --test scene_shots -- --nocapture` | 按场景名出截图和节点清单，场景定义在 `src-nana/src/shell/acceptance*.rs` |
| `cargo check -p momobako-backend -p momobako-nana --all-targets --locked` | 共享领域边界和原生界面的编译，`yarn verify` 的最后一步 |
| `yarn deps:check-git` | `Cargo.lock` 里的 Git 依赖提交都在上游默认分支上；例外登记在 `scripts/check-git-deps.ts`。要联网，CI 单独跑 |
| `yarn test:backend` | `momobako-backend` 单测，等于 `cargo test -p momobako-backend --locked`，不在 `yarn verify` 里 |
| `cargo test -p momobako_source_netease_cloud_music`、`-p momobako_mutsuki_plugin_sdk` | 网易云来源插件（下载落盘不覆盖、暂存目录、错误原因）和插件 SDK（调用结果带回插件日志）；插件都是根 workspace 成员，用根目录的 `Cargo.lock` |
| `yarn verify` | Node 脚本类型检查、vitest（工具链、打包、文档和插件清单）和上面的 `cargo check`，不跑 `momobako-nana` 的测试 |
| `yarn nana:build`、`yarn nana:package` | dist 版主程序，打安装版布局和便携版、`nana-packager validate`、便携版自检，见 [Nana 发布包](./nana-packaging.md#本地打包) |

Vue 界面已经删掉。还要和 Vue 对照时，在提交 `1948ed9` 的检出里用本机的 `tmp/vue-mock`（`tmp/` 被 git 忽略，不在仓库里）：模拟 Tauri IPC，在无头 Edge 里渲染那份检出里 `src/` 的真实页面，和 Nana 用同名场景、同一份夹具。做法见已归档的 [Nana 与 Vue 对照](./archive/nana-vue-parity.md#对照方法)。

颜色和字号以 `src-nana/src/theme_map.rs` 为准，组件目录以 `src-nana/src/capability.rs` 为准。
