//! 音视频的来源：把一条播放请求换成本地文件，打开成流式会话；打不开时整段读出来用旧的内存解码。
//!
//! 本地条目的路径由仓库服务给出。在线条目先经 Mutsuki 协议 `momobako.playback.prepare` 让来源插件把音频准备到本地。
//!
//! 网易云这类来源资源库里的单曲是虚拟条目（`is_virtual`），仓库里没有文件。预览页和播放条遇到
//! 在线条目时在任务线程里跑一次这个协议（`dispatch/inspect.rs`、`dispatch/player.rs`）。
//!
//! - Nana 的解码只认本地文件：用响应里的 `localPath`，没有时用 `tempFilePath`（网易云插件两者相同，都在资源库
//!   本地缓存的 `.momo/cache/netease-playback` 下）。来源只交回网址（`sourceUrl`）时不另去下载它，按失败交回。
//! - 进度事件随结果一起交回（`docs/api-design.md`），准备期间看不到中间阶段，界面停在「准备音频」和不定进度，
//!   和旧版一样。
//! - 切曲、停止、换仓库时不取消任务：`execute` 不交出任务编号，来源插件下载中途也不看取消。旧的结果按代次丢弃
//!   （`player_clip::finish_load`、`inspect_support::note_media`）。
//! - 后端在播放源准备好时写下访问时间，结果里带上 [`SourcePrep::prepared`]，归约当场改「最近使用」。
//! - 准备失败（登录失效、网络、缓存目录不可用）记进系统日志，交回来源的原话，预览框和播放条给「重试」。

use std::path::{Path, PathBuf};

use serde_json::json;

use crate::backend::app::{RepositoryQueryService, TaskService};
use crate::backend::services::logging::write_log;
use crate::backend::services::mutsuki_runner::PlaybackPrepare;
use crate::backend::services::repository::{
    EntryPlaybackRequest, EntryPlaybackSourceResponse, FileReadRequest, SystemLogLocationInput,
    SystemLogWriteRequest,
};
use crate::shell::inspect_lyrics::{LyricHint, hint_from_prepare};
use crate::shell::player::{MediaSource, StreamParts, decode_media, open_stream};
use crate::shell::{MediaParts, SourcePrep};

/// 来源只交回网址、没有本地文件时的原因。
pub(crate) const URL_ONLY: &str = "来源只交回了网络地址，没有本地文件，无法播放";

/// 是谁要准备播放源：日志里分开写成 `player.prepareSource` 和 `preview.prepareSource`。
#[derive(Clone, Copy, Debug)]
pub(crate) enum Requester {
    Player,
    Preview,
}

impl Requester {
    fn action(self) -> &'static str {
        match self {
            Self::Player => "player.prepareSource",
            Self::Preview => "preview.prepareSource",
        }
    }

    fn message(self) -> &'static str {
        match self {
            Self::Player => "播放列表播放源准备失败。",
            Self::Preview => "预览播放源准备失败。",
        }
    }
}

/// 一次打开音视频的请求。
pub(crate) struct MediaRequest<'a> {
    pub requester: Requester,
    pub repo_id: &'a str,
    pub path: &'a str,
    pub extension: &'a str,
    pub virtual_entry: bool,
}

/// 打开的结果。
pub(crate) enum Opened {
    Stream(StreamParts),
    /// 流式会话打不开时整段解进内存的后备，和旧的内存播放器一起删（`shell/player/stream.rs`）。
    Memory(MediaParts),
}

/// 在任务线程里打开一条音视频。
///
/// 先拿到本地文件再打开流式会话。打不开时照旧读出全部字节解码：能解就放，解不开时交回的原因和以前一样。
/// 在线条目成功时附带后端写下的访问；播放源准备失败或读不出来时标成可以重试，已经读到文件的解码失败不标。
pub(crate) fn open_media(
    query: &RepositoryQueryService,
    tasks: &TaskService,
    request: MediaRequest<'_>,
) -> (Result<Opened, String>, SourcePrep, LyricHint) {
    let MediaRequest {
        requester,
        repo_id,
        path,
        extension,
        virtual_entry,
    } = request;
    if virtual_entry {
        let (local, hint) = prepare_local(tasks, requester, repo_id, path);
        let local = match local {
            Ok(local) => PathBuf::from(local),
            Err(error) => return (Err(error), SourcePrep::failed(), hint),
        };
        let mut prep =
            SourcePrep::prepared(repo_id, path, &crate::shell::admin::support::now_iso8601());
        let result = open_or_decode(repo_id, extension, &local, || {
            read_prepared(requester, repo_id, path, &local).inspect_err(|_| prep.retryable = true)
        });
        return (result, prep, hint);
    }
    let file = || FileReadRequest {
        repo_id: repo_id.to_string(),
        path: path.to_string(),
    };
    let read_error = |error: String| {
        eprintln!("Nana 音视频读取失败：{path}：{error}");
        match requester {
            Requester::Player => format!("无法读取当前项：{error}"),
            Requester::Preview => error,
        }
    };
    let result = query
        .resolve_file_path(file())
        .map_err(read_error)
        .and_then(|local| {
            open_or_decode(repo_id, extension, &local, || {
                query.read_file(file()).map_err(read_error)
            })
        });
    (result, SourcePrep::default(), LyricHint::Absent)
}

