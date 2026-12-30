# 壳层绑定式视图：分块和改常驻的约定

壳层用 NanaUI 的绑定式视图：树只建一次，状态放进信号或 Store，绑定只改自己写的那个字段。还整块换的只剩浮层按身份换块。这篇写分块的结构，以及把一块区域改成常驻时要做的事。总体数据流见 [迁移边界](./nana-migration.md) 的「壳层视图同步」。

## 分块和各自的文件

`ShellView`（`src-nana/src/shell/view_host.rs`）只做调度：写热信号和标题栏，按同一套流程调三块内容，再把侧栏和主区的根放进 AppShell 和工作区的槽位；浮层块自己把各块放进浮层层。三块都实现 `ShellPart`（`view_part.rs`）：

| 方法 | 做什么 |
| --- | --- |
| `signals(model)` / `new(signals)` | 常驻的信号和 Store，在骨架的挂载闭包里建，跟骨架一起回收，整块重挂时不重建 |
| `root()` | 放进骨架槽位的根节点，这块没有内容时为 `None` |
| `mount(cx, model, mode)` | 首次挂载，或工作台排法变了时调用，不等输入法组合。侧栏只在第一次排成工作台时建；主区外框只建一次，换排法时记下焦点和滚动交给 `Swap`。挪位置由 `ShellView::place` 和 `PrimaryPart::hold_solo` 做 |
| `sync(model)` | 只写本块的信号。每次整体同步都调，组合输入中也调 |
| `needs_remount(model)` | 有没有必须重挂才能跟上的变化 |
| `remount(cx, model)` | 重挂需要重挂的部分 |
| `composing(document)` | 焦点在本块里、输入法还有预编辑：这时 `ShellView` 把重挂记成延后，组合结束后的下一帧补挂 |

重挂换下来的旧内容和要找回的焦点、选区、滚动放进 `Swap`，等新根放进槽位以后由 `ShellView` 收尾。

| 块 | 模块 | 切换 | 现状 |
| --- | --- | --- | --- |
| 侧栏 | `view_part_sidebar.rs`，投影在 `src-nana/src/shell/view_part_sidebar/project.rs` | 无 | 常驻：`SidebarSignals`（几个信号加播放集、文件夹树、智能文件夹树三份 Store）建在骨架作用域里，同步只写变了的；第一次排成工作台时建，收起时跟着工作区停放，展开时原样回来 |
| 主区 | `view_part_primary.rs`，路由在 `route_*.rs` | `dynamic(RouteKey)` | 所有路由（启动、文件、缺失仓库、空库、搜索含空库搜索、设置、日志、拓展、动作和播放集页）都常驻；播放条共两处：预览页底部（看图和音频没有）、播放集面板底部，都用 `player_view/bar.rs` 的 `player_bar`，露出来的那一处用 `when` 建；别处是侧栏最下面的迷你条（`player_view/mini.rs`） |
| 浮层 | `view_part_overlay.rs` | 按 `OverlayIdentity` 换块 | 常驻：浮层层一直在 AppShell 的 overlay 槽位里，各块按身份换进换出；身份不变时只经会话写信号；对话框走统一框架，靠 `open` 开合，换下的放完退场才卸 |

并行改区域时各改各的文件：

- 浮层和对话框：`view_part_overlay.rs`（`overlay_branch` 里自己那种浮层的分支，身份的结构见 `OverlayIdentity`），对话框框架 `src-nana/src/shell/view_part_overlay/dialog.rs`、`src-nana/src/shell/view_part_overlay/dialog/form.rs`，会话 `src-nana/src/shell/view_part_overlay/session.rs`，以及 `src-nana/src/shell/sidebar_view/dialogs.rs`、`src-nana/src/shell/sidebar_view/dialogs/smart.rs`、`src-nana/src/shell/sidebar_view/popover.rs`、`src-nana/src/shell/admin/view.rs` 的任务弹层、文件和文件夹两种右键菜单（共用 `context_menu.rs`，条目在 `src-nana/src/shell/files_view/menu.rs`、`src-nana/src/shell/sidebar_view/tree.rs`）、`workspace_dialogs.rs`、`src-nana/src/shell/workspace_dialogs/export.rs` 等浮层视图。
- 文件页和详情：`route_files.rs` 和 `files_*.rs`、`inspect_*.rs`。
- 侧栏和其余路由：`view_part_sidebar.rs`、`sidebar_*.rs`，以及 `route_search.rs`、`route_playlists.rs`、`route_settings.rs`、`route_admin.rs`、`route_startup.rs`、`route_missing.rs`、`route_empty.rs`；首页外框和滚动主体在 `route_home.rs`。

`view_host.rs` 和 `view_part.rs` 不必动。`view_part_primary.rs` 里只改自己路由那一行：`route_view` 和 `RouteSignals`。

## 主区的路由键和分支

`RouteKey` 是身份键：启动状态、设置页、区域（有仓库、丢失、空库）和工作区面板合起来决定主区显示哪种页面，它本身就是 `dynamic` 的键。`ShellPage` 只有设置页参与路由，播放集页这类页面身份只给验收场景起名。所有路由都常驻：

- 分支只在进入路由时建一次，之后 `sync` 只写 `RouteSignals` 里它的信号。分支在刷新时由 `dynamic` 建，拿不到 `&ShellViewModel`，只能读信号；热信号要显式传进去（`hot::current` 只在 `mount_detached` 建视图期间有值）。
- 换路由时同步只把新路由写进键，下一次刷新 `dynamic` 换出新分支。主区外框、路由容器、侧栏和浮层都不动。换走又在刷新前换回来时把键写回去，分支不换。

路由容器（键 `primary-route`）夹在外框和分支之间，`css!` 写成和 `Stack::fill_column(0)` 一样的排版，分支的样子和直接放在外框里一样。

工作台排法变了（收起或展开侧栏）时只挪位置，外框、分支和滚动都留着。外框只挂一次：有侧栏时它自己放进工作区的主区；主区独占时 `ShellView::place` 先让工作区放下它，`PrimaryPart::hold_solo` 再把它放进一层壳层底色（第一次独占时挂，之后留着），底色当 AppShell 的 body。

- 工作区放下外框时会把它停放，外框上还带着区域打的样式和无障碍补丁（区域底色、圆角、`primary` 的无障碍名），放进底色后让外框重新投影一次换回自己的；放回工作区时区域照常重打。
- 停放会清掉焦点。挪位置前 `mount` 在外框下记下焦点、选区和滚动，放好后由 `Swap` 收尾时找回；节点没换，找回的就是原来那个节点。输入法组合会被打断，和以前一样不等。
- 侧栏收起时留在工作区的资源区里，跟着工作区一起停放，照常写信号；展开时工作区回到 body，侧栏原样回来。
- 收起和展开的宽度过渡是工作区自己的区域过渡（`render::set_resources_collapsed`，NanaUI 按自己的动画时钟推进）：收起时资源区先在工作区里收到 0，`ShellView::stale` 等过渡走完才报排法变了、换成主区独占；展开时主区先回到工作区，`ShellView::sync` 在放好以后再让资源区从 0 展开。过渡期间工作区每帧重投影，会冲掉 AppShell 给 body 打的布局补丁，`prepare` 经 `ShellView::settle_workspace` 让 AppShell 重新投影补回。减少动态效果（`AppContext::reduced_motion()`）或工作区停放在树外时直接到位。过渡中读回的资源区尺寸不写进侧栏宽度（`window_host::sync_sidebar_resize`）。

