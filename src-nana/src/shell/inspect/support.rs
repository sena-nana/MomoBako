//! 预览扩展名分派、文本字节上限和可解码音频的预览会话。搜索条件解析在 `shell/inspect/search/request.rs`。
//!
//! Markdown 先于普通文本。压缩包、PDF、文档和模型走内置绘制（`shell/inspect/native_preview.rs`）。插件清单声明的预览
//! 贡献要运行插件的前端组件，Nana 不运行；随附插件声明的扩展名都已经在这几张表里。
//! 认不出的扩展名不预览：显示缩略图或类型图标，不写字。
//! 能解出的 WAV、mp3、flac、ogg 同时带上 PCM，供预览和播放条共用同一出声游标。

mod video_preview;
pub(crate) use video_preview::VideoFrame;

/// 包内预览：只接受纯 Rust 能解的未压缩 AVI，返回画面。不是这类返回 `Ok(None)`。不返回 PCM。
pub(super) fn uncompressed_avi_frames(bytes: &[u8]) -> Result<Option<Vec<VideoFrame>>, String> {
    video_preview::uncompressed_avi_frames(bytes)
}
#[cfg(test)]
pub(super) fn sample_uncompressed() -> Vec<u8> {
    video_preview::sample_uncompressed()
}
/// 系统媒体基础读得了的多帧 AVI，流式播放的测试用。
#[cfg(all(test, windows))]
pub(crate) fn sample_avi(count: u32, width: u32, height: u32, fps: u32) -> Vec<u8> {
    video_preview::sample_frames(count, width, height, fps)
}

use std::collections::BTreeMap;

use serde_json::Value;

use crate::backend::services::image_codec::is_image_extension;
use crate::backend::services::mutsuki_host::plugin_decodes;
use crate::backend::services::repository::{MetadataEntry, PlaybackSessionState};

use super::PreviewKind;

const TEXT_BYTE_LIMIT: usize = 768 * 1024;

const MARKDOWN_EXTENSIONS: &[&str] = &["md", "markdown", "mdown", "mkd", "mkdn", "mdx"];
const TEXT_EXTENSIONS: &[&str] = &[
    "txt",
    "text",
    "log",
    "csv",
    "tsv",
    "json",
    "jsonl",
    "yaml",
    "yml",
    "toml",
    "xml",
    "html",
    "css",
    "scss",
    "sass",
    "less",
    "js",
    "jsx",
    "ts",
    "tsx",
    "vue",
    "rs",
    "py",
    "rb",
    "go",
    "java",
    "c",
    "h",
    "cpp",
    "hpp",
    "cs",
    "php",
    "sh",
    "bash",
    "zsh",
    "ps1",
    "bat",
    "cmd",
    "ini",
    "cfg",
    "conf",
    "env",
    "gitignore",
    "gitattributes",
];
const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mov", "mkv", "webm", "avi", "m4v"];
const AUDIO_EXTENSIONS: &[&str] = &["mp3", "wav", "ogg", "flac", "m4a", "aac", "opus"];
/// 扩展名分派：先看宿主自己会的（[`classify_builtin`]），都不会时有解码插件认它就是图片，否则认不出。
pub fn classify(extension: &str) -> PreviewKind {
    match classify_builtin(extension) {
        PreviewKind::Unsupported if plugin_decodes(&normalize_extension(extension)) => {
            PreviewKind::Image
        }
        kind => kind,
    }
}

/// 宿主自己会预览的扩展名：图片、Markdown（先于普通文本）、文本、音视频，再是内置的压缩包、PDF、文档和模型。
/// 压缩包里的文件只有内存里的字节，用不了解码插件，按这个分派。
pub fn classify_builtin(extension: &str) -> PreviewKind {
    let extension = normalize_extension(extension);
    if is_image_extension(&extension) {
        return PreviewKind::Image;
    }
    if MARKDOWN_EXTENSIONS.contains(&extension.as_str()) {
        return PreviewKind::Markdown;
    }
    if TEXT_EXTENSIONS.contains(&extension.as_str()) {
        return PreviewKind::Text;
    }
    if VIDEO_EXTENSIONS.contains(&extension.as_str())
        || AUDIO_EXTENSIONS.contains(&extension.as_str())
    {
        return PreviewKind::Media;
    }
    if let Some((view_id, label)) = super::native_preview::builtin_view(&extension) {
        return PreviewKind::Native {
            view_id: view_id.to_string(),
            label: label.to_string(),
        };
    }
    PreviewKind::Unsupported
}

