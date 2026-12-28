//! 3D 模型插件的隔离进程入口。坏文件最多弄崩这个进程，不影响宿主。

fn main() {
    momobako_mutsuki_plugin_sdk::process::run_process(momobako_parser_model::handle_call);
}