### 搜索框和更多条件

搜索框是标题栏里的 NanaUI `Popover`（`finder_view.rs`）：框是触发器，里面有条件和输入框，面板挂在下面，所以面板开合不重建输入框。信号 `FinderSignals` 在标题栏的 `TitleSignals::finder`，其中「更多条件」是 `FilterBarSignals`，收着时不算候选和库类型快捷方式。状态和归约在 `inspect/search/finder.rs`，条件清单和标题在 `conditions.rs`，建议在 `suggest.rs`。条件生效以后 `sidebar::reveal` 按 `SearchRequestDraft` 查出一个没有名字的智能文件夹，文件页照常显示；只有在全部资源库里找才走 `search_assets` 和搜索路由。

### 首页外框

首页外框和纵向滚动主体只有一套：`route_home::{home_page, home_scroll}`，缺失仓库和空库页也用它；设置和启动页的整页滚动是 `route_home::scroll_route`。日志页和拓展、动作页一样用 `home_scroll`：面板（`admin::style::workbench_panel`）至少撑满主体，日志列表的基准高写定为最矮高度 72（`admin_logs_view::LIST_FLOOR`）、伸展分走页头、工具条和筛选以下的高度，自己滚动，追踪时 `follow_end` 绑在列表上；窗口矮到连 72 都放不下时主体滚动。里层滚动区只把自己的盒子算进外层的滚动范围（NanaUI `941df646d` 起），列表里的日志再多，放得下的主体也不滚。

## 改成常驻的步骤

以 `route_startup.rs` 为样板。

1. **投影**：写一个 `XxxView::project(model) -> Self`，`#[derive(Clone, Debug, PartialEq)]`，只放视图要读的值，按视图要显示的样子算好（文案、拼好的字符串、列表）。给 `project` 写单测：取值对，同一状态两次投影相等。
2. **信号**：投影按「谁一起变、谁读它」拆成几个信号，`XxxSignals::new(model)` 建在本块的 `signals()` 里（主区路由放进 `RouteSignals`），`write(view)` 对每个信号用 `try_set_if_changed`，值没变不触发绑定。
3. **视图只建一次**：文字和样式字段用 `.prop::<T, W>(信号或闭包)` 绑定；可有可无的一块用 `.visible(..)`，节点留着、不占布局，不改兄弟之间的间距（`when` 会多一个容器，空着也占一个间距）；结构真的要换时才用 `when` / `dynamic`。初值可以 `get_untracked()` 取，绑定在挂载时会再写一次同样的值。
4. **去掉整块重挂**：本块的 `needs_remount` 不看 ViewModel 版本，只在结构变了时返回真；主区路由在 `route_view` 里登记分支。
5. **测试**：见下文。

### Signal 还是 Store

- 几个平铺的值、读者不多：`Signal<T>`，`T` 是投影里的一段结构，绑定用 `move || sig.with(|v| v.field.clone())` 取字段。值变了以后读者重跑，按字段比较，没变的字段不打补丁，成本很低。
- 嵌套的状态，或者列表里每行的字段各自在变、行数又多：`store(..)` 加 `#[derive(Store)]`（壳层已开 `view-macro`），行用 `keyed(LogRowView::key).each(..)` 这样按行键建，行内绑定读 `item.title()` 这样的路径，改一行只重跑读这一行的绑定。整体 `set` 列表会让所有行的绑定重跑一遍再按字段比较，大列表写回时只改变了的项（`at(&key).set(..)`、`push`、`retain`）。
- 投影出的整份新列表写回 Store 时按键做差异：删掉没有了的、按位置插入新的、只改内容变了的，顺序变了再排一次；键重复时两边都只认第一行。侧栏的播放集、文件夹树和智能文件夹树，以及播放集条目、搜索结果、日志和插件面板共用 `row_sync::sync_rows`，删、插、排只通知列表本身，留下的行一个绑定都不重跑；文件页的卡片仓另有自己的写法（`src-nana/src/shell/files_view/board.rs` 的 `write_cards`）。新日志到达只建新的一行。管理页的行内绑定用 `admin::bind::row_text` / `row_flag`，读 `try_with`，行已经删掉时读默认值；侧栏和播放集的行直接读 `item.try_with(..)`。
- 行的类型不一定要派生 `Store`：行内绑定整行读 `item.try_with(..)`，也只在这一行变了时重跑。要按字段取下一层列表时（分组里的插件卡片 `group.cards()`）才派生。
- 不要把整个 ViewModel 放进一个信号。

### 列表和滚动

- 跟着数据增删的行用 keyed `each`，长列表用 `each_virtual`（文件页已经在用）。key 是身份：有 id 用 id。行的结构由某个状态决定时（启动步骤的圆标由状态决定）把状态放进 key，状态变了整行重建，别的行不动；没有 id 的行（启动日志）用「位置 + 内容」。
- `each(..).gap(n)` 的容器就是 `Stack::column(n)`，用它替换原来手写的那一列，不多一层节点。
- `dynamic` 和 `when` 的容器不能直接给一个 `Stack`；`each` 可以用 `.container(元素)` 把行直接建进给定的元素（播放集条目这样建进 `ReorderList`）。要替换一行有样式的芯片（筛选芯片行、结果行右侧）时用 `.horizontal(n)`，再用 `css!` 补上原来那个 `Stack` 写过的字段（`flex-wrap`、`justify-content`、`width`、`flex-grow` 等），改完跑 `scene_shots` 逐字节比较。竖排父容器里的 `dynamic` 容器不改排版：内容变了整块换、里面又没有可聚焦控件的小块（插件卡片的芯片、原因和四段）可以这样包，可有可无时再给容器 `.visible(..)`。
- 一行里固定几个、可有可无的块（日志卡片的来源芯片和元数据芯片）直接建出来，各自 `.visible(..)`，不用嵌套列表。
- 滚动容器写 key，并让 key 带上内容身份（例如 `workspace-page-scroll-{区域}-{面板}`）：换内容时从顶部开始，同一内容重挂时 `remount_state` 按键路径找回偏移。常驻以后滚动容器不再重建，偏移自然留着。
- 滚动条的尺寸、颜色和显隐都跟主题（`appearance.rs` 照 Vue 的 overlay 滚动条写），`ScrollView` 不写 `.scrollbars`。滚动条叠在内容上、不占布局，内容右边不用给它让宽度。
- 面板高度按内容量（`workbench_panel` 的 `min-height` 是 `MinContent`）时，没写定高度的滚动区按里面的全部内容量高，和 CSS 的 `min-height: min-content` 一样：日志列表只写 `flex-basis: 0` 和最小高，面板会被量成全部日志那么高。要在面板里伸展的滚动列表写定基准高（日志列表 72）再 `flex-grow`。

