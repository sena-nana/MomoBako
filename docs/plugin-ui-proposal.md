# 插件界面方案

**已定**：插件可以自带界面，用 `.vue` 的模板和 CSS 写，宿主在**运行时**装载，由 NanaUI 渲染；逻辑留在插件后端，界面文件里没有可执行代码。

**已确认**：下面的合同，按两期实施。清单字段和打包规则以 [API 设计](./api-design.md) 的 Plugin API 为准。

分两期：

- **第一期**：`tile` 和 `inspector`，只读，只用宿主给的数据，不调插件后端。
- **第二期**：`view`、`preview`、`settings`、`tool`，可以向后端取数据、发事件。前提是插件宿主先补上短时限、取消、重启和权限执行。

没有采用的做法：插件进程自己渲染（输入法、焦点和无障碍都要跨进程转发）；把 `.vue` 编译进宿主（第三方插件用不了）。

## NanaUI 现状和缺口

核对的是 `main` 的 `0cc6f37`（2026-12-23）。写这份合同时项目锁定的是 `cd651e9`，现在锁定的版本见 `src-nana/Cargo.toml`。

| 部分 | 现状 | 要做什么 |
| --- | --- | --- |
| CSS 解析 | `nana-ui-css` 只依赖 `nana-ui-core`，现在在构建期运行；有嵌套和变量展开的上限，没有文件大小和规则数上限 | 在运行时调用，补上大小、规则数和选择器数上限 |
| 样式套用 | `Sheet`、`Class` 要求静态数据；开发期热替换只能替换已编译、形状相同的视图，不含过渡、动画和 `@media` | 新做一份随插件释放的样式表，包括级联和匹配；不能用现在的静态样式表和 `light-dark()`，它们会永久占用内存 |
| 模板解析 | `nana-ui-sfc` 能拆出模板，但表达式按 Rust 语法解析，再生成 Rust 代码 | 新写一个小的表达式语言和解释器 |
| 控件 | `nana-ui-view-schema` 有一张控件表，列出属性、事件和类型；布局标签、虚拟列表和表格不在表里 | 从表里生成允许清单内的控件；表外的另写；定好 JSON 值怎么转成属性类型 |
| 边界 | NanaUI 规定 CSS 解析不进 `nana-ui-runtime` 和 `nana-ui` | 放进新 crate `nana-ui-template`，只有要装载模板的宿主才链接，同时更新它的边界规定 |

NanaUI 的 `dist` 配置遇到 panic 会终止进程，MomoBako 的 `dist` 保留展开。两边都不能靠接住 panic 来处理坏模板：解析和求值的失败一律返回错误。

## 插件包

`contributes.ui` 声明界面：

```json
{
  "contributes": {
    "ui": {
      "version": 1,
      "items": [
        { "id": "anime-tile", "slot": "tile", "kinds": ["anime"],
          "capabilityId": "ui.tile.anime", "entry": "ui/tile.vue", "aspect": "2:3" }
      ]
    }
  }
}
```

- `version`：界面合同版本。宿主不认识时不装载，并在扩展页说明原因。
- `kinds`：用于哪些素材类型，按素材的主类型匹配；一个素材只有一个主类型。`settings` 和 `tool` 不写。
- `entry` 和模板引用的图片都登记在 `momobako.package.json` 的 `artifacts`，角色是 `ui` 和 `ui-asset`，带 SHA-256。引用了没登记的文件就拒绝安装。打包脚本现在不给 `manifest-only` 插件生成产物清单，要补上。
- 装载时读的是校验过的同一份内容，不再去磁盘另读。

### 谁来画

| 插槽 | 规则 |
| --- | --- |
| `tile`、`preview` | 每种类型只用一个。沿用现有的 `capabilityId` 偏好，依次是：用户所选、官方、宿主默认画法 |
| `inspector`、`view`、`tool` | 多个并列，按 `order` 和 `id` 排 |
| `settings` | 只用于插件自己，别的插件不能替换 |

