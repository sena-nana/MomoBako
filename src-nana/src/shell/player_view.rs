//! 播放集页和底部播放条的组合。
//!
//! 播放集页是一张 bg-elev 面板：眉题、标题、「播放器 · N 项」和右上角播放；下面每条是
//! 白底圆角行（拖动柄、扩展名方块、文件名和路径、播放与移除），最后是播放条。
//! 没点开播放集时只有虚线空框。播放集页本身（投影、信号和视图）在 `shell/player_view/playlist.rs`。
//! 播放条（`shell/player_view/bar.rs`，NanaUI 的 `MediaTransportBar` 加媒体行）由文件页、预览页和播放集页共用，
//! 信号跟着各路由的常驻信号走。

use super::player::PlayerMessage;
use super::{ShellMessage, ShellViewModel};

pub(super) mod bar;
pub(super) mod cover;
pub(super) mod icons;
pub(crate) mod mini;
pub(super) mod playlist;

/// 拼进键的外部文本（条目编号、路径）：`/` 是键路径分隔符，`%` 和 `/` 转义成 `%25`、`%2F`，
/// 不同的原文不会撞成同一个键。
pub(crate) fn key_part(text: &str) -> String {
    text.replace('%', "%25").replace('/', "%2F")
}

/// 没有对应播放插件时，页眉和行上的播放都不可点。
pub(super) fn playlist_plugin_missing(model: &ShellViewModel, player_type_id: &str) -> bool {
    let ready = model
        .player
        .candidates
        .iter()
        .any(|candidate| candidate.player_type_id == player_type_id)
        || model
            .player
            .contributions
            .iter()
            .any(|player| player.player_type_id == player_type_id);
    !ready
}

fn player_message(message: PlayerMessage) -> ShellMessage {
    ShellMessage::Player(message)
}