/// 文本预览读出的内容。只显示了开头一段时，`truncated_at` 记实际解码的字节数。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PreviewText {
    pub text: String,
    pub truncated_at: Option<u64>,
}

/// 和 text-preview 一致：只取前 768 KiB，按 BOM 认 UTF-8 / UTF-16，其余按 UTF-8 宽松解码。
///
/// 截断处若切在多字节字符中间，丢掉这半个字符，不在末尾留替换符。
pub fn prepare_text(bytes: &[u8]) -> PreviewText {
    let truncated = bytes.len() > TEXT_BYTE_LIMIT;
    let shown = &bytes[..bytes.len().min(TEXT_BYTE_LIMIT)];
    PreviewText {
        text: decode_text(shown, truncated),
        truncated_at: truncated.then_some(shown.len() as u64),
    }
}

/// 按 BOM 选编码：EF BB BF 是 UTF-8，FF FE / FE FF 是 UTF-16 小端 / 大端，没有 BOM 按 UTF-8。
fn decode_text(bytes: &[u8], truncated: bool) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        return utf8_text(rest, truncated);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
        return utf16_text(rest, u16::from_le_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xfe, 0xff]) {
        return utf16_text(rest, u16::from_be_bytes);
    }
    utf8_text(bytes, truncated)
}

fn utf8_text(bytes: &[u8], truncated: bool) -> String {
    let bytes = if truncated {
        trim_partial_utf8(bytes)
    } else {
        bytes
    };
    String::from_utf8_lossy(bytes).into_owned()
}