没有选过时，第三方插件的 `tile` 和 `preview` 不会自动顶掉宿主的画法。某种素材有第三方画法时，设置页出现「卡片和预览」，按类型选由谁画。启停、升级插件或换了选择，已经列出的卡片当场换画法。

「官方」按宿主写入的 `provenance` 和 `trustLevel` 判断，不看插件自己写的内容。

### 和现有声明的关系

| 现有声明 | 处理 |
| --- | --- |
| `settings.fields` | 保留，仍是配置的结构和校验依据；没有 `settings` 界面时由宿主画表单 |
| `toolPages[]` | 保留，负责登记页面；`tool` 界面按 `toolPageId` 对应上去 |
| `libraryKind.fields`、`facets` | 保留，是模板能用的字段和筛选项的来源 |
| `libraryKind.views` | 保留，只是说明；用户能选的视图是 `contributes.ui` 里的 `view` 界面 |
| `libraryKind.preview` | 保留，决定由哪个能力处理；`preview` 界面按 `capabilityId` 对应 |

## 插槽

| 插槽 | 期 | 位置 | 能拿到的数据 |
| --- | --- | --- | --- |
| `tile` | 一 | 混排网格里一张卡的画面 | `asset` |
| `inspector` | 一 | 右侧详情，通用信息下面 | `asset` |
| `view` | 二 | 只看一种类型时的内容区 | `query`、`data` |
| `preview` | 二 | 打开后的预览区 | `asset`、`data` |
| `settings` | 二 | 插件自己的设置 | `config`、`data` |
| `tool` | 二 | 扩展页里的工具 | `data` |

`asset` 的结构：`{ id, kind, name, extension, size, modifiedAt, rating, tags, progress, fields }`。`fields` 只含该类型在 `libraryKind.fields` 里声明的字段。模板用到没声明的字段，装载时记一条警告日志。`name` 是去掉扩展名的显示名；`_` 开头的键归宿主，模板不要读。

选中框、类型图标、名称、拖拽、右键菜单和预览的翻页由宿主画，插件不能改，混排时各类型的操作才会一致。

### `tile` 的规则

`tile` 会成百上千地出现，而网格在建卡之前就要排好位置：

- 只画在宿主定好的矩形里，超出就裁掉，内容不影响高度。需要别的比例时用 `aspect` 声明，范围是 5:9 到 12:5。
- 装载时收集模板引用的字段，编入卡片的指纹；这些字段变了卡片才重画，其他字段变化不影响它。
- 没有本地状态，滚出视口就销毁。
- 每个模板只解析一次，所有卡片共用。
- 折成一张的组、文件夹、列表模式和没有元数据的分类视图由宿主画。没有画面的素材有了 `tile` 就按图排，不再画成一条。
- 每种布局里卡片下面的名字都由宿主写，`tile` 不用再写一遍。

### `view` 的规则

- 只看一种类型时才有：筛选条件里只有一种类型，或者打开的智能文件夹只收一种类型。布局菜单分成「通用」和这种类型两组，类型那组列出它的 `view`，按 `order` 和 `id` 排。选了哪个按类型记住。
- 没有选过时用官方插件的第一个 `view`；没有官方的用通用布局，第三方的不自动顶上。
- `query` 是 `{ kind, name, count, groups, query }`：类型、标题、列着几个素材、折成几张卡、合并以后的条件（`EntryQuery`，见 `docs/api-design.md`）。
- `AssetGrid` 画宿主的素材网格，选择、拖拽、右键菜单、折叠和虚拟化都和平时一样；一个界面里只能有一个。怎么排由清单的 `grid` 说明（布局、折不折组、只列哪些），模板只管放在哪里和它周围的内容。
- `grid.only` 的范围在查询回来或换视图时定下，看完一集不会让它当场从列表里消失。

## 模板能写什么

