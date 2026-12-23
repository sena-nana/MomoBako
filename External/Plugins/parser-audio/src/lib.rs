//! 音频标签解析器：从本地文件里读标签和流信息，按路径交回元数据候选。
//!
//! 只读文件，不写库也不决定采不采纳：宿主把候选存进 `providerCandidates` 等用户确认。
//! 一个文件读不出来只记它自己的错误，不影响同一批的其他文件。

use std::collections::BTreeMap;
use std::path::Path;

use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey, Tag};
use momobako_mutsuki_plugin_sdk::{export_mutsuki_momobako_plugin, PluginCallEnvelope};
use serde::Deserialize;
use serde_json::{json, Map, Value};

/// 候选的来源名。同一来源再读一次会换掉上一次的候选。
const SOURCE: &str = "音频标签";

#[derive(Debug, Deserialize)]
struct Payload {
    entries: Vec<Entry>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    path: String,
    absolute_path: String,
}

export_mutsuki_momobako_plugin!(
    "momobako.parser.audio",
    "0.1.0",
    protocols = ["metadata.candidates.batch"],
    requires = [],
    permissions = ["readRepository", "readMetadata", "writeCandidates"],
    handle_call
);

fn handle_call(request: PluginCallEnvelope) -> Result<Value, String> {
    match request.method.as_str() {
        "metadata.candidates.batch" => {
            let payload: Payload =
                serde_json::from_value(request.payload).map_err(|error| error.to_string())?;
            let mut candidates = BTreeMap::new();
            let mut errors = BTreeMap::new();
            for entry in payload.entries {
                match read_fields(Path::new(&entry.absolute_path)) {
                    Ok(fields) if fields.is_empty() => {}
                    Ok(fields) => {
                        candidates.insert(
                            entry.path,
                            json!({ "source": SOURCE, "confidence": "文件内", "fields": fields }),
                        );
                    }
                    Err(error) => {
                        errors.insert(entry.path, error);
                    }
                }
            }
            Ok(json!({ "candidatesByPath": candidates, "errorsByPath": errors }))
        }
        method => Err(format!("unsupported method: {method}")),
    }
}

/// 读一个文件的标签和流信息。按内容认格式，扩展名写错也读得出；没有的字段不写。
fn read_fields(path: &Path) -> Result<Map<String, Value>, String> {
    let file = Probe::open(path)
        .and_then(|probe| probe.guess_file_type().map_err(Into::into))
        .and_then(|probe| probe.read())
        .map_err(|error| format!("不是能识别的音频文件（{error}）"))?;
    let mut fields = Map::new();
    if let Some(tag) = file.primary_tag().or_else(|| file.first_tag()) {
        tag_fields(tag, &mut fields);
    }
    let properties = file.properties();
    let duration = properties.duration().as_millis() as u64;
    let numbers = [
        ("durationMs", (duration > 0).then_some(duration)),
        ("bitrate", properties.audio_bitrate().map(u64::from)),
        ("sampleRate", properties.sample_rate().map(u64::from)),
        ("channels", properties.channels().map(u64::from)),
    ];
    for (key, value) in numbers {
        if let Some(value) = value.filter(|value| *value > 0) {
            fields.insert(key.to_string(), json!(value));
        }
    }
    if let Some(codec) = codec_name(file.file_type()) {
        fields.insert("codec".to_string(), json!(codec));
    }
    Ok(fields)
}

fn tag_fields(tag: &Tag, fields: &mut Map<String, Value>) {
    let texts = [
        ("title", tag.title()),
        ("artist", tag.artist()),
        ("album", tag.album()),
        ("genre", tag.genre()),
        (
            "albumArtist",
            tag.get_string(&ItemKey::AlbumArtist).map(Into::into),
        ),
    ];
    for (key, value) in texts {
        // 有的写入工具在文字末尾留下 NUL。
        if let Some(value) = value {
            let value = value.trim_matches(|c: char| c == '\0' || c.is_whitespace());
            if !value.is_empty() {
                fields.insert(key.to_string(), json!(value));
            }
        }
    }
    let numbers = [
        ("trackNumber", tag.track()),
        ("discNumber", tag.disk()),
        ("year", tag.year()),
    ];
    for (key, value) in numbers {
        if let Some(value) = value.filter(|value| *value > 0) {
            fields.insert(key.to_string(), json!(value));
        }
    }
}

/// 编码的写法。m4a 里可能是 AAC 也可能是 ALAC，光看容器分不出来，不写。
fn codec_name(file_type: FileType) -> Option<&'static str> {
    Some(match file_type {
        FileType::Aac => "AAC",
        FileType::Aiff => "AIFF",
        FileType::Ape => "APE",
        FileType::Flac => "FLAC",
        FileType::Mpeg => "MP3",
        FileType::Opus => "Opus",
        FileType::Vorbis => "Vorbis",
        FileType::Wav => "WAV",
        FileType::WavPack => "WavPack",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use lofty::config::WriteOptions;
    use lofty::tag::{TagExt, TagType};

    /// 一秒 8 kHz 单声道 16 位静音。
    fn silent_wav() -> Vec<u8> {
        let data = vec![0_u8; 16_000];
        let mut wav = b"RIFF".to_vec();
        wav.extend((36 + data.len() as u32).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16_u32.to_le_bytes());
        wav.extend(1_u16.to_le_bytes());
        wav.extend(1_u16.to_le_bytes());
        wav.extend(8_000_u32.to_le_bytes());
        wav.extend(16_000_u32.to_le_bytes());
        wav.extend(2_u16.to_le_bytes());
        wav.extend(16_u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend((data.len() as u32).to_le_bytes());
        wav.extend(data);
        wav
    }

    /// 读得出标签和流信息；坏文件只记自己的错误。
    #[test]
    fn reads_tags_and_properties_and_reports_broken_files_alone() {
        let root = std::env::temp_dir().join(format!("momobako-audio-tags-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("temp dir");
        let good = root.join("a.wav");
        let bad = root.join("b.mp3");
        std::fs::write(&good, silent_wav()).expect("wav");
        std::fs::write(&bad, b"not audio").expect("bad file");
        let mut tag = Tag::new(TagType::Id3v2);
        tag.set_title("曲名".into());
        tag.set_artist(" 歌手 ".into());
        tag.set_track(3);
        tag.save_to_path(&good, WriteOptions::default())
            .expect("tag should be written");

        let entry = |path: &str, file: &Path| json!({ "path": path, "absolutePath": file });
        let response = handle_call(PluginCallEnvelope {
            method: "metadata.candidates.batch".into(),
            payload: json!({ "entries": [entry("a.wav", &good), entry("b.mp3", &bad)] }),
            runtime: Default::default(),
        })
        .expect("batch should answer");
        let fields = &response["candidatesByPath"]["a.wav"]["fields"];
        assert_eq!(fields["title"], "曲名");
        assert_eq!(fields["artist"], "歌手");
        assert_eq!(fields["trackNumber"], 3);
        assert_eq!(fields["durationMs"], 1000);
        assert_eq!(fields["sampleRate"], 8000);
        assert_eq!(fields["channels"], 1);
        assert_eq!(fields["codec"], "WAV");
        assert!(fields.get("album").is_none());
        assert!(response["errorsByPath"]["b.mp3"].is_string());
        assert!(response["candidatesByPath"].get("b.mp3").is_none());
        let _ = std::fs::remove_dir_all(root);
    }
}
