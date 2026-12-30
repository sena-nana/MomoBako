# MomoBako 插件开发说明

## 1. 目标与边界

- 插件源码唯一根目录是 `External/Plugins/`
- 每个插件一个独立工程，产出独立的 `.momoplug`；Rust 插件都是仓库根 Cargo workspace 的成员，共用根 `Cargo.lock` 与 `target/`
- 新建 Rust 插件要把目录加进根 `Cargo.toml` 的 `workspace.members`，插件目录里不放 `Cargo.lock`；`template/backend-rust/` 与 `example/backend-rust/` 是示例，不在 workspace 里
- `External/Plugins/` 自带插件开发所需工具链与打包脚本
- 主应用的构建（`cargo build -p momobako-nana`、`yarn nana:build`）和 `verify` 不隐式编译插件，也不要求已有插件包；开发时从仓库根目录 `cargo run -p momobako-nana`，宿主直接读 `External/Plugins/.packages`（`src-nana/src/app_paths.rs`），目录不存在就不同步；发布流程由 `yarn nana:package` 把 `.packages/*.momoplug` 放进 Nana 发布包的 `runtime/plugins`
- 插件运行时目录固定为 `<serviceRoot>/plugins`：随附插件在 `plugins/builtin`（宿主启动时从 `.packages` 或发布包同步进来），用户安装的在 `plugins/user`
- `<serviceRoot>/plugins` 只保存 `.momoplug` 文件，不做持久解压安装
- 宿主直接读取 `.momoplug` 内部的 `manifest.json`、`plugin.toml`、原生库和资源
- 插件只有后端形态：`native-dylib`（进程内加载的 Mutsuki ABI 动态库，只给随附插件用）、`process`（独立进程里的 Mutsuki runner）、`manifest-only`（只有声明，不执行任何代码）
- 插件可以用不含脚本的 `.vue` 模板自带界面（`contributes.ui`，文件放在 `ui/` 下），没有自带的部分由宿主按清单里的声明绘制；合同见 `docs/api-design.md` 的 Plugin API 和 `docs/plugin-ui-proposal.md`

## 2. 目录规范

插件工具链与主应用一致，固定使用 Node.js 26.5.0、Corepack 0.35.0 和 Yarn 4.17.1。首次在插件目录独立工作时执行：

```bash
npm install --global corepack@0.35.0
corepack enable
corepack yarn install --immutable
```

标准结构：

```text
External/Plugins/
  dev.md
  package.json
  scripts/
    build.mjs
    package.ts
    plugin-package-manifest.ts
  _sdk/
    mutsuki-rust/
  template/
    backend-rust/
  example/
    backend-rust/
  <plugin-slug>/
    manifest.json
    plugin.project.json
    plugin.toml          # 执行型后端（native-dylib、process）才有
    Cargo.toml           # Rust 插件才有
    src/
      lib.rs
```

打包后产物：

```text
External/Plugins/.dist/<plugin-slug>/
External/Plugins/.packages/<plugin-slug>-<version>-<目标三元组或 any>.momoplug
```

## 3. Manifest v2

示例：

```json
{
  "pluginId": "example.backend-ping",
  "name": "Example Backend Ping",
  "version": "0.1.0",
  "type": {
    "layer": "provider-service",
    "kind": "service"
  },
  "kind": "service",
  "description": "Example backend plugin for ping-style service calls.",
  "capabilities": ["service", "ping"],
  "enabled": true,
  "sdk": "backend",
  "runtime": "process",
  "entry": {
    "backend": {
      "executable": "example_backend_ping_runner.exe"
    }
  },
  "permissions": [],
  "source": "user",
  "status": "ready",
  "compat": {
    "sdkVersion": "1",
    "legacyPluginIds": []
  }
}
```

约束：