```vue
<template>
  <Column class="cover">
    <AssetImage :asset="asset" />
    <Text v-if="asset.fields.episodeNumber" class="badge">
      第 {{ asset.fields.episodeNumber }} 集
    </Text>
  </Column>
</template>

<style>
.cover { border-radius: var(--radius-sm); }
.badge { color: var(--text); background: var(--bg-elev); }
</style>
```

- 指令：`v-if`、`v-else-if`、`v-else`、`v-for`（必须有 `:key`）和 `:属性`。第二期加 `@事件` 和 `v-model`。
- 表达式：取字段、下标、字面量、`!`、比较、`&&`、`||`、`? :` 和加减乘除。没有赋值、函数定义和任意调用；格式化只用宿主给的 `date`、`size`、`duration`、`count` 和 `text`（把几个值用「、」连成一行）。
- 字段没有值时得到空值，不报错；类型对不上时该属性用默认值，并记一次日志。
- 带 `<script>` 的文件拒绝装载，写明原因和行号。
- 第一期开放的控件：`Column`、`Row`、`Inline`（里面只能放文字和 `Text`）、`Text`、进度条，以及宿主组件 `AssetImage` 和 `ShareBar`（一条占比条，`:parts` 是 `[{ name, percent, color }]`，小的并进最后一段）。允许清单精确到属性，图标这类不能由 JSON 得到的值由宿主按名字提供。
- 第二期的控件：`Button`、`TextInput`、`TextArea`、`Switch`、`Select`、`Segmented`、`Slider`、`Scroll`、`VirtualList` 和 `Table`，属性见 [NanaUI 的说明](https://github.com/sena-nana/NanaUI/blob/claude/admiring-hypatia-ngneav/crates/nana-ui-template/README.zh-CN.md)。前七个 `tile` 不能用。`Button` 的 `icon` 可以写 `check`、`chevron-left`、`chevron-right`、`close`、`download`、`edit`、`external-link`、`folder-open`、`grid`、`heart`、`list`、`play`、`playlist-add`、`plus`、`refresh`、`search`、`star`、`trash`。
- 第二期的宿主组件：`ImageViewport`、`MediaPlayer`、`AssetGrid`、`ModelViewport`。前两个和 `ModelViewport` 只在 `preview` 里能用，占满所在的框，画宿主原来的图片、音视频和模型；读取中和失败也由它们写。素材的内容不归这个组件画时空着。`AssetGrid` 只在 `view` 里能用，见下面「`view` 的规则」。
- 样式只作用于本文件。首版支持布局、间距、文字、颜色、边框和圆角；不支持过渡、动画、`@media`、`@import`、自带字体、外部网址和 `position: fixed`。
- `DESIGN.md` 的变量由宿主对应到主题角色，切换深浅主题时跟着变。写了宿主没有的变量，安装检查时报错。

## 第二期：数据、状态和事件

### 前提

插件宿主已经补上，合同见 [API 设计](./api-design.md) 的「插件权限」「进程插件的重启」和「插件界面调用」：

- 界面调用有自己的通道和 3 秒时限，可以取消；超时只丢弃结果，不结束插件进程，也不和普通调用互相排队。进程退出后，下一次调用自动重新拉起。
- 界面调用查素材时只读资源库，存储缺失或要升级就返回 `momobako.ui_repository_unavailable`，不在这里重建。
- 宿主按清单的 `permissions` 拦截调用，所以 `data` 和事件对官方插件和正常安装的用户插件都开放；没有经过包校验的旧包和目录不开放。独立进程仍然没有沙箱。
- 带 `repositoryId` 的调用要求被调的就是该资源库的来源插件，并会注入来源配置。界面调用不走这条路，请求里没有来源配置。

### 调用格式

取数据用 `ui.data`，事件用 `ui.event`，插件要在 `contributes.uiHandler` 声明对应的处理方法。`manifest-only` 插件不能使用。

- 请求：`{ repoId, uiId, instanceId, requestId, asset?, query?, state, event?: { name, args } }`。`asset` 是宿主给的字段快照，不含来源配置和凭据。
- 响应：`{ data?, actions?, error? }`。`actions` 是候选动作，例如修改元数据或移动文件，只有事件的响应能带，由宿主走确认和撤销后执行。
- `instanceId` 或 `requestId` 对不上的响应视为过期，直接丢弃。
- 内置事件由宿主处理，不经过后端：`open(assetId)` 打开预览，`play(assetId)` 打开并播放，`select(assetId)` 只选中，`filter(字段, 值)` 按元数据搜索，`refresh` 重新取数据。素材必须在当前列表里，不在时界面上方写明。
- 候选动作的参数、确认清单和撤销见 [API 设计](./api-design.md)的「候选动作」。确认和结果用同一个对话框，一次只处理一组。

### 状态和更新

- 界面在清单的 `state` 里声明本地状态的名字和初值，例如当前页签，模板里写成 `state.tab`；`tile` 没有本地状态；`v-model` 只能写本地状态。
- `settings` 编辑的是草稿，和配置字段同名的本地状态就是它的草稿，从现在的配置值开始。「保存」按钮由宿主画在界面下面，改过的字段全部合格才一起写入。
- 素材版本、查询或插件配置变了，宿主重新取 `data`；取到以前保留旧内容。插件不能主动推送。
- 切换素材、停用或更新插件时，本地状态清空，在途的调用取消。只换了后端的新包也算更新。`settings` 不分资源库，换资源库时草稿留着。
- 播放进度在播放时每隔几秒存一次，它变了只更新 `asset.progress`，不重新取 `data`。
- 取数据失败时，原因和「重试」写在界面上方，旧内容留着。

## 安全边界

- 模板本身不能联网、读文件或执行代码；图片只能来自素材、缩略图和插件包。
- 插件后端是另一回事：权限只管宿主交出去的数据和代插件做的事，插件自己的进程没有沙箱，能联网和读写文件。扩展页要照实写明，不能说成「不能联网」。

## 上限和降级

| 项 | 初值，实测后调整 |
| --- | --- |
| 单个 `.vue` | 256 KB |
| 一个插件全部 `.vue` | 2 MB |
| 样式规则 | 500 条 |
| 标签嵌套 | 12 层 |
| 表达式深度 | 16 |
| 每张 `tile` 的节点 | 40 |
| 其他插槽的节点 | 5,000 |

- 安装时检查声明、文件是否登记、摘要和大小，不合格的包拒绝安装。模板内容在装载时检查，不合格的不用它，原因写在扩展页的插件卡片上。
- 不另外统计视口内全部 `tile` 的节点：每张最多 40 个，而且只有窗口附近的卡片才挂载。
- 模板比 `view!` 多一层裁剪容器：一千张同款卡片逐行滚动时每帧约 12 ms，`view!` 约 10–11 ms（无 GPU 的容器里实测）。
- 解析失败、超出上限或插件停用时，`tile` 和 `preview` 依次退到官方插件和宿主默认画法，其他插槽显示原因；扩展页同时标明，日志记插件、文件和行号。同一网格里的其他素材不受影响。

## 实施步骤

1. **本仓库**：升级 NanaUI，现有测试全过。
2. **本仓库**：逐个素材记类型；成组素材的数据合同单独写清，再做专辑和系列。可以和第 3 步并行，见[产品定位](./product.md)。
3. **NanaUI**：新增 `nana-ui-template`，依次做表达式、模板、样式、上限和诊断。用一千张 `tile` 的网格和 `view!` 写的同款对比挂载、滚动耗时和内存。
4. **合同**：改 API 设计、插件开发说明、清单校验和打包脚本。
5. **第一期**：接 `tile` 和 `inspector`，番剧和音频各做一个，放进同一个文件夹验收。
6. **插件宿主**：短时限、取消、自动重启、权限执行。
7. **第二期**：接 `view` 和 `preview`，把宿主里的 ASMR 专用界面搬成插件；最后接 `settings` 和 `tool`。

第 3 步如果滚动明显慢于 `view!`，`tile` 先只开放声明式的角标和进度，不开放模板。
