//! 音频的标题、艺人、专辑从元数据里怎么取，封面用哪个文件。

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::{AudioMeta, audio_caption, cover_file};

/// 按元数据写标题、艺人和专辑；没有时退回文件名和「通用音频」。
#[test]
fn captions_read_title_artist_and_album() {
    let empty = audio_caption("track-01.mp3", "mp3", AudioMeta::Empty);
    assert_eq!(empty.title, "track-01");
    assert_eq!(empty.subtitle, "通用音频");
    assert!(empty.album.is_empty());

    let mut fields = BTreeMap::new();
    fields.insert("title".into(), json!("  "));
    fields.insert("artist".into(), json!("某人"));
    fields.insert("artists".into(), json!([" 周杰伦 ", " ", 1, "方文山"]));
    fields.insert("album".into(), json!(" 十一月的萧邦 "));
    let full = audio_caption("track-01.mp3", "mp3", AudioMeta::Map(&fields));
    assert_eq!(full.title, "track-01", "空白标题退回文件名");
    assert_eq!(
        full.subtitle, "周杰伦 / 方文山",
        "艺人数组里的空白和非字符串丢掉，也不再看 artist"
    );
    assert_eq!(full.album, "十一月的萧邦");

    fields.insert("title".into(), json!("夜曲"));
    fields.insert("artists".into(), json!([]));
    fields.remove("album");
    let ignored = audio_caption("track-01.mp3", "mp3", AudioMeta::Map(&fields));
    assert_eq!(ignored.title, "夜曲");
    assert_eq!(
        ignored.subtitle, "通用音频",
        "空的 artists 数组不退回 artist"
    );
    assert!(ignored.album.is_empty());

    let object = json!({"artist": " 桃 ", "album": "专辑"});
    let from_object = audio_caption(
        "song.mp3",
        "mp3",
        AudioMeta::Object(object.as_object().unwrap()),
    );
    assert_eq!(from_object.title, "song");
    assert_eq!(from_object.subtitle, "桃");
    assert_eq!(from_object.album, "专辑");

    let only_album = {
        let mut fields = BTreeMap::new();
        fields.insert("album".into(), Value::String("只有专辑".into()));
        fields
    };
    let album_only = audio_caption("track-01.mp3", "mp3", AudioMeta::Map(&only_album));
    assert_eq!(album_only.subtitle, "只有专辑");
    assert_eq!(album_only.album, "只有专辑");
}

/// `thumbnailPath` 优先于 `coverArt`；只有网址的不算文件。
#[test]
fn covers_prefer_the_thumbnail_file() {
    let fields = BTreeMap::from([("coverArt".into(), json!("C:/art.png"))]);
    let meta = AudioMeta::Map(&fields);
    assert_eq!(cover_file(Some("C:/thumb.png"), meta), Some("C:/thumb.png"));
    assert_eq!(cover_file(None, meta), Some("C:/art.png"));
    assert_eq!(
        cover_file(Some("https://example.com/cover.png"), AudioMeta::Empty),
        None
    );
}
