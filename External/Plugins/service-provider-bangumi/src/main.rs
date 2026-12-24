//! Bangumi 番剧候选源的隔离进程入口。

fn main() {
    momobako_mutsuki_plugin_sdk::process::run_process(
        momobako_service_provider_bangumi::handle_call,
    );
}