### 输入框的四条纪律

1. 受控输入用 `.model(Signal<String>)`，不要每次同步重设 `TextInput` 的值。
2. ViewModel 的值写回信号时用 `ModelField`：只在 ViewModel 的值相对上次投影变了时写。按键已经由 `.model` 写进信号，对应的消息可能还排在后台消息后面；这时把 ViewModel 里较旧的草稿写回去，下一次刷新就把刚打的字冲掉。`ModelField` 是 `Copy` 的句柄（上次投影的值也放在信号里），可以直接放进常驻的信号结构；列表行里的输入框（插件设置字段）用 `admin::bind::row_draft` 在行的作用域里建，读这一行在 ViewModel 里的值同步。
3. `update` 和 `prepare` 里只写信号，不调用 `flush_reactive`。刷新由输入路由和帧开头完成；中途刷新会让一批消息里的中间值落到输入框上。
4. 输入框的事件一律 `cx.dispatch_program_all(..)` 发消息，由归约改 ViewModel，不在事件里改信号以外的状态。

### 事件闭包

事件处理器在节点的整个生命周期里都在，常驻以后不会因为重挂换成新的。处理器只能：

- 发意图消息，参数是建节点时就确定、之后不会变的值（行的 id、常量），由归约按当时的 ViewModel 决定怎么做；或者
- 用 `sig.get_untracked()` 现读信号里的值。

不要在处理器里捕获建视图那一刻从 ViewModel 抄来的、之后会变的值。旧视图里的拖放标志（`file_drop_flags`）就是这样抄下来的，它能用是因为内容每次都整块重挂；改常驻时要换成意图消息或者读信号。文件列的拖放现在发 `FilesMessage::HostDrop`，归约时按当时的仓库条件收成宿主拖放消息；空库页把这组标志投影进信号，事件里现读（`route_empty.rs`）。设置页的复制按钮、日志的暂停、插件卡片的启用和动作页的执行都是点下去时现读信号。

`style::action` 按钮禁用时整体 45% 不透明。绑定禁用用 `admin::bind::ActionDisabled`，禁用标志和透明度一起写；只绑 `fields::button::disabled` 会留着建按钮时的透明度。

### 播放条

播放条在播放集页，和插件自己画的音视频预览页底下。音频和视频自带播放控制的页面共用 `page_track.rs`；文本、PDF 这些没有东西可放，不放播放条。

`BarSignals`（`player_view/bar.rs`）是一份投影 `BarProps`、一个窄窗口标记和当前队列的 `Store`，文件路由和播放集路由各持一份，同步时 `write`：

- 播放进度每帧都变，不进 `BarProps`，走热信号 `HotSignals::position`；队列条目只在弹层开着时投影；
- 传输条的第二行（图片、视频的设置）按种类用 `dynamic` 换掉整条传输条：`MediaTransportBar` 只在自己更新时看第二行空不空，在里面用 `.visible` 藏一行它不知道；
- 封面在 `computed` 里按路径解码（`player_view/cover.rs`），路径不变不重读，播放集行也用它。

### 音频的作品页

预览的是音频、又没有插件自己画预览时，预览页整页是 `work_page.rs`：

- `WorkSignals` 一份投影（开头、曲目、歌词、波形），`MainKey::work` 只在排法（`Spread`，按窗口宽）或作品变了时重建；滚动区的键按组取，换一轨不重建，焦点和滚动都留着；
- 曲目借同组列表的行（`group_list::track_list`），当前那一轨展开以后里面读播放条的 `BarProps` 和热信号 `position`，不另存播放状态；
- 播放器停在别的条目上时按播放发 `InspectMessage::ReplayMedia`，换一个代次重新装；播放器自己换轨时 `page_track::settle` 让页面跟过去；光标在备注或链接里、改动没存好、开着菜单或对话框、文件变更进行中，或者这一页不在屏幕上时先不跟，过后再跟；
- 打开预览只选正在看的那一个文件，不带上同组的（`FilesState::previewing_alone`），菜单里的删除和改名只管它；回到列表再补齐整组。改名以后 `yield_files::settled` 把预览和播放队列一起换到新路径；
- 波形（`waveform.rs`、`dispatch/waveform.rs`）在后台读一遍文件，每 100 毫秒留一个峰值再并成 200 格，记住最近 64 个文件；换轨就取消没读完的，读不出来时画一条进度线；
- 歌词列在 `inspect_view/lyrics.rs`，画完一帧以后 `follow_active_lyric` 把唱到的一句滚到正中。

### 视频页

预览的是视频、又没有插件自己画预览时，预览页整页是 `watch_page.rs`：

- `WatchSignals` 一份投影（画面上的控制、名字、选集、右栏），滚动区的键和作品页一样按组取，换一集不重建，`view_requests.rs` 把页面滚回顶上看画面；
- `stage::layers` 是画面、点击层、说明和控制，页面和全屏（`watch_page/full.rs`，浮层 `OverlayKey::ImageFull`）共用。控制隐去只改不透明度，按钮和焦点都留着；停了多久记在 `image_view.rs`，视频在放（`watch_page::rolling`）时才计时；
- 画面上的点按和双击在 `image_view/input.rs` 按 `watch_page::SURFACE` 认，和播放钮走同一个 `page_track::toggle_now`；
- 选集借同组列表的行（`group_list::episode_list`），缩略图是成员合同里的 `thumbnailPath`，不要求文件在当前列表里。没有图的经 `FilesState::want_thumbnails` 排生成，好了由 `note_thumbnail` 写回那一行；要解码的图从 `watch_page::pictures` 交给搜索封面那条路；
- 右栏的字段：自带插件只写字段的信息块由宿主排行（`PluginUis::plain_fields`），第三方插件的信息块照画；候选来自 `completion/inline.rs`，点一下发 `CompletionMessage::ApplyField`，只写这一个字段。

### 动图

看图页和列表里会动的图都归 `motion.rs`：