- `pluginId` 用自己的前缀，例如 `example.backend-ping`。`momobako.` 和 `builtin.` 是官方前缀，不能用：用户安装的插件写了就装不上，`legacyPluginIds` 也一样，见第 11 节
- `type.layer` 是新真相源
- 顶层 `kind` 保留为兼容字段
- `sdk` 只能是 `backend`；`runtime` 只能是 `native-dylib`、`process` 或 `manifest-only`。别的形态（包括原来的前端插件 `sdk: "frontend"`、`runtime: "vue-module"`）宿主读包时拒绝，插件管理里显示为读取失败的插件
- 入口：`native-dylib` 写 `entry.backend.library`，`process` 写 `entry.backend.executable`，`manifest-only` 的 `entry` 是 `{}`
- 宿主优先读取 `type`，兼容层再回落到 `kind`

## 4. 五层职责

- `source`
  - 负责“怎么列出和读到文件/目录”
  - 例如本地、WebDAV、云盘
- `library-kind`
  - 负责“这类资源怎么理解”
  - 例如字段 schema、默认视图、交互模式、候选整理规则
- `extractor-parser`
  - 负责“这个具体文件能解析出什么”
  - 例如音频标签、视频轨道、EPUB 目录、压缩包清单
- `provider-service`
  - 负责“去哪里补信息或做外部能力”
  - 例如搜索、元数据补完、下载、OCR、ASR、封面获取
- `integration-capability-hook`
  - 负责把能力挂进核心体验
  - 例如播放列表、PiP、继续观看、下载队列、批量整理

## 5. 宿主读取的声明

插件通过 manifest 的 `contributes` 把能力交给宿主，宿主按声明原生绘制和调用。各字段的完整合同在 `docs/api-design.md` 的 Plugin API：

- `settings`：`fields[]` 声明配置 schema，`settingsPage` 给出插件设置区的标题和说明。插件管理面板按字段画表单，配置值由宿主写入插件自有数据目录下的 `config.json`，后端调用时作为 `runtime.pluginConfig` 交给插件。插件不能自带设置界面
- `apiTests[]`：后端插件声明可调试的方法，每项使用 `method`、可选 `summary`、`payload` 或 `requestTemplate`。API Playground 会把这些声明和 `provider.lookup` / `metadataDefaults` 贡献点一起合并到宿主 API 快照中
- `toolPages[]`：把宿主内置的工具页（文件导入、Eagle 导入、API Playground）放到拓展页上。插件不能自带页面，宿主没有的 `toolPageId` 只画页头和说明
- `playlistPlayers[]`：登记播放集的播放类型，宿主用自己的解码器播放
- `imageDecoder`：让宿主能看自己解不开的图片格式，见下面的「图片解码」
- `exporter`：让导出多几种格式，见下面的「导出格式」
- `pageReader`：让宿主能一页一页读漫画这类书，见下面的「取页」
- `libraryKind`、`libraryExtension`：素材类型的判定规则、字段、视图、整理模板和筛选栏快捷方式。`libraryKind.match[]` 决定哪些素材归这个类型，见 API 设计的 Asset API
  - 整理模板写在 `libraryKind.organizeTemplates[]`，每项是 `id`、`label`、`template`，例如 `音乐/{artist}/{year} {album}/{trackNumber} {title}`。占位符写字段 key（界面显示中文名），日期可以写 `{shotAt:year}`、`{shotAt:month}`，`{name}` 是原来的文件名。不用写扩展名。模板只是文字，移动、冲突检查和退回都由宿主做
- `nearbyFiles: { references[]?, extensions[]? }`：这些格式会用到旁边别的文件（模型的贴图、排版稿链接的图）。查重时宿主据此说出谁用着一份，不让全部并好把它移走。写错了整份清单不收，插件页写着原因
  - 文字格式写进 `references[]`，宿主照着读出真的引用。JSON 用 `{ "extensions": ["gltf"], "jsonPointers": ["/images/*/uri"] }`，`*` 是每一个；一行一条的用 `{ "extensions": ["mtl"], "lineWords": ["map_Kd"] }`，取以这些词开头的行后面的文件名
  - 读不出引用的（二进制）写进 `extensions[]`，宿主只看放在一起的有谁，说「可能用着它」。能读的别写在这里，会把不相干的也挡住
  - 一条本地引用没对上去处（作者电脑上的完整路径、文件挪过地方）时，附近同名的也说「可能用着它」
