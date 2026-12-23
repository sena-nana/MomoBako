//! 压缩包解析器的隔离进程入口。RAR 由 C++ 库解析，坏文件最多弄崩这个进程，不影响宿主。

fn main() {
    momobako_mutsuki_plugin_sdk::process::run_process(momobako_parser_archive::handle_call);
}
