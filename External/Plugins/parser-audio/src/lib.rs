//! 音频标签解析器：从本地文件里读标签和流信息，按路径交回元数据候选。
//!
//! 只读文件，不写库也不决定采不采纳：同步时交回默认值，宿主只填空着的字段；手动「读取」时交回候选，
//! 宿主存进 `providerCandidates` 等用户确认。
//! 一个文件读不出来只记它自己的错误，不影响同一批的其他文件。

mod encoding;

use std::io::BufReader;
use std::path::Path;

use lofty::config::ParseOptions;
use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::mp4::{Mp4Codec, Mp4File};
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey, Tag, TagType};
use momobako_mutsuki_plugin_sdk::disk;
use momobako_mutsuki_plugin_sdk::{
    candidates::{candidates_batch, defaults_batch, put_number, put_text},
    export_mutsuki_momobako_plugin, PluginCallEnvelope,
};
use serde_json::{Map, Value};

/// 候选的来源名。同一来源再读一次会换掉上一次的候选。
const SOURCE: &str = "音频标签";
/// 同步时读的扩展名，和清单里 `parser.extensions` 一致。
const EXTENSIONS: &[&str] = &[
    "mp3", "flac", "wav", "m4a", "aac", "ogg", "opus", "ape", "wv", "aiff", "aif",
];

export_mutsuki_momobako_plugin!(
    "momobako.parser.audio",
    "0.1.0",
    protocols = ["metadata.candidates.batch", "metadata.defaults.batch"],
    requires = [],
    permissions = ["readRepository", "readMetadata", "writeCandidates"],
    handle_call
);

fn handle_call(request: PluginCallEnvelope) -> Result<Value, String> {
    match request.method.as_str() {
        // 有编码就是读过了：每次同步都会把全部文件再交来一遍。
        "metadata.defaults.batch" => defaults_batch(
            request,
            |entry| {
                EXTENSIONS.contains(&entry.extension.to_lowercase().as_str())
                    && !entry.metadata.contains_key("codec")
            },
            read_fields,
        ),
        _ => candidates_batch(request, SOURCE, read_fields),
    }
}

/// 读一个文件的标签和流信息。按内容认格式，扩展名写错也读得出；没有的字段不写。
fn read_fields(path: &Path) -> Result<Map<String, Value>, String> {
    let unknown = |error| format!("不是能识别的音频文件（{error}）");
    let file = BufReader::new(disk::open(path).map_err(|error| unknown(error.into()))?);
    // 内容认不出来的看扩展名。
    let probe = match FileType::from_path(path) {
        Some(kind) => Probe::with_file_type(file, kind),
        None => Probe::new(file),
    };
    let file = probe
        .guess_file_type()
        .map_err(Into::into)
        .and_then(|probe| probe.read())
        .map_err(unknown)?;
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
        put_number(&mut fields, key, value);
    }
    let codec = match file.file_type() {
        FileType::Mp4 => Some(mp4_codec(path)?),
        other => codec_name(other),
    };
    if let Some(codec) = codec {
        put_text(&mut fields, "codec", codec);
    }
    Ok(fields)
}

/// ID3v1 的一格文字最多这么多字节，写满的多半是截断的。
const ID3V1_TEXT: usize = 30;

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
    let short = tag.tag_type() == TagType::Id3v1;
    let texts = texts
        .into_iter()
        .filter_map(|(key, value)| Some((key, value?.into_owned())))
        .filter(|(_, value)| !short || value.chars().count() < ID3V1_TEXT)
        .collect();
    for (key, value) in encoding::repair(texts) {
        put_text(fields, key, &value);
    }
    let numbers = [
        ("trackNumber", tag.track()),
        ("discNumber", tag.disk()),
        ("year", tag.year()),
    ];
    for (key, value) in numbers {
        put_number(fields, key, value.map(u64::from));
    }
}

/// m4a 里装的是哪种编码：光看容器分不出 AAC 和 ALAC，要看音轨的说明。都不是时写容器名，下次同步不再重读。
fn mp4_codec(path: &Path) -> Result<&'static str, String> {
    let mut file = disk::open(path).map_err(|error| error.to_string())?;
    let mp4 = Mp4File::read_from(&mut file, ParseOptions::new().read_tags(false))
        .map_err(|error| format!("音轨说明读不出来（{error}）"))?;
    Ok(match mp4.properties().codec() {
        Mp4Codec::AAC => "AAC",
        Mp4Codec::ALAC => "ALAC",
        Mp4Codec::FLAC => "FLAC",
        Mp4Codec::MP3 => "MP3",
        _ => "MP4",
    })
}

/// 编码的写法。m4a 另看音轨，见 [`mp4_codec`]。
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
    use momobako_mutsuki_plugin_sdk::candidates::{batch_request, DEFAULTS_BATCH};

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

        let response = handle_call(batch_request([
            ("a.wav", good.as_path()),
            ("b.mp3", bad.as_path()),
        ]))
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

    /// 同步时只读认得的、还没读过的，没有本地文件的在线条目不读。
    #[test]
    fn defaults_fill_unread_songs() {
        let path =
            std::env::temp_dir().join(format!("momobako-default-{}.wav", std::process::id()));
        std::fs::write(&path, silent_wav()).expect("wav");
        let mut request = batch_request(std::iter::empty());
        request.method = DEFAULTS_BATCH.into();
        request.payload = serde_json::json!({ "entries": [
            { "path": "新.WAV", "absolutePath": path, "extension": "WAV", "metadata": { "durationMs": 1 } },
            { "path": "旧.wav", "absolutePath": path, "extension": "wav", "metadata": { "codec": "WAV" } },
            { "path": "在线.wav", "extension": "wav" },
            { "path": "片.mkv", "absolutePath": path, "extension": "mkv" },
        ] });
        let answer = handle_call(request);
        let _ = std::fs::remove_file(&path);
        let answer = answer.expect("batch");
        let found = answer["defaultsByPath"].as_object().expect("defaults");
        assert_eq!(found.len(), 1);
        assert_eq!(found["新.WAV"]["durationMs"], 1000);
        assert_eq!(found["新.WAV"]["codec"], "WAV");
    }
}