- `MotionState` 最多开两段：看图页的一段，指针底下那张卡片的一段；归约收尾的 `settle` 决定开和放。每段一个解码线程（`dispatch/motion.rs`），句柄 `Session` 放掉、窗口看不见时停下；所有线程合起来同时最多解两帧。一步只解一帧，往后跳很多帧的途中也能停、能改去别处，等解码插件时不占名额；
- 整段都在缓存里以后线程收工，文件跟着关上。还占着文件时，改名、移动、删除（含上级文件夹和撤销）交出去以前由 `player/yield_files.rs` 叫它放开，最多等 300 毫秒，有了结果再开；
- 解好的帧放在按字节封顶的缓存里（看图页 96 MB，卡片 32 MB），放不下时只留播放头前后一段，往回看时把前面几帧一起解回来（`motion/session.rs`）；
- 播放头（`motion/play.rs`）按每帧时长走宿主的计时器，到点才画一帧。没解好时停着等，解好的消息叫醒它；
- 画面写进已经登记的宿主纹理（`frame_host.rs`，看图、视频和动图共用），尺寸不变时只换像素；帧号走热信号 `HotSignals::motion`，换帧不整体同步；
- 帧数和时长来自 `parser-image` 写的 `frameCount`、`durationMs`。没有这两个字段的旧素材，格式能动就在指针移上去时直接试。太大没数的写 `framesUncounted`，同样处理；列表和横条没有会动的那一层，指针移上去不解，换了摆法也停掉正在放的；
- 只放一遍的放完停在最后一帧，不算用户停住，左右键照样换素材（`MotionState::paused`）。

### 重复的

视图在 `src-nana/src/shell/duplicates/`：`view.rs` 是标题和一句话，`same_view.rs`、`near_view.rs` 是两页，`words.rs` 只管字，`state.rs` 管读取、选留和拿掉，`drawn.rs` 是并排比时画出来的那几张，`work.rs` 交出合并和记录，`large.rs` 管并排比的大图。

- 列表放在 `Arc` 里，信号按指针比（`view::Shared`），几千组也不逐项比；行按组的编号做键，选留、圈和压暗原地换。
- 行挂上以后才排缩略图：挂载回调里借这一行的节点发 `WantThumbnails`，走文件页同一条生成队列（`files/ensure.rs`），一次一张，眼前这页要的排在文件列表前面；离开这一页，还没轮到的就不排了。
- 「留这张」「合成一组」「不是一回事」带着画出来的那几张（`Drawn`：编号和列出来时的内容）走，不照归约时的列表算；后端按内容认，有一张对不上就都不做，说是哪一张。处理过的当场从组里拿掉，只剩一张接着跟没处理的比。
- 看着像的组编号会变（扫到更大的图排到第一），重读以后按成员认回正在比的那一组，认不回来时 `current` 是空的。
- 换资源库时交出 `Forget`，后端停掉给上一个库读的引用、清掉记着的。成批合并后端会再看一遍有没有别的文件用着，不只靠界面收起「全部并好」。
- 大图只解正在比的几张，一张一张来，按内容记，换组就丢。
- 读取带代次，换了资源库、换了程度以后回来的丢掉；正在读时再要一次，回来以后补读。没看完、组数没数好、引用没读完（`reading`）时由 `due_in` / `tick` 隔一会儿再问，离开这一页就停。
- 合并走文件操作同一把锁（`files/operation.rs`），做着时别的文件变更等着；写记录的锁在 `DuplicatesState::working`。

### 测试

- 投影的单测：取值、相等性，以及哪些消息改投影、哪些不改（侧栏的在 `src-nana/src/shell/view_part_sidebar/project/tests.rs`）。
- 用 `view_harness::ShellHarness`：
  - `assert_same_as_fresh_mount()`：增量更新后的文档和同一 ViewModel 新挂的文档逐个比较，每一步更新后都调。先比无障碍树（角色、名称、值、布局盒），再按文档顺序比每个节点（含不进无障碍树的容器）的组装路径、组件类型、无障碍状态（禁用、选中、勾选、忙、无效）和整份样式，只绑在样式和状态上的字段也比得到。路径里 `#v0`、`#adopt-1` 这类自动起名的段不比：先挂后插的行和一次建出的行名字不同，结构一样。滚动偏移、焦点和悬停不比。
  - 「N 次无关更新后节点 id 不变」：用 `harness.keyed("键")` 记下节点，`apply` 几条无关消息并 `flush` 后再取，应该是同一个节点；相关更新后绑定的字段原地变，结构变了的那一行才换（`src-nana/src/shell/route_startup/tests.rs`）。
  - `view_stats().remounts` 不变：填充过渡、悬停、播放推进和常驻区域的更新都不该重挂。
  - `route_branch()`、`sidebar_root()`、`content_roots()` 判断哪一块换了（`src-nana/src/shell/view_part_primary/tests.rs`）。
  - 常驻路由里的输入框：组合输入中后台消息和相关消息都不换节点、不断预编辑；按键消息排在后台消息后面时刚打的字不回滚；新列表项到达时已有行的节点不换（`src-nana/src/shell/route_search/tests.rs`、`src-nana/src/shell/route_admin/tests.rs`）。
- 藏起（`.visible(false)`）的块排过一次版才退出无障碍树，取节点前先 `flush`（`ShellHarness::mount` 已经排过）。
- 改完用 `scene_shots` 出受影响的场景（`NANA_SCENES` 点名，命令见 [离屏验收证据](./nana-offscreen-evidence.md)），和改动前逐字节比较。

## 全局状态区

侧栏顶部的状态条对应 Vue `WorkspaceSidebarStatus.vue`。状态在 `status.rs`：`ShellViewModel::status` 只有一个槽位，记最近一次失败（来源 `FailureSource` 加文案），后记的顶替先记的；要提醒、但不算失败的结果（`StatusState::warn`）记进同一个槽位，投影成警告色的提醒条（DESIGN.md 8.1 的 Warning）。投影 `StatusLine` 放进侧栏投影（`SidebarView::status`），顺序照 Vue：失败或提醒 > 忙碌 > 同步进度。视图里错误条、提醒条、忙碌行和同步进度四块都留着，按投影 `.visible` 互换，侧栏不重挂。四块都是 NanaUI 组件：错误条和提醒条是 `callout`（危险和警告色调），忙碌行是带文字的 `spinner`（转圈跟着行一起藏起来，藏着时不转），同步进度是一行文案加百分比、下面一条 `progress`。

**记什么。** 只记没有就近显示的失败：