- `source`：来源插件的操作、元数据镜像、认证、媒体和条目动作
- `parser`、`metadataDefaults`、`provider.lookup`：读取文件里的元数据、同步时补默认元数据、手动查询元数据候选
- `provider`（带 `action`）：联网候选源，见下面一节
- `uiHandler`：响应插件界面调用，`{ "data": { "action": "ui.data" }, "event": { "action": "ui.event" } }`，只声明实际处理的那种。请求和响应格式、候选动作、3 秒时限和大小上限见 API 设计的「插件界面调用」

`permissions` 会真正执行：插件没有声明调用需要的权限时，宿主直接拒绝，不把调用发给插件。哪个方法和字段要哪个权限见 API 设计的「插件权限」。改 `native-dylib` 插件的权限时，`manifest.json`、`plugin.toml` 的 `permissions.effects` 和代码里的声明要一起改。

经任务网关提交宿主长任务（`momobako.playback.prepare`、`momobako.repository.sync` 等）时，光有权限还不够：只能写本机资源库和自己这个来源插件的资源库，写了别的来源的就整批拒绝，因为宿主会带着那个资源库的凭据去做。新建、导入资源库时写的来源插件也一样。每个任务的规则见 API 设计的「任务能用谁的资源库」。

带 `action` 的 `parser` 和 `metadataDefaults` 会收到文件路径，必须声明 `readRepository`（或范围更大的 `filesystem:read`）。没有声明的，宿主不调用它，插件列表和读取结果里会写明原因。

`metadataDefaults: { action, sameFolder? }`。答案还取决于同一个文件夹里有哪些别的文件时（音轨旁边的歌词、分卷的其他卷）写 `sameFolder: true`：文件夹里增减了文件，整库同步会拿直接放在里面的文件再问这个插件一遍。不写就是只看文件自己，旁边怎么变都不再问。真的会看旁边才写，一个文件夹里可能有上万个文件；再问时已经填过的字段不会被盖掉，插件应当很快跳过没有新东西的。只管这一层里文件的来去：旁边文件的内容改了、上级或下级文件夹里的变化都不会再问。只能写 `true` 或 `false`，写成别的整份清单都读不进来；以前的宿主不认得这个字段，会忽略它。改这个声明不用换版本号，宿主会自己拿旧素材补问。

`metadata.defaults.batch` 的答复是 `{ defaultsByPath, unreadPaths }`。这次没读成、下次还要读的（被占着、没有权限、时间用完）写进 `unreadPaths`；两边都不写的算读过了但没有字段，不认得的和坏了的文件都是这种。`unreadPaths` 空着也要写，不写的话宿主分不清漏掉的是哪一种，只能留着旧值也不再问。宿主记着每一项是哪个插件填的，文件内容变了会再问一遍，这时条目带着 `reread`，里面是这个插件以前填的字段，`metadata` 里只剩用户和别的插件填的（入库时按文件名种的标题一直不在里面，看见 `title` 就是有人写过或读出来过，不用和文件名比）：读过却没有的字段会去掉，在 `unreadPaths` 里的留着旧值，下次同步接着问。Rust SDK 的 `defaults_batch` 已经这样做，读不出的坏文件返回 `Err` 就行，文件没变时不会再打开。打开和读文件用 SDK 的 `disk::open`、`disk::read`：读到一半断开（网络盘）的由它记下，自动算这次没读成，不会当成坏文件。旁边的文件（材质、分卷、`.git/HEAD`）没有权限读的当成没有；断开的，读出的字段照样交回，同时列进 `unreadPaths`，宿主先填上，下次同步再问一遍补全。列文件夹、看大小用 `disk::read_dir`、`disk::metadata`，断开了也会记下；还有 `is_file`、`is_dir`、`canonicalize`。上次没读完的 SDK 排到一批最后读；连着三次断在同一处、又说不清会不会好的（坏扇区之类），隔十分钟再试，间隔逐次翻倍，最长六小时，文件一变马上再读，期间照样列在 `unreadPaths` 里。看过一处把结论记下来接着用的，连同 `disk::breaks()` 一起记，用的时候 `note_again()`。

