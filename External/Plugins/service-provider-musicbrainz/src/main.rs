//! MusicBrainz 联网候选源的隔离进程入口。

fn main() {
    momobako_mutsuki_plugin_sdk::process::run_process(
        momobako_service_provider_musicbrainz::handle_call,
    );
}
