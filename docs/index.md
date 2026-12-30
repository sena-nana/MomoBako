# MomoBako

MomoBako 是一个桌面资源库工作台，面向本地素材管理、文件同步、预览、缩略图和可扩展插件能力。桌面端是 NanaUI 原生壳层 `momobako-nana`。原来的 Vue 3 与 Tauri 2 界面已经删掉，Vue/Tauri 源码最后一次出现在提交 `1948ed9`。

## 文档入口

- [产品定位](./product.md)：做成什么、宿主和插件怎么分工、用户故事、每种类型的验收标准和现状。
- [插件界面方案](./plugin-ui-proposal.md)：插件自带的 `.vue` 界面在运行时装载，合同草案待确认。
- [架构](./architecture.md)：资源库布局、SQLite 存储、同步、缓存和插件运行时。
- [API 设计](./api-design.md)：宿主在进程内调用的资源库、文件、缩略图、插件和缓存接口，以及外部 HTTP API 和插件合同。
- [整体检查](./project-review.md)：架构、产品和界面交互的检查结论，哪些已改、哪些建议接着做。
- [接下来的方案](./next-plan.md)：还没做的事项、分阶段的做法、完成标准和要产品决定的问题。
- [接下来的架构变更](./next-architecture.md)：流式播放、联网候选源、分面和进度、批量整理要动的架构。
- [插件分层 TODO](./plugin-taxonomy-todo.md)：插件类别落地后的核心宿主、解析器、服务和库类型后续任务。
- [样式标准](./design/style-standard.md)：Nana 原生界面的样式分层、标准组件和扩展规则。
- [Nana 迁移边界](./nana-migration.md)：原生端的入口和运行命令、渲染和验收路径、服务和宿主事件边界、按领域列出的已接通能力、还没做和要靠设备验证的部分，以及怎么验证。
- [Nana 壳层绑定式视图](./nana-shell-view.md)：常驻壳层的分块、路由、浮层和对话框框架、全局状态区，以及把一块区域改成常驻的约定。
- [Nana 组件对应](./nana-component-map.md)：当前构建编译的 Nana 组件、产品用到的组件、旧框架对应、主题、图标和没有现成组件的部分。
- [NanaUI 盘点](./nanaui-audit.md)：自己写的通用能力里哪些 NanaUI 已有、哪些该由 NanaUI 补、哪些不该换。
- [行为和外观约定](./nana-behavior.md)：刷新、下载、任务进度、焦点、颜色和对话框这些看代码不容易看出来的约定。
- [Nana 离屏验收证据](./nana-offscreen-evidence.md)：离屏验收的命令、场景和证据文件，`scene_shots` 按场景出图，以及实况视觉和点击测试。
- 已归档，不再更新：[Nana 与 Vue 对照](./archive/nana-vue-parity.md)、[Nana 逻辑矩阵](./archive/nana-logic-matrix.md)。
- [Nana 设备矩阵](./nana-device-matrix.md)：离屏验收替代不了的设备验收项：真窗口、拖放和文件对话框、剪贴板和外部打开、托盘、IME、UIA/AccessKit。
- [流式播放真机验收](./nana-streaming-acceptance.md)：边读边放在 Windows 真机上要过的项目，全过以后删掉旧的内存播放器。
- [Nana 发布包](./nana-packaging.md)：用 `nana-packager` 打的两个 zip、包里的插件和外部程序、数据目录、本地打包和发布流程。

## 本地开发

项目使用 Node.js 26.5.0、Corepack 0.35.0 和 Yarn 4.17.1。首次准备 Node 26 环境时需显式安装 Corepack。

```bash
npm install --global corepack@0.35.0
corepack enable
corepack yarn install --immutable
(cd External/Plugins && corepack yarn install --immutable)
corepack yarn plugins:build
corepack yarn plugins:package
cargo run -p momobako-nana
corepack yarn verify
corepack yarn test:backend
```

`cargo run -p momobako-nana` 从仓库根目录启动桌面端，服务数据写在当前目录的 `.service-data`，随附插件读 `External/Plugins/.packages`，所以第一次运行前先构建并打包插件。

`yarn verify` 会串行运行 Node 脚本类型检查、测试和 `momobako-backend`、`momobako-nana` 的编译检查。`yarn test:backend` 运行 `momobako-backend` 的单元测试（`cargo test -p momobako-backend --locked`），不在 `yarn verify` 里，CI 单独执行。