### 图片解码

`contributes.imageDecoder: { action, extensions[] }`。缩略图、主色和全屏预览都会用它。只收 `process` 插件，要声明 `readRepository`；宿主自己会解的格式不能接管。

宿主传 `{ absolutePath, maxEdge, outputPath }`。插件把图解出来、摆正、缩到最长边不超过 `maxEdge`（不放大），写到 `outputPath`（建议 PNG，文件名没有扩展名），交回缩小前的 `{ width, height }`。临时文件由宿主删。解不开就返回一句用户看得懂的原因。

解不开的文件十分钟内不会再送，除非文件改了或用户刷新缩略图；让插件进程退出或超时的一直不送。十分钟内失败六次插件会停用，所以用 C 库解码时最好像 `decoder-image` 那样每张图另起一个子进程。

插件能读会动的图时再写 `frames: { action, extensions[] }`，`extensions` 是上面那些扩展名里可能会动的；不写就只显示一帧。宿主自己逐帧读 GIF、APNG（`.png` 和 `.apng`）和动态 WebP，不用声明。透明的画面照原样交回，底色由宿主按整段定一次。

- 收到 `{ absolutePath, first, count, maxEdge, outputPath }`，把从 `first`（从 0 数）起最多 `count` 帧合成好、缩小，写成一个会动的图（建议 APNG），只有一帧时写普通图片
- 交回 `{ frameCount, delaysMs[], loopCount?, width?, height? }`：总帧数（1 是不会动）、写出来的每一帧停多少毫秒、放几遍（0 或不写是一直循环）和缩小前的宽高

### 导出格式

`contributes.exporter: { action, extensions[], formats: [{ id, label, extension, quality? }] }`。导出时「存成」里会多出这些格式。只收 `process` 插件，要声明 `readRepository`；PNG、JPEG、WebP、BMP 由宿主自己写，不能占用。照 `decoder-image` 的 TIFF 写。

- `extensions` 是插件读得懂的源文件。写了 `png` 时，宿主自己能打开的图片都先摆正、缩好、转成 PNG 再交过来，插件不用管方向和大小；别的文件原样交
- 动作收到 `{ absolutePath, format, quality?, outputPath }`，把结果写到 `outputPath`（没有扩展名，最大 1 GB）。`quality` 只在这种格式写了 `quality: true` 时给，1 到 100
- 写不成就返回一句用户看得懂的原因；单次最多 30 秒

### 取页

`contributes.pageReader: { listAction, extractAction, extensions[], archives[] }`。阅读页、预取和封面都会用它，规矩和图片解码一样。`archives` 里的普通压缩包只有元数据写着 `pageCount` 才当书读，由插件自己的 `metadataDefaults` 认出来时填上。

- 列页收到 `{ absolutePath }`，按阅读次序交回 `{ pages: [{ name, width?, height? }] }`；宽高量得快才给
- 取页收到 `{ absolutePath, outputs: [{ index, outputPath }] }`，把每一页原样写出来，不用解码。交回 `{ pages: [{ index, name }] }`，某一页坏了写 `error`，不要让整次调用失败
- 单次调用最多 30 秒，一次要的几页在一趟里读完

### 联网候选源

照 `service-provider-musicbrainz` 写：`process` 插件，清单声明 `network` 权限和下面这一段。

```json
"provider": {
  "action": "provider.searchCandidates",
  "label": "MusicBrainz",
  "libraryKinds": ["audio"],
  "queryFields": ["title", "artist", "album"],
  "requiredFields": ["title"],
  "matchFields": ["durationMs"],
  "requestsPerSecond": 1
}
```

