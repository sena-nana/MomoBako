# 插件界面方案

**已定**：插件可以自带界面，用 `.vue` 的模板和 CSS 写，宿主在**运行时**装载，由 NanaUI 渲染；逻辑留在插件后端，界面文件里没有可执行代码。

**待确认**：下面的合同。确认后先改[API 设计](./api-design.md)，再改 NanaUI 和本仓库的代码；在那以前，「插件不带界面代码」的现行合同仍然有效。

没有采用的做法：插件进程自己渲染（输入法、焦点和无障碍都要跨进程转发）；把 `.vue` 编译进宿主（第三方插件用不了）。

## NanaUI 现状和缺口

核对的是 `main` 的 `0cc6f37`（2026-12-23）。项目锁定的是 `c15d67c`（2026-11-21），动手前要先升级。

| 部分 | 现状 | 要做什么 |
| --- | --- | --- |
| CSS 解析 | `nana-ui-css` 只依赖 `nana-ui-core`，构建期运行，产出样式数据 | 直接在运行时调用，沿用它的上限 |
| 样式套用 | `Sheet`、`Class` 要求静态数据；开发期热替换已能套用运行时生成的 `HotStyleSheet` | 支持随插件释放的样式表，不能每次重载都泄漏内存 |
| 模板解析 | `nana-ui-sfc` 能拆出模板，但表达式按 Rust 语法解析，再生成 Rust 代码 | 新写一个小的表达式语言和解释器 |
| 控件 | `nana-ui-view-schema` 已有一张表，列出每个控件的属性、事件和类型 | 从同一张表生成按名字创建控件的代码，避免两份清单 |
| 边界 | NanaUI 规定 CSS 解析不进 `nana-ui-runtime` 和 `nana-ui` | 放进新 crate `nana-ui-template`，只有要装载模板的宿主才链接 |

NanaUI 的发布构建遇到 panic 会直接终止进程，所以解析和求值的一切失败都必须返回错误。

## 插件包

`contributes.ui[]` 声明界面，文件和其他产物一样登记 SHA-256。三种运行形态都可以带界面；`manifest-only` 插件的界面只能显示宿主给的数据。

```json
{
  "contributes": {
    "ui": [
      { "slot": "tile", "kinds": ["anime"], "entry": "ui/tile.vue" },
      { "slot": "view", "kinds": ["anime"], "id": "series", "label": "系列",
        "entry": "ui/series.vue", "data": "anime.series.list" }
    ]
  }
}
```

- `slot`：界面放在哪里，见下表。
- `kinds`：用于哪些素材类型。`settings` 和 `tool` 不写。
- `data`：可选，宿主打开界面时调用的后端方法，返回值就是模板里的 `data`。`tile` 不允许写。
- 同一插槽和类型有多个插件时，由用户在扩展页选，默认用官方插件。

## 插槽

| 插槽 | 位置 | 能拿到的数据 |
| --- | --- | --- |
| `tile` | 混排网格里的一张卡 | `asset` |
| `inspector` | 右侧详情，放在通用信息下面 | `asset`、`data` |
| `preview` | 打开后的预览区 | `asset`、`data` |
| `view` | 只看一种类型时的整个内容区 | `query`、`data` |
| `settings` | 插件自己的设置 | `config`、`data` |
| `tool` | 扩展页里的工具 | `data` |

选中框、类型图标、名称、拖拽、右键菜单和预览的翻页由宿主画，插件不能改，混排时各类型的操作才会一致。

## 模板能写什么

```vue
<template>
  <Stack class="cover">
    <AssetImage :asset="asset" />
    <Text v-if="asset.fields.episodeCount" class="badge">
      {{ asset.fields.watched }} / {{ asset.fields.episodeCount }} 集
    </Text>
    <Button v-if="asset.fields.nextEpisode"
            @activate="emit('play', asset.fields.nextEpisode)">继续看</Button>
  </Stack>
</template>

<style>
.cover { border-radius: var(--radius-sm); }
.badge { color: var(--text); background: var(--bg-elev); }
</style>
```

- 指令：`v-if`、`v-else-if`、`v-else`、`v-for`（必须有 `:key`）、`:属性`、`@事件`、`v-model`（只在 `settings` 和 `tool` 里）。
- 表达式：取字段、下标、字面量、`!`、比较、`&&`、`||`、`? :` 和加减乘除。没有赋值、函数定义和任意调用；格式化只用宿主给的 `date`、`size`、`duration`、`count`。
- 字段不存在时得到空值，不报错；类型对不上时该属性用默认值，并记一次日志。
- 带 `<script>` 的文件拒绝装载，写明原因和行号。
- 控件只开放一份允许清单：布局、文字、图片、按钮、输入、列表、表格、进度。另加宿主组件 `AssetImage`、`ImageViewport`、`MediaPlayer`、`AssetGrid`、`ModelViewport`。
- 样式只作用于本文件。颜色用主题变量，深浅主题才都可读；不支持 `@import`、外部网址和 `position: fixed`。

## 事件

模板只能 `emit(名字, 参数)`。宿主先认内置的几个，其余交给插件后端：

- 内置：`open`、`play`、`select`、`filter`、`refresh`。参数里的素材必须属于当前资源库。
- 其余：以 `ui.event` 调用插件后端，载荷是 `{ slot, name, args, assetId? }`；返回新的 `data` 或错误，宿主据此重画或提示。
- 改元数据、移动和删除文件仍走候选、确认和撤销，界面不能绕过。

## 上限和降级

| 项 | 上限（初值，实测后调整） |
| --- | --- |
| 单个 `.vue` | 256 KB |
| 标签嵌套 | 32 层 |
| 每张 `tile` 的节点 | 40 |
| 其他插槽的节点 | 5,000，长列表用虚拟列表 |
| 表达式深度 | 16 |

- 安装时检查一遍，不合格的包拒绝安装；装载时再检查一遍。
- 解析失败、超出上限、后端超时或插件停用时，只有这一个插槽换成宿主的默认画法，扩展页显示原因，日志记插件、文件和行号。同一网格里的其他素材不受影响。
- `tile` 只用已经在内存里的字段，滚动时不调后端。
- 界面不能联网或读文件；图片只能来自素材、缩略图和插件包。

## 实施步骤

1. **本仓库**：升级 NanaUI 到带新 crate 拆分的版本，现有测试全过。
2. **NanaUI**：新增 `nana-ui-template`，依次做表达式、模板、样式、上限和诊断；用一千张 `tile` 的网格和 `view!` 写的同款对比挂载、滚动耗时和内存。
3. **合同**：改 API 设计、插件开发说明、清单校验和打包脚本。
4. **宿主**：接 `tile` 和 `inspector`，番剧和音频各做一个，放进同一个文件夹验收。
5. **其余插槽**：接 `preview` 和 `view`，把宿主里的 ASMR 专用界面搬成插件；最后接 `settings` 和 `tool`。

第 2 步如果滚动明显慢于 `view!`，`tile` 先只开放声明式的角标和进度，不开放模板。

逐个素材记类型和成组素材是第 4 步的前提，可以和第 2 步并行，见[产品定位](./product.md)。
