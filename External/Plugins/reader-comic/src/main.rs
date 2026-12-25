//! 漫画取页的隔离进程入口。RAR 由 C++ 库解，坏文件最多弄崩这个进程，不影响宿主。

fn main() {
    momobako_mutsuki_plugin_sdk::process::run_process(momobako_reader_comic::handle_call);
}