| 来源 | 失败 | 在哪里记 |
| --- | --- | --- |
| `Host` | 打开、定位、拖出文件（原 `input.error`，已删） | `host_bridge::perform`、`drag_out::apply_result` |
| `Tray` | 最小化到托盘（原来借 `input.notice`，关闭确认框以外没有显示位）；收进托盘成功时作废 | `host_bridge::perform` |
| `Repository` | 启动以后读资源库列表、读仓库摘要失败；添加资源库时的文件夹选择失败（弹层已关） | `shell.rs` 归约、`src-nana/src/shell/input/reduce.rs` |
| `Directory` | 文件区以外发起的目录读取失败（文件区自己的写在文件列表里） | `shell.rs` 归约 |
| `Asset` | 读素材详情失败 | `shell.rs` 归约 |
| `Metadata` | 保存元数据失败 | `inspect::reduce` |
| `Playlist` | 播放集的读写、条目增删排序、播放器类型 | `shell.rs` 归约 |
| `Player` | 播放控制、播放集成员写入 | `PlayerState::note_failure`，归约结束时取走 |
| `Settings`、`Logs` | 读写应用设置、系统服务状态；读系统日志 | `src-nana/src/shell/admin/reduce.rs` |
| `SmartFolder` | 智能文件夹删除失败（编辑对话框没开着）；查询、读列表失败 | `sidebar.rs` 归约；`sidebar.smart_error` |
| `FolderTree` | 文件夹树读取失败 | `sidebar.tree_error` |
| `Sync` | 刷新文件夹树：同步仓库，或之后重读摘要、目录树失败 | `tree_sync.rs` |
| `Download` | 来源下载里插件报告失败的条目：「{动作名}「{名称}」有 N 项失败，原因见「日志」。」，每一条的原因写进系统日志；目标资源库里本来就有的写有几项、没有再收；只有跳过、或者一项也没有下载到（「{动作名}「{名称}」没有下载到任何条目。」）时是提醒（警告色） | `src-nana/src/shell/admin/source_download.rs` |
| `Files` | 文件操作失败 | `files.error` |
| `Gather` | 没收进来的（几件时写第一件的原因）、剪贴板里没有能收的（警告色）、没能截屏、没能改「盯着的文件夹」或「收进来就加标签」 | `gather.rs`、`watch.rs` |

文案先写失败的对象（「定位失败：」「无法读取文件元数据：」），后接系统返回的原因。`files.error`、`sidebar.tree_error`、`sidebar.smart_error` 三个字段被盯着（`observe_failures`）：新写一次记一次，字段清掉时它记下的那一条一起清。宿主在归约以外写下的失败（服务派发、拖出结果）在 `update` 同步视图之前、`prepare` 里收进来。

对话框错误行、搜索面板、缺失仓库页、空库页、启动页、插件面板、导出对话框、预览和播放条这些已经就近显示的失败不进状态区。文件操作失败写在文件列表的状态框里，列表显示着（文件路由、不在预览页）时状态区让位，换到别的面板时状态区显示它。

**什么时候清。** 照 Vue `error.value = null` 的时机：用户开始一个会写全局错误的操作时清掉上一次失败，成功不专门清（托盘例外）。开始的迹象：

- 消息本身（`status::starts_operation`）：打开、定位、拖出（过了守卫：有仓库、有路径；拖出和别的取用由 `take::hand` 清掉上一次的 `Host` 失败），换仓库、刷新资源库列表、重试启动、打开智能文件夹；
- 忙碌标志由假变真、换了文件（`status::Activity`）：读目录（非静默）、文件变更、刷新文件夹树（按钮禁用时被拦下的点击不算）、保存元数据、搜索、智能文件夹增改删、插件操作、执行仓库动作，以及选中别的文件（Vue `selectAsset`）。
- 后台的静默刷新不清。Vue 结构更新后的静默刷新会经 `refreshRepositoryActions` 顺带清掉错误，用户还没看到的失败就被抹掉了，这里不照抄。
- 来源下载收尾的刷新不清。下载记下失败的条目以后照 Vue `context.refreshRepo()` 刷新资源库（`WorkspaceState::refresh_after_download`），这一轮是下载本身的收尾，`RefreshRun::keeps_status` 为真时它读列表、选仓库和重读目录的忙碌标志不算开始；用户开始下一个操作时照常清。

清只作用在归约开始时已经记下的失败上：同一次归约里新记的失败按序号留着。

**忙碌。** Vue `isBusy`：启动以后在读资源库列表（`workspace.list_loading`）、读仓库摘要（`workspace.snapshot_loading`）、打开以后在后台同步（`workspace.quiet_sync`）或读素材详情（`inspect.detail_loading`）。显示「正在同步仓库状态」，前面是 NanaUI 的转圈（`spinner`），自己转，减少动态效果时停住。排的次序过了 0.3 秒还没记好时，同一行写「正在记下次序」，排在它前面（`collections/queue.rs`）。启动中由启动页显示进度。

**同步进度。** 第三档是仓库同步的进度。文件夹分组的「刷新」照 Vue `refreshFileBrowserTree` 同步整个仓库（`tree_sync.rs`，请求在 `dispatch/sync.rs`，同步走启动时同一条 `PROTOCOL_REPOSITORY_SYNC`）：
- 进度记在 `tree_sync.progress`（`SyncProgress`，照 Vue `RepositorySyncProgress` 记阶段、文案、第几步、一共几步和百分比，初值是空闲 0/3），依次是「扫描文件夹结构」1/3 → 「写入索引结果」2/3 → 「刷新文件夹树」3/3 → 「刷新完成」。2/3 和 3/3 在同一次归约里连写（照 Vue），状态区实际看到的是 1/3 和 3/3：转圈、文案、右边弱色的百分比，占满一行。失败和忙碌优先。
- 同步完一起重读仓库摘要和目录树（回收站面板不读树），都成功后非静默地重读当前目录，读完才算完成；虚拟视图不读目录。任务弹层里同时有一条「刷新文件树」的操作进度。
- 任何一段失败写进状态区（来源 `Sync`，「刷新文件夹树失败：」接原因），重读里成功的几份照样写进去。刷新途中换了仓库，这一轮作废。
- 刷新期间按钮转圈并禁用：条件是 Vue 的「正在读目录」（`tree_sync::loading_file_browser`：非静默读目录或正在刷新），加上目录树自己在读。按钮的禁用和归约的拦截读同一个 `tree_sync::refresh_blocked`。

## 浮层：常驻和统一的对话框

浮层块（`view_part_overlay.rs`）按 `OverlayIdentity` 换块：身份是 `OverlayKey`（哪一种浮层）加上它结构上的变化（文件对话框的种类、仓库弹层的页、右键菜单的目标和落点）。身份不变时浮层常驻，同一时刻最多显示一块。仓库弹层的页不进浮层层：仓库头是 NanaUI 的 `Popover`，面板里只有一格（`OverlaySignals::popover_slot`，和 `SidebarSignals::popover_slot` 共用），浮层块把仓库弹层当前这一页放进这一格，浮层层这时空着、不挡点击；`Popover` 的 `open` 绑 `OverlayKey::of` 是不是仓库弹层，框架开合发的 `PopoverToggled` 换成 `OpenRepositorySwitcher` / `CloseRepositoryPopover`，侧栏每次同步都重申 `open`，提交中框架自己开合了也照 ViewModel 写回。

**浮层层。** 骨架挂载时把一个空容器（`view_part_overlay::layer`，键 `shell-overlay`）直接交给 AppShell 的 `.overlay(..)`，之后一直在。浮层块把各块挂成脱离树的内容，再用 `reconcile_children` 放进浮层层：还在放退场的块在前，现在这块在最后；换下就卸的块被省掉、停放，随这次换块卸掉。AppShell 盯着浮层层的子节点：有没隐藏的子节点时挡住下面的点击，空了就放开，增删子节点不重新装配，`place_shell` 只管 body。