/// UTF-16 两字节一个码元；截断留下的单个尾字节丢掉，坏的代理对换成替换符。
fn utf16_text(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> String {
    let units = bytes.chunks_exact(2).map(|pair| unit([pair[0], pair[1]]));
    char::decode_utf16(units)
        .map(|item| item.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// 算法：从末尾往前最多看 3 个字节，找到最后一个字符的首字节，按首字节算出该字符应有的长度；
/// 剩下的字节不够这个长度，说明截断切在了字符中间，把这半个字符去掉。
fn trim_partial_utf8(bytes: &[u8]) -> &[u8] {
    let tail = bytes.len().saturating_sub(3);
    for start in (tail..bytes.len()).rev() {
        let lead = bytes[start];
        if lead & 0b1100_0000 == 0b1000_0000 {
            continue;
        }
        let width = match lead {
            0xc0..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf7 => 4,
            _ => 1,
        };
        return if bytes.len() - start < width {
            &bytes[..start]
        } else {
            bytes
        };
    }
    bytes
}

/// 音视频预览先排队读文件；在线条目先准备播放源（见 `playback_prep.rs`）。可解码音频成功后才允许播放控制。
pub(super) fn begin_media(state: &mut super::InspectState, repo_id: &str, path: &str) {
    state.loading = true;
    state.body = super::PreviewBody::Empty;
    state.error.clear();
    state.media_retry = false;
    state.lyrics.clear();
    state.effects.push(super::InspectEffect::LoadMedia {
        repo_id: repo_id.to_string(),
        path: path.to_string(),
        generation: state.generation,
        virtual_entry: state.virtual_asset,
    });
}

/// 代次或路径过期时保留当前预览。可解码音频写入 paused 会话，其余失败；`retryable` 是失败出在准备在线条目的
/// 播放源上，预览框给「重试」。
pub(super) fn note_media(
    state: &mut super::InspectState,
    path: String,
    generation: u64,
    result: Result<PlaybackSessionState, String>,
    frames: Option<Vec<VideoFrame>>,
    prep: &super::super::SourcePrep,
) {
    if generation != state.generation || state.target_path.as_deref() != Some(path.as_str()) {
        eprintln!("Nana 忽略过期的音视频预览：{path}");
        return;
    }
    state.loading = false;
    match result {
        Ok(session) => {
            state.error.clear();
            state.media_retry = false;
            super::bridge::install_video(state, frames);
            // 播放源就绪、页面已经画出来以后才读歌词，读到了歌词列才出来。
            if prep.lyrics_pending {
                state.lyrics.clear();
                let repo_id = state.repo_id.clone().unwrap_or_default();
                state.effects.push(super::InspectEffect::LoadLyrics {
                    repo_id,
                    audio_path: path.clone(),
                    generation,
                    lyric_path: prep.lyric_path.clone(),
                });
            } else {
                state.lyrics = super::super::inspect_lyrics::parse_lrc(&prep.lyric_text);
            }
            state.body = super::PreviewBody::Media(session);
        }
        Err(error) => {
            eprintln!("Nana 音视频预览失败：{error}");
            super::bridge::install_video(state, None);
            state.lyrics.clear();
            let repo_id = state.repo_id.clone().unwrap_or_default();
            state.body = super::PreviewBody::Media(failed_session(&repo_id, error.clone()));
            state.error = error;
            state.media_retry = prep.retryable;
        }
    }
}

/// 预览内容读好以后要记的访问（先准备好预览文件或播放源，再记访问）。
pub(super) enum PreviewAccess {
    None,
    /// 在线条目的播放源准备好了，后端已经写下访问时间：当场改「最近使用」。结果过期了也改。
    Recorded {
        repo_id: String,
        path: String,
        at: String,
    },
    /// 当前预览的本地文件读好了字节，后端没有经手：排一次访问记录。
    Record {
        path: String,
    },
}

/// 在归约消费消息之前看出这次读取要记的访问。只有读的正是当前预览（代次和文件都对得上）、读成功了才记本地文件；
/// 图片的预览源由 `PreviewPixelsLoaded` 在壳层记。
pub(super) fn preview_access(
    state: &super::InspectState,
    message: &super::InspectMessage,
) -> PreviewAccess {
    let current = |path: &str, generation: u64| {
        generation == state.generation && state.target_path.as_deref() == Some(path)
    };
    match message {
        super::InspectMessage::MediaLoaded {
            prep:
                super::super::SourcePrep {
                    accessed: Some(access),
                    ..
                },
            ..
        }
        | super::InspectMessage::StreamLoaded {
            prep:
                super::super::SourcePrep {
                    accessed: Some(access),
                    ..
                },
            ..
        } => PreviewAccess::Recorded {
            repo_id: access.repo_id.clone(),
            path: access.path.clone(),
            at: access.at.clone(),
        },
        super::InspectMessage::MediaLoaded {
            path,
            generation,
            result: Ok(_),
            ..
        }
        | super::InspectMessage::StreamLoaded {
            path, generation, ..
        } if current(path, *generation) && !state.virtual_asset => {
            PreviewAccess::Record { path: path.clone() }
        }
        super::InspectMessage::BodyLoaded {
            path,
            generation,
            result: Ok(_),
            ..
        }
        | super::InspectMessage::NativeLoaded {
            path,
            generation,
            result: Ok(_),
        } if current(path, *generation) => PreviewAccess::Record { path: path.clone() },
        _ => PreviewAccess::None,
    }
}

/// 歌词文件读完。代次或路径对不上就丢掉，正在读的那一份继续留着。
/// 空正文把「读取歌词...」换成「暂无歌词」，不编造歌词。
pub(super) fn note_lyrics(
    state: &mut super::InspectState,
    path: String,
    generation: u64,
    text: String,
) {
    if generation != state.generation || state.target_path.as_deref() != Some(path.as_str()) {
        eprintln!("Nana 忽略过期的歌词：{path}");
        return;
    }
    state.lyrics = super::super::inspect_lyrics::parse_lrc(&text);
}

/// 预览框里的「重试」：在线条目的播放源准备失败以后，换一个代次重新准备，上一次晚到的结果丢掉。
/// 不是这种失败（解码失败、已经换了文件）时不动。
pub(super) fn retry_media(state: &mut super::InspectState) {
    if !state.media_retry || state.kind != Some(PreviewKind::Media) {
        eprintln!("Nana 当前预览没有可以重试的播放源准备");
        return;
    }
    replay_media(state);
}

/// 换一个代次把正在预览的音视频重新装一遍，装好以后自己开始放。播放器已经换去放别的时用它换回来。
pub(super) fn replay_media(state: &mut super::InspectState) {
    if state.kind != Some(PreviewKind::Media) {
        eprintln!("Nana 正在预览的不是音视频，不能重新播放");
        return;
    }
    let (Some(repo_id), Some(path)) = (state.repo_id.clone(), state.target_path.clone()) else {
        eprintln!("Nana 重新装载预览缺少资源库或文件");
        return;
    };
    state.generation += 1;
    begin_media(state, &repo_id, &path);
}

/// 一次预览解出的会话、音轨和可选画面。
#[derive(Clone, Debug)]
pub struct MediaParts {
    pub session: PlaybackSessionState,
    pub pcm: Option<crate::shell::player::PreviewPcm>,
    pub frames: Option<Vec<video_preview::VideoFrame>>,
}

/// WAV 优先。失败后再试 mp3、flac、ogg/Vorbis，然后解视频容器。没有画面的 m4a、aac、opus 走媒体基础音轨。认不出的字节仍是没有解码器。
#[cfg(test)]
pub(crate) fn preview_media_session(
    repo_id: &str,
    bytes: &[u8],
) -> Result<PlaybackSessionState, String> {
    preview_media_parts(repo_id, bytes).map(|parts| parts.session)
}

/// 会话、PCM 和画面一次解出。播放时由壳层装进 winmm 游标；测试构建不打开设备。
pub(crate) fn preview_media_parts(repo_id: &str, bytes: &[u8]) -> Result<MediaParts, String> {
    match crate::shell::player::pcm_from_bytes(bytes) {
        Ok(pcm) => {
            let duration = pcm.duration_ms;
            Ok(MediaParts {
                session: paused_audio_session(repo_id, duration),
                pcm: Some(pcm),
                frames: None,
            })
        }
        Err(_) => match video_preview::open_clip(repo_id, bytes) {
            Ok((session, pcm, frames)) => Ok(MediaParts {
                session,
                pcm,
                frames: Some(frames),
            }),
            Err(error) => {
                eprintln!("Nana 视频预览失败：{error}");
                Err(error)
            }
        },
    }
}

fn paused_audio_session(repo_id: &str, duration_ms: u64) -> PlaybackSessionState {
    PlaybackSessionState {
        status: "paused".into(),
        duration_ms: Some(duration_ms),
        can_seek: true,
        can_volume: true,
        error: None,
        ..fresh_session(repo_id)
    }
}

fn failed_session(repo_id: &str, error: String) -> PlaybackSessionState {
    PlaybackSessionState {
        status: "failed".into(),
        error: Some(error),
        ..fresh_session(repo_id)
    }
}

fn fresh_session(repo_id: &str) -> PlaybackSessionState {
    PlaybackSessionState {
        session_id: format!("preview-{repo_id}"),
        repo_id: repo_id.to_string(),
        playlist_id: String::new(),
        playlist_item_id: None,
        status: "loading".into(),
        current_time_ms: 0,
        duration_ms: None,
        volume: 1.0,
        can_seek: false,
        can_volume: false,
        error: None,
        updated_at: String::new(),
    }
}

pub(super) fn extension_of(extension: &str, filename: &str) -> String {
    let extension = normalize_extension(extension);
    if !extension.is_empty() {
        return extension;
    }
    filename
        .rsplit_once('.')
        .map(|(_, suffix)| normalize_extension(suffix))
        .unwrap_or_default()
}

fn normalize_extension(extension: &str) -> String {
    extension
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase()
}

/// 扩展名是不是视频容器。音视频预览失败时按它选标题。
/// 能放的声音文件。
pub(crate) fn is_audio_extension(extension: &str) -> bool {
    AUDIO_EXTENSIONS.contains(&normalize_extension(extension).as_str())
}

pub(crate) fn is_video_extension(extension: &str) -> bool {
    VIDEO_EXTENSIONS.contains(&normalize_extension(extension).as_str())
}

pub(super) fn metadata_string(metadata: &[MetadataEntry], key: &str) -> Option<String> {
    metadata
        .iter()
        .find(|entry| entry.key == key)
        .and_then(|entry| entry.value.as_str().map(str::to_string))
}

pub(super) fn metadata_rating(metadata: &[MetadataEntry]) -> i64 {
    metadata
        .iter()
        .find(|entry| entry.key == "rating")
        .and_then(|entry| {
            entry
                .value
                .as_i64()
                .or_else(|| entry.value.as_f64().map(|value| value.round() as i64))
        })
        .map(|value| value.clamp(0, 5))
        .unwrap_or(0)
}

/// 元数据 `tagGroups` 展平成标签：字符串项直接用；旧格式的对象项
/// `{ label, tags }` 取它 `tags` 里的字符串，`tags` 里没有字符串时取 `label`。去空白、去重，保持原顺序。
/// 不是数组时返回 `None`，由调用方退回索引标签。
pub(super) fn metadata_tags(metadata: &[MetadataEntry]) -> Option<Vec<String>> {
    let value = metadata
        .iter()
        .find(|entry| entry.key == "tagGroups")?
        .value
        .as_array()?;
    Some(flatten_tag_groups(value))
}

/// 列表行元数据的评分，没有这个键时为 `None`（分类视图的行来自摘要，不带元数据）。
pub(in crate::shell) fn map_rating(metadata: &BTreeMap<String, Value>) -> Option<i64> {
    metadata
        .contains_key("rating")
        .then(|| preview_rating(metadata))
}

/// 列表行元数据的标签组，展平；没有或不是数组时为 `None`。
pub(in crate::shell) fn map_tags(metadata: &BTreeMap<String, Value>) -> Option<Vec<String>> {
    metadata
        .get("tagGroups")?
        .as_array()
        .map(|items| flatten_tag_groups(items))
}

/// 从预览条目的元数据取出编辑器的四个输入。
///
/// 评分不是有限数字时是 0。`comment` 是空字符串时用 `note`，不去掉首尾空白。
/// `tagGroups` 不是数组时是空列表，不退回索引标签。
pub(super) fn preview_entry_editor(
    metadata: &BTreeMap<String, Value>,
) -> (i64, String, String, Vec<String>) {
    let comment = json_string(metadata, "comment");
    let comment = if comment.is_empty() {
        json_string(metadata, "note")
    } else {
        comment
    };
    let tags = match metadata.get("tagGroups") {
        Some(Value::Array(items)) => flatten_tag_groups(items),
        _ => Vec::new(),
    };
    (
        preview_rating(metadata),
        comment,
        json_string(metadata, "link"),
        tags,
    )
}

/// 预览页打开、且草稿还没改过时，用列表条目盖住编辑器的四个输入。正在输入时不动。
pub(crate) fn adopt_preview_entry(
    state: &mut super::InspectState,
    metadata: &BTreeMap<String, Value>,
) {
    if state.dirty() {
        return;
    }
    let (rating, comment, link, tags) = preview_entry_editor(metadata);
    state.draft.rating = rating;
    state.baseline.rating = rating;
    state.draft.comment = comment.clone();
    state.baseline.comment = comment;
    state.draft.link = link.clone();
    state.baseline.link = link;
    state.draft.tags = tags.clone();
    state.baseline.tags = tags;
}

fn json_string(metadata: &BTreeMap<String, Value>, key: &str) -> String {
    metadata
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// 评分：只有有限数字才四舍五入并夹到 0–5。
fn preview_rating(metadata: &BTreeMap<String, Value>) -> i64 {
    let Some(Value::Number(number)) = metadata.get("rating") else {
        return 0;
    };
    let Some(value) = number.as_f64().filter(|value| value.is_finite()) else {
        return 0;
    };
    (value.round() as i64).clamp(0, 5)
}

fn flatten_tag_groups(items: &[Value]) -> Vec<String> {
    let mut tags = Vec::new();
    for item in items {
        for tag in tag_group_item(item) {
            if !tags.iter().any(|existing| existing == &tag) {
                tags.push(tag);
            }
        }
    }
    tags
}

/// `tagGroups` 的一项展平出来的标签。认不出的项（数字、空对象）记日志后不出标签。
fn tag_group_item(item: &Value) -> Vec<String> {
    let trimmed = |value: &Value| {
        value
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
    };
    match item {
        Value::String(_) => trimmed(item).into_iter().collect(),
        Value::Object(group) => {
            let nested = group
                .get("tags")
                .and_then(Value::as_array)
                .map(|tags| tags.iter().filter_map(trimmed).collect::<Vec<_>>())
                .unwrap_or_default();
            if !nested.is_empty() {
                return nested;
            }
            let label = group.get("label").and_then(trimmed);
            if label.is_none() {
                eprintln!("Nana 旧格式标签组没有标签也没有名称：{item}");
            }
            label.into_iter().collect()
        }
        other => {
            eprintln!("Nana 标签组里有认不出的项：{other}");
            Vec::new()
        }
    }
}

/// 元数据值画成一行字：字符串去掉首尾空白；数字、布尔原样；全是标量的数组用「，」连起来
/// （空的项跳过）；含对象的数组和对象写紧凑 JSON；null 是空串。
pub(in crate::shell) fn display_value(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.trim().to_string(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Array(items)
            if items
                .iter()
                .all(|item| !item.is_array() && !item.is_object()) =>
        {
            items
                .iter()
                .map(display_value)
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join("，")
        }
        other => other.to_string(),
    }
}

/// 把详情卡里的只读行从元数据抄进事实。缺字段留空，不补当前时间。
pub(super) fn fill_recorded_facts(facts: &mut super::FileFacts, metadata: &[MetadataEntry]) {
    facts.added_to_library_at = metadata_string(metadata, "addedToLibraryAt").unwrap_or_default();
    facts.file_created_at = metadata_string(metadata, "fileCreatedAt").unwrap_or_default();
    facts.file_modified_meta = metadata_string(metadata, "fileModifiedAt").unwrap_or_default();
    facts.meta_width = metadata_u32(metadata, "width");
    facts.meta_height = metadata_u32(metadata, "height");
    facts.original_size_bytes = metadata_f64(metadata, "originalSizeBytes");
}

fn metadata_u32(metadata: &[MetadataEntry], key: &str) -> u32 {
    let Some(value) = metadata
        .iter()
        .find(|entry| entry.key == key)
        .map(|entry| &entry.value)
    else {
        return 0;
    };
    let number = match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    };
    match number {
        Some(number) if number.is_finite() && number > 0.0 && number <= u32::MAX as f64 => {
            number.round() as u32
        }
        _ => {
            eprintln!("Nana 元数据尺寸不是正数：{key}");
            0
        }
    }
}

fn metadata_f64(metadata: &[MetadataEntry], key: &str) -> Option<f64> {
    let value = metadata
        .iter()
        .find(|entry| entry.key == key)
        .map(|entry| &entry.value)?;
    let number = match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    };
    match number {
        Some(number) if number.is_finite() && number >= 0.0 => Some(number),
        _ => {
            eprintln!("Nana 原始大小不是非负数字：{key}");
            None
        }
    }
}
