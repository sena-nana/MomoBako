# Backend Rust Example

这个示例是用户能安装的最小后端插件：`ping` 方法交回 `pong`。

- `manifest.json`：编号用 `example.` 开头。换成自己的前缀，`momobako.` 和 `builtin.` 留给官方插件，用了装不上。
- `runtime` 是 `process`：用户安装的原生插件只能用独立进程，`native-dylib` 只给随附插件用。
- `plugin.toml`、`plugin.project.json`：打包要的 Mutsuki 执行清单和构建方式。改编号时，这两个文件和 `src/main.rs` 里的也要改。

它不在根 workspace 里，`yarn build` 也不构建它。要打成能安装的包：

1. 复制成 `External/Plugins/<plugin-slug>/`，把 `Cargo.toml` 里 SDK 的路径改成 `../_sdk/mutsuki-rust`
2. 把目录加进根 `Cargo.toml` 的 `workspace.members`
3. 运行一次 `cargo metadata --format-version 1`，让 `Cargo.lock` 认到新成员，构建时不再改它
4. 在主仓库根运行 `yarn plugins:build <plugin-slug>`、`yarn plugins:package`，包在 `External/Plugins/.packages`，在插件管理里安装

更多说明见 `External/Plugins/dev.md` 第 9 节。
