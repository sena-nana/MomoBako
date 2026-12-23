# 插件界面示例：分集命名

按番剧的作品名、集数和本集标题给文件起名，演示第二期的三种界面和后端处理。

| 界面 | 文件 | 演示 |
| --- | --- | --- |
| 预览 | `ui/preview.vue` | 宿主组件 `MediaPlayer`、按素材取数据、提出改名由用户确认 |
| 设置 | `ui/settings.vue` | 用本地状态改配置草稿，`refresh` 重取数据看效果，「保存」由宿主画 |
| 工具页 | `ui/tool.vue` | 输入、提交事件、表格 |

- `src/naming.rs`：回答 `ui.data` 和 `ui.event`，不依赖宿主，可以单独测。
- `src/main.rs`：独立进程入口。用户安装的原生插件只能用独立进程。

```bash
cargo test --manifest-path External/Plugins/example/plugin-ui/Cargo.toml
```

它不在根 workspace 里，也不经 `yarn build` 构建。要打成可安装的包，照 `service-archive-preview/` 补上 `plugin.project.json` 和 `plugin.toml`，步骤见 `External/Plugins/dev.md` 第 9 节。界面能用的元素和数据见 `docs/plugin-ui-proposal.md`。
