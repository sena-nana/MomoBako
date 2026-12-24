//! 归档预览插件的隔离进程入口，使用逐行 JSON 请求响应协议。

fn main() {
    momobako_mutsuki_plugin_sdk::process::run_process(
        momobako_service_archive_preview::handle_call,
    );
}
