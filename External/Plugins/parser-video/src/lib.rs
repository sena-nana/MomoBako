//! 视频解析器：读容器头里的时长、分辨率、编码、音轨和字幕语言，按路径交回元数据候选。
//!
//! 只读描述信息，不解码画面和声音，也不依赖 ffmpeg。每种容器一个模块，都把结果填进 [`VideoInfo`]。

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use momobako_mutsuki_plugin_sdk::{
    candidates::{candidates_batch, put_list, put_number, put_text},
    export_mutsuki_momobako_plugin, PluginCallEnvelope,
};
use serde_json::{Map, Value};

mod avi;
mod matroska;
mod mp4;

/// 候选的来源名。同一来源再读一次会换掉上一次的候选。
const SOURCE: &str = "视频信息";
/// 一次最多读进内存的描述信息。几小时的影片也只有几 MB，再大多半是坏文件。
const MAX_HEADER_BYTES: u64 = 64 * 1024 * 1024;
/// 最外层最多看这么多块。正常文件的描述信息排在最前或最后，块数远到不了；防的是塞满空块的文件。
const MAX_TOP_LEVEL: usize = 200_000;

export_mutsuki_momobako_plugin!(
    "momobako.parser.video",
    "0.1.0",
    protocols = ["metadata.candidates.batch"],
    requires = [],
    permissions = ["readRepository", "readMetadata", "writeCandidates"],
    handle_call
);

/// 从容器里读到的东西，没有的留空。
#[derive(Debug, Default, PartialEq)]
struct VideoInfo {
    container: &'static str,
    duration_ms: u64,
    size: Option<(u32, u32)>,
    video_codec: Option<String>,
    audio_codec: Option<String>,
    audio_languages: Vec<String>,
    subtitle_languages: Vec<String>,
}

fn handle_call(request: PluginCallEnvelope) -> Result<Value, String> {
    candidates_batch(request, SOURCE, read_fields)
}

/// 按文件头认容器，扩展名写错也读得出。
fn read_fields(path: &Path) -> Result<Map<String, Value>, String> {
    let file = File::open(path).map_err(|error| format!("读不出文件（{error}）"))?;
    let mut reader = BufReader::new(file);
    let mut head = Vec::new();
    reader
        .by_ref()
        .take(12)
        .read_to_end(&mut head)
        .map_err(|error| format!("读不出文件（{error}）"))?;
    let info = if head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        matroska::read(&mut reader)
    } else if head.starts_with(b"RIFF") && head.get(8..12) == Some(b"AVI ") {
        avi::read(&mut reader)
    } else if head.get(4..8).is_some_and(|kind| {
        [b"ftyp", b"moov", b"mdat", b"wide", b"free", b"skip"]
            .iter()
            .any(|k| kind == *k)
    }) {
        mp4::read(&mut reader)
    } else {
        return Err("不是能识别的视频文件".into());
    }
    .map_err(|error| format!("视频文件头有错（{error}）"))?;

    let mut fields = Map::new();
    put_text(&mut fields, "container", info.container);
    put_number(&mut fields, "durationMs", Some(info.duration_ms));
    if let Some((width, height)) = info
        .size
        .filter(|(width, height)| *width > 0 && *height > 0)
    {
        put_text(&mut fields, "resolution", &format!("{width}x{height}"));
    }
    put_text(
        &mut fields,
        "videoCodec",
        &info.video_codec.unwrap_or_default(),
    );
    put_text(
        &mut fields,
        "audioCodec",
        &info.audio_codec.unwrap_or_default(),
    );
    put_list(&mut fields, "audioLanguages", info.audio_languages);
    put_list(&mut fields, "subtitleLanguages", info.subtitle_languages);
    Ok(fields)
}

/// 语言代码。`und` 是没写语言。
fn language(code: &str) -> Option<String> {
    let code = code.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    (!code.is_empty() && code != "und").then(|| code.to_string())
}

/// 从 `bytes` 的 `at` 处读 `N` 个字节，越界是 `None`。
fn array<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..at.checked_add(N)?)?.try_into().ok()
}

#[cfg(test)]
mod tests;