- `queryFields` 是会发到网上的字段，界面上的说明照它生成，所以只写真的要发的。只能写通用的候选字段，和 `libraryKinds` 里的类型自己声明的字段。`matchFields` 只在本机打分，不能发出去，目前只接受 `durationMs` 和 `episodeNumber`
- 没有 `network` 权限、是 `manifest-only`、字段或次数不合规则的，宿主不注册这个源，原因写进系统日志。没有 `action` 的旧写法照常读取，不算联网源
- 动作收到 `{ query, match }`，一次调用尽量只发一个请求；要先搜再取详情的，照 `service-provider-tmdb` 写，`requestsPerSecond` 按最多几个请求往低里写。交回 `{ status, candidates?, retryAfterSeconds?, message? }`；`status` 是 `found`、`notFound`、`networkError` 或 `throttled`。看不懂的应答返回错误
- 限流、缓存、重试、取消和存结果都由宿主做，插件不要自己等、不要自己存；同一批里反复要的同一份应答可以在内存里留几分钟。要密钥的写进 `contributes.settings`，没填时返回错误，说清到哪里填。宿主等一次调用最多 30 秒，HTTP 超时要短得多
- 路径、文件名和资源库名不会交给插件，也不要去要。请求头里的联系方式写项目主页，不写个人邮箱
- HTTP 地址做成只有测试能换的参数，用本机的假服务端测命中、没有结果、限流、断网、应答太大和看不懂的应答

### 按编号查的来源

照 `service-provider-bangumi` 写。预览右侧「补全」一栏的来源下拉就是这些插件，`provider.domain` 要等于素材主类型的 `libraryKind.id`。

```json
"provider": {
  "domain": "anime",
  "source": "bangumi",
  "label": "Bangumi",
  "lookup": {
    "action": "provider.lookupMetadataCandidate",
    "idPattern": "\\d{1,10}",
    "example": "412207",
    "idFields": ["bangumiId"]
  }
}
```

- `label` 是下拉里的名字，`example` 是编号框里的示例，`idFields` 是素材上已经存着编号的字段，按先后取第一个有值的填进编号框。`idPattern` 只作说明，宿主不拿它检查，编号对不对由插件判断
- 动作收到 `{ id }`，查到的结果先作为候选存下，用户点「写入」才写进素材：空着的字段直接补，已经有值的要勾选才替换，动到 `libraryKind.group.by` 里的字段时可以一起写给整组
- 几个来源同时可用时，先后照类型插件清单里 `optional` 列的顺序

## 6. 后端插件 ABI

执行型后端插件只支持 Mutsuki ABI v2。`.momoplug` 必须同时包含 `manifest.json` 与 `plugin.toml`，两份清单的插件 ID 和版本必须一致；`manifest-only` 插件不需要 `plugin.toml`。

原生动态库及 companion artifacts 不会持久解压安装。宿主（`momobako_backend::services::mutsuki_host`）只会在运行期将通过路径与 SHA-256 校验的执行文件提取到按包内容哈希隔离的缓存目录。

`process` 插件的进程退出或超过 30 秒没有响应时，宿主结束它，下一次调用重新拉起，不重放失败的调用；短时间内失败太多次就停用到下次重载。插件不要把要保留的状态只放在内存里。界面调用用同一个可执行文件的另外的进程，和普通调用不共享内存。

后端调用 envelope 会带上插件数据目录、运行缓存目录和宿主从 `config.json` 读取的当前 key-value 配置快照。

后端插件日志作为 Mutsuki `DomainEvent` 随这次调用的结果交回，不再同步回调宿主。

`External/Plugins/_sdk/mutsuki-rust` 已提供：

```rust
write_host_log_silently(runtime, "info", "taskStarted", "开始处理任务。", serde_json::json!({
    "taskId": "demo-1"
}));
```

这个 helper 会自动补齐：

- `pluginId = runtime.plugin_id`
- `kind = "momobako.plugin.log"`
- 日志上下文序列化到领域事件 payload