/// 准备一条在线条目的播放源并读出字节，图片幻灯片用。成功时附带后端写下的访问，失败标成可以重试。
pub(crate) fn prepare_and_read(
    tasks: &TaskService,
    requester: Requester,
    repo_id: &str,
    path: &str,
) -> (Result<Vec<u8>, String>, SourcePrep) {
    let local = match prepare_local(tasks, requester, repo_id, path).0 {
        Ok(local) => PathBuf::from(local),
        Err(error) => return (Err(error), SourcePrep::failed()),
    };
    let mut prep =
        SourcePrep::prepared(repo_id, path, &crate::shell::admin::support::now_iso8601());
    let bytes = read_prepared(requester, repo_id, path, &local);
    prep.retryable = bytes.is_err();
    (bytes, prep)
}

/// 读出准备好的本地文件。失败写进系统日志。
fn read_prepared(
    requester: Requester,
    repo_id: &str,
    path: &str,
    local: &Path,
) -> Result<Vec<u8>, String> {
    std::fs::read(local).map_err(|error| {
        let reason = format!("读取播放源失败：{error}");
        let shown = local.display();
        report_failure(requester, repo_id, path, &format!("{reason}（{shown}）"));
        reason
    })
}

/// 打开流式会话，打不开时用 `read` 读出全部字节整段解码。
fn open_or_decode(
    repo_id: &str,
    extension: &str,
    local: &Path,
    read: impl FnOnce() -> Result<Vec<u8>, String>,
) -> Result<Opened, String> {
    let source = MediaSource {
        path: local.to_path_buf(),
        extension: extension.to_string(),
    };
    match open_stream(repo_id, source) {
        Ok(parts) => Ok(Opened::Stream(parts)),
        Err(error) => {
            eprintln!(
                "Nana 改用整段解码的后备播放器：{}：{error}",
                local.display()
            );
            decode_media(repo_id, extension, &read()?).map(Opened::Memory)
        }
    }
}

/// 准备一条在线条目的播放源，交回本地文件和歌词线索。失败时原因已经写进系统日志。
fn prepare_local(
    tasks: &TaskService,
    requester: Requester,
    repo_id: &str,
    path: &str,
) -> (Result<String, String>, LyricHint) {
    let request = EntryPlaybackRequest {
        repo_id: repo_id.to_string(),
        path: path.to_string(),
    };
    let prepared = tasks
        .run::<PlaybackPrepare>(request)
        .map(|output| output.result);
    let hint = prepared
        .as_ref()
        .map(hint_from_prepare)
        .unwrap_or(LyricHint::Absent);
    let local = prepared
        .and_then(|response| local_source(&response))
        .inspect_err(|error| report_failure(requester, repo_id, path, error));
    (local, hint)
}

/// 从准备好的结果里取本地文件：本地路径，没有时临时文件。只有网址时没有能读的文件。
pub(crate) fn local_source(response: &EntryPlaybackSourceResponse) -> Result<String, String> {
    let filled = |value: &Option<String>| {
        value
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    if let Some(local) = filled(&response.local_path).or_else(|| filled(&response.temp_file_path)) {
        return Ok(local);
    }
    match filled(&response.source_url) {
        Some(url) => {
            eprintln!("Nana 播放源只有网址，Nana 只解本地文件：{url}");
            Err(URL_ONLY.into())
        }
        None => Err("播放源不可用".into()),
    }
}

/// 准备失败写进标准错误和系统日志，记在这个资源库名下。
fn report_failure(requester: Requester, repo_id: &str, path: &str, error: &str) {
    eprintln!("Nana {}{path}：{error}", requester.message());
    let request = SystemLogWriteRequest {
        level: "error".into(),
        category: "playback".into(),
        action: requester.action().into(),
        message: requester.message().into(),
        context: Some(json!({ "path": path, "message": error })),
        repo_id: Some(repo_id.to_string()),
        plugin_id: None,
        source_kind: Some("host".into()),
        source_label: None,
        location: Some(SystemLogLocationInput {
            module_path: Some(module_path!().into()),
            file: Some(file!().into()),
            line: Some(line!()),
        }),
    };
    if let Err(error) = write_log(request) {
        eprintln!("Nana 写入播放源失败日志失败：{error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(
        local: Option<&str>,
        temp: Option<&str>,
        url: Option<&str>,
    ) -> EntryPlaybackSourceResponse {
        EntryPlaybackSourceResponse {
            repo_id: "repo".into(),
            path: "a.mp3".into(),
            media_type: "audio/mpeg".into(),
            source_url: url.map(str::to_string),
            local_path: local.map(str::to_string),
            temp_file_path: temp.map(str::to_string),
            lyric_path: None,
            word_lyric_path: None,
            expires_at: None,
            size_bytes: None,
            modified_at: None,
        }
    }

    /// 本地文件优先用本地路径，没有时用临时文件。
    #[test]
    fn local_source_prefers_the_local_file() {
        let both = response(Some("D:/cache/a.mp3"), Some("D:/cache/b.mp3"), None);
        assert_eq!(local_source(&both).as_deref(), Ok("D:/cache/a.mp3"));
        let temp = response(Some(" "), Some("D:/cache/b.mp3"), None);
        assert_eq!(local_source(&temp).as_deref(), Ok("D:/cache/b.mp3"));
    }

    /// 只有网址时不去下载它，按失败交回；什么都没有也是失败。
    #[test]
    fn url_only_or_empty_sources_fail() {
        let url_only = response(None, None, Some("https://music.example/a.mp3"));
        assert_eq!(local_source(&url_only), Err(URL_ONLY.to_string()));
        assert_eq!(
            local_source(&response(None, None, None)),
            Err("播放源不可用".to_string())
        );
    }
}
