//! 哪些扩展名是能放的声音和视频，各由谁解。预览、播放条、图标和流式解码都看这里。
//!
//! 认不认成「音频」这种素材由库类型插件的清单决定；这里只管能不能放。清单认、这里没有的（APE、WavPack、
//! MIDI）能收进来、能看信息，放不了。

/// 视频，由系统的媒体基础（只有 Windows 有）和 ffmpeg 解。`ts` 和 TypeScript 源码同名，不在里面。
pub(crate) const VIDEO: &[&str] = &[
    "mp4", "mov", "mkv", "webm", "avi", "m4v", "wmv", "flv", "m2ts", "mpg", "mpeg",
];
/// 自己能解的压缩音频，各平台都能放。WAV 另有解析。
pub(crate) const COMPRESSED_AUDIO: &[&str] = &[
    "mp3", "flac", "ogg", "opus", "m4a", "aac", "aiff", "aif", "mka",
];
/// 只有媒体基础能解的音频。
pub(crate) const SYSTEM_AUDIO: &[&str] = &["wma"];
/// 自己也能解，但有媒体基础时先用它：它还支持 HE-AAC 和多一些的封装写法。
pub(crate) const SYSTEM_FIRST: &[&str] = &["m4a", "aac", "opus", "mka"];

/// 扩展名在不在单子里，大小写、前后空白和开头的点都不管。
pub(crate) fn listed(list: &[&str], extension: &str) -> bool {
    let extension = extension.trim().trim_start_matches('.');
    list.iter().any(|item| item.eq_ignore_ascii_case(extension))
}

/// 能放的声音文件。
pub(crate) fn is_audio(extension: &str) -> bool {
    listed(&["wav"], extension)
        || listed(COMPRESSED_AUDIO, extension)
        || listed(SYSTEM_AUDIO, extension)
}

/// 视频容器。
pub(crate) fn is_video(extension: &str) -> bool {
    listed(VIDEO, extension)
}