- 浮层层上不放绑定（AppShell 的布局补丁只在它投影时写）。各块的根不是槽位根，可以带绑定。
- 各块自己铺满浮层层：对话框的外层绝对定位铺满。右键菜单这一块是一个 `OverlayHost`，下面是 NanaUI 的 `AnchoredActionMenu`，菜单按落点定位、收进窗口由框架负责。仓库弹层的各页不在浮层层里，放进侧栏仓库头上 NanaUI `Popover` 面板里的那一格。
- 块里自己画的定位相对浮层层（它铺满窗口），用绝对定位，不用固定定位：固定定位的节点按自己的层级参与整窗排序，不写层级就排在浮层层（层级 1）下面，点击被浮层层吞掉；绝对定位的节点留在浮层层里，按先后叠放，不用写层级。

**会话。** 浮层视图的签名不变（`fn(&ShellViewModel) -> Option<AnyView>`），建的时候把同步要用的东西交给 `session::register`，浮层块挂这一块时用 `session::collect` 收下：

- `Projected::register(signal, project)`：一个投影放在一个信号里，每次整体同步按 ViewModel 重算，变了才写；浮层已关、取不到投影时不写。
- `Draft::register(model, read)`：输入框的草稿信号，按 `ModelField` 的规矩回写，给 `.model(..)` 用。
- 对话框框架自己登记开合会话 `Presence`（见下）。
- 右键菜单登记开合会话 `MenuPresence`（`context_menu.rs`）：会话的 `show` / `hide` 拿着 `AppContext`，这一块放进浮层层以后经宿主激活菜单（`activate_overlay`），换下时经宿主收起（`dismiss_anchored_menu`，焦点还到打开前），这一块随即卸掉，浮层层不再挡点击。框架收起菜单（点外面、Escape、选了一项）发 `AnchoredMenuDismissed`，菜单把它换成关闭消息写回 ViewModel；浮层块自己换下时不再回发。
- 菜单和弹层打开时，NanaUI 把里面的行放进一个会裁剪溢出的滚动区（内容比可用高度高时在菜单里滚，滚动条常驻），所以伸到面板外面的内容不能以里面的盒子做包含块。右键菜单的子菜单就这样挂：分组那一行不定位，子菜单以菜单本身为包含块。

会话还有三个钩子：`show()` 声明打开、`hide()` 声明关上（返回要不要等退场）、`settled()` 说退场放完没有。默认实现是没有退场的浮层：换下就卸。

信号建在这一块的挂载作用域里，随浮层一起回收。列表行按内容做键（变了的行重建）或按编号做键、字段从投影里取（任务进度只改字段）。

**对话框框架**（`src-nana/src/shell/view_part_overlay/dialog.rs`）。所有对话框都用 `DialogFrame`：

```rust
DialogFrame::new("folder-dialog", move || view.with(|view| view.title.to_string()), || close_message())
    .size(MODAL_CARD)                // 照 Vue 的宽度类：MODAL_CARD 是 min(520px, 92vw)，导出 DialogSize::capped(560.0, 92.0)
    .danger(true)                    // 危险口气：标题和标题图标用主题的危险色
    .title_icon(COPY)                // Vue 标题前有图标的才写
    .busy(move || view.with(|view| view.busy))
    .close_button()                  // 标题右侧的关闭位（导出）
    .dialog(body, footer(None, vec![action(..), action(..)]))
// 确认框：.confirm(message, intent_button(..), intent_button(..), || confirm_message())
```

- 对话框是 NanaUI `Dialog` / `ConfirmDialog`，常驻在自己的 `OverlayHost` 下，靠 `open` 开合；焦点陷阱、无障碍角色、初始焦点和开合动效都归框架；关上以后框架把焦点还到打开前的位置，这个位置由焦点归还（见下文）在对话框打开前放好。距顶、最高、圆角、三段内边距和分隔线、遮罩和进退场归主题配方（`appearance.rs`），对话框上只写宽度、口气和标题图标。
- 关闭策略是 `DialogClosePolicy::requests_only()`：Escape、点外面、关闭位只在对话框上发一次 `DialogCloseRequested`，框架换成 `new` 给的关闭消息；处理中（`busy`）什么也不发。确认框的取消和确认由框架变成 `ConfirmIntent`，按钮自己不发消息。开合仍然只由归约决定。
- 开合信号：对话框 `.model(open)`，`open` 由会话 `Presence` 写。新块挂出来时是假；放进浮层层以后浮层块调 `show()` 写真，下一次刷新时对话框、宿主和插槽都在树上，框架打开它。建的时候不写真：那样插进树的那一刻就打开，排在换下的对话框关上之前，新对话框记下的「打开前的焦点」会落在旧对话框里。
- 换块：旧块的会话 `hide()` 写假，框架连退场一起关上它、把焦点还给打开前的位置；这块留在浮层层里放退场。新块在同一次同步里放进来、`show()` 写真。旧的先写、新的后写，刷新时先关旧的再开新的，焦点一路按打开的先后还回去（关闭确认压在新建文件夹上、取消以后新建文件夹回来，再关掉时焦点回到最初的搜索框）。
- 退场放完：宿主清掉激活时（`settled()`），`OverlayPart::sweep` 卸掉这块，AppShell 跟着放开点击。`ShellView` 每次整体同步和每帧准备（`settle_overlays`）都调它；还有块在放退场时准备帧一直要帧（`window.demand`），放完的下一帧就卸。卸掉以前浮层层还挡着点击，和 Vue 离场过渡时一样。不要在关的时候连节点拿掉，那样没有退场。
- 宿主自己关掉对话框（被同一宿主上别的浮层顶替、所在的块被停放）时发 `DialogToggled { open: false }`，`.model` 把开合信号写回假。不同步回 ViewModel：这不是用户的意思，开合只听归约。这块还是现在显示的块（ViewModel 还要它开着）时，下一帧 `sweep` 调 `show()` 再写真，放回树上以后重新打开，不发消息。只用 `.open(信号)` 不听回写的话，信号一直是真，再写真不算变化，就打不开了。
- 字段、按钮、底栏、错误行用框架里的 `text_field` / `text_area_field` / `select_field` / `two_columns` / `action` / `footer` / `error_line` / `busy_note`，照 Vue `.dialog-field` 和 `.dialog-card__actions`。错误行是危险色调的 NanaUI `callout`，没有错误时不占位；底栏左边的「处理中...」是带文字的 NanaUI `spinner`。

