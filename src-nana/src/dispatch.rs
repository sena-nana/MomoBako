//! 领域服务派发层：把壳层的意图交给 `momobako-backend` 的应用服务，结果作为新消息回到事件循环。
//!
//! 壳层（`shell`）只归约状态、排出副作用，不碰服务；这里是唯一调用服务的地方。每次 `update` 在归约之后调用
//! [`queued`]，依次取走各表面排下的副作用（`take_effects`），交给对应的子模块。
//!
//! 每个子模块对应壳层的一个表面，入口都叫 `effects`。任务一律经 [`task_guard::spawn_service`] 提交到 NanaUI 的
//! 任务线程：服务没起来、任务排不进去或任务 panic 时，按失败消息送回，界面不会停在进行中。服务调用是同步的，
//! 只在任务线程里做，不占 UI 线程。

use nana_ui::RuntimeProgramContext;

use crate::MomoBakoApplication;
use crate::shell::ShellMessage;

pub(crate) mod admin;
pub(crate) mod archive_page;
pub(crate) mod clients;
pub(crate) mod collections;
pub(crate) mod design_page;
pub(crate) mod download;
pub(crate) mod duplicates;
pub(crate) mod files;
pub(crate) mod font_page;
pub(crate) mod gather;
pub(crate) mod group_list;
pub(crate) mod inspect;
pub(crate) mod launch_page;
mod legacy_asmr_playlist;
pub(crate) mod library;
pub(crate) mod library_views;
pub(crate) mod lookup;
pub(crate) mod model_page;
pub(crate) mod motion;
pub(crate) mod operations;
pub(crate) mod playback_source;
pub(crate) mod player;
pub(crate) mod plugin_ui;
pub(crate) mod progress;
pub(crate) mod read_page;
pub(crate) mod sidebar;
pub(crate) mod sync;
pub(crate) mod tags;
pub(crate) mod take;
pub(crate) mod task_guard;
pub(crate) mod watch;
pub(crate) mod waveform;
pub(crate) mod workspace;

/// 按固定顺序取走各表面排下的副作用交给领域服务。工作台在前（换仓库会先停播放），文件和检查器在后。
/// 归约一条消息以后、准备一帧以后、计时器到点以后都调。
pub(crate) fn queued(app: &mut MomoBakoApplication, context: &RuntimeProgramContext<ShellMessage>) {
    workspace::effects(app, context);
    player::effects(app, context);
    admin::effects(app, context);
    plugin_ui::effects(app, context);
    sidebar::effects(app, context);
    sync::effects(app, context);
    files::effects(app, context);
    operations::effects(app, context);
    tags::effects(app, context);
    duplicates::effects(app, context);
    gather::effects(app, context);
    watch::effects(app, context);
    collections::effects(app, context);
    inspect::effects(app, context);
    library::effects(app, context);
    library_views::effects(app, context);
    group_list::effects(app, context);
    waveform::effects(app, context);
    read_page::effects(app, context);
    font_page::effects(app, context);
    model_page::effects(app, context);
    motion::effects(app, context);
    design_page::effects(app, context);
    launch_page::effects(app, context);
    archive_page::effects(app, context);
    progress::effects(app, context);
    clients::effects(app, context);
    lookup::effects(app, context);
    take::effects(app, context);
}