宿主收下调用结果时把这些事件写进系统日志（`src-backend/src/services/plugin_events.rs`），日志页按插件筛选。

### 大量内容分批交

进程内插件一次调用最多收发 4 MiB，一个列表或表最多 65536 项，最多套 64 层。答复超过时 SDK 交回写明原因的错误。来源插件的列表随资源库变大，要分批交，约定见 `docs/api-design.md` 的「分批交回」。SDK 这样用：

```rust
let page = Page::of(&request.method, &request.payload)?;
// 第一次请求才会列；后面的批从留着的那一份里取。没要分批的整份交。
"filesystem.listFiles" => pages::answer(page, || list_files(&root)),
```

- `pages::answer` 切批、留着这一份、认游标；`pages::flatten_tree` 把套着的文件夹树变成平的列表。
- `pages::directory_page` 给 `filesystem.listDirectoryPage` 用，装满一批就停并带 `nextOffset`。
- `state::entries` 和 `state::gather` 在仓库状态和分批的条目之间转换；`state::collect_part` 收 `filesystem.writeRepositoryStatePart`，收齐才交回整份，插件这时再写文件。
- 同一份列表的内容要能放在内存里几分钟，不要把凭据放进去。

## 7. `.momoplug` 包结构

`.momoplug` 物理格式是 zip，但产品、文档、安装器和宿主校验都只接受 `.momoplug` 扩展名。

包内要求：

- 必须包含单插件根目录
- 根目录下必须包含 `manifest.json` 和包信封 `momobako.package.json`
- 执行型后端必须同时包含 Mutsuki `plugin.toml`；`manifest-only` 插件不需要伪造该文件
- 双清单的插件 ID 与版本必须一致
- 后端入口和资源路径都使用包内相对路径
- `plugin.toml` 的主 artifact 与 companion artifacts 必须存在于包内，并携带匹配内容的规范小写 SHA-256
- 包信封的 `deployment` 跟 `runtime` 对应：`native-dylib` 是 `abi`，`process` 是 `process`，`manifest-only` 是 `manifest`

典型结构：

```text
parser-asmr-folder-0.1.0-x86_64-pc-windows-msvc.momoplug
  parser-asmr-folder/
    manifest.json
    momobako.package.json
    plugin.toml
    momobako_parser_asmr_folder.dll
```

执行型后端的产物由 `plugin.toml` 声明：

```toml
[manifest.artifact]
artifact_type = "abi"
path = "momobako_service_office_convert.dll"
sha256 = "sha256:<build 阶段生成的 64 位小写十六进制>"

[[manifest.artifact.companion_artifacts]]
path = "office-convert-helper.exe"
sha256 = "sha256:<build 阶段生成的 64 位小写十六进制>"
executable = true
role = "office-convert-helper"
```

需要额外 Cargo 构建的 companion 在 `plugin.project.json` 中使用相同包内路径：

```json
{
  "build": {
    "companionArtifacts": [
      {
        "manifestPath": "helper/Cargo.toml",
        "binaryName": "office-convert-helper",
        "path": "office-convert-helper.exe"
      }
    ]
  }
}
```

构建器仅刷新清单已经声明的文件哈希；打包器会再次校验相对路径、文件存在性和 SHA-256，不会隐式补入未声明产物。

安装动作本质上是：

1. 校验扩展名为 `.momoplug`
2. 读取包内 `manifest.json`
3. 复制包文件到 `<serviceRoot>/plugins`
4. 刷新插件索引

不会做持久解压。

安装前请确认信得过这个插件。权限声明只决定宿主把什么交给插件；插件是独立进程，仍能自己读写磁盘和联网，宿主拦不住。

## 8. 压缩包直读与临时执行策略

- manifest: 直接从 zip 读取
- 后端动态库和进程 runner: 提取到宿主临时目录，按内容哈希缓存
- 插件更新后，缓存 key 会变化，旧缓存自动失效
- 宿主退出后，临时文件允许被清理

以下情况必须进入 `error` 或 `unavailable`，且宿主 UI 不能崩溃：