**先后和 Escape。** `OverlayKey` 的顺序就是同时打开时谁显示：关闭确认最先；其后是原来浮层槽位里的对话框、弹层和菜单；导出和文件对话框原来画在主区、压在浮层槽位下面，排在最后。Escape 先关显示着的那一层：显示着的对话框已经打开，由运行时拿到 Escape、发自己的关闭请求（`prevent_default` 为真，全局 Escape 不再发）；在放退场的对话框已经关上，运行时不再把 Escape 交给它；显示着的右键菜单也已经激活，Escape 由框架交给它，不进 `escape_layer`；显示着的是仓库弹层时由 NanaUI 的 `Popover` 收下 Escape（提交中它不收，`escape_layer` 停在提交中的仓库弹层这一层，不越过它去关别的层）。等着的对话框不会先被关掉。

**焦点归还。** `focus_return.rs` 照 WAI-ARIA 对话框给所有浮层定一条规则：关掉以后回到打开它的控件。它跟着浮层块显示的那一层（`OverlayPart::identity`）和页面里的「导入」菜单走：
- 一层打开时记下打开它的控件：右键菜单是它所属的条目或文件夹行；别的层是这次同步开始前焦点所在的页面控件（`Before`，换块会卸掉旧块，事后查不到焦点原来在哪）。从刚关掉的上一层里打开的（弹层换页、菜单项打开对话框、排在后面的对话框接着显示）接着用上一层记下的控件。菜单项打开对话框时，框架选中这一项就收起菜单、把焦点还到打开菜单前的位置，对话框随后打开，记下的就是这个控件。
- 对话框打开前焦点没了（菜单项随菜单卸掉）时，先把焦点放回打开它的控件，框架激活对话框时记下它，关上以后还回来。弹层换页时焦点跟进新的一页：第一个输入框，没有输入框时菜单的首项。
- 一层关掉、焦点随它没了（对话框总算；菜单和弹层要焦点本来在里面）时还给打开它的控件；控件不在了或者不能聚焦，从它原来的上层往外找第一层还在的容器，取里面选中的项，没有就取第一个能聚焦的控件，最远到侧栏或主区的根。还不上（整个区域藏着）就留着，等区域回来再还，期间焦点被放到别处就作罢。焦点还在换下来、没关上的对话框里时等着。
- 还到的控件随后被删掉或换掉、焦点还在它上面时，再在它那一片里找一次；焦点被放到别处以后不再管。
- 对话框在刷新时才关上，列表里的行也在刷新时才卸掉，所以除了同步收尾，每帧画完以后 `MomoBakoApplication::presented` 也经 `ShellView::settle_focus` 补还，焦点动了再画一帧。测试支撑的 `flush` 照做。
- NanaUI 的 `ListItem` 只用聚焦底色表示键盘焦点；自己写 `interaction` 的列表项（文件条目、评分星、详情里可折叠的标题、下载目标）没有这块底色，挂 `focus_ring.rs` 的 `ItemFocusRing` 画主题的焦点环。

| 浮层 | 从哪打开 | 关掉以后焦点 |
| --- | --- | --- |
| 文件右键菜单 | 文件条目（右键、菜单键、Shift+F10） | 打开前焦点所在的控件（菜单键时就是那个条目）；打开前没有焦点时是那个条目 |
| 复制到、改名、选择目标资源库 | 文件右键菜单的项 | 那个条目；改名以后条目换了键，落在文件列表里选中的或第一个条目 |
| 导入（文件夹、ZIP、Eagle） | 「导入」菜单的项 | 「导入」 |
| 文件夹右键菜单 | 文件夹行 | 打开前焦点所在的控件（菜单键时就是那一行）；打开前没有焦点时是那一行 |
| 新建子文件夹、改名、处理文件夹 | 文件夹右键菜单的项 | 那一行；删掉、改名以后目录树重读，落在树里选中的或第一个文件夹 |
| 新建文件夹、新建智能文件夹、新建播放集 | 侧栏的按钮 | 那个按钮 |
| 编辑、删除智能文件夹 | 智能文件夹行上的按钮 | 那个按钮；删掉以后落在树里还在的智能文件夹 |
| 切换列表、添加菜单、后端表单 | 仓库头（换页都在弹层里） | 仓库头 |
| 删除资源库 | 仓库弹层的「删除当前资源库」，或缺失页的「删除资源库」 | 仓库头或那个按钮；删掉以后换仓库期间侧栏收起、缺失页换掉，等侧栏回来还给仓库头，缺失页的按钮没了时落在主区里 |
| 删除插件 | 插件卡片的「删除」 | 那个按钮；删掉以后落在同一组里还在的插件 |
| 任务弹层 | 「任务」 | 「任务」 |
| 导出 | 右键「导出...」、`Ctrl+E`、资源库弹层的「导出当前资源库」、命令面板 | 打开前的控件；打开前没有焦点时是文件列表里选中的或第一个条目 |
| 关闭确认 | 标题栏的关闭或系统关窗 | 打开前的控件；打开前没有焦点时不放 |

**组合输入。** 浮层换块会换掉输入框，新开的对话框一激活还会把焦点从别处的输入框拿走，所以文档里任何获得焦点的输入框还有预编辑时，浮层块都把换块延后到组合结束（`composing`）。打开期间的变化只写信号，不受影响。

**离屏截图和测试。** 离屏会话没有帧时钟，打开的对话框停在开场动效的第一帧（透明度 0），换下的对话框停在退场开头、一直留在浮层层里。`scene_shots` 截图前在有激活的浮层时把动效走完；没有激活的浮层时什么也不做，别的场景的像素不受影响。测试支撑的 `finish_motion` 先刷新、再把动画推到放完、卸掉放完退场的块；`assert_same_as_fresh_mount` 比较之前两边都先走完动效。

## 不再扫描文档补登

树常驻以后，后来才建出来的节点不会再被「挂载后扫一遍」补登，下面三件事都改成了声明式或全局：

- **Escape**：激活的对话框由运行时直接拿到 Escape、发自己的关闭请求（见上一节）。其余的层：`MomoBakoApplication::input_event` 收到运行时没处理掉的 Escape 按下（`prevent_default` 为假）时，按 `escape_layer(model)` 判断还有没有能关的层，有就发 `GapMessage::Escape`，归约时 `dismiss_top` 照同一个顺序关掉最上面一层。焦点在哪都一样。下拉框收起选项这类控件自己处理的 Escape 不会再关别的层。新的可关闭层加进 `EscapeLayer`。
- **系统文件拖放**：在建拖放目标的视图里给它一个 `node_ref`，调用 `input::accept_file_drops(node_ref)`，挂上后由 `on_mount` 登记。
- **字段的无障碍名**：标题和控件分开写的字段，标题加 `.node_ref(caption)`，下拉框这类没有自己名称的控件加 `.labelled_by(caption)`（对话框框架 `src-nana/src/shell/view_part_overlay/dialog/form.rs` 的 `select_field`）。没有可见标题时写控件自己的 `label`。

## NanaUI 缺口

这次搭底座时遇到、在 MomoBako 里绕开的：

