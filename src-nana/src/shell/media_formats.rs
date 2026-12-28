//! 哪些扩展名是能放的声音和视频，各由谁解。预览、播放条、图标和流式解码都看这里。
//!
//! 认不认成「音频」这种素材由库类型插件的清单决定；这里只管能不能放。清单认、这里没有的（APE、WavPack、
//! MIDI）能收进来、能看信息，放不了。

use super::inspect::PreviewKind;
use super::inspect::support::classify;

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

/// 是声音，但谁都放不了，只用来画图标。
const SILENT_SOUNDS: &[&str] = &["ape", "wv", "mid", "midi"];
/// 是图片，但要解码插件才看得见，插件停了也画图片的图标。
const PLUGIN_PICTURES: &[&str] = &[
    "heic", "heif", "avif", "raw", "cr2", "cr3", "nef", "arw", "dng", "orf", "rw2", "raf",
];

/// 是不是声音，放不放得了都算。
pub(crate) fn is_sound(extension: &str) -> bool {
    is_audio(extension) || listed(SILENT_SOUNDS, extension)
}

/// 是不是图片，看不看得见都算。
pub(crate) fn is_picture(extension: &str) -> bool {
    listed(PLUGIN_PICTURES, extension) || classify(extension) == PreviewKind::Image
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 随附的图片、音频、视频类型列出的扩展名都认得出是什么格式，图标不用看类型名。
    #[test]
    fn every_bundled_media_extension_is_recognized() {
        type Test = fn(&str) -> bool;
        let cases: [(&str, Test); 3] = [
            ("library-image", is_picture),
            ("library-audio", is_sound),
            ("library-video", is_video),
        ];
        for (plugin, recognized) in cases {
            let path = format!(
                "{}/../External/Plugins/{plugin}/manifest.json",
                env!("CARGO_MANIFEST_DIR")
            );
            let text = std::fs::read_to_string(path).expect("清单");
            let manifest: serde_json::Value = serde_json::from_str(&text).expect("清单 JSON");
            let rules = &manifest["contributes"]["libraryKind"]["match"];
            let extensions = rules[0]["extensions"].as_array().expect("扩展名");
            for extension in extensions.iter().filter_map(|value| value.as_str()) {
                assert!(recognized(extension), "{plugin} 的 {extension}");
            }
        }
    }
}