- 包损坏
- 缺失 `manifest.json`
- 不支持的插件形态（不是后端的 `native-dylib`、`process`、`manifest-only`）
- 缺失声明入口
- 非法相对路径或路径越界
- 动态库加载失败

## 9. 构建与调试

主仓库根只保留可选辅助命令：

- `yarn plugins:build`：发布构建；`yarn plugins:build:dev <目录名或 pluginId>` 用 dev 配置做增量调试
- `yarn plugins:package`

推荐流程：

1. 进入 `External/Plugins/` 并执行 `yarn install`
2. 要给用户安装的插件复制 `example/backend-rust/`，`plugin.project.json` 和 `plugin.toml` 已经写好，改掉编号、名字和 SDK 路径；随附的进程内插件复制 `template/backend-rust/`，补上这两个文件（照现有原生插件，例如 `parser-asmr-folder/`）。两种都把目录加进根 `Cargo.toml` 的 `workspace.members`；只有声明的插件只要 `manifest.json`，`plugin.project.json` 写 `build.type` 为 `manifest-only`（不写这个文件时也按它构建）
3. 编写 `manifest.json` 与 `src/lib.rs`
4. 回到主仓库根目录执行 `yarn plugins:build`、`yarn plugins:package`，再 `cargo run -p momobako-nana`

主仓库根的 `plugins:build`、`plugins:package` 只是对 `External/Plugins/package.json` 脚本的转发，方便单独排查构建阶段，不再承载插件工具链本体。开发时宿主启动就把 `External/Plugins/.packages` 里的包同步进服务目录（当前目录下的 `.service-data`）的 `plugins/builtin`，不用另外暂存。

`template/backend-rust/` 与 `example/backend-rust/` 不在根 workspace 里，也不经 `yarn build` 构建；要打成包，照上面第 2 步复制出来并加进 workspace。
双清单与 artifact 规则可用 `yarn test:package` 做定向验证。

## 10. 模板与示例

- `template/backend-rust/`
  - 随附的进程内后端插件模板，用户装不了这种
  - 演示如何使用 `External/Plugins/_sdk/mutsuki-rust`
- `example/backend-rust/`
  - 用户能安装的最小后端插件：独立进程，清单和打包文件齐全
- `example/plugin-ui/`
  - 插件自带界面的示例：预览、设置和工具页，以及 `ui.data`、`ui.event` 的后端处理

## 11. 兼容与版本

- `compat.sdkVersion` 当前为 `1`
- 旧顶层 `kind` 仍保留
- `legacyPluginIds` 为可选别名字段；当前官方插件默认留空，仅在明确需要宿主侧别名迁移时才使用
- 一个编号只认一个插件。`momobako.` 和 `builtin.` 开头的编号留给官方插件，不是随附的插件，编号和 `legacyPluginIds` 都不能用（不分大小写），装不上，直接放进插件目录也读不进来
- `legacyPluginIds` 不能是别的插件的编号或旧编号，这样的包装不上；直接放进插件目录时，几个插件争一个旧编号时归随附的官方插件，都不是随附的就对谁都不生效
- 换了编号的新版本在 `legacyPluginIds` 写旧编号。安装不会替用户换掉旧包，会提示先在插件管理里删掉旧的再装；装好以后用旧编号登记的资源库认到新插件，设置要重新填
- 本轮不支持同一 `pluginId` 多版本并存
- 若 `<serviceRoot>/plugins` 中出现重复 `pluginId`，当前策略是拒绝安装第二个包
`plugin.project.json` 用于描述该独立工程的本地构建方式，例如：

```json
{
  "pluginId": "momobako.parser.asmr-folder",
  "build": {
    "type": "cargo-native",
    "sourceDir": "src",
    "outputDir": ".dist/parser-asmr-folder"
  }
}
```

常见 `build.type`：

- `cargo-native`
- `cargo-process`
- `manifest-only`

还没实现、不该给用户装的插件写 `"release": false`：`yarn build` 不构建它，点名时照样能构建。