- `dynamic` 没有同步重建单个结构块的公开入口（`run_structural_now` 是 crate 内部的），分支只能在下一次刷新时换，而 `update` 里又不能刷新。换路由时因此只写键。
- 结构块的容器只收 `class` / `class_when` / `css` / `visible`，不能给一个现成的 `Stack` 或 `node_ref`。路由容器的排版只好开 `view-macro` 写 `css!`，找容器靠键。
- `mount_view_detached` 挂出的根不在装配键表里，根节点的键路径是父节点的路径，自己的键不出现。`remount_state` 对根节点按父路径加类型找回，能用，但根自己的键查不到。
- （已补）`activate_overlay` 要求宿主已经在树里，视图层原来没有声明式的 `open`，浮层块只好借 `when(placed, ..)` 在放进槽位后的那次刷新里激活。现在 `Dialog` / `ConfirmDialog` 有 `.open` / `.model`，插进树、插槽装好以后自己打开，写假时连退场一起关上。
- 元素上没有声明式的拖放目标，要靠 `on_mount` 调 `set_drop_target_node`。
- （已补）AppShell 原来只在自己投影时按「有没有子节点」决定 overlay 槽位挡不挡点击，浮层块只好每次换块都换掉 overlay 槽位、重新装配。现在 AppShell 盯着槽位的子节点（增删、显隐都重新判断，隐藏的不算），浮层层改成常驻的槽位内容。
- `TreeView` 是一个自绘节点：`nodes` 只能整份绑定，展开、计数变了都整树重投影；行不是节点，放不了行内按钮、右侧计数、右键菜单和行级无障碍。侧栏的文件夹树和智能文件夹树改成按显示顺序展开的扁平行，放进按键对照的 Store，用 `keyed(..).each` 建：展开只插子级，三角、当前目录和计数原地改。
- 侧栏的快捷方式、快捷访问和「动作」入口是 NanaUI 的 `SidebarRow`（行图标、计数、当前和禁用合成一个 `SidebarRowState` 绑定）。分组没有换成 `SidebarSection`：它的标题工具只在指针悬停标题时显出，键盘焦点不会让它们出来，「新建」「刷新文件夹树」「新建播放集」就到不了；播放集的开合和空状态说明也由 ViewModel 决定（锁定时的说明随原因变），不是组件自己的开合和固定空文案。文件夹树的行也没有换成 `SidebarRow`：树行要按行接系统文件拖放（放下目标高亮）、三角和卡片分开激活、缩进导引线和右键菜单，智能文件夹行的三颗工具常驻。播放集行是两行（名称和「播放器 · N 项」），`SidebarRow` 是固定的单行高度。
- 侧栏底部入口没有换成 `SidebarFooterButton`：它没有样式入口，底栏平时 0.44 透明度、悬停淡入（这里写成样式表的 `footer-entry` / `lit` 两个类，`transition: opacity 350ms ease`）和「任务」有任务时的强调色都写不进去；「任务」又必须是 `Popover` 的触发器，混用会是两套样子。任务数和标题栏筛选条件数的角标也留着自绘：`StatusBadge` 总带一个状态圆点，是一枚状态标签，不是压在图标角上的数字角标。
- （已补）`ReorderList` 拖动时按自己的直接子节点取行的盒子（`reorder_row_boxes`），`each` 原来总会多一层容器，播放集页只好用按条目顺序做键的 `dynamic`，增删、重排时整个列表重建。现在 `each(..).container(元素)` 把行直接建进给定的元素，播放集条目用 Store 的 `keyed(..).each(..)` 建进 `ReorderList`，留下的行不重建。
- （已补）`ReorderList` 原来按下行就开始拖动手势、把指针抓走，行里的按钮收不到点击，只能用 `.tools(节点)` 给一行标一块不拖的区域，播放集条目只好把扩展名方块、标题、播放和移除包成一段登记成 `tools`。NanaUI `b02eaa231` 起按在行里能获得焦点的控件上，不移动松开就是控件自己的点击，移动超过 4px 才拖这一行；`tools` 登记已删，整行都能拖，和 Vue 一样。
- `#[derive(Store)]` 给每个字段生成同名访问器，但 `Item` 自己有 `id()`（键的哈希），名叫 `id` 的字段在行上读不到，行结构里的编号字段要换个名字（`playlist_id`、`item_id`）。
- 结构块先删旧分支再建新分支，删的时候焦点被清空；`on_cleanup` 拿不到 `AppContext`，没有在换分支之前能读焦点的回调。原来播放集页换列表前要分两步记焦点；条目改成带键的 `each` 以后列表不再整块换，现在没有用到这条的地方。

搜索、设置和管理页改常驻时遇到的：

- 控件表里没有的可绑定字段要自己写 `FieldWrite`：`ScrollView.follow_end`、`TextInput.read_only`（`admin::bind`），以及按地址重新编码的 `QrCode`（`source_auth_page::QrPayload`）。不止一处页面要绑的 `Button.icon`（`ButtonIcon`）、整份 `NodeStyle`（`StyleField`）和 `IconGlyph.icon`（`GlyphIcon`）各只有一份，在 `field_bind.rs`，各页的 `bind` 模块转出去用。
- （已修）滚动范围（`scroll_content_extent`）原来是全部后代布局盒的并集，不在里层的滚动区或裁剪盒处停下：滚动区里再套一个滚动区时，里层溢出的内容会撑出外层的滚动范围，外层能滚进一片空白。日志页只好改用不滚的 `home_fixed`，窗口矮时内容被裁掉。NanaUI `941df646d` 起范围只算到最近的裁剪盒，日志页改回 `home_scroll`，`home_fixed` 已删。
- `css!` 的 `min-width: 0` 除了 `min_width` 还写 `allow_shrink`，和构建器的 `min_width(Px(0))` 字段不完全相同；现在布局不读它，画面一样。
- `StorePath` 没有 `with_untracked`，同步里比较 Store 的现值用 `untrack(|| store.with(..))`。
- `layout.hidden` 的子树要等排版以后才退出无障碍投影，没刷新的文档投影出来还带着藏起的节点。

文件页改常驻时遇到的：

- `each` 的容器只有 `Stack::column(n)` 和 `Stack::row(n)`，换行的药丸行（面包屑、标签片）要再写 `css! { flex-wrap: wrap; row-gap: 8px; }`；一行里「标签片 + 末尾的加号」只好把加号也当成一项。
- `each` / `each_virtual` 的数据源要 `Readable`，闭包不行，派生的列表要包一层 `computed`。
- `El<C, K>` 的子节点类型写在类型参数里，带子节点的元素没法在函数之间传递后再 `.visible(..)`，只好把显隐当参数传进去。
- `Store` 没有不追踪的 `try_with`，建视图时取初值要 `untrack`。
- （已补）`Icon` 有 `PartialEq`，按指针比较，不用再写 `as_ptr`。
- 每个新建的节点第一次布局都会发 `SizeChanged`。监听它、再发消息改状态的旧视图要是每次归约都整块重挂，就会量了又建、建了又量（文件列表的 `ListResized`）。
