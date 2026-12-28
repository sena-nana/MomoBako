//! 图片解码插件的进程入口：平时答宿主的调用；带 [`WORKER_ARGUMENT`] 起动时只解一张图就退出。

use momobako_decoder_image::worker::{run_worker, WORKER_ARGUMENT};

fn main() {
    if std::env::args().nth(1).as_deref() == Some(WORKER_ARGUMENT) {
        run_worker();
        return;
    }
    momobako_mutsuki_plugin_sdk::process::run_process(momobako_decoder_image::handle_call);
}
